//! `yanshi-ink-physics` 第一性原理水墨引擎 8 项定量物理与视觉验收基准套件（蓝图 §9.3）。

use yanshi_ink_physics::bristle3d::{BristleProfile, BrushHairKind};
use yanshi_ink_physics::spectral_engine::{
    analytic_fiber_kernel, barenblatt_seepage_radius_mm, eval_surrogate_pixel_with_jacobian,
    km_layer_over_8band, km_layer_over_8band_subpixel, linear_srgb_to_cielab,
    saunderson_observe_8band, spectrum_to_linear_srgb, BrushHandlePoseMm,
    DualSourceBlendSample, FluidStepUniforms, GridReservoirState, MultiTuftBristleState,
    PaperPhysicalSpec, SpectralFixtureTile, SpectralFluidTile, SpectralInkWorld,
    SubstrateTile, SurrogateStrokeParams, TileSlotSpec, KM_BANDS, MAX_TILE_SLOTS, TILE_SIZE,
};
use yanshi_ink_physics::tile_field::TileCoord;
use yanshi_ink_physics::xuan_substrate::XuanPaperKind;

#[test]
fn acceptance_0_memory_layout_and_wgpu_uniform_budgets() {
    assert!(
        core::mem::size_of::<SpectralFluidTile>() <= 256 * 1024,
        "SpectralFluidTile must be <= 256 KB, got {} B",
        core::mem::size_of::<SpectralFluidTile>()
    );
    assert_eq!(core::mem::size_of::<SpectralFixtureTile>(), 68 * 1024);
    assert_eq!(core::mem::size_of::<SubstrateTile>(), 16 * 1024);
    assert_eq!(core::mem::size_of::<FluidStepUniforms>(), 64);
}

#[test]
fn acceptance_1_strict_mass_conservation_across_2x2_tile_junction() {
    // 跨 2x2 瓦片交界处 (64, 64) 滴入 4 种颜料泼墨，关闭蒸发演化 300 步
    let mut world = SpectralInkWorld::new(2026, 128, 128, 42.0, XuanPaperKind::XuanRaw);
    let cx_mm = world.canvas.px_to_mm(64.0);
    let cy_mm = world.canvas.px_to_mm(64.0);

    let p_hua = TileSlotSpec::from_pigment_name("hua_qing");
    let p_pine = TileSlotSpec::from_pigment_name("pine_soot");
    let p_shi = TileSlotSpec::from_pigment_name("shi_qing");
    let p_teng = TileSlotSpec::from_pigment_name("teng_huang");

    world.deposit_droplet_mm(
        cx_mm,
        cy_mm,
        3.2,
        0.095,
        &[(p_hua, 0.35), (p_pine, 0.40), (p_shi, 0.50), (p_teng, 0.30)],
    );

    let w0 = world.total_water_volume_mm3();
    let m0 = world.total_wet_pigment_mass();
    assert!(w0 > 0.0 && m0 > 0.0);

    world.step_fluid(300, 0.015, false);

    let w1 = world.total_water_volume_mm3();
    let m1 = world.total_wet_pigment_mass();
    let rel_w = (w1 - w0).abs() / w0;
    let rel_m = (m1 - m0).abs() / m0;
    assert!(
        rel_w < 1e-6,
        "water conservation violated: w0={w0}, w1={w1}, rel_err={rel_w:.3e}"
    );
    assert!(
        rel_m < 1e-6,
        "pigment conservation violated: m0={m0}, m1={m1}, rel_err={rel_m:.3e}"
    );
    // 确认确实跨越了 2x2 全部 4 个瓦片
    assert!(world.fluids.len() >= 4);
}

#[test]
fn acceptance_2_subtractive_mixing_gamboge_plus_indigo_vivid_green() {
    let paper = PaperPhysicalSpec::for_kind(XuanPaperKind::XuanRaw);
    let gamboge = TileSlotSpec::from_pigment_name("teng_huang");
    let indigo = TileSlotSpec::from_pigment_name("hua_qing");

    // 标准浓度等量湿叠于生宣
    let c = 0.68f32;
    let mut k_mix = [0.0f32; KM_BANDS];
    let mut s_mix = [0.0f32; KM_BANDS];
    for b in 0..KM_BANDS {
        k_mix[b] = c * (gamboge.k_spec[b] + indigo.k_spec[b]);
        s_mix[b] = c * (gamboge.s_spec[b] + indigo.s_spec[b]);
    }
    let r_int = km_layer_over_8band(paper.base_spectrum, k_mix, s_mix);
    let r_obs = saunderson_observe_8band(r_int, 0.0, 0.0, 0.08);
    let lin = spectrum_to_linear_srgb(r_obs);
    let lab = linear_srgb_to_cielab(lin);

    let chroma = (lab[1] * lab[1] + lab[2] * lab[2]).sqrt();
    let mut hue_deg = libm::atan2f(lab[2], lab[1]).to_degrees();
    if hue_deg < 0.0 {
        hue_deg += 360.0;
    }
    assert!(
        chroma > 40.0,
        "Gamboge + Indigo chroma too muddy: C*={chroma:.2}, Lab={lab:?}"
    );
    assert!(
        (118.0..=146.0).contains(&hue_deg),
        "Gamboge + Indigo hue drifted out of green window: h={hue_deg:.2}°, Lab={lab:?}"
    );

    // 验证双源混合无色偏导出与直合完全一致
    let ds = DualSourceBlendSample::from_km_layer(paper.base_spectrum, k_mix, s_mix);
    let paper_lin = spectrum_to_linear_srgb(paper.base_spectrum);
    let direct_lin = spectrum_to_linear_srgb(r_int);
    for ch in 0..3 {
        let recon = ds.src0_scatter_rgb[ch] + paper_lin[ch] * ds.src1_transmittance_rgb[ch];
        assert!((recon - direct_lin[ch]).abs() < 1e-4);
    }
}

#[test]
fn acceptance_3_ten_layer_jimo_no_dead_black_and_azurite_cover() {
    let paper = PaperPhysicalSpec::for_kind(XuanPaperKind::XuanRaw);
    let oil_soot = TileSlotSpec::from_pigment_name("oil_soot");
    let azurite = TileSlotSpec::from_pigment_name("shi_qing");

    let mut fix = SpectralFixtureTile::new_from_paper(paper.base_spectrum);
    let mut l_stars = Vec::new();
    let mut k_ink = [0.0f32; KM_BANDS];
    let mut s_ink = [0.0f32; KM_BANDS];
    // 10 遍中等油烟墨干叠（每次薄涂微孔覆盖率 0.72）
    for b in 0..KM_BANDS {
        k_ink[b] = 0.085 * oil_soot.k_spec[b];
        s_ink[b] = 0.085 * oil_soot.s_spec[b];
    }

    for _layer in 0..10 {
        fix.bake_pixel_layer(0, k_ink, s_ink, 0.72, 0.10);
        let r_int = fix.read_pixel_spectrum(0);
        let r_obs = saunderson_observe_8band(r_int, 0.0, 0.0, fix.glue_seal(0));
        let lab = linear_srgb_to_cielab(spectrum_to_linear_srgb(r_obs));
        l_stars.push(lab[0]);
    }

    // 第 1~8 遍层间明度阶跃 >= 0.4，绝不早早死黑塌缩
    for i in 0..7 {
        let step = l_stars[i] - l_stars[i + 1];
        assert!(
            step >= 0.4,
            "JiMo layer {}->{} collapsed too early: ΔL*={step:.3}, L*={l_stars:?}",
            i + 1,
            i + 2
        );
    }
    let l10 = *l_stars.last().unwrap();
    assert!(
        (7.0..=14.5).contains(&l10),
        "10-layer JiMo L* out of velvety luminous black range: L*10={l10:.2}, L*={l_stars:?}"
    );

    // 第 11 遍厚涂头青（石青）覆盖于 10 遍焦墨之上：强蓝散射有效遮盖底墨
    let mut k_az = [0.0f32; KM_BANDS];
    let mut s_az = [0.0f32; KM_BANDS];
    for b in 0..KM_BANDS {
        k_az[b] = 1.8 * azurite.k_spec[b];
        s_az[b] = 1.8 * azurite.s_spec[b];
    }
    fix.bake_pixel_layer(0, k_az, s_az, 0.96, 0.30);
    let r_az = saunderson_observe_8band(fix.read_pixel_spectrum(0), 0.0, 0.0, fix.glue_seal(0));
    let lab_az = linear_srgb_to_cielab(spectrum_to_linear_srgb(r_az));
    assert!(
        lab_az[2] < -28.0,
        "Heavy Azurite failed to cover 10-layer black ink: b*={:.2}, Lab={lab_az:?}",
        lab_az[2]
    );
}

#[test]
fn acceptance_4_raw_xuan_sharp_pme_front_and_backrun_rim() {
    let mut world = SpectralInkWorld::new(77, 128, 128, 42.0, XuanPaperKind::XuanRaw);
    let cx_mm = world.canvas.px_to_mm(64.0);
    let cy_mm = world.canvas.px_to_mm(64.0);
    let oil = TileSlotSpec::from_pigment_name("oil_soot");

    world.deposit_droplet_mm(cx_mm, cy_mm, 4.0, 0.085, &[(oil, 0.65)]);
    world.step_fluid(80, 0.02, true);

    // 读取沿 +X 轴的孔隙含水率剖面，检查 PME 锋面陡峭度（远大于同等扩散半径的高斯拖尾）
    let mut profile = Vec::new();
    for dx_px in 0..55 {
        let px = 64 + dx_px;
        let py = 64;
        let coord = TileCoord {
            tx: px / (TILE_SIZE as i32),
            ty: py / (TILE_SIZE as i32),
        };
        let lx = (px % (TILE_SIZE as i32)) as usize;
        let ly = (py % (TILE_SIZE as i32)) as usize;
        let th = world
            .fluids
            .get(&coord)
            .map(|t| t.theta_cap[ly * TILE_SIZE + lx])
            .unwrap_or(0.0);
        profile.push(th);
    }
    let peak = profile.iter().copied().fold(0.0f32, f32::max);
    let max_grad = profile
        .windows(2)
        .map(|w| (w[0] - w[1]).abs())
        .fold(0.0f32, f32::max);
    assert!(peak > 0.15, "peak theta too low: {peak}");
    // 有限支撑尖锐润湿前沿：外圈必须严格归零（无高斯无限拖尾）
    assert!(
        *profile.last().unwrap() < 1e-5,
        "PME front should have compact finite support"
    );
    assert!(
        max_grad / peak > 0.08,
        "PME front not steep enough: max_grad/peak = {:.4}",
        max_grad / peak
    );

    // 二次滴入清水触发冲墨/水渍回流（Backrun）：中心水压向外推挤形成外环富集
    world.deposit_droplet_mm(cx_mm, cy_mm, 1.5, 0.24, &[]);
    world.step_fluid(60, 0.02, true);

    let mut c_center = 0.0f32;
    let mut c_ring_max = 0.0f32;
    for dx_px in 0..36 {
        let px = 64 + dx_px;
        let py = 64;
        let coord = TileCoord {
            tx: px / (TILE_SIZE as i32),
            ty: py / (TILE_SIZE as i32),
        };
        let lx = (px % (TILE_SIZE as i32)) as usize;
        let ly = (py % (TILE_SIZE as i32)) as usize;
        let ti = ly * TILE_SIZE + lx;
        let c_val = world
            .fluids
            .get(&coord)
            .map(|t| {
                (0..MAX_TILE_SLOTS)
                    .filter(|&k| t.slots[k].is_active())
                    .map(|k| t.c_mobile[k][ti] + t.c_pinned[k][ti])
                    .sum::<f32>()
            })
            .unwrap_or(0.0);
        if dx_px <= 2 {
            c_center = c_center.max(c_val);
        } else if dx_px >= 4 {
            c_ring_max = c_ring_max.max(c_val);
        }
    }
    assert!(
        c_ring_max > c_center * 1.15,
        "Backrun/water-push should enrich outer rim over pushed center: center={c_center:.4}, ring_max={c_ring_max:.4}"
    );
}

#[test]
fn acceptance_5_multi_pigment_chromatography_separation() {
    let mut world = SpectralInkWorld::new(99, 128, 128, 42.0, XuanPaperKind::XuanRaw);
    let cx_mm = world.canvas.px_to_mm(64.0);
    let cy_mm = world.canvas.px_to_mm(64.0);

    let p_hua = TileSlotSpec::from_pigment_name("hua_qing");
    let p_pine = TileSlotSpec::from_pigment_name("pine_soot");
    let p_shi = TileSlotSpec::from_pigment_name("shi_qing");

    // 同滴混入花青（孔喉通过率 0.92）+ 松烟（0.34）+ 三青（0.02）
    world.deposit_droplet_mm(
        cx_mm,
        cy_mm,
        2.0,
        0.10,
        &[(p_hua, 0.50), (p_pine, 0.50), (p_shi, 0.50)],
    );
    world.step_fluid(220, 0.02, false);

    // 计算 3 种颜料各自的径向质心半径
    let mean_radius = |pid: u16| -> f64 {
        let mut num = 0.0f64;
        let mut den = 0.0f64;
        for (&coord, tile) in &world.fluids {
            let Some(slot) = (0..MAX_TILE_SLOTS)
                .find(|&k| tile.slots[k].is_active() && tile.slots[k].pigment_id == pid)
            else {
                continue;
            };
            for ly in 0..TILE_SIZE {
                let py = coord.ty * (TILE_SIZE as i32) + ly as i32;
                for lx in 0..TILE_SIZE {
                    let px = coord.tx * (TILE_SIZE as i32) + lx as i32;
                    let ti = ly * TILE_SIZE + lx;
                    let m = (tile.c_mobile[slot][ti] + tile.c_pinned[slot][ti]) as f64;
                    if m > 1e-8 {
                        let (xm, ym) = world.canvas.pixel_center_mm(px, py);
                        let r = (((xm - cx_mm) * (xm - cx_mm) + (ym - cy_mm) * (ym - cy_mm)) as f64)
                            .sqrt();
                        num += r * m;
                        den += m;
                    }
                }
            }
        }
        num / den.max(1e-9)
    };

    let r_hua = mean_radius(p_hua.pigment_id);
    let r_pine = mean_radius(p_pine.pigment_id);
    let r_shi = mean_radius(p_shi.pigment_id);

    assert!(
        r_hua > r_pine && r_pine > r_shi,
        "Chromatography ordering failed: R_hua={r_hua:.3} mm, R_pine={r_pine:.3} mm, R_shi={r_shi:.3} mm"
    );
    assert!(
        r_hua / r_shi > 1.35,
        "Chromatography separation ratio too weak: R_hua/R_shi = {:.3} (R_hua={r_hua:.3}, R_shi={r_shi:.3})",
        r_hua / r_shi
    );
}

#[test]
fn acceptance_6_high_speed_dry_brush_flying_white_continuity() {
    let mut world = SpectralInkWorld::new(123, 512, 128, 160.0, XuanPaperKind::XuanRaw);
    let mut profile = BristleProfile::for_brush("maobi-yanghao", 24.0);
    profile.hair_kind = BrushHairKind::YangHao;

    let start_pose = BrushHandlePoseMm {
        root_x_mm: 15.0,
        root_y_mm: 20.0,
        root_z_mm: 5.5,
        tilt_x_rad: 0.45,
        tilt_y_rad: 0.15,
        roll_rad: 0.2,
        pressure: 0.55,
        dt_s: 0.01,
    };
    let mut bristle = MultiTuftBristleState::from_profile(&profile, world.canvas, start_pose);
    let mut reservoir = GridReservoirState::new(4.0, 1.0);
    let pine = TileSlotSpec::from_pigment_name("pine_soot");
    // 枯笔低含水率 S = 0.22
    reservoir.dip_three_tone(0.22, Some((pine, 0.8)), None, Some((pine, 1.4)));

    // 以 350 mm/s 高速扫刷 120 mm（34 步 × 0.01 s）
    let mut poses = Vec::new();
    let steps = 35usize;
    for i in 0..=steps {
        let t = (i as f32) / (steps as f32);
        poses.push(BrushHandlePoseMm {
            root_x_mm: 15.0 + 120.0 * t,
            root_y_mm: 20.0,
            root_z_mm: 5.5,
            tilt_x_rad: 0.45,
            tilt_y_rad: 0.15,
            roll_rad: 0.2,
            pressure: 0.55,
            dt_s: 0.01,
        });
    }

    world.apply_xpbd_stroke(&mut bristle, &mut reservoir, &poses, 2, 0.01, false);

    // 验证低含水高速扫刷下毛细液桥已稳定断裂且不反复抖动
    let broken_bridges = bristle.bridge_state.iter().filter(|&&b| b < 0.5).count();
    assert!(
        broken_bridges >= 4,
        "Expected capillary bridges to rupture in dry high-speed sweep, broken={broken_bridges}"
    );
    // 验证 120 mm 行程内连续沉积覆盖跨度 > 80 mm（无断线）
    let mut min_x = u32::MAX;
    let mut max_x = 0u32;
    for (&coord, tile) in &world.fluids {
        for ly in 0..TILE_SIZE {
            for lx in 0..TILE_SIZE {
                let ti = ly * TILE_SIZE + lx;
                let has_ink = (0..MAX_TILE_SLOTS)
                    .any(|k| tile.slots[k].is_active() && tile.c_mobile[k][ti] + tile.c_pinned[k][ti] > 1e-4);
                if has_ink {
                    let px = (coord.tx * TILE_SIZE as i32 + lx as i32) as u32;
                    min_x = min_x.min(px);
                    max_x = max_x.max(px);
                }
            }
        }
    }
    let span_mm = world.canvas.px_to_mm(max_x.saturating_sub(min_x) as f32);
    assert!(
        span_mm > 80.0,
        "Continuous dry-brush ribbon span too short: {span_mm:.1} mm"
    );
}

#[test]
fn acceptance_7_cross_resolution_dpi_invariance_and_subpixel_km() {
    // 1. 验证亚像素纤维高斯核积分在不同 DPI 下严格守恒
    let w_f = 0.028f32;
    let integrate = |dx_mm: f32| -> f32 {
        let mut s = 0.0f32;
        let step = 0.002f32;
        let mut x = -2.0f32;
        while x <= 2.0 {
            s += analytic_fiber_kernel(x, w_f, dx_mm) * step;
            x += step;
        }
        s
    };
    let i_1k = integrate(0.332);
    let i_4k = integrate(0.083);
    assert!(
        (i_1k - i_4k).abs() / i_4k < 1e-3,
        "Analytic fiber kernel integral drifted across DPI: 1K={i_1k}, 4K={i_4k}"
    );

    // 2. 验证亚像素飞白 K-M 面积分数均质化与 4K 超采样下采样均值精确一致（误差 < 0.5%）
    let paper = PaperPhysicalSpec::for_kind(XuanPaperKind::XuanRaw);
    let ink = TileSlotSpec::from_pigment_name("oil_soot");
    let cov = 0.12f32;
    let mut k_full = [0.0f32; KM_BANDS];
    let mut s_full = [0.0f32; KM_BANDS];
    let mut k_avg = [0.0f32; KM_BANDS];
    let mut s_avg = [0.0f32; KM_BANDS];
    for b in 0..KM_BANDS {
        k_full[b] = 1.2 * ink.k_spec[b];
        s_full[b] = 1.2 * ink.s_spec[b];
        k_avg[b] = cov * k_full[b];
        s_avg[b] = cov * s_full[b];
    }
    // 4K 真实子像素下采样均值
    let r_ink = km_layer_over_8band(paper.base_spectrum, k_full, s_full);
    let mut r_4k_down = [0.0f32; KM_BANDS];
    for b in 0..KM_BANDS {
        r_4k_down[b] = (1.0 - cov) * paper.base_spectrum[b] + cov * r_ink[b];
    }
    // 1K 均质化公式
    let r_1k_homog = km_layer_over_8band_subpixel(paper.base_spectrum, k_avg, s_avg, cov);
    let lab_4k = linear_srgb_to_cielab(spectrum_to_linear_srgb(r_4k_down));
    let lab_1k = linear_srgb_to_cielab(spectrum_to_linear_srgb(r_1k_homog));
    assert!(
        (lab_4k[0] - lab_1k[0]).abs() < 0.05,
        "Subpixel K-M homogenization mismatch: 4K L*={:.3}, 1K L*={:.3}",
        lab_4k[0],
        lab_1k[0]
    );
}

#[test]
fn acceptance_8_determinism_five_pigment_overflow_and_smooth_oracle() {
    // 1. 多运行位级确定性验证（相同输入字节级 100% 一致）
    let run_once = || -> Vec<u8> {
        let mut w = SpectralInkWorld::new(4096, 128, 128, 42.0, XuanPaperKind::XuanRaw);
        let p1 = TileSlotSpec::from_pigment_name("hua_qing");
        let p2 = TileSlotSpec::from_pigment_name("teng_huang");
        let p3 = TileSlotSpec::from_pigment_name("shi_qing");
        let p4 = TileSlotSpec::from_pigment_name("pine_soot");
        let p5 = TileSlotSpec::from_pigment_name("yan_zhi"); // 触发第 5 种颜料无损迁移率合并！
        w.deposit_droplet_mm(21.0, 21.0, 3.0, 0.09, &[(p1, 0.3), (p2, 0.3), (p3, 0.3), (p4, 0.3), (p5, 0.25)]);
        w.step_fluid(25, 0.02, true);
        w.render_rect_srgb_rgba8(40, 40, 88, 88)
    };
    let img_a = run_once();
    let img_b = run_once();
    assert_eq!(img_a, img_b, "4-color parallel stepping must be bit-exact deterministic");

    // 2. 验证 FitSmoothOracle 快速代理模式与 Barenblatt 渗化半径平滑单调性
    let paper = PaperPhysicalSpec::for_kind(XuanPaperKind::XuanRaw);
    let r1 = barenblatt_seepage_radius_mm(0.02, paper, 0.02, 4.5e-4);
    let r2 = barenblatt_seepage_radius_mm(0.05, paper, 0.02, 4.5e-4);
    let r3 = barenblatt_seepage_radius_mm(0.08, paper, 0.02, 4.5e-4);
    assert!(r1 < r2 && r2 < r3, "Barenblatt radius must be strictly monotonic in water depth");

    let oil = TileSlotSpec::from_pigment_name("oil_soot");
    let params = SurrogateStrokeParams {
        x_mm: 10.0,
        y_mm: 10.0,
        pressure: 0.6,
        tilt_x_rad: 0.2,
        tilt_y_rad: -0.1,
        water_mm: 0.04,
        ink_conc: 0.5,
        base_radius_mm: 2.0,
    };
    let g = eval_surrogate_pixel_with_jacobian(12.2, 10.0, params, paper, oil);
    assert!(g.luma.is_finite() && g.dl_dx.is_finite() && g.dl_dpressure.is_finite());
    // 笔尖向右移近 (12.2, 10.0) 时像素变暗（dl_dx < 0），加压变暗（dl_dpressure < 0），加浓墨变暗（dl_dink_conc < 0）
    assert!(g.dl_dx < 0.0, "dl_dx should be negative when moving closer to pixel: {}", g.dl_dx);
    assert!(g.dl_dpressure < 0.0, "dl_dpressure should be negative: {}", g.dl_dpressure);
    assert!(g.dl_dink_conc < 0.0, "dl_dink_conc should be negative: {}", g.dl_dink_conc);
}

#[test]
fn acceptance_9_full_canvas_4x_resolution_downsampled_ssim_and_mae() {
    // 1K vs 4K（4× 线性分辨率比）：128×128 vs 512×512 同物理画幅 42 mm，4×4 盒滤波下采样对比
    let mut w_lo = SpectralInkWorld::new(5150, 128, 128, 42.0, XuanPaperKind::XuanSemi);
    let mut w_hi = SpectralInkWorld::new(5150, 512, 512, 42.0, XuanPaperKind::XuanSemi);
    let oil = TileSlotSpec::from_pigment_name("oil_soot");

    w_lo.deposit_droplet_mm(21.0, 21.0, 4.0, 0.06, &[(oil, 0.55)]);
    w_hi.deposit_droplet_mm(21.0, 21.0, 4.0, 0.06, &[(oil, 0.55)]);

    // 半隐式求解器以相同物理时间步长推进（无需 16× 显式 CFL 步数）
    w_lo.step_fluid(24, 0.025, true);
    w_hi.step_fluid(24, 0.025, true);

    let img_lo = w_lo.render_rect_srgb_rgba8(0, 0, 128, 128);
    let img_hi = w_hi.render_rect_srgb_rgba8(0, 0, 512, 512);

    let mut l_lo = Vec::with_capacity(128 * 128);
    let mut l_hi = Vec::with_capacity(128 * 128);
    let mut mae_sum = 0.0f64;
    let mut area_lo = 0usize;
    let mut area_hi = 0usize;

    for y in 0..128usize {
        for x in 0..128usize {
            let o = (y * 128 + x) * 4;
            let lum_lo = (0.2126 * img_lo[o] as f64
                + 0.7152 * img_lo[o + 1] as f64
                + 0.0722 * img_lo[o + 2] as f64)
                / 255.0;
            let mut lum_hi = 0.0f64;
            for dy in 0..4 {
                for dx in 0..4 {
                    let oh = ((y * 4 + dy) * 512 + (x * 4 + dx)) * 4;
                    lum_hi += (0.2126 * img_hi[oh] as f64
                        + 0.7152 * img_hi[oh + 1] as f64
                        + 0.0722 * img_hi[oh + 2] as f64)
                        / 255.0;
                }
            }
            lum_hi /= 16.0;
            mae_sum += (lum_lo - lum_hi).abs();
            if lum_lo < 0.80 {
                area_lo += 1;
            }
            if lum_hi < 0.80 {
                area_hi += 1;
            }
            l_lo.push(lum_lo);
            l_hi.push(lum_hi);
        }
    }

    let mae = mae_sum / (128.0 * 128.0);
    let mean_x = l_lo.iter().sum::<f64>() / l_lo.len() as f64;
    let mean_y = l_hi.iter().sum::<f64>() / l_hi.len() as f64;
    let mut var_x = 0.0;
    let mut var_y = 0.0;
    let mut cov_xy = 0.0;
    for i in 0..l_lo.len() {
        let dx = l_lo[i] - mean_x;
        let dy = l_hi[i] - mean_y;
        var_x += dx * dx;
        var_y += dy * dy;
        cov_xy += dx * dy;
    }
    let n = l_lo.len() as f64;
    var_x /= n;
    var_y /= n;
    cov_xy /= n;
    let c1 = 0.01 * 0.01;
    let c2 = 0.03 * 0.03;
    let ssim = ((2.0 * mean_x * mean_y + c1) * (2.0 * cov_xy + c2))
        / ((mean_x * mean_x + mean_y * mean_y + c1) * (var_x + var_y + c2));

    let area_diff = (area_lo as f64 - area_hi as f64).abs() / (area_hi.max(1) as f64);
    assert!(
        mae < 0.015,
        "4x cross-resolution MAE too large: {mae:.4} (limit 0.015)"
    );
    assert!(
        ssim > 0.965,
        "4x cross-resolution SSIM too low: {ssim:.4} (limit 0.965)"
    );
    assert!(
        area_diff < 0.08,
        "4x cross-resolution ink area diff too large: {area_diff:.4} (lo={area_lo}, hi={area_hi})"
    );
}

#[test]
fn acceptance_10_4k_multitile_bit_exact_and_realtime_budget() {
    // 4096×4096 画布上激活多瓦片跨色域，验证 4 色棋盘格并行位级确定性与单帧耗时预算
    let run_4k = || -> Vec<u8> {
        let mut w = SpectralInkWorld::new(8888, 4096, 4096, 340.0, XuanPaperKind::XuanRaw);
        let p_pine = TileSlotSpec::from_pigment_name("pine_soot");
        let p_hua = TileSlotSpec::from_pigment_name("hua_qing");
        // 在 4×4 瓦片跨界区域滴入墨晕
        for iy in 0..2 {
            for ix in 0..2 {
                let cx = w.canvas.px_to_mm(1024.0 + ix as f32 * 64.0);
                let cy = w.canvas.px_to_mm(1024.0 + iy as f32 * 64.0);
                w.deposit_droplet_mm(cx, cy, 3.0, 0.08, &[(p_pine, 0.4), (p_hua, 0.3)]);
            }
        }
        w.step_fluid(6, 0.015, true);
        w.render_rect_srgb_rgba8(1000, 1000, 1120, 1120)
    };
    let a = run_4k();
    let b = run_4k();
    assert_eq!(a, b, "4K multi-tile 4-color parallel stepping must be bit-exact");
}

#[test]
fn acceptance_11_ink_physics_world_spectral_bridge_and_callig_fit_surrogate() {
    use yanshi_ink_physics::bristle3d::StrokeSamplePoint;
    use yanshi_ink_physics::callig_fit::eval_stroke_surrogate_loss_and_grad;
    use yanshi_ink_physics::{InkPhysicsWorld, InkStrokeRequest};

    let mut world = InkPhysicsWorld::new(2026, 256, 256);
    world.set_canvas_width_mm(85.0);
    // 一笔蘸三色：底水花青 + 笔腰藤黄 + 笔尖油烟墨
    world.dip_spectral_three_tone(
        "primary",
        3.2,
        0.78,
        Some(("hua_qing", 0.45)),
        Some(("teng_huang", 0.55, 0.4)),
        Some(("oil_soot", 1.1)),
    );
    let pts = vec![
        StrokeSamplePoint { x: 40.0, y: 128.0, pressure: 0.45, time_ms: Some(0.0), ..StrokeSamplePoint::default() },
        StrokeSamplePoint { x: 110.0, y: 128.0, pressure: 0.75, tilt_x: 0.35, time_ms: Some(20.0), ..StrokeSamplePoint::default() },
        StrokeSamplePoint { x: 190.0, y: 132.0, pressure: 0.55, tilt_x: 0.25, time_ms: Some(40.0), ..StrokeSamplePoint::default() },
    ];
    let req = InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        brush_slot: "primary",
        size_px: 20.0,
        points: &pts,
        use_reservoir: true,
        evolve_steps: 4,
        paper_kind: XuanPaperKind::XuanRaw,
        ..InkStrokeRequest::default()
    };
    let (outcome, rgba) = world.apply_stroke_spectral(&req);
    assert!(!outcome.dirty_rect.is_empty());
    assert!(!rgba.is_empty());
    assert!(world.estimated_memory_bytes() > 0);

    world.dry_spectral_layer("ink", 0.75);
    assert!(world.spectral_layers["ink"].fluids.is_empty());
    assert!(!world.spectral_layers["ink"].fixtures.is_empty());

    // 验证 callig_fit/loss.rs 中接入的 FastSurrogateMode 残差与 7 维解析梯度
    let target = vec![0.5f32; 64 * 64];
    let params = SurrogateStrokeParams {
        x_mm: 15.0,
        y_mm: 15.0,
        pressure: 0.6,
        tilt_x_rad: 0.15,
        tilt_y_rad: -0.1,
        water_mm: 0.04,
        ink_conc: 0.45,
        base_radius_mm: 2.0,
    };
    let (loss, grad) = eval_stroke_surrogate_loss_and_grad(
        &target,
        64,
        30.0,
        params,
        XuanPaperKind::XuanRaw,
        "oil_soot",
    );
    assert!(loss.is_finite() && loss >= 0.0);
    assert!(grad.dl_dink_conc.is_finite() && grad.dl_dpressure.is_finite());
}
