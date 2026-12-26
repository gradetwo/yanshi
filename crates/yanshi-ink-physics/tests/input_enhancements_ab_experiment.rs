//! 三项进阶笔触与输入动力学增强 A/B 对比实验：
//! 1. 自然握笔倾角归零校准 (`TiltZeroCalibrator`)：消除常规 32° 握姿误触侧锋 + 释放完整侧锋动态范围；
//! 2. 入笔速度自适应藏锋 / 露锋 (`adaptive_entry_bluntness`)：慢落藏锋圆头 vs 快带露锋尖入；
//! 3. 笔尖蘸浓 + 笔腹淡墨双区蓄墨 (`TipBellyInkState`)：单笔连续浓→润→淡自然过渡。

use std::f32::consts::FRAC_PI_2;
use std::fs;
use std::path::Path;

use yanshi_ink_physics::spectral_engine::km8::TileSlotSpec;
use yanshi_ink_physics::spectral_engine::leash_stamp::{
    generate_leash_teardrop_stamps_reported_ex, LeashBrushConfig, LeashStrokeSample,
};
use yanshi_ink_physics::spectral_engine::{
    adaptive_entry_bluntness, InkPhysicsTuning, SpectralInkWorld, TiltZeroCalibrator,
    TipBellyInkState,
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

fn measure_vertical_width_px(
    rgba: &[u8],
    w: u32,
    h: u32,
    x_px: u32,
    y0: u32,
    y1: u32,
    paper_luma: f32,
) -> f32 {
    let mut cnt = 0u32;
    for y in y0.min(h)..y1.min(h) {
        let o = ((y * w + x_px.min(w - 1)) * 4) as usize;
        if srgb_luma(rgba[o], rgba[o + 1], rgba[o + 2]) < paper_luma - 24.0 {
            cnt += 1;
        }
    }
    cnt as f32
}

fn mean_luma_in_rect(rgba: &[u8], w: u32, x0: u32, y0: u32, x1: u32, y1: u32) -> f32 {
    let mut sum = 0.0f64;
    let mut cnt = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let o = ((y * w + x) * 4) as usize;
            sum += srgb_luma(rgba[o], rgba[o + 1], rgba[o + 2]) as f64;
            cnt += 1;
        }
    }
    (sum / cnt.max(1) as f64) as f32
}

fn make_line_with_tilt(
    x0: f32,
    y: f32,
    x1: f32,
    steps: usize,
    pressure: f32,
    altitude_rad: f32,
    azimuth: [f32; 2],
) -> Vec<LeashStrokeSample> {
    (0..=steps)
        .map(|i| {
            let t = (i as f32) / (steps.max(1) as f32);
            LeashStrokeSample {
                x_mm: x0 + (x1 - x0) * t,
                y_mm: y,
                pressure,
                altitude_rad,
                azimuth,
                dt_s: 0.012,
            }
        })
        .collect()
}

/// Exp 1: 自然握笔倾角归零校准
/// 模拟用户自然握姿 (tiltX=36°, tiltY=30°，约 47° 倾斜) 写上笔中锋、下笔再卧 34° (tiltX=36°, tiltY=64°) 写侧锋。
fn run_exp1_tilt_zero(calibrated: bool) -> (Vec<u8>, f32, f32, f32, f32) {
    let (w, h, w_mm) = (384u32, 224u32, 128.0f32);
    let mut world = SpectralInkWorld::new(5101, w, h, w_mm, XuanPaperKind::XuanRaw);
    world.set_physics_tuning(InkPhysicsTuning::enhanced());
    world.enable_crisp_dual_layer_deposition();

    let oil_soot = TileSlotSpec::from_pigment_name("oil_soot");
    let cal = TiltZeroCalibrator::from_resting(36.0, 30.0);

    // 上笔：自然握姿中锋 (36°, 30°)
    let (alt_upright, az_upright) = if calibrated {
        cal.map_tilt_to_leash(36.0, 30.0)
    } else {
        TiltZeroCalibrator::raw_tilt_to_leash(36.0, 30.0)
    };
    // 下笔：刻意卧笔侧锋 (36°, 64°)
    let (alt_side, az_side) = if calibrated {
        cal.map_tilt_to_leash(36.0, 64.0)
    } else {
        TiltZeroCalibrator::raw_tilt_to_leash(36.0, 64.0)
    };

    let cfg = LeashBrushConfig {
        max_width_mm: 12.0,
        softness: 0.45,
        paper_friction: 0.50,
        paper_grain: 0.65,
        initial_load: 0.52,
        capacity: 2.0,
        pigment_strength: 1.18,
        seed: 0.31,
        ..Default::default()
    };

    let s_top = make_line_with_tilt(14.0, 22.0, 114.0, 60, 0.72, alt_upright, az_upright);
    let s_bot = make_line_with_tilt(14.0, 52.0, 114.0, 60, 0.72, alt_side, az_side);
    world.apply_leash_teardrop_stroke(&s_top, cfg, oil_soot, 0, 0.016, false);
    world.apply_leash_teardrop_stroke(&s_bot, cfg, oil_soot, 0, 0.016, false);

    let rgba = world.render_rect_srgb_rgba8(0, 0, w, h);
    let paper_luma = srgb_luma(rgba[0], rgba[1], rgba[2]);
    let top_w = measure_vertical_width_px(&rgba, w, h, 192, 24, 108, paper_luma);
    let bot_w = measure_vertical_width_px(&rgba, w, h, 192, 114, 200, paper_luma);
    (
        rgba,
        alt_upright.to_degrees(),
        alt_side.to_degrees(),
        top_w,
        bot_w,
    )
}

/// Exp 2: 空中带笔速度自适应藏锋 / 露锋
fn run_exp2_adaptive_entry(adaptive: bool) -> (Vec<u8>, [f32; 3], [f32; 3]) {
    let (w, h, w_mm) = (384u32, 224u32, 128.0f32);
    let mut world = SpectralInkWorld::new(5202, w, h, w_mm, XuanPaperKind::XuanRaw);
    world.set_physics_tuning(InkPhysicsTuning::enhanced());
    world.enable_crisp_dual_layer_deposition();

    let oil_soot = TileSlotSpec::from_pigment_name("oil_soot");
    let speeds = [40.0f32, 260.0, 680.0];
    let dwells = [80.0f32, 15.0, 0.0];
    let ys = [16.0f32, 37.0, 58.0];
    let mut blunts = [1.0f32; 3];

    for i in 0..3 {
        let blunt = if adaptive {
            adaptive_entry_bluntness(speeds[i], dwells[i])
        } else {
            1.0
        };
        blunts[i] = blunt;
        let samples = make_line_with_tilt(18.0, ys[i], 112.0, 56, 0.72, FRAC_PI_2, [0.0, 1.0]);
        let cfg = LeashBrushConfig {
            max_width_mm: 13.0,
            softness: 0.42,
            paper_friction: 0.35,
            paper_grain: 0.25,
            initial_load: 0.88,
            capacity: 2.2,
            pigment_strength: 1.20,
            seed: 0.43 + (i as f32) * 0.13,
            entry_bluntness: blunt,
        };
        world.apply_leash_teardrop_stroke(&samples, cfg, oil_soot, 0, 0.016, false);
    }

    let rgba = world.render_rect_srgb_rgba8(0, 0, w, h);
    let paper_luma = srgb_luma(rgba[0], rgba[1], rgba[2]);
    // 测量起笔处（x=19mm -> 57px）的垂直宽度，量化圆钝藏锋 vs 尖锐露锋
    let mut head_widths = [0.0f32; 3];
    for i in 0..3 {
        let cy = (ys[i] * 3.0) as u32;
        head_widths[i] = measure_vertical_width_px(
            &rgba,
            w,
            h,
            57,
            cy.saturating_sub(24),
            (cy + 24).min(h),
            paper_luma,
        );
    }
    (rgba, blunts, head_widths)
}

/// Exp 3: 笔尖蘸浓 + 笔腹淡墨/水双区蓄墨（一笔分浓淡）
fn run_exp3_tip_belly_split(enable_split: bool) -> (Vec<u8>, f32, f32, f32) {
    let (w, h, w_mm) = (384u32, 224u32, 128.0f32);
    let mut world = SpectralInkWorld::new(5303, w, h, w_mm, XuanPaperKind::XuanRaw);
    world.set_physics_tuning(InkPhysicsTuning::enhanced());
    world.enable_crisp_dual_layer_deposition();

    let pine_soot = TileSlotSpec::from_pigment_name("pine_soot");
    // 两条长行笔（上：浓淡渐变横扫，下：微弧带墨）
    let s1 = make_line_with_tilt(14.0, 24.0, 114.0, 72, 0.82, FRAC_PI_2, [0.0, 1.0]);
    let s2: Vec<LeashStrokeSample> = (0..=72)
        .map(|i| {
            let t = (i as f32) / 72.0;
            LeashStrokeSample {
                x_mm: 14.0 + 100.0 * t,
                y_mm: 52.0 - 6.5 * (std::f32::consts::PI * t).sin(),
                pressure: 0.86 - 0.20 * t,
                altitude_rad: FRAC_PI_2,
                azimuth: [0.0, 1.0],
                dt_s: 0.014,
            }
        })
        .collect();

    let cfg = LeashBrushConfig {
        max_width_mm: 15.0,
        softness: 0.58,
        paper_friction: 0.35,
        paper_grain: 0.32,
        initial_load: 0.88,
        capacity: 2.8,
        pigment_strength: 0.95,
        seed: 0.55,
        ..Default::default()
    };

    let split = TipBellyInkState::dip_tip_only(1.35, 0.14, 28.0);
    for samples in [&s1, &s2] {
        let (mut stamps, rep) = generate_leash_teardrop_stamps_reported_ex(samples, cfg, true);
        if enable_split {
            split.modulate_stamps(&mut stamps);
        }
        world.deposit_leash_teardrop_stamps(
            &stamps,
            rep.effective_cfg.softness,
            pine_soot,
            18,
            0.032,
            true,
        );
    }

    let rgba = world.render_rect_srgb_rgba8(0, 0, w, h);
    // 测量上笔起笔段 (x=54..84), 中段 (x=176..206), 尾段 (x=298..328) 平均亮度
    let l_start = mean_luma_in_rect(&rgba, w, 54, 62, 84, 82);
    let l_mid = mean_luma_in_rect(&rgba, w, 176, 62, 206, 82);
    let l_end = mean_luma_in_rect(&rgba, w, 298, 62, 328, 82);
    (rgba, l_start, l_mid, l_end)
}

#[test]
fn input_enhancements_three_ab_experiments() {
    let (e1_bef, e1_bu_alt, e1_bs_alt, e1_bu_w, e1_bs_w) = run_exp1_tilt_zero(false);
    let (e1_aft, e1_au_alt, e1_as_alt, e1_au_w, e1_as_w) = run_exp1_tilt_zero(true);
    println!(
        "\n[Exp 1 - TiltZeroCalibrator]\n  BEFORE (raw):        upright_alt={e1_bu_alt:.1}deg w={e1_bu_w:.1}px | side_alt={e1_bs_alt:.1}deg w={e1_bs_w:.1}px (ratio={:.2}x)\n  AFTER  (calibrated): upright_alt={e1_au_alt:.1}deg w={e1_au_w:.1}px | side_alt={e1_as_alt:.1}deg w={e1_as_w:.1}px (ratio={:.2}x)",
        e1_bs_w / e1_bu_w.max(1.0),
        e1_as_w / e1_au_w.max(1.0),
    );
    assert!(
        (e1_au_alt - 90.0).abs() < 0.5,
        "resting grip must calibrate to strict upright 90 deg"
    );
    assert!(
        e1_au_w < e1_bu_w,
        "calibrated upright stroke must eliminate accidental side-tilt widening"
    );
    assert!(
        (e1_as_w / e1_au_w.max(1.0)) > (e1_bs_w / e1_bu_w.max(1.0)) + 0.08,
        "calibrated side-to-upright contrast ratio must expand significantly"
    );

    let (e2_bef, e2_bb, e2_bw) = run_exp2_adaptive_entry(false);
    let (e2_aft, e2_ab, e2_aw) = run_exp2_adaptive_entry(true);
    println!(
        "\n[Exp 2 - Adaptive Entry Bluntness]\n  BEFORE (fixed 1.0): blunts={:?} head_w={:?}\n  AFTER  (adaptive):  blunts={:?} head_w={:?}",
        e2_bb, e2_bw, e2_ab, e2_aw
    );
    assert!(
        e2_aw[2] < e2_bw[2] - 8.0,
        "fast aerial approach must produce sharp pointed entry ({:.1}px vs {:.1}px)",
        e2_aw[2],
        e2_bw[2]
    );
    assert!(
        e2_aw[0] > e2_aw[2] + 8.0,
        "slow landing must remain blunt ({:.1}px) while fast approach is sharp ({:.1}px)",
        e2_aw[0],
        e2_aw[2]
    );

    let (e3_bef, e3_bs, e3_bm, e3_be) = run_exp3_tip_belly_split(false);
    let (e3_aft, e3_as, e3_am, e3_ae) = run_exp3_tip_belly_split(true);
    println!(
        "\n[Exp 3 - Tip/Belly Dual-Zone Ink]\n  BEFORE (uniform): start={e3_bs:.1} -> mid={e3_bm:.1} -> end={e3_be:.1} (delta={:.1})\n  AFTER  (tip-dip): start={e3_as:.1} -> mid={e3_am:.1} -> end={e3_ae:.1} (delta={:.1})",
        e3_be - e3_bs,
        e3_ae - e3_as
    );
    assert!(
        (e3_ae - e3_as) > (e3_be - e3_bs) + 45.0,
        "tip-belly dual-zone ink must produce a strong continuous dark->light tonal graduation in one stroke"
    );
    assert!(e3_as < 45.0 && e3_ae > 80.0);

    if std::env::var("YANSHI_EXPORT_ENH_AB").ok().as_deref() == Some("1") {
        let out_dir = Path::new("/tmp/yanshi_enh_ab");
        save_raw_rgba(out_dir, "e1_before", 384, 224, &e1_bef);
        save_raw_rgba(out_dir, "e1_after", 384, 224, &e1_aft);
        save_raw_rgba(out_dir, "e2_before", 384, 224, &e2_bef);
        save_raw_rgba(out_dir, "e2_after", 384, 224, &e2_aft);
        save_raw_rgba(out_dir, "e3_before", 384, 224, &e3_bef);
        save_raw_rgba(out_dir, "e3_after", 384, 224, &e3_aft);
        let json = format!(
            r#"{{
  "e1": {{"bu_alt": {:.1}, "bs_alt": {:.1}, "bu_w": {:.1}, "bs_w": {:.1}, "au_alt": {:.1}, "as_alt": {:.1}, "au_w": {:.1}, "as_w": {:.1}}},
  "e2": {{"bw": [{:.1}, {:.1}, {:.1}], "aw": [{:.1}, {:.1}, {:.1}], "ab": [{:.2}, {:.2}, {:.2}]}},
  "e3": {{"b": [{:.1}, {:.1}, {:.1}], "a": [{:.1}, {:.1}, {:.1}]}}
}}"#,
            e1_bu_alt,
            e1_bs_alt,
            e1_bu_w,
            e1_bs_w,
            e1_au_alt,
            e1_as_alt,
            e1_au_w,
            e1_as_w,
            e2_bw[0],
            e2_bw[1],
            e2_bw[2],
            e2_aw[0],
            e2_aw[1],
            e2_aw[2],
            e2_ab[0],
            e2_ab[1],
            e2_ab[2],
            e3_bs,
            e3_bm,
            e3_be,
            e3_as,
            e3_am,
            e3_ae
        );
        fs::write(out_dir.join("metrics.json"), json).expect("write metrics.json");
    }
}
