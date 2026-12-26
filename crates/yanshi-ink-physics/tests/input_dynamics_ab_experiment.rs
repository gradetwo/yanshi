//! 非对称伪压感状态机 + 舔笔刮墨 (`wipe_ink`) + 墨量状态机 真实水墨引擎 A/B 对比实验。

use std::f32::consts::FRAC_PI_2;
use std::fs;
use std::path::Path;
use std::time::Instant;

use yanshi_ink_physics::spectral_engine::km8::TileSlotSpec;
use yanshi_ink_physics::spectral_engine::leash_stamp::{LeashBrushConfig, LeashStrokeSample};
use yanshi_ink_physics::spectral_engine::{
    synthesize_pseudo_pressure_for_leash, InkLoadEvent, InkLoadPhase, InkLoadStateMachine,
    InkPhysicsTuning, PseudoPressureMode, PseudoPressureStateMachine, SpectralInkWorld,
    INK_WIPE_DEFAULT_FLOOR,
};
use yanshi_ink_physics::xuan_substrate::XuanPaperKind;

fn srgb_luma(r: u8, g: u8, b: u8) -> f32 {
    0.2126 * (r as f32) + 0.7152 * (g as f32) + 0.0722 * (b as f32)
}

fn save_raw_rgba(dir: &Path, name: &str, w: u32, h: u32, rgba: &[u8]) {
    let _ = fs::create_dir_all(dir);
    let mut buf = Vec::with_capacity(8 + rgba.len());
    buf.extend_from_slice(&w.to_le_bytes());
    buf.extend_from_slice(&h.to_le_bytes());
    buf.extend_from_slice(rgba);
    fs::write(dir.join(format!("{name}.rgba")), buf).expect("write raw rgba");
}

/// 构造“横折钩”鼠标轨迹：起笔微顿 -> 提速行横 -> 转折顿笔 -> 下行 -> 快速挑钩出锋。
/// 原始鼠标输入压感恒定 0.5。
fn make_heng_zhe_gou_mouse_samples() -> Vec<LeashStrokeSample> {
    let mut out = Vec::new();
    let push = |out: &mut Vec<LeashStrokeSample>, x: f32, y: f32, dt_s: f32| {
        out.push(LeashStrokeSample {
            x_mm: x,
            y_mm: y,
            pressure: 0.5,
            altitude_rad: FRAC_PI_2,
            azimuth: [0.0, 1.0],
            dt_s,
        });
    };

    // 1. 起笔微顿（约 90 ms）
    for i in 0..5 {
        push(&mut out, 18.0 + (i as f32) * 0.25, 22.0, 0.018);
    }
    // 2. 横画中段（先加速行笔，后段临近折角减速）
    let n_horiz = 26usize;
    for i in 1..=n_horiz {
        let t = (i as f32) / (n_horiz as f32);
        // 中段步长快、两端慢
        let ease = t - 0.14 * (std::f32::consts::TAU * t).sin() / std::f32::consts::TAU;
        let x = 19.0 + ease * 77.0;
        let y = 22.0 - 1.2 * (std::f32::consts::PI * t).sin();
        let dt_s = if t > 0.22 && t < 0.72 { 0.008 } else { 0.018 };
        push(&mut out, x, y, dt_s);
    }
    // 3. 折角顿笔停顿（约 110 ms）
    for i in 0..6 {
        push(&mut out, 96.0, 22.0 + (i as f32) * 0.22, 0.019);
    }
    // 4. 竖画向下（中速稳行，末端略放慢蓄势）
    let n_vert = 20usize;
    for i in 1..=n_vert {
        let t = (i as f32) / (n_vert as f32);
        let x = 96.0 - 1.8 * t;
        let y = 23.3 + t * 38.0;
        let dt_s = if t < 0.75 { 0.011 } else { 0.018 };
        push(&mut out, x, y, dt_s);
    }
    // 5. 挑钩前小顿 + 快速向左上出锋
    for _ in 0..3 {
        push(&mut out, 94.2, 61.3, 0.018);
    }
    let n_hook = 12usize;
    for i in 1..=n_hook {
        let t = (i as f32) / (n_hook as f32);
        let x = 94.2 - t * 20.0;
        let y = 61.3 - t * 10.5;
        push(&mut out, x, y, 0.006);
    }
    out
}

/// 构造“长撇”鼠标轨迹：重顿起笔 -> 持续加速撇出细锋。
fn make_pie_mouse_samples() -> Vec<LeashStrokeSample> {
    let mut out = Vec::new();
    let push = |out: &mut Vec<LeashStrokeSample>, x: f32, y: f32, dt_s: f32| {
        out.push(LeashStrokeSample {
            x_mm: x,
            y_mm: y,
            pressure: 0.5,
            altitude_rad: FRAC_PI_2,
            azimuth: [0.0, 1.0],
            dt_s,
        });
    };

    // 1. 起笔顿笔（120 ms）
    for i in 0..6 {
        push(
            &mut out,
            62.0 - (i as f32) * 0.15,
            36.0 + (i as f32) * 0.18,
            0.020,
        );
    }
    // 2. 加速弧形撇出（速度逐步拉高至 ~1100 px/s）
    let n = 22usize;
    for i in 1..=n {
        let t = (i as f32) / (n as f32);
        let x = 61.2 - 42.0 * t.powf(1.32);
        let y = 37.0 + 36.0 * t.powf(1.08);
        let dt_s = (0.018 - 0.0125 * t).max(0.0055);
        push(&mut out, x, y, dt_s);
    }
    out
}

/// 测量垂直于指定列 `x_px` 的有效墨迹跨度（px），用于量化提按粗细变化。
fn measure_vertical_stroke_width_px(
    rgba: &[u8],
    w: u32,
    h: u32,
    x_px: u32,
    y0: u32,
    y1: u32,
    paper_luma: f32,
) -> f32 {
    let mut ink_px = 0u32;
    for y in y0.min(h)..y1.min(h) {
        let o = ((y * w + x_px.min(w - 1)) * 4) as usize;
        let l = srgb_luma(rgba[o], rgba[o + 1], rgba[o + 2]);
        if l < paper_luma - 28.0 {
            ink_px += 1;
        }
    }
    ink_px as f32
}

/// 测量指定矩形带内的平均亮度与飞白露白比例。
fn measure_band_stats(
    rgba: &[u8],
    w: u32,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
    paper_luma: f32,
) -> (f32, f32) {
    let mut sum = 0.0f64;
    let mut white_cnt = 0usize;
    let mut tot = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let o = ((y * w + x) * 4) as usize;
            let l = srgb_luma(rgba[o], rgba[o + 1], rgba[o + 2]);
            sum += l as f64;
            if l > paper_luma - 24.0 {
                white_cnt += 1;
            }
            tot += 1;
        }
    }
    let mean_luma = (sum / tot.max(1) as f64) as f32;
    let white_ratio = (white_cnt as f32) / (tot.max(1) as f32);
    (mean_luma, white_ratio)
}

#[derive(Debug)]
struct ExpAResult {
    rgba: Vec<u8>,
    p_min: f32,
    p_max: f32,
    mid_horiz_width_px: f32,
    corner_width_px: f32,
    hook_tip_width_px: f32,
    pie_start_width_px: f32,
    pie_tip_width_px: f32,
    stroke1_pressures: Vec<f32>,
    stroke2_pressures: Vec<f32>,
}

fn run_exp_a_pseudo_pressure(enable_pseudo: bool) -> ExpAResult {
    let (w, h, w_mm) = (384u32, 256u32, 128.0f32);
    let px_per_mm = (w as f32) / w_mm;
    let mut world = SpectralInkWorld::new(4101, w, h, w_mm, XuanPaperKind::XuanRaw);
    world.set_physics_tuning(InkPhysicsTuning::enhanced());
    world.enable_crisp_dual_layer_deposition();

    let oil_soot = TileSlotSpec::from_pigment_name("oil_soot");
    let raw_s1 = make_heng_zhe_gou_mouse_samples();
    let raw_s2 = make_pie_mouse_samples();

    let s1 = if enable_pseudo {
        synthesize_pseudo_pressure_for_leash(&raw_s1, px_per_mm, PseudoPressureMode::Mouse)
    } else {
        raw_s1
    };
    let s2 = if enable_pseudo {
        synthesize_pseudo_pressure_for_leash(&raw_s2, px_per_mm, PseudoPressureMode::Mouse)
    } else {
        raw_s2
    };

    let cfg = LeashBrushConfig {
        max_width_mm: 12.5,
        softness: 0.45,
        paper_friction: 0.35,
        paper_grain: 0.24,
        initial_load: 0.90,
        capacity: 2.2,
        pigment_strength: 1.20,
        seed: 0.37,
        ..Default::default()
    };
    world.apply_leash_teardrop_stroke(&s1, cfg, oil_soot, 0, 0.016, false);
    world.apply_leash_teardrop_stroke(&s2, cfg, oil_soot, 0, 0.016, false);

    let rgba = world.render_rect_srgb_rgba8(0, 0, w, h);
    let paper_luma = srgb_luma(rgba[0], rgba[1], rgba[2]);

    let s1_p: Vec<f32> = s1.iter().map(|s| s.pressure).collect();
    let s2_p: Vec<f32> = s2.iter().map(|s| s.pressure).collect();
    let p_min = s1_p
        .iter()
        .chain(s2_p.iter())
        .copied()
        .fold(1.0f32, f32::min);
    let p_max = s1_p
        .iter()
        .chain(s2_p.iter())
        .copied()
        .fold(0.0f32, f32::max);

    // 横画中段 (x=56mm -> 168px), 折角顿笔处 (x=96mm -> 288px, y=22mm -> 66px), 挑钩尾端 (x=78mm -> 234px)
    let mid_horiz_width_px =
        measure_vertical_stroke_width_px(&rgba, w, h, 168, 30, 100, paper_luma);
    let corner_width_px = measure_vertical_stroke_width_px(&rgba, w, h, 282, 30, 110, paper_luma);
    let hook_tip_width_px =
        measure_vertical_stroke_width_px(&rgba, w, h, 232, 130, 185, paper_luma);
    // 撇画起笔顿处 (x=61mm -> 183px, y=36mm -> 108px) vs 撇尾出锋 (x=24mm -> 72px, y=68mm -> 204px)
    let pie_start_width_px =
        measure_vertical_stroke_width_px(&rgba, w, h, 182, 80, 145, paper_luma);
    let pie_tip_width_px = measure_vertical_stroke_width_px(&rgba, w, h, 72, 170, 235, paper_luma);

    ExpAResult {
        rgba,
        p_min,
        p_max,
        mid_horiz_width_px,
        corner_width_px,
        hook_tip_width_px,
        pie_start_width_px,
        pie_tip_width_px,
        stroke1_pressures: s1_p,
        stroke2_pressures: s2_p,
    }
}

#[derive(Debug)]
struct StrokeInkMetrics {
    label: &'static str,
    start_load: f32,
    end_load: f32,
    phase_name: &'static str,
    mean_luma: f32,
    white_ratio: f32,
}

fn phase_str(p: InkLoadPhase) -> &'static str {
    match p {
        InkLoadPhase::Infinite => "Infinite",
        InkLoadPhase::Wet => "Wet",
        InkLoadPhase::Dry => "Dry",
        InkLoadPhase::Low => "Low",
        InkLoadPhase::Empty => "Empty",
    }
}

fn run_exp_b_ink_load_and_wipe(finite_mode: bool) -> (Vec<u8>, Vec<StrokeInkMetrics>) {
    let (w, h, w_mm) = (384u32, 256u32, 128.0f32);
    let mut world = SpectralInkWorld::new(4202, w, h, w_mm, XuanPaperKind::XuanRaw);
    world.set_physics_tuning(InkPhysicsTuning::enhanced());
    world.enable_crisp_dual_layer_deposition();

    let oil_soot = TileSlotSpec::from_pigment_name("oil_soot");
    let mut sm = if finite_mode {
        InkLoadStateMachine::finite(1.0)
    } else {
        InkLoadStateMachine::infinite()
    };

    let ys_mm = [13.0f32, 28.0, 43.0, 58.0, 73.0];
    let labels = [
        "S1: Dip (Wet)",
        "S2: Natural Drain",
        "S3: Wipe x2 (Dry)",
        "S4: Wipe x1 (Low)",
        "S5: Dip Again (Wet)",
    ];
    let mut records: Vec<(f32, f32, InkLoadPhase)> = Vec::with_capacity(5);

    for (idx, &y_mm) in ys_mm.iter().enumerate() {
        match idx {
            0 => {
                sm.dip_ink();
            }
            1 => {
                // 自然延续上一笔余墨
            }
            2 => {
                // 舔笔刮墨两次：从湿态直达半干出飞白态
                sm.wipe_ink();
                sm.wipe_ink();
            }
            3 => {
                // 再刮一次进入枯墨态
                sm.wipe_ink();
            }
            4 => {
                // 重新蘸墨回满
                sm.dip_ink();
            }
            _ => {}
        }

        let start_load = sm.belly_ink;
        let start_phase = sm.phase();

        // 5 笔使用完全相同的运笔轨迹与画刷参数，唯一输入差异由 InkLoadStateMachine.belly_ink 驱动
        let mut samples = Vec::with_capacity(61);
        for i in 0..=60 {
            let t = (i as f32) / 60.0;
            samples.push(LeashStrokeSample {
                x_mm: 14.0 + t * 100.0,
                y_mm,
                pressure: 0.82,
                altitude_rad: FRAC_PI_2,
                azimuth: [0.0, 1.0],
                dt_s: 0.008,
            });
        }
        let cfg = LeashBrushConfig {
            max_width_mm: 11.5,
            softness: 0.48,
            paper_friction: 0.58,
            paper_grain: 0.68,
            initial_load: start_load,
            capacity: 0.95,
            pigment_strength: 1.22,
            seed: 0.21 + (idx as f32) * 0.17,
            ..Default::default()
        };
        let report =
            world.apply_leash_teardrop_stroke_reported(&samples, cfg, oil_soot, 0, 0.016, false);
        let tr = sm.sync_after_leash_stroke(&report);
        records.push((start_load, tr.belly_ink, start_phase));
    }

    let rgba = world.render_rect_srgb_rgba8(0, 0, w, h);
    let paper_luma = srgb_luma(rgba[0], rgba[1], rgba[2]);

    let mut out = Vec::with_capacity(5);
    for (idx, &y_mm) in ys_mm.iter().enumerate() {
        let cy = (y_mm * 3.0) as u32;
        let (mean_luma, white_ratio) = measure_band_stats(
            &rgba,
            w,
            64,
            cy.saturating_sub(11),
            320,
            (cy + 11).min(h),
            paper_luma,
        );
        let (start_load, end_load, phase) = records[idx];
        out.push(StrokeInkMetrics {
            label: labels[idx],
            start_load,
            end_load,
            phase_name: phase_str(phase),
            mean_luma,
            white_ratio,
        });
    }
    (rgba, out)
}

#[test]
fn input_dynamics_pseudo_pressure_and_wipe_ink_ab_experiment() {
    // 1. 硬件压感严格透传校验（零干扰）
    let mut hw =
        PseudoPressureStateMachine::new(0.0, 0.0, 0.0, PseudoPressureMode::HardwarePassthrough);
    let hw_samples = [0.12f32, 0.37, 0.89, 0.64, 0.05];
    for (i, &expected) in hw_samples.iter().enumerate() {
        let got = hw.step(
            (i as f32) * 20.0,
            0.0,
            (i as f32 + 1.0) * 0.016,
            1.0,
            Some(expected),
        );
        assert!(
            (got - expected).abs() < 1e-6,
            "HardwarePassthrough must preserve stylus pressure verbatim: got={got}, expected={expected}"
        );
    }

    // 2. 舔笔刮墨保底与墨尽/蘸墨状态机边界校验
    let mut sm_check = InkLoadStateMachine::finite(1.0);
    for _ in 0..12 {
        sm_check.wipe_ink();
    }
    assert!(
        sm_check.belly_ink >= INK_WIPE_DEFAULT_FLOOR - 1e-5,
        "wipe_ink must respect min_floor >= 0.12, got {}",
        sm_check.belly_ink
    );
    assert!(sm_check.can_draw(), "wipe_ink must never block drawing");
    assert_eq!(sm_check.phase(), InkLoadPhase::Low);

    sm_check.apply(InkLoadEvent::Drain { amount: 0.50 });
    assert_eq!(sm_check.phase(), InkLoadPhase::Empty);
    assert!(!sm_check.can_draw());
    sm_check.dip_ink();
    assert_eq!(sm_check.phase(), InkLoadPhase::Wet);
    assert!((sm_check.belly_ink - 1.0).abs() < 1e-6);
    assert!(sm_check.can_draw());

    // 3. 伪压感 CPU 微基准（10,000 采样点）
    let bench_t0 = Instant::now();
    let mut bench_sm = PseudoPressureStateMachine::new(0.0, 0.0, 0.0, PseudoPressureMode::Mouse);
    let mut acc = 0.0f32;
    for i in 1..=10_000u32 {
        let t = (i as f32) * 0.008;
        let x = (i as f32) * 3.5;
        let y = (t * 2.0).sin() * 18.0;
        acc += bench_sm.step(x, y, t, 1.0, None);
    }
    let ns_per_sample = bench_t0.elapsed().as_nanos() as f64 / 10_000.0;
    assert!(acc.is_finite());

    // 4. 运行 Exp A: 恒定 0.5 鼠标 vs 非对称伪压感
    let a_before = run_exp_a_pseudo_pressure(false);
    let a_after = run_exp_a_pseudo_pressure(true);

    println!(
        "\n[Exp A - PseudoPressure] bench={ns_per_sample:.1} ns/sample\n  BEFORE (const 0.5): range=[{:.3}, {:.3}] mid_w={:.1}px corner_w={:.1}px hook_tip={:.1}px pie_start={:.1}px pie_tip={:.1}px\n  AFTER  (asymmetric): range=[{:.3}, {:.3}] mid_w={:.1}px corner_w={:.1}px hook_tip={:.1}px pie_start={:.1}px pie_tip={:.1}px",
        a_before.p_min,
        a_before.p_max,
        a_before.mid_horiz_width_px,
        a_before.corner_width_px,
        a_before.hook_tip_width_px,
        a_before.pie_start_width_px,
        a_before.pie_tip_width_px,
        a_after.p_min,
        a_after.p_max,
        a_after.mid_horiz_width_px,
        a_after.corner_width_px,
        a_after.hook_tip_width_px,
        a_after.pie_start_width_px,
        a_after.pie_tip_width_px,
    );

    assert!(
        (a_after.p_max - a_after.p_min) > 0.40,
        "asymmetric pseudo-pressure should produce rich dynamic range (>0.40), got {:.3}",
        a_after.p_max - a_after.p_min
    );
    assert!(
        a_after.corner_width_px > a_after.mid_horiz_width_px,
        "corner pause + turn boost should be thicker than fast mid-stroke"
    );
    assert!(
        a_after.pie_start_width_px > a_after.pie_tip_width_px + 3.0,
        "pie stroke should taper from heavy entry ({:.1}px) to sharp exit ({:.1}px)",
        a_after.pie_start_width_px,
        a_after.pie_tip_width_px
    );
    assert!(
        a_after.hook_tip_width_px < a_before.hook_tip_width_px,
        "fast hook flick must taper sharper than const-0.5 baseline without ink knot: after={:.1}px vs before={:.1}px",
        a_after.hook_tip_width_px,
        a_before.hook_tip_width_px
    );

    // 5. 运行 Exp B: 无限墨 vs 有限蓄墨 + 舔笔刮墨 (wipe_ink)
    let (b_before_rgba, b_before) = run_exp_b_ink_load_and_wipe(false);
    let (b_after_rgba, b_after) = run_exp_b_ink_load_and_wipe(true);

    println!("\n[Exp B - InkLoad + wipe_ink]");
    for i in 0..5 {
        println!(
            "  {} | BEFORE ({:8} load={:.2}->{:.2} luma={:.1} white={:.1}%) | AFTER ({:5} load={:.2}->{:.2} luma={:.1} white={:.1}%)",
            b_after[i].label,
            b_before[i].phase_name,
            b_before[i].start_load,
            b_before[i].end_load,
            b_before[i].mean_luma,
            b_before[i].white_ratio * 100.0,
            b_after[i].phase_name,
            b_after[i].start_load,
            b_after[i].end_load,
            b_after[i].mean_luma,
            b_after[i].white_ratio * 100.0,
        );
    }

    assert_eq!(b_after[0].phase_name, "Wet");
    assert_eq!(b_after[2].phase_name, "Dry");
    assert_eq!(b_after[3].phase_name, "Low");
    assert_eq!(b_after[4].phase_name, "Wet");
    assert!(
        b_after[3].white_ratio > b_after[0].white_ratio + 0.12,
        "Low dry-wiped stroke must expose much more feibai paper white than Wet stroke"
    );
    assert!(
        b_after[3].mean_luma > b_after[0].mean_luma + 25.0,
        "Low dry-wiped stroke must be visibly drier/lighter than Wet stroke"
    );
    assert!(
        (b_after[4].mean_luma - b_after[0].mean_luma).abs() < 12.0,
        "dip_ink() on S5 should restore wet ink darkness close to S1"
    );

    if std::env::var("YANSHI_EXPORT_AB").ok().as_deref() == Some("1") {
        let out_dir = Path::new("/tmp/yanshi_input_ab");
        save_raw_rgba(out_dir, "expA_before", 384, 256, &a_before.rgba);
        save_raw_rgba(out_dir, "expA_after", 384, 256, &a_after.rgba);
        save_raw_rgba(out_dir, "expB_before", 384, 256, &b_before_rgba);
        save_raw_rgba(out_dir, "expB_after", 384, 256, &b_after_rgba);

        let b_json_entries: Vec<String> = (0..5)
            .map(|i| {
                format!(
                    r#"{{"label":"{}","before_load":{:.4},"before_luma":{:.2},"before_white":{:.4},"after_start":{:.4},"after_end":{:.4},"after_phase":"{}","after_luma":{:.2},"after_white":{:.4}}}"#,
                    b_after[i].label,
                    b_before[i].start_load,
                    b_before[i].mean_luma,
                    b_before[i].white_ratio,
                    b_after[i].start_load,
                    b_after[i].end_load,
                    b_after[i].phase_name,
                    b_after[i].mean_luma,
                    b_after[i].white_ratio
                )
            })
            .collect();

        let json = format!(
            r#"{{
  "ns_per_sample": {:.2},
  "expA": {{
    "before": {{"p_min": {:.4}, "p_max": {:.4}, "mid_w": {:.2}, "corner_w": {:.2}, "hook_tip": {:.2}, "pie_start": {:.2}, "pie_tip": {:.2}}},
    "after":  {{"p_min": {:.4}, "p_max": {:.4}, "mid_w": {:.2}, "corner_w": {:.2}, "hook_tip": {:.2}, "pie_start": {:.2}, "pie_tip": {:.2}}},
    "stroke1_p_after": {:?},
    "stroke2_p_after": {:?}
  }},
  "expB": [{}]
}}"#,
            ns_per_sample,
            a_before.p_min,
            a_before.p_max,
            a_before.mid_horiz_width_px,
            a_before.corner_width_px,
            a_before.hook_tip_width_px,
            a_before.pie_start_width_px,
            a_before.pie_tip_width_px,
            a_after.p_min,
            a_after.p_max,
            a_after.mid_horiz_width_px,
            a_after.corner_width_px,
            a_after.hook_tip_width_px,
            a_after.pie_start_width_px,
            a_after.pie_tip_width_px,
            a_after.stroke1_pressures,
            a_after.stroke2_pressures,
            b_json_entries.join(",")
        );
        fs::write(out_dir.join("metrics.json"), json).expect("write metrics.json");
    }
}
