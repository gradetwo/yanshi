//! 零 DL 逆向物理求解与 `callig-ir/2.1` 增量契约合成闭环集成测试。

use yanshi_ink_physics::bristle3d::{
    expand_stroke_with_micro_actions, BristleProfile, StrokeSamplePoint,
};
use yanshi_ink_physics::callig_fit::{
    fit_calligraphy_plate, FitCalligraphyConfig, FittedMaterialParams,
};
use yanshi_ink_physics::callig_fit_ir::{
    build_continuous_bristle_ir, export_plate_ir, replay_glyph_ir, CornerPivotMicroAction,
    IrExportMeta, PlateIr, TipMicroContourIr,
};
use yanshi_ink_physics::hanzi_skeleton::{plan_calligraphy_strokes, PlanCalligraphyStrokesRequest};
use yanshi_ink_physics::xuan_substrate::XuanPaperKind;
use yanshi_ink_physics::{InkPhysicsWorld, InkStrokeRequest};

fn render_synthetic_char_rgba(ch: &str, size: u32, brush: &str, water: f32) -> Vec<u8> {
    let req = PlanCalligraphyStrokesRequest {
        text: ch.to_string(),
        script: "kaishu".to_string(),
        canvas_w: size as f32,
        canvas_h: size as f32,
        ..Default::default()
    };
    let plan = plan_calligraphy_strokes(&req);
    let mut world = InkPhysicsWorld::new(42, size, size);
    for (seq_i, st) in plan
        .characters
        .iter()
        .flat_map(|c| c.strokes.iter())
        .enumerate()
    {
        let seq = (seq_i + 1) as u64;
        let pts: Vec<StrokeSamplePoint> = st
            .points
            .iter()
            .map(|p| StrokeSamplePoint {
                x: p.x,
                y: p.y,
                pressure: p.pressure,
                tilt_x: p.tilt_x,
                tilt_y: p.tilt_y,
                width: None,
                width_left: p.width_left,
                width_right: p.width_right,
                nib_angle_deg: p.nib_angle_deg,
                dwell: (p.dwell_ms / 240.0).clamp(0.0, 1.0),
                time_ms: Some(p.time_ms),
                dwell_ms: Some(p.dwell_ms),
                z: Some(p.z),
                roll_deg: Some(p.roll_deg),
                nib_ar: p.nib_ar,
                tilt_angle_deg: p.tilt_angle_deg,
            })
            .collect();
        let stroke_req = InkStrokeRequest {
            layer_id: "synth",
            atom_seq: seq,
            brush_name: brush,
            size_px: st.brush_size_px.max(6.0),
            points: &pts,
            use_reservoir: false,
            fallback_tip_rgb: [16, 15, 14],
            fallback_belly_rgb: [28, 26, 24],
            fallback_tip_ink: 0.92,
            fallback_belly_ink: 0.72,
            fallback_water: water,
            paper_kind: XuanPaperKind::parse("xuan_raw"),
            evolve_steps: 2,
            ..InkStrokeRequest::default()
        };
        world.apply_stroke(&stroke_req);
    }
    let rect = yanshi_ink_physics::tile_field::PixelRect {
        x0: 0,
        y0: 0,
        x1: size as i32,
        y1: size as i32,
    };
    let base = vec![245u8; (size * size * 4) as usize];
    let mut out = base.clone();
    if let Some(layer) = world.layer("synth") {
        layer.composite_rect_over_base(rect, size, size, &base, &mut out);
    }
    out
}

#[test]
fn synthetic_loopback_exports_continuous_bristle_reservoir_micro_contours_and_dynamics() {
    let size = 256u32;
    let rgba = render_synthetic_char_rgba("十", size, "maobi-langhao", 0.45);
    let cfg = FitCalligraphyConfig {
        script: "kaishu".into(),
        layout_mode: "single_char".into(),
        work_size_px: 128,
        inner_passes: 2,
        seed: 2026,
        ..Default::default()
    };
    let fit_res = fit_calligraphy_plate(&rgba, size, size, "十", &cfg);
    assert_eq!(fit_res.characters.len(), 1);

    // 1. 连续 6 维虚拟毛笔毫性已解析初始化
    let mat = &fit_res.fitted_material;
    assert!(mat.stiffness.is_some());
    assert!(mat.rebound_speed.is_some());
    assert!(mat.split_threshold.is_some());
    assert!(mat.water_capacity_mul.is_some());
    assert!(mat.tip_sharpness.is_some());
    assert!(mat.depletion_scale.is_some());

    // 2. 导出 PlateIr 并校验 callig-ir/2.1 全字段
    let meta = IrExportMeta {
        plate_id: "synth_shi".into(),
        image_path: "synth_shi.png".into(),
        image_sha256: "sha256:0000".into(),
        image_width: size,
        image_height: size,
        layout_mode: "single_char".into(),
        script_variant: "auto".into(),
        ..Default::default()
    };
    let (plate_ir, _residuals) = export_plate_ir(&fit_res, &meta);

    let carrier = plate_ir
        .material
        .carrier_obs
        .as_ref()
        .expect("carrier_obs present");
    assert!(
        carrier.degradation_score < 0.72,
        "synthetic authentic ink should not be classified as stone rubbing: {:?}",
        carrier
    );

    let bristle = plate_ir
        .material
        .bristle_physics
        .as_ref()
        .expect("bristle_physics present");
    assert!(bristle.stiffness.confidence > 0.25);
    assert!(bristle.tip_sharpness.confidence > 0.25);

    // 验证 BristleProfile::from_continuous_ir 可直接消费导出的 ContinuousBristleIr
    let prof = BristleProfile::from_continuous_ir(&mat.brush_name, 18.0, bristle);
    assert!((prof.stiffness - bristle.stiffness.value).abs() < 1e-3);

    let glyph = &plate_ir.glyphs[0];
    assert!(!glyph.strokes.is_empty());
    for st in &glyph.strokes {
        assert!(st.reservoir.is_some(), "stroke reservoir must be populated");
        assert!(
            st.tips.entry_micro.is_some(),
            "entry_micro must be populated"
        );
        assert!(st.tips.exit_micro.is_some(), "exit_micro must be populated");
        let mut prev_t = -1.0_f32;
        for k in &st.centerline.knots {
            assert!(k.ink_deposition.is_some());
            assert!(k.water_content.is_some());
            assert!(k.feibai_ratio.is_some());
            assert!(k.accel_em_s2.is_some());
            let t = k.time_ms.expect("time_ms present");
            assert!(t >= prev_t, "time_ms must be monotonic non-decreasing");
            prev_t = t;
        }
    }
    if glyph.strokes.len() >= 2 {
        assert!(glyph.strokes[0].penup_duration_ms_to_next.is_some());
    }

    // 3. 验证 replay_glyph_ir 消费 TipMicroContourIr + CornerPivotMicroAction 正常渲染
    let replayed = replay_glyph_ir(glyph, &plate_ir.material, 128).expect("replay ok");
    assert_eq!(replayed.len(), 128 * 128 * 4);
}

#[test]
fn stone_rubbing_degradation_attenuates_material_confidence_vs_authentic_ink() {
    let mat = FittedMaterialParams::default();
    let auth = build_continuous_bristle_ir(&mat, 0.85, 6, 0.10);
    let rub = build_continuous_bristle_ir(&mat, 0.85, 6, 0.88);

    assert!(
        rub.water_capacity_mul.confidence < auth.water_capacity_mul.confidence * 0.65,
        "rubbing must attenuate water_capacity_mul confidence: rub={} auth={}",
        rub.water_capacity_mul.confidence,
        auth.water_capacity_mul.confidence
    );
    assert!(
        rub.depletion_scale.confidence < auth.depletion_scale.confidence * 0.65,
        "rubbing must attenuate depletion_scale confidence: rub={} auth={}",
        rub.depletion_scale.confidence,
        auth.depletion_scale.confidence
    );
    // 几何毫性（刚度/锋颖）在碑拓下仍应显著高于材质置信度
    assert!(rub.stiffness.confidence > rub.depletion_scale.confidence);
}

#[test]
fn backward_compatibility_callig_ir_2_0_deserializes_cleanly() {
    // 构造不含任何 2.1 可选字段的纯 2.0 JSON，确保严格向后兼容
    let json_2_0 = r#"{
      "ir_version": "2.0",
      "kind": "plate_fit",
      "producer": {"system":"yanshi-fit","version":"0.3.2","commit":"abc","run_id":"r1","seed":1,"config_hash":"h","created_at":"2026-01-01"},
      "source": {"plate_id":"p1","image_path":"a.png","image_sha256":"s","width":128,"height":128,"script":"kaishu","script_variant":"auto","layout_mode":"single_char","provenance_grade":"authentic"},
      "material": {
        "fitted_material": {"brush_name":"maobi-jianhao","paper_kind":"xuan_raw","water_load":0.44,"dry_edge_crispness":0.35,"ink_floor_luma":0.08,"tip_ink":0.9,"belly_ink":0.72,"size_scale":1.0},
        "side_brush_ratio": 0.2,
        "confidence": 0.85
      },
      "plate_stats": {"mean_final_loss":0.1,"mean_final_iou":0.85,"mean_final_l1":0.08,"outer_evaluations":2,"total_inner_iterations":10,"elapsed_ms":100},
      "glyphs": []
    }"#;
    let parsed: PlateIr = serde_json::from_str(json_2_0).expect("2.0 IR must deserialize");
    assert!(parsed.material.carrier_obs.is_none());
    assert!(parsed.material.bristle_physics.is_none());
    assert!(parsed.material.fitted_material.stiffness.is_none());
}

#[test]
fn expand_stroke_with_micro_actions_synthesizes_entry_pivot_exit_gestures() {
    let base: Vec<StrokeSamplePoint> = (0..5)
        .map(|i| StrokeSamplePoint {
            x: 20.0 + i as f32 * 20.0,
            y: 40.0 + if i >= 3 { (i - 2) as f32 * 20.0 } else { 0.0 },
            pressure: 0.65,
            tilt_x: 0.0,
            tilt_y: 0.0,
            width: None,
            width_left: Some(6.0),
            width_right: Some(6.0),
            nib_angle_deg: Some(45.0),
            dwell: 0.1,
            time_ms: Some(25.0 + i as f32 * 20.0),
            dwell_ms: Some(12.0),
            z: Some(0.35),
            roll_deg: Some(0.0),
            nib_ar: Some(0.6),
            tilt_angle_deg: Some(0.0),
        })
        .collect();

    let sharp_entry = TipMicroContourIr {
        protrusion_em: 45.0,
        apex_lateral_offset: 0.3,
        apex_sharpness: 0.82,
        cut_angle_deg: 38.0,
        bevel_flatness: 0.65,
        left_shoulder_bulge: 0.15,
        right_shoulder_bulge: 0.05,
    };
    let blunt_exit = TipMicroContourIr {
        protrusion_em: 30.0,
        apex_lateral_offset: 0.0,
        apex_sharpness: 0.25,
        cut_angle_deg: 0.0,
        bevel_flatness: 0.1,
        left_shoulder_bulge: 0.1,
        right_shoulder_bulge: 0.1,
    };
    let pivot = CornerPivotMicroAction {
        s_norm: 0.5,
        lift_dz: 0.22,
        press_dz: 0.15,
        brush_azimuth_delta_deg: 75.0,
        dwell_s: 0.045,
        lift_dip_delta_z: Some(0.24),
        outer_ridge_offset_em: Some([28.0, -22.0]),
        inner_fillet_radius_em: Some(16.0),
        pivot_dwell_ms: Some(45.0),
        azimuth_turn_deg: Some(75.0),
        width_bulge_ratio: Some(1.35),
    };

    let expanded = expand_stroke_with_micro_actions(
        &base,
        Some(&sharp_entry),
        Some(&blunt_exit),
        &[pivot],
        0.128,
    );
    // 起笔 +1、折笔(提+顿) +2、收笔 +1 => 至少增加 4 个物理微动作采样点
    assert!(expanded.len() >= base.len() + 3, "len={}", expanded.len());
    // 全局时间戳严格单调递增
    for w in expanded.windows(2) {
        let t0 = w[0].time_ms.unwrap();
        let t1 = w[1].time_ms.unwrap();
        assert!(t1 > t0, "non-monotonic time_ms: {t0} -> {t1}");
    }
}

#[test]
fn bristle_profile_override_drives_real_3d_physics_rendering() {
    let pts: Vec<StrokeSamplePoint> = (0..12)
        .map(|i| StrokeSamplePoint {
            x: 18.0 + i as f32 * 8.5,
            y: 64.0 + ((i as f32 * 0.45).sin() * 14.0),
            pressure: 0.72,
            tilt_x: 0.15,
            tilt_y: -0.10,
            width: None,
            width_left: Some(6.0),
            width_right: Some(6.0),
            nib_angle_deg: Some(42.0),
            dwell: 0.12,
            time_ms: Some(i as f32 * 18.0),
            dwell_ms: Some(12.0),
            z: Some(0.32),
            roll_deg: Some(0.0),
            nib_ar: Some(0.65),
            tilt_angle_deg: Some(12.0),
        })
        .collect();

    let render_with_override =
        |stiffness: f32, tip_sharpness: f32, split_threshold: f32| -> Vec<u8> {
            let mut prof = BristleProfile::for_brush("maobi-jianhao", 16.0);
            prof.stiffness = stiffness;
            prof.tip_sharpness = tip_sharpness;
            prof.split_threshold = split_threshold;
            let mut world = InkPhysicsWorld::new(77, 128, 128);
            let req = InkStrokeRequest {
                layer_id: "ov",
                atom_seq: 1,
                brush_name: "maobi-jianhao",
                size_px: 16.0,
                points: &pts,
                use_reservoir: false,
                fallback_tip_rgb: [16, 15, 14],
                fallback_belly_rgb: [28, 26, 24],
                fallback_tip_ink: 0.90,
                fallback_belly_ink: 0.70,
                fallback_water: 0.25,
                paper_kind: XuanPaperKind::parse("xuan_raw"),
                evolve_steps: 2,
                bristle_profile_override: Some(prof),
                ..InkStrokeRequest::default()
            };
            world.apply_stroke(&req);
            let rect = yanshi_ink_physics::tile_field::PixelRect {
                x0: 0,
                y0: 0,
                x1: 128,
                y1: 128,
            };
            let base = vec![245u8; 128 * 128 * 4];
            let mut out = base.clone();
            if let Some(layer) = world.layer("ov") {
                layer.composite_rect_over_base(rect, 128, 128, &base, &mut out);
            }
            out
        };

    let stiff_sharp = render_with_override(0.92, 0.95, 0.95);
    let soft_splay = render_with_override(0.18, 0.28, 0.15);
    let l1_diff: u64 = stiff_sharp
        .iter()
        .zip(soft_splay.iter())
        .map(|(a, b)| a.abs_diff(*b) as u64)
        .sum();
    assert!(
        l1_diff > 2000,
        "bristle_profile_override must measurably alter 3D brush rendering (l1_diff={})",
        l1_diff
    );
}

#[test]
fn benchmark_suite_a_simulated_rubbing_degradation_and_confidence_gating() {
    // 模拟黑底白字碑拓 + 硬二值化 + 约 8% 随机石花腐蚀斑点
    let size = 256u32;
    let auth_rgba = render_synthetic_char_rgba("口", size, "maobi-langhao", 0.42);
    let mut rub_rgba = vec![0u8; auth_rgba.len()];
    let mut rng_state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next_f32 = || -> f32 {
        rng_state = rng_state.wrapping_mul(6364136223846793005).wrapping_add(1);
        ((rng_state >> 40) as u32) as f32 / ((1u32 << 24) as f32)
    };
    for i in 0..(size * size) as usize {
        let luma = auth_rgba[i * 4];
        // 硬二值化反转（黑底白字）+ 8% 石花白斑/腐蚀黑点
        let is_stroke = luma < 180;
        let noise = next_f32();
        let v = if is_stroke {
            if noise < 0.08 {
                12u8
            } else {
                242u8
            }
        } else if noise < 0.04 {
            235u8
        } else {
            16u8
        };
        rub_rgba[i * 4] = v;
        rub_rgba[i * 4 + 1] = v;
        rub_rgba[i * 4 + 2] = v;
        rub_rgba[i * 4 + 3] = 255;
    }

    let cfg = FitCalligraphyConfig {
        script: "kaishu".into(),
        layout_mode: "single_char".into(),
        work_size_px: 128,
        inner_passes: 2,
        seed: 2027,
        ..Default::default()
    };
    let fit_rub = fit_calligraphy_plate(&rub_rgba, size, size, "口", &cfg);
    assert_eq!(fit_rub.characters.len(), 1);
    let meta = IrExportMeta {
        plate_id: "synth_rub_kou".into(),
        image_path: "synth_rub_kou.png".into(),
        image_sha256: "sha256:rub".into(),
        image_width: size,
        image_height: size,
        layout_mode: "single_char".into(),
        script_variant: "auto".into(),
        ..Default::default()
    };
    let (plate_ir, _) = export_plate_ir(&fit_rub, &meta);
    let carrier = plate_ir
        .material
        .carrier_obs
        .as_ref()
        .expect("carrier_obs present");
    assert!(
        carrier.degradation_score >= 0.55,
        "simulated stone rubbing must be diagnosed with elevated degradation_score: {:?}",
        carrier
    );
    let bristle = plate_ir
        .material
        .bristle_physics
        .as_ref()
        .expect("bristle_physics present");
    assert!(
        bristle.stiffness.confidence > bristle.depletion_scale.confidence,
        "rubbing should attenuate depletion_scale confidence relative to geometric stiffness: {:?}",
        bristle
    );
}

#[test]
fn benchmark_suite_a_multi_char_crossing_and_counter_cpu_budget() {
    let size = 256u32;
    let cfg = FitCalligraphyConfig {
        script: "kaishu".into(),
        layout_mode: "single_char".into(),
        work_size_px: 128,
        inner_passes: 2,
        seed: 2028,
        ..Default::default()
    };
    for ch in ["十", "口", "田"] {
        let rgba = render_synthetic_char_rgba(ch, size, "maobi-jianhao", 0.48);
        let t0 = std::time::Instant::now();
        let res = fit_calligraphy_plate(&rgba, size, size, ch, &cfg);
        let elapsed_ms = t0.elapsed().as_millis();
        assert_eq!(res.characters.len(), 1);
        let budget_ms: u128 = if cfg!(debug_assertions) { 15_000 } else { 3500 };
        assert!(
            elapsed_ms < budget_ms,
            "single glyph '{}' exceeded CPU budget: {} ms (budget {} ms)",
            ch,
            elapsed_ms,
            budget_ms
        );
        let fc = &res.characters[0];
        assert!(
            fc.final_metrics.soft_iou >= 0.65,
            "glyph '{}' soft_iou too low: {}",
            ch,
            fc.final_metrics.soft_iou
        );
    }
}

#[test]
fn subpixel_hairline_rapid_widening_does_not_panic_on_back_r_clamp() {
    let mut world = InkPhysicsWorld::new(42, 64, 64);
    // 复现《西江月·井冈山》fit-plate 中 r_major < 1.2 且短程铺毫触发 max_r_back clamp panic 的路径
    let pts = vec![
        StrokeSamplePoint {
            x: 16.0,
            y: 32.0,
            pressure: 0.12,
            width: Some(0.45),
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 17.2,
            y: 32.0,
            pressure: 0.40,
            width: Some(1.50),
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 18.5,
            y: 32.0,
            pressure: 0.45,
            width: Some(1.53),
            ..StrokeSamplePoint::default()
        },
    ];
    let req = InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-langhao",
        size_px: 2.0,
        points: &pts,
        preserve_stroke_width: true,
        evolve_steps: 1,
        ..InkStrokeRequest::default()
    };
    let out = world.apply_stroke(&req);
    assert!(out.dirty_rect.x1 > out.dirty_rect.x0 && out.dirty_rect.y1 > out.dirty_rect.y0);
}
