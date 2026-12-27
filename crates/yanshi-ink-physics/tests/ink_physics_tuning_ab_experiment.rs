use std::f32::consts::FRAC_PI_2;
use std::fs;
use std::path::Path;
use std::time::Instant;

use yanshi_ink_physics::spectral_engine::km8::TileSlotSpec;
use yanshi_ink_physics::spectral_engine::leash_stamp::{LeashBrushConfig, LeashStrokeSample};
use yanshi_ink_physics::spectral_engine::{InkPhysicsTuning, SpectralInkWorld};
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

#[allow(clippy::too_many_arguments)]
fn make_straight_samples(
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    steps: usize,
    pressure: f32,
    dt_s: f32,
    pause_steps_start: usize,
) -> Vec<LeashStrokeSample> {
    let mut out = Vec::with_capacity(steps + pause_steps_start + 1);
    for _ in 0..pause_steps_start {
        out.push(LeashStrokeSample {
            x_mm: x0,
            y_mm: y0,
            pressure,
            altitude_rad: FRAC_PI_2,
            azimuth: [0.0, 1.0],
            dt_s,
        });
    }
    for i in 0..=steps {
        let t = (i as f32) / (steps.max(1) as f32);
        out.push(LeashStrokeSample {
            x_mm: x0 + (x1 - x0) * t,
            y_mm: y0 + (y1 - y0) * t,
            pressure,
            altitude_rad: FRAC_PI_2,
            azimuth: [0.0, 1.0],
            dt_s,
        });
    }
    out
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
    if cnt == 0 {
        0.0
    } else {
        (sum / cnt as f64) as f32
    }
}

fn min_luma_in_rect(rgba: &[u8], w: u32, x0: u32, y0: u32, x1: u32, y1: u32) -> f32 {
    let mut best = 255.0f32;
    for y in y0..y1 {
        for x in x0..x1 {
            let o = ((y * w + x) * 4) as usize;
            best = best.min(srgb_luma(rgba[o], rgba[o + 1], rgba[o + 2]));
        }
    }
    best
}

fn run_exp1_km_optics(tuning: InkPhysicsTuning) -> (Vec<u8>, f32, f32, f32, f32, f32, f64) {
    let (w, h, w_mm) = (384u32, 256u32, 128.0f32);
    let mut world = SpectralInkWorld::new(1001, w, h, w_mm, XuanPaperKind::XuanAged);
    world.set_physics_tuning(tuning);
    world.enable_crisp_dual_layer_deposition();

    let oil_soot = TileSlotSpec::from_pigment_name("oil_soot");
    let su_mo = TileSlotSpec::from_pigment_name("su_mo");
    let hu_fen = TileSlotSpec::from_pigment_name("hu_fen");

    // 顶部 5 阶墨色条：淡(0.14)、中(0.40)、浓(0.95)、焦(1.65)、宿墨叠笔(1.25 x2)
    let strengths = [0.14f32, 0.40, 0.95, 1.65, 1.25];
    for (idx, &str_val) in strengths.iter().enumerate() {
        let x0 = 12.0 + (idx as f32) * 22.0;
        let x1 = x0 + 16.0;
        let samples = make_straight_samples(x0, 22.0, x1, 22.0, 24, 0.85, 0.016, 0);
        let cfg = LeashBrushConfig {
            max_width_mm: 12.0,
            softness: 0.4,
            paper_friction: 0.3,
            paper_grain: 0.15,
            initial_load: 0.95,
            capacity: 2.5,
            pigment_strength: str_val,
            seed: 0.21 + idx as f32 * 0.1,
            ..Default::default()
        };
        let pig = if idx == 4 { su_mo } else { oil_soot };
        world.apply_leash_teardrop_stroke(&samples, cfg, pig, 0, 0.016, false);
        if idx == 4 {
            world.apply_leash_teardrop_stroke(&samples, cfg, pig, 0, 0.016, false);
        }
    }

    // 底部：先铺一道重油烟黑墨带（并烘焙进干底），再横向扫一道胡粉不透明白颜料
    let dark_band = make_straight_samples(44.0, 42.0, 44.0, 78.0, 32, 0.92, 0.016, 0);
    let dark_cfg = LeashBrushConfig {
        max_width_mm: 24.0,
        softness: 0.4,
        paper_friction: 0.25,
        paper_grain: 0.12,
        initial_load: 0.96,
        capacity: 3.0,
        pigment_strength: 1.5,
        seed: 0.55,
        ..Default::default()
    };
    world.apply_leash_teardrop_stroke(&dark_band, dark_cfg, oil_soot, 0, 0.016, false);
    world.dry_all_to_fixture(1.0);

    let white_stroke = make_straight_samples(14.0, 60.0, 114.0, 60.0, 60, 0.88, 0.016, 0);
    let white_cfg = LeashBrushConfig {
        max_width_mm: 11.0,
        softness: 0.4,
        paper_friction: 0.25,
        paper_grain: 0.12,
        initial_load: 0.92,
        capacity: 2.5,
        pigment_strength: 0.55,
        seed: 0.77,
        ..Default::default()
    };
    world.apply_leash_teardrop_stroke(&white_stroke, white_cfg, hu_fen, 0, 0.016, false);

    let t0 = Instant::now();
    let rgba = world.render_rect_srgb_rgba8(0, 0, w, h);
    let render_ms = t0.elapsed().as_secs_f64() * 1000.0;

    // px_per_mm = 3.0
    let dan_luma = mean_luma_in_rect(&rgba, w, 46, 56, 74, 76);
    let nong_luma = mean_luma_in_rect(&rgba, w, 178, 56, 206, 76);
    let jiao_luma = min_luma_in_rect(&rgba, w, 244, 56, 272, 76);
    let sumo_luma = mean_luma_in_rect(&rgba, w, 310, 56, 338, 76);
    // 胡粉覆盖在黑墨带（x=44mm -> 132px, y=60mm -> 180px）交汇处
    let hufen_over_ink = mean_luma_in_rect(&rgba, w, 118, 172, 146, 188);

    (
        rgba,
        dan_luma,
        nong_luma,
        jiao_luma,
        sumo_luma,
        hufen_over_ink,
        render_ms,
    )
}

fn run_exp2_feibai_slits(tuning: InkPhysicsTuning) -> (Vec<u8>, f32, f32, f32, f32, f64) {
    let (w, h, w_mm) = (384u32, 256u32, 128.0f32);
    let mut world = SpectralInkWorld::new(2002, w, h, w_mm, XuanPaperKind::XuanRaw);
    world.set_physics_tuning(tuning);
    world.enable_crisp_dual_layer_deposition();

    let oil_soot = TileSlotSpec::from_pigment_name("oil_soot");

    // 1. 先落一道纵向饱墨底笔（验证飞白切缝绝对不会擦除画布已有墨层）
    let under = make_straight_samples(34.0, 10.0, 34.0, 76.0, 48, 0.85, 0.018, 0);
    let under_cfg = LeashBrushConfig {
        max_width_mm: 10.0,
        softness: 0.45,
        paper_friction: 0.35,
        paper_grain: 0.30,
        initial_load: 0.92,
        capacity: 2.0,
        pigment_strength: 1.25,
        seed: 0.13,
        ..Default::default()
    };
    world.apply_leash_teardrop_stroke(&under, under_cfg, oil_soot, 0, 0.016, false);

    // 2. 两道横向枯笔飞白交叉扫过底笔（上：中枯 load=0.26，下：重枯 load=0.16）
    let t0 = Instant::now();
    let dry_mid = make_straight_samples(14.0, 28.0, 114.0, 28.0, 64, 0.86, 0.008, 0);
    let cfg_mid = LeashBrushConfig {
        max_width_mm: 14.0,
        softness: 0.50,
        paper_friction: 0.65,
        paper_grain: 0.72,
        initial_load: 0.26,
        capacity: 1.6,
        pigment_strength: 1.2,
        seed: 0.41,
        ..Default::default()
    };
    world.apply_leash_teardrop_stroke(&dry_mid, cfg_mid, oil_soot, 0, 0.016, false);

    let dry_hi = make_straight_samples(14.0, 58.0, 114.0, 58.0, 64, 0.88, 0.006, 0);
    let cfg_hi = LeashBrushConfig {
        max_width_mm: 15.0,
        softness: 0.55,
        paper_friction: 0.70,
        paper_grain: 0.78,
        initial_load: 0.16,
        capacity: 1.6,
        pigment_strength: 1.2,
        seed: 0.83,
        ..Default::default()
    };
    world.apply_leash_teardrop_stroke(&dry_hi, cfg_hi, oil_soot, 0, 0.016, false);
    let deposit_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let rgba = world.render_rect_srgb_rgba8(0, 0, w, h);
    let paper_luma = srgb_luma(rgba[0], rgba[1], rgba[2]);

    // 统计中枯笔（非交叉段 x=150..320, y=68..100）的露白比例
    let mut white_cnt = 0usize;
    let mut tot_cnt = 0usize;
    for y in 68..100u32 {
        for x in 150..320u32 {
            let o = ((y * w + x) * 4) as usize;
            let l = srgb_luma(rgba[o], rgba[o + 1], rgba[o + 2]);
            if l > paper_luma - 18.0 {
                white_cnt += 1;
            }
            tot_cnt += 1;
        }
    }
    let mid_white_ratio = (white_cnt as f32) / (tot_cnt.max(1) as f32);

    // 统计重枯笔中心主骨（y=170..178）vs 外缘（y=158..164 & y=184..190）平均墨深差（越负说明中心主骨更实、外毛脱落更明显）
    let core_luma = mean_luma_in_rect(&rgba, w, 150, 170, 320, 178);
    let edge_luma = 0.5
        * (mean_luma_in_rect(&rgba, w, 150, 158, 320, 164)
            + mean_luma_in_rect(&rgba, w, 150, 184, 320, 190));
    let edge_minus_core = edge_luma - core_luma;

    // 交叉点（x=96..108, y=78..90）最小亮度：验证底墨完全保留，不被飞白挖穿
    let cross_mean_luma = mean_luma_in_rect(&rgba, w, 96, 78, 108, 90);
    let cross_min_luma = min_luma_in_rect(&rgba, w, 96, 78, 108, 90);

    (
        rgba,
        mid_white_ratio,
        edge_minus_core,
        cross_mean_luma,
        cross_min_luma,
        deposit_ms,
    )
}

fn run_exp3_dwell_pinning_anisotropy(
    tuning: InkPhysicsTuning,
) -> (Vec<u8>, f32, f32, f32, f32, f64) {
    let (w, h, w_mm) = (384u32, 256u32, 128.0f32);
    let mut world = SpectralInkWorld::new(3003, w, h, w_mm, XuanPaperKind::XuanRaw);
    world.set_physics_tuning(tuning);
    world.set_dual_layer_fixed_share(0.22);
    world.set_single_stroke_max_blend(true);

    let pine_soot = TileSlotSpec::from_pigment_name("pine_soot");
    let base_cfg = LeashBrushConfig {
        max_width_mm: 5.5,
        softness: 0.55,
        paper_friction: 0.45,
        paper_grain: 0.45,
        initial_load: 0.90,
        capacity: 2.2,
        pigment_strength: 0.95,
        seed: 0.31,
        ..Default::default()
    };

    let t0 = Instant::now();
    // 1. 左上：慢速带起笔停顿（涨墨顿笔，18 步停顿 * 18ms = 324ms + 慢速拖行）
    let slow_dwell = make_straight_samples(16.0, 24.0, 48.0, 24.0, 32, 0.78, 0.018, 18);
    world.apply_leash_teardrop_stroke(&slow_dwell, base_cfg, pine_soot, 0, 0.04, true);

    // 2. 右上：高速行笔（无停顿，32mm 在 0.12s 内完成 ~266 mm/s）
    let fast_sweep = make_straight_samples(76.0, 24.0, 108.0, 24.0, 24, 0.78, 0.005, 0);
    world.apply_leash_teardrop_stroke(&fast_sweep, base_cfg, pine_soot, 0, 0.04, true);

    // 3. 底部中央：饱墨顿点（直接观测竹帘纹横向各向异性展宽与干湿带水线钉扎）
    let drop_cfg = LeashBrushConfig {
        max_width_mm: 7.5,
        initial_load: 0.96,
        ..base_cfg
    };
    let drop_samples = make_straight_samples(63.6, 60.0, 64.4, 60.0, 4, 0.95, 0.025, 16);
    world.apply_leash_teardrop_stroke(&drop_samples, drop_cfg, pine_soot, 0, 0.04, true);

    // 统一推进 48 步生宣毛细渗流 + 蒸发
    world.step_fluid(48, 0.045, true);
    let fluid_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let rgba = world.render_rect_srgb_rgba8(0, 0, w, h);
    let paper_luma = srgb_luma(rgba[0], rgba[1], rgba[2]);

    let count_inked = |x0: u32, y0: u32, x1: u32, y1: u32| -> usize {
        let mut c = 0usize;
        for y in y0..y1 {
            for x in x0..x1 {
                let o = ((y * w + x) * 4) as usize;
                if srgb_luma(rgba[o], rgba[o + 1], rgba[o + 2]) < paper_luma - 8.0 {
                    c += 1;
                }
            }
        }
        c
    };

    let slow_area = count_inked(16, 20, 180, 124) as f32;
    let fast_area = count_inked(200, 20, 364, 124) as f32;
    let dwell_fast_ratio = slow_area / fast_area.max(1.0);

    // 测量底部单点墨滴（中心 x=192, y=180）的横向与纵向墨晕扩展跨度（px）
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (w, 0u32, h, 0u32);
    for y in 128..244u32 {
        for x in 110..274u32 {
            let o = ((y * w + x) * 4) as usize;
            if srgb_luma(rgba[o], rgba[o + 1], rgba[o + 2]) < paper_luma - 6.0 {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    let drop_w = (max_x.saturating_sub(min_x) + 1) as f32;
    let drop_h = (max_y.saturating_sub(min_y) + 1) as f32;
    let aniso_aspect = drop_w / drop_h.max(1.0);

    // 统计全部瓦片在干湿带（0.05..0.24）中的已钉扎质量占比
    let mut rim_pinned = 0.0f64;
    let mut rim_total = 0.0f64;
    for tile in world.fluids.values() {
        for i in 0..4096 {
            let th = tile.theta_cap[i];
            if (0.04..=0.25).contains(&th) {
                for k in 0..4 {
                    if tile.slots[k].is_active() {
                        rim_pinned += tile.c_pinned[k][i] as f64;
                        rim_total += (tile.c_pinned[k][i] + tile.c_mobile[k][i]) as f64;
                    }
                }
            }
        }
    }
    let rim_pin_frac = if rim_total > 1e-6 {
        (rim_pinned / rim_total) as f32
    } else {
        0.0
    };

    // 检查跨 64px 瓦片边界（x=191|192 穿过墨滴中心）平均相邻跳变与内部相邻跳变的超额差值，验证零方块接缝
    let mut seam_sum = 0.0f32;
    let mut interior_sum = 0.0f32;
    let rows = (135..225u32).len() as f32;
    for y in 135..225u32 {
        let luma_at = |x: u32| {
            let o = ((y * w + x) * 4) as usize;
            srgb_luma(rgba[o], rgba[o + 1], rgba[o + 2])
        };
        seam_sum += (luma_at(191) - luma_at(192)).abs();
        interior_sum +=
            0.5 * ((luma_at(189) - luma_at(190)).abs() + (luma_at(193) - luma_at(194)).abs());
    }
    let max_seam_jump = (seam_sum / rows - interior_sum / rows).max(0.0);

    (
        rgba,
        dwell_fast_ratio,
        aniso_aspect,
        rim_pin_frac,
        max_seam_jump,
        fluid_ms,
    )
}

#[test]
fn ab_experiment_all_three_enhancements() {
    let base = InkPhysicsTuning::baseline();
    let t1 = InkPhysicsTuning {
        km_dark_bypass_and_opaque_split: true,
        ..base
    };
    let t2 = InkPhysicsTuning {
        curved_feibai_slits: true,
        ..base
    };
    let t3 = InkPhysicsTuning {
        dwell_pinning_and_laid_anisotropy: true,
        ..base
    };

    let (rgba1_b, dan_b, nong_b, jiao_b, sumo_b, hufen_b, ms1_b) = run_exp1_km_optics(base);
    let (rgba1_a, dan_a, nong_a, jiao_a, sumo_a, hufen_a, ms1_a) = run_exp1_km_optics(t1);

    let (rgba2_b, white_b, edge_core_b, cross_mean_b, cross_min_b, ms2_b) =
        run_exp2_feibai_slits(base);
    let (rgba2_a, white_a, edge_core_a, cross_mean_a, cross_min_a, ms2_a) =
        run_exp2_feibai_slits(t2);

    let (rgba3_b, df_b, aniso_b, pin_b, seam_b, ms3_b) = run_exp3_dwell_pinning_anisotropy(base);
    let (rgba3_a, df_a, aniso_a, pin_a, seam_a, ms3_a) = run_exp3_dwell_pinning_anisotropy(t3);

    if std::env::var("YANSHI_EXPORT_AB").ok().as_deref() == Some("1") {
        let out_dir = Path::new("/tmp/yanshi_ab_exp");
        save_raw_rgba(out_dir, "exp1_before", 384, 256, &rgba1_b);
        save_raw_rgba(out_dir, "exp1_after", 384, 256, &rgba1_a);
        save_raw_rgba(out_dir, "exp2_before", 384, 256, &rgba2_b);
        save_raw_rgba(out_dir, "exp2_after", 384, 256, &rgba2_a);
        save_raw_rgba(out_dir, "exp3_before", 384, 256, &rgba3_b);
        save_raw_rgba(out_dir, "exp3_after", 384, 256, &rgba3_a);

        let metrics = format!(
            concat!(
                "{{\n",
                "  \"exp1\": {{\"dan_b\": {:.2}, \"dan_a\": {:.2}, \"nong_b\": {:.2}, \"nong_a\": {:.2}, \"jiao_b\": {:.2}, \"jiao_a\": {:.2}, \"sumo_b\": {:.2}, \"sumo_a\": {:.2}, \"hufen_b\": {:.2}, \"hufen_a\": {:.2}, \"ms_b\": {:.2}, \"ms_a\": {:.2}}},\n",
                "  \"exp2\": {{\"white_b\": {:.4}, \"white_a\": {:.4}, \"edge_core_b\": {:.2}, \"edge_core_a\": {:.2}, \"cross_mean_b\": {:.2}, \"cross_mean_a\": {:.2}, \"cross_min_b\": {:.2}, \"cross_min_a\": {:.2}, \"ms_b\": {:.2}, \"ms_a\": {:.2}}},\n",
                "  \"exp3\": {{\"dwell_fast_b\": {:.3}, \"dwell_fast_a\": {:.3}, \"aniso_b\": {:.3}, \"aniso_a\": {:.3}, \"rim_pin_b\": {:.4}, \"rim_pin_a\": {:.4}, \"seam_b\": {:.2}, \"seam_a\": {:.2}, \"ms_b\": {:.2}, \"ms_a\": {:.2}}}\n",
                "}}\n"
            ),
            dan_b, dan_a, nong_b, nong_a, jiao_b, jiao_a, sumo_b, sumo_a, hufen_b, hufen_a, ms1_b, ms1_a,
            white_b, white_a, edge_core_b, edge_core_a, cross_mean_b, cross_mean_a, cross_min_b, cross_min_a, ms2_b, ms2_a,
            df_b, df_a, aniso_b, aniso_a, pin_b, pin_a, seam_b, seam_a, ms3_b, ms3_a,
        );
        fs::write(out_dir.join("metrics.json"), &metrics).expect("write metrics.json");
        println!("{metrics}");
    }

    assert!(
        (dan_a - dan_b).abs() < 3.0,
        "dan wash drifted: {dan_b} -> {dan_a}"
    );
    assert!(
        nong_a < nong_b - 6.0,
        "nong ink should deepen: {nong_b} -> {nong_a}"
    );
    assert!(
        jiao_a < 18.0 && jiao_a < jiao_b - 8.0,
        "jiao ink should be rich black: {jiao_b} -> {jiao_a}"
    );
    assert!(
        sumo_a < sumo_b - 6.0,
        "su_mo stack should deepen: {sumo_b} -> {sumo_a}"
    );
    assert!(
        hufen_a > hufen_b + 8.0,
        "hu_fen over dark ink should be brighter: {hufen_b} -> {hufen_a}"
    );

    assert!(
        white_a > white_b + 0.03,
        "feibai white ratio should rise: {white_b} -> {white_a}"
    );
    assert!(cross_mean_a <= cross_mean_b + 8.0 && cross_min_a < 45.0, "crossing stroke must not erase existing ink: {cross_mean_b}->{cross_mean_a}, min {cross_min_a}");

    assert!(
        df_a > df_b + 0.10,
        "dwell/fast area ratio should increase: {df_b} -> {df_a}"
    );
    assert!(
        aniso_a > aniso_b + 0.05,
        "laid-paper horizontal anisotropy should increase: {aniso_b} -> {aniso_a}"
    );
    assert!(
        pin_a > pin_b + 0.03,
        "dry-band rim pinning should increase: {pin_b} -> {pin_a}"
    );
    assert!(seam_a < 4.0, "tile boundary seam jump too high: {seam_a}");
}
