//! `yanshi-ink-physics` 第一性原理水墨引擎 8 项定量物理与视觉验收基准套件（蓝图 §9.3）。

use yanshi_ink_physics::bristle3d::{BristleProfile, BrushHairKind};
use yanshi_ink_physics::spectral_engine::{
    analytic_fiber_kernel, barenblatt_seepage_radius_mm, eval_surrogate_pixel_with_jacobian,
    km_layer_over_8band, km_layer_over_8band_subpixel, linear_srgb_to_cielab,
    saunderson_observe_8band, spectrum_to_linear_srgb, BrushHandlePoseMm, DualSourceBlendSample,
    FluidStepUniforms, GridReservoirState, MultiTuftBristleState, PaperPhysicalSpec,
    SpectralFixtureTile, SpectralFluidTile, SpectralInkWorld, SubstrateTile, SurrogateStrokeParams,
    TileSlotSpec, KM_BANDS, MAX_TILE_SLOTS, TILE_SIZE,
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
                        let r = (((xm - cx_mm) * (xm - cx_mm) + (ym - cy_mm) * (ym - cy_mm))
                            as f64)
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
                let has_ink = (0..MAX_TILE_SLOTS).any(|k| {
                    tile.slots[k].is_active() && tile.c_mobile[k][ti] + tile.c_pinned[k][ti] > 1e-4
                });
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
        w.deposit_droplet_mm(
            21.0,
            21.0,
            3.0,
            0.09,
            &[(p1, 0.3), (p2, 0.3), (p3, 0.3), (p4, 0.3), (p5, 0.25)],
        );
        w.step_fluid(25, 0.02, true);
        w.render_rect_srgb_rgba8(40, 40, 88, 88)
    };
    let img_a = run_once();
    let img_b = run_once();
    assert_eq!(
        img_a, img_b,
        "4-color parallel stepping must be bit-exact deterministic"
    );

    // 2. 验证 FitSmoothOracle 快速代理模式与 Barenblatt 渗化半径平滑单调性
    let paper = PaperPhysicalSpec::for_kind(XuanPaperKind::XuanRaw);
    let r1 = barenblatt_seepage_radius_mm(0.02, paper, 0.02, 4.5e-4);
    let r2 = barenblatt_seepage_radius_mm(0.05, paper, 0.02, 4.5e-4);
    let r3 = barenblatt_seepage_radius_mm(0.08, paper, 0.02, 4.5e-4);
    assert!(
        r1 < r2 && r2 < r3,
        "Barenblatt radius must be strictly monotonic in water depth"
    );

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
    assert!(
        g.dl_dx < 0.0,
        "dl_dx should be negative when moving closer to pixel: {}",
        g.dl_dx
    );
    assert!(
        g.dl_dpressure < 0.0,
        "dl_dpressure should be negative: {}",
        g.dl_dpressure
    );
    assert!(
        g.dl_dink_conc < 0.0,
        "dl_dink_conc should be negative: {}",
        g.dl_dink_conc
    );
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
    assert_eq!(
        a, b,
        "4K multi-tile 4-color parallel stepping must be bit-exact"
    );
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
        StrokeSamplePoint {
            x: 40.0,
            y: 128.0,
            pressure: 0.45,
            time_ms: Some(0.0),
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 110.0,
            y: 128.0,
            pressure: 0.75,
            tilt_x: 0.35,
            time_ms: Some(20.0),
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 190.0,
            y: 132.0,
            pressure: 0.55,
            tilt_x: 0.25,
            time_ms: Some(40.0),
            ..StrokeSamplePoint::default()
        },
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

#[test]
fn acceptance_12_transparent_delta_sparse_arc_three_tone_and_no_gray_box() {
    use yanshi_ink_physics::bristle3d::{EntryStyle, ExitStyle, StrokeSamplePoint};
    use yanshi_ink_physics::xuan_substrate::XuanPaperKind;
    use yanshi_ink_physics::{InkPhysicsWorld, InkStrokeRequest};

    // 1. P0-1: 空白宣纸区域 alpha == 0（零灰框）+ 第二笔不二次叠暗第一笔未交叉像素
    let mut world = InkPhysicsWorld::new(12001, 512, 256);
    world.set_canvas_width_mm(200.0);
    let pts1 = vec![
        StrokeSamplePoint {
            x: 60.0,
            y: 120.0,
            pressure: 0.78,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 260.0,
            y: 120.0,
            pressure: 0.78,
            ..Default::default()
        },
    ];
    let req1 = InkStrokeRequest {
        layer_id: "ink",
        brush_name: "maobi-yanghao-wash",
        size_px: 26.0,
        points: &pts1,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanRaw,
        fallback_water: 0.72,
        fallback_tip_ink: 0.92,
        fallback_belly_ink: 0.65,
        evolve_steps: 4,
        ..Default::default()
    };
    let (out1, rgba1) = world.apply_stroke_spectral(&req1);
    assert!(!out1.dirty_rect.is_empty());
    // 四个角必须是纯透明空白纸面（alpha == 0），绝不能出现灰色脏矩形
    let w1 = out1.dirty_rect.width();
    let h1 = out1.dirty_rect.height();
    assert_eq!(rgba1[3], 0, "top-left blank paper must have alpha=0");
    assert_eq!(
        rgba1[(w1 - 1) * 4 + 3],
        0,
        "top-right blank paper must have alpha=0"
    );
    assert_eq!(
        rgba1[((h1 - 1) * w1) * 4 + 3],
        0,
        "bottom-left blank paper must have alpha=0"
    );
    assert_eq!(
        rgba1[((h1 - 1) * w1 + (w1 - 1)) * 4 + 3],
        0,
        "bottom-right blank paper must have alpha=0"
    );

    // P0-2 + P1-2: 2 控制点 200px 长线段起/中/尾均必须连续落墨，且羊毫大笔浓淡充足
    let check_ink_near =
        |rgba: &[u8], rect: yanshi_ink_physics::tile_field::PixelRect, gx: i32, gy: i32| -> u8 {
            let rw = rect.width() as i32;
            let rh = rect.height() as i32;
            let mut max_a = 0u8;
            for dy in -12..=12 {
                for dx in -12..=12 {
                    let lx = gx + dx - rect.x0;
                    let ly = gy + dy - rect.y0;
                    if lx >= 0 && lx < rw && ly >= 0 && ly < rh {
                        let a = rgba[((ly * rw + lx) as usize) * 4 + 3];
                        max_a = max_a.max(a);
                    }
                }
            }
            max_a
        };
    let a_start = check_ink_near(&rgba1, out1.dirty_rect, 65, 120);
    let a_mid = check_ink_near(&rgba1, out1.dirty_rect, 160, 120);
    let a_end = check_ink_near(&rgba1, out1.dirty_rect, 255, 120);
    assert!(
        a_start >= 60,
        "2-point sparse stroke start dropped: alpha={a_start}"
    );
    assert!(
        a_mid >= 60,
        "2-point sparse stroke mid dropped: alpha={a_mid}"
    );
    assert!(
        a_end >= 60,
        "2-point sparse stroke end dropped: alpha={a_end}"
    );
    assert!(
        out1.effective_ink_density >= 0.18,
        "maobi-yanghao-wash should deposit rich ink, got {}",
        out1.effective_ink_density
    );

    // 第二笔仅在右端交叉：第一笔左端（x=70, y=120）在第二笔增量中必须 alpha==0（不二次叠暗）
    let pts2 = vec![
        StrokeSamplePoint {
            x: 220.0,
            y: 60.0,
            pressure: 0.75,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 220.0,
            y: 180.0,
            pressure: 0.75,
            ..Default::default()
        },
    ];
    let req2 = InkStrokeRequest {
        layer_id: "ink",
        brush_name: "maobi-jianhao",
        size_px: 20.0,
        points: &pts2,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanRaw,
        fallback_water: 0.65,
        fallback_tip_ink: 0.90,
        fallback_belly_ink: 0.55,
        evolve_steps: 3,
        ..Default::default()
    };
    let (out2, rgba2) = world.apply_stroke_spectral(&req2);
    assert_eq!(rgba2[3], 0, "second stroke blank corner must be alpha=0");
    // 交叉点上方/下方之外的第一笔像素（若落入 dirty_rect）不应被二次加深
    let rx_far = 160 - out2.dirty_rect.x0;
    let ry_far = 120 - out2.dirty_rect.y0;
    if rx_far >= 0
        && rx_far < out2.dirty_rect.width() as i32
        && ry_far >= 0
        && ry_far < out2.dirty_rect.height() as i32
    {
        let a_far = rgba2[((ry_far * out2.dirty_rect.width() as i32 + rx_far) as usize) * 4 + 3];
        assert!(
            a_far <= 8,
            "prior stroke outside stroke 2 must not be darkened, got alpha={a_far}"
        );
    }

    // 2. P1-1: 单点落笔（点画）不断墨、熟宣垂露收笔连续饱满
    let dot_pts = vec![StrokeSamplePoint {
        x: 350.0,
        y: 120.0,
        pressure: 0.85,
        ..Default::default()
    }];
    let dot_req = InkStrokeRequest {
        layer_id: "callig",
        brush_name: "maobi-shufa",
        size_px: 22.0,
        points: &dot_pts,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanSized,
        fallback_water: 0.68,
        fallback_tip_ink: 0.95,
        fallback_belly_ink: 0.75,
        entry_style: EntryStyle::CangFeng,
        exit_style: ExitStyle::ChuiLu,
        evolve_steps: 1,
        ..Default::default()
    };
    let (dot_out, dot_rgba) = world.apply_stroke_spectral(&dot_req);
    let dot_a = check_ink_near(&dot_rgba, dot_out.dirty_rect, 350, 120);
    assert!(
        dot_a >= 50,
        "single-point dot must deposit visible ink, got alpha={dot_a}"
    );

    // 3. P1-2: three_tone_dip（底花青 + 腰藤黄 + 尖胭脂）起笔段必须可见胭脂偏红且不被裁切
    let mut w3 = InkPhysicsWorld::new(12002, 512, 256);
    w3.set_canvas_width_mm(200.0);
    w3.dip_spectral_three_tone(
        "primary",
        5.0,
        0.78,
        Some(("indigo", 0.55)),
        Some(("gamboge", 0.75, 0.2)),
        Some(("carmine", 0.95)),
    );
    let pts3 = vec![
        StrokeSamplePoint {
            x: 60.0,
            y: 128.0,
            pressure: 0.72,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 220.0,
            y: 128.0,
            pressure: 0.80,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 380.0,
            y: 128.0,
            pressure: 0.65,
            ..Default::default()
        },
    ];
    let req3 = InkStrokeRequest {
        layer_id: "color",
        brush_name: "maobi-jianhao",
        brush_slot: "primary",
        use_reservoir: true,
        size_px: 28.0,
        points: &pts3,
        pigment_type: "indigo",
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 3,
        ..Default::default()
    };
    let (out3, rgba3) = w3.apply_stroke_spectral(&req3);
    assert_eq!(rgba3[3], 0, "three_tone_dip blank corner must be alpha=0");
    // 检查起笔段（x in 55..85）存在明显偏红（R > B）的胭脂笔尖像素
    let rw3 = out3.dirty_rect.width() as i32;
    let rh3 = out3.dirty_rect.height() as i32;
    let mut red_bias_hits = 0usize;
    for gy in 110..=146 {
        for gx in 50..=95 {
            let lx = gx - out3.dirty_rect.x0;
            let ly = gy - out3.dirty_rect.y0;
            if lx >= 0 && lx < rw3 && ly >= 0 && ly < rh3 {
                let o = ((ly * rw3 + lx) as usize) * 4;
                if rgba3[o + 3] >= 35 && rgba3[o] > rgba3[o + 2].saturating_add(12) {
                    red_bias_hits += 1;
                }
            }
        }
    }
    assert!(
        red_bias_hits >= 15,
        "three_tone_dip tip carmine (yan_zhi) must be visible at stroke entry, hits={red_bias_hits}"
    );
}

/// 复测验收（8e8348c 四项物理与标定修复）：
/// - P0-1：250px 焦墨、180px 交叉积墨、430px 枯笔飞白大弧全程不断墨（后 1/4 笔程稳定着墨）；
/// - P0-2：五墨浓淡分明（dan 呈通透淡灰、jiao 呈深沉乌黑，淡赭石清透且焦墨覆上沉实）；
/// - P1-1：枯笔飞白毛束沿切线紧绷顺直（无剧烈侧向波浪面条抖动）；
/// - P1-2：熟宣书法折角（类「下」字）不断裂、短露锋水滴点连续饱满。
#[test]
fn acceptance_13_full_stroke_continuity_five_ink_tones_taut_feibai_and_sized_calligraphy() {
    use yanshi_ink_physics::bristle3d::{EntryStyle, ExitStyle, StrokeSamplePoint};
    use yanshi_ink_physics::{InkPhysicsWorld, InkStrokeRequest};
    let mut world = InkPhysicsWorld::new(20261224, 512, 512);
    world.set_canvas_width_mm(220.0);

    // ------------------------------------------------------------------
    // 1. P0-1 & P0-2: 生宣 dan 淡墨 vs jiao 焦墨（250px 完整笔程不断墨 + 浓淡拉大）
    // ------------------------------------------------------------------
    let dan_pts = vec![
        StrokeSamplePoint {
            x: 60.0,
            y: 80.0,
            pressure: 0.72,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 310.0,
            y: 80.0,
            pressure: 0.72,
            ..Default::default()
        },
    ];
    let dan_req = InkStrokeRequest {
        layer_id: "five_tones",
        brush_name: "maobi-yanghao-wash",
        size_px: 26.0,
        points: &dan_pts,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanRaw,
        fallback_tip_rgb: [140, 138, 134],
        fallback_belly_rgb: [158, 156, 152],
        fallback_tip_ink: 0.52,
        fallback_belly_ink: 0.34,
        fallback_water: 0.78,
        evolve_steps: 4,
        ..Default::default()
    };
    let (dan_out, dan_rgba) = world.apply_stroke_spectral(&dan_req);
    let sample_rgba =
        |out: &yanshi_ink_physics::InkStrokeOutcome, rgba: &[u8], x: i32, y: i32| -> [u8; 4] {
            let rx = (x - out.dirty_rect.x0).clamp(0, out.dirty_rect.width() as i32 - 1) as usize;
            let ry = (y - out.dirty_rect.y0).clamp(0, out.dirty_rect.height() as i32 - 1) as usize;
            let idx = (ry * out.dirty_rect.width() + rx) * 4;
            [rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3]]
        };
    let composite_luma_on_xuan = |px: [u8; 4]| -> f32 {
        let a = px[3] as f32 / 255.0;
        let r = 242.0 * (1.0 - a) + px[0] as f32 * a;
        let g = 238.0 * (1.0 - a) + px[1] as f32 * a;
        let b = 228.0 * (1.0 - a) + px[2] as f32 * a;
        0.299 * r + 0.587 * g + 0.114 * b
    };

    let mut dan_tail_covered = 0usize;
    let mut dan_luma_sum = 0.0f32;
    let mut dan_luma_cnt = 0usize;
    for x in 245..=295 {
        let px = sample_rgba(&dan_out, &dan_rgba, x, 80);
        if px[3] > 20 {
            dan_tail_covered += 1;
            dan_luma_sum += composite_luma_on_xuan(px);
            dan_luma_cnt += 1;
        }
    }
    assert!(
        dan_tail_covered >= 40,
        "dan 250px stroke tail must stay continuous, got {dan_tail_covered}/51 px"
    );
    let dan_luma = dan_luma_sum / (dan_luma_cnt.max(1) as f32);

    let jiao_pts = vec![
        StrokeSamplePoint {
            x: 60.0,
            y: 150.0,
            pressure: 0.78,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 310.0,
            y: 150.0,
            pressure: 0.78,
            ..Default::default()
        },
    ];
    let jiao_req = InkStrokeRequest {
        layer_id: "five_tones",
        brush_name: "maobi-jianhao",
        size_px: 22.0,
        points: &jiao_pts,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanRaw,
        fallback_tip_rgb: [14, 13, 12],
        fallback_belly_rgb: [18, 17, 16],
        fallback_tip_ink: 0.96,
        fallback_belly_ink: 0.90,
        fallback_water: 0.52,
        evolve_steps: 4,
        ..Default::default()
    };
    let (jiao_out, jiao_rgba) = world.apply_stroke_spectral(&jiao_req);
    let mut jiao_tail_covered = 0usize;
    let mut jiao_luma_sum = 0.0f32;
    let mut jiao_luma_cnt = 0usize;
    for x in 245..=295 {
        let px = sample_rgba(&jiao_out, &jiao_rgba, x, 150);
        if px[3] > 80 {
            jiao_tail_covered += 1;
            jiao_luma_sum += composite_luma_on_xuan(px);
            jiao_luma_cnt += 1;
        }
    }
    assert!(
        jiao_tail_covered >= 42,
        "jiao 250px stroke tail must stay continuous (no mid-stroke breakup), got {jiao_tail_covered}/51 px"
    );
    let jiao_luma = jiao_luma_sum / (jiao_luma_cnt.max(1) as f32);
    assert!(
        (145.0..=225.0).contains(&dan_luma),
        "dan ink should be translucent light gray (145..225), got {dan_luma:.1}"
    );
    assert!(
        jiao_luma <= 32.0 && (dan_luma - jiao_luma) >= 120.0,
        "jiao ink must be jet black (<=32) with >=120 luma separation from dan, got dan={dan_luma:.1}, jiao={jiao_luma:.1}"
    );

    // ------------------------------------------------------------------
    // 2. P0-1 & P1-1: 430px 枯笔飞白大弧全程走完且笔道切向顺直（无剧烈侧向摆动）
    // ------------------------------------------------------------------
    let feibai_pts: Vec<StrokeSamplePoint> = (0..=8)
        .map(|i| {
            let t = i as f32 / 8.0;
            StrokeSamplePoint {
                x: 40.0 + 430.0 * t,
                y: 260.0 - 28.0 * (core::f32::consts::PI * t).sin(),
                pressure: 0.58,
                ..Default::default()
            }
        })
        .collect();
    let feibai_req = InkStrokeRequest {
        layer_id: "feibai",
        brush_name: "maobi-kubi-feibai",
        size_px: 26.0,
        points: &feibai_pts,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanRaw,
        fallback_tip_rgb: [24, 23, 22],
        fallback_belly_rgb: [36, 35, 34],
        fallback_tip_ink: 0.88,
        fallback_belly_ink: 0.72,
        fallback_water: 0.26,
        splay_boost: 0.55,
        evolve_steps: 2,
        ..Default::default()
    };
    let (fb_out, fb_rgba) = world.apply_stroke_spectral(&feibai_req);
    // 检查后 1/3 笔程（x=340..440）是否仍有稳定着墨列
    let mut tail_cols_hit = 0usize;
    for x in (340..=440).step_by(4) {
        let mut col_hit = false;
        for y in 215..=285 {
            if sample_rgba(&fb_out, &fb_rgba, x, y)[3] > 20 {
                col_hit = true;
                break;
            }
        }
        if col_hit {
            tail_cols_hit += 1;
        }
    }
    assert!(
        tail_cols_hit >= 18,
        "430px dry-brush arc must reach final third continuously, got {tail_cols_hit}/26 cols"
    );

    // ------------------------------------------------------------------
    // 3. P1-2: 熟宣书法折角（类「下」字横折竖）不断裂 + 短露锋水滴点饱满连续
    // ------------------------------------------------------------------
    let xia_corner_pts = vec![
        StrokeSamplePoint {
            x: 120.0,
            y: 340.0,
            pressure: 0.65,
            width: Some(14.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 240.0,
            y: 336.0,
            pressure: 0.75,
            width: Some(16.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 240.0,
            y: 460.0,
            pressure: 0.80,
            width: Some(18.0),
            ..Default::default()
        },
    ];
    let xia_req = InkStrokeRequest {
        layer_id: "callig_sized",
        brush_name: "maobi-shufa",
        size_px: 20.0,
        points: &xia_corner_pts,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanSized,
        fallback_tip_rgb: [18, 17, 16],
        fallback_belly_rgb: [22, 21, 20],
        fallback_tip_ink: 0.94,
        fallback_belly_ink: 0.88,
        fallback_water: 0.68,
        entry_style: EntryStyle::LuFeng,
        exit_style: ExitStyle::HuiFeng,
        preserve_stroke_width: true,
        evolve_steps: 2,
        ..Default::default()
    };
    let (xia_out, xia_rgba) = world.apply_stroke_spectral(&xia_req);
    let corner_px = sample_rgba(&xia_out, &xia_rgba, 240, 340);
    assert!(
        corner_px[3] > 120,
        "sized Xuan corner must stay solid without breaking, got alpha={}",
        corner_px[3]
    );
    let mut stem_rows_hit = 0usize;
    for y in (350..=450).step_by(5) {
        let mut row_hit = false;
        for x in 232..=248 {
            if sample_rgba(&xia_out, &xia_rgba, x, y)[3] > 100 {
                row_hit = true;
                break;
            }
        }
        if row_hit {
            stem_rows_hit += 1;
        }
    }
    assert!(
        stem_rows_hit >= 19,
        "sized Xuan vertical stem must stay continuous without hollow break, got {stem_rows_hit}/21 rows"
    );

    // 短露锋水滴点
    let dot_pts = vec![
        StrokeSamplePoint {
            x: 280.0,
            y: 380.0,
            pressure: 0.35,
            width: Some(6.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 296.0,
            y: 394.0,
            pressure: 0.85,
            width: Some(18.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 304.0,
            y: 404.0,
            pressure: 0.92,
            width: Some(20.0),
            ..Default::default()
        },
    ];
    let dot_req = InkStrokeRequest {
        layer_id: "callig_sized",
        brush_name: "maobi-shufa",
        size_px: 20.0,
        points: &dot_pts,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanSized,
        fallback_tip_rgb: [18, 17, 16],
        fallback_belly_rgb: [22, 21, 20],
        fallback_tip_ink: 0.94,
        fallback_belly_ink: 0.88,
        fallback_water: 0.68,
        entry_style: EntryStyle::LuFeng,
        exit_style: ExitStyle::HuiFeng,
        preserve_stroke_width: true,
        evolve_steps: 2,
        ..Default::default()
    };
    let (dot_out, dot_rgba) = world.apply_stroke_spectral(&dot_req);
    let dot_belly = sample_rgba(&dot_out, &dot_rgba, 298, 396);
    assert!(
        dot_belly[3] > 120,
        "sized Xuan teardrop dot belly must be solid and unbroken, got alpha={}",
        dot_belly[3]
    );
}

#[test]
fn acceptance_14_tile_seam_pressure_taper_and_speckle_free() {
    use yanshi_ink_physics::bristle3d::{BristleProfile, EntryStyle, ExitStyle, StrokeSamplePoint};
    use yanshi_ink_physics::spectral_engine::{
        BrushHandlePoseMm, GridReservoirState, MultiTuftBristleState, SpectralInkWorld,
        TileSlotSpec,
    };
    use yanshi_ink_physics::xuan_substrate::XuanPaperKind;
    use yanshi_ink_physics::{InkPhysicsWorld, InkStrokeRequest};

    // ------------------------------------------------------------------
    // 1. 跨 64px 瓦片边界第 5 色无损烘焙：消除瓦片边界色相突变接缝
    // ------------------------------------------------------------------
    let mut sw = SpectralInkWorld::new(2026, 192, 192, 60.0, XuanPaperKind::XuanRaw);
    let dx = sw.canvas.dx_mm();
    // 在瓦片 (1, 0) [x=64..127, y=0..63] 内预先填入 4 种不同颜料占满全部 4 槽（远离中心 x=96）
    let p1 = TileSlotSpec::from_pigment_name("hua_qing");
    let p2 = TileSlotSpec::from_pigment_name("teng_huang");
    let p3 = TileSlotSpec::from_pigment_name("zhe_shi");
    let p4 = TileSlotSpec::from_pigment_name("yan_zhi");
    sw.deposit_droplet_mm(74.0 * dx, 18.0 * dx, 2.0, 0.05, &[(p1, 0.35)]);
    sw.deposit_droplet_mm(74.0 * dx, 36.0 * dx, 2.0, 0.05, &[(p2, 0.35)]);
    sw.deposit_droplet_mm(118.0 * dx, 18.0 * dx, 2.0, 0.05, &[(p3, 0.40)]);
    sw.deposit_droplet_mm(118.0 * dx, 36.0 * dx, 2.0, 0.05, &[(p4, 0.35)]);

    // 用第 5 种颜料（松烟墨）沿 x=96 垂直穿过 y=64 瓦片边界，从满槽瓦片 (1,0) 进入空瓦片 (1,1)
    let stem_spec = TileSlotSpec::from_pigment_name("pine_soot");
    let prof = BristleProfile::for_brush("maobi-zhongfeng", 14.0);
    let mut bristle = MultiTuftBristleState::from_profile(
        &prof,
        sw.canvas,
        BrushHandlePoseMm {
            root_x_mm: 96.0 * dx,
            root_y_mm: 24.0 * dx,
            root_z_mm: 1.2,
            tilt_x_rad: 0.0,
            tilt_y_rad: 0.0,
            roll_rad: 0.0,
            pressure: 0.70,
            dt_s: 0.015,
        },
    );
    let touch_z = (bristle.segment_len_mm * 5.0 * 0.35).max(0.25);
    let mut res = GridReservoirState::from_legacy_gradients_calibrated(
        2.6,
        2.0,
        0.55,
        stem_spec,
        [20, 20, 20],
        [24, 24, 24],
        0.90,
        0.85,
        0.0,
        0.0,
    );
    let stem_poses: Vec<BrushHandlePoseMm> = (0..=16)
        .map(|i| {
            let t = i as f32 / 16.0;
            BrushHandlePoseMm {
                root_x_mm: 96.0 * dx,
                root_y_mm: (24.0 + 80.0 * t) * dx,
                root_z_mm: touch_z,
                tilt_x_rad: 0.0,
                tilt_y_rad: 0.0,
                roll_rad: 0.0,
                pressure: 0.70,
                dt_s: 0.015,
            }
        })
        .collect();
    sw.apply_xpbd_stroke(&mut bristle, &mut res, &stem_poses, 4, 0.015, true);

    let lab_above = sw.sample_pixel_cielab(96, 61);
    let lab_below = sw.sample_pixel_cielab(96, 66);
    let da = (lab_above[1] - lab_below[1]).abs();
    let db = (lab_above[2] - lab_below[2]).abs();
    assert!(
        lab_above[0] < 65.0 && lab_below[0] < 65.0,
        "stem across y=64 tile boundary must stay dark ink on both sides: above={lab_above:?}, below={lab_below:?}"
    );
    assert!(
        da < 4.5 && db < 4.5,
        "no tile-boundary color jump allowed across y=64: above={lab_above:?}, below={lab_below:?}, da={da:.2}, db={db:.2}"
    );

    // ------------------------------------------------------------------
    // 2. 压感驱动笔宽收尖（无显式 pt.width，0.25 -> 0.95 -> 0.25 须自然收尖铺腹）
    // ------------------------------------------------------------------
    let mut world = InkPhysicsWorld::new(2026, 512, 512);
    world.set_canvas_width_mm(150.0);
    let petal_pts: Vec<StrokeSamplePoint> = (0..=16)
        .map(|i| {
            let t = i as f32 / 16.0;
            let p = 0.25 + 0.70 * (core::f32::consts::PI * t).sin();
            StrokeSamplePoint {
                x: 60.0 + 320.0 * t,
                y: 160.0,
                pressure: p,
                ..Default::default()
            }
        })
        .collect();
    let petal_req = InkStrokeRequest {
        layer_id: "petal_taper",
        brush_name: "maobi-zhongfeng",
        size_px: 48.0,
        points: &petal_pts,
        pigment_type: "yan_zhi",
        paper_kind: XuanPaperKind::XuanRaw,
        fallback_tip_rgb: [196, 64, 92],
        fallback_belly_rgb: [238, 178, 190],
        fallback_tip_ink: 0.78,
        fallback_belly_ink: 0.45,
        fallback_water: 0.72,
        entry_style: EntryStyle::LuFeng,
        exit_style: ExitStyle::ChuFeng,
        evolve_steps: 2,
        ..Default::default()
    };
    let (p_out, p_rgba) = world.apply_stroke_spectral(&petal_req);

    let measure_col_height = |x: i32| -> usize {
        let mut h = 0usize;
        for y in 90..=230 {
            if x >= p_out.dirty_rect.x0
                && x < p_out.dirty_rect.x1
                && y >= p_out.dirty_rect.y0
                && y < p_out.dirty_rect.y1
            {
                let rx = (x - p_out.dirty_rect.x0) as usize;
                let ry = (y - p_out.dirty_rect.y0) as usize;
                let rw = p_out.dirty_rect.width();
                let a = p_rgba[(ry * rw + rx) * 4 + 3];
                if a > 30 {
                    h += 1;
                }
            }
        }
        h
    };
    let h_start = measure_col_height(76);
    let h_belly = measure_col_height(220);
    let h_end = measure_col_height(364);
    assert!(
        h_belly >= 24 && (h_belly as f32) >= 1.75 * (h_start.max(1) as f32) && (h_belly as f32) >= 1.75 * (h_end.max(1) as f32),
        "pressure 0.25->0.95->0.25 must taper tips vs belly: start={h_start}px, belly={h_belly}px, end={h_end}px"
    );

    // ------------------------------------------------------------------
    // 3. 湿笔曲线边缘无游离脱离飞溅杂点
    // ------------------------------------------------------------------
    let mut stray_px = 0usize;
    for y in p_out.dirty_rect.y0..p_out.dirty_rect.y1 {
        if (y - 160).abs() > 44 {
            for x in p_out.dirty_rect.x0..p_out.dirty_rect.x1 {
                let rx = (x - p_out.dirty_rect.x0) as usize;
                let ry = (y - p_out.dirty_rect.y0) as usize;
                let rw = p_out.dirty_rect.width();
                if p_rgba[(ry * rw + rx) * 4 + 3] > 25 {
                    stray_px += 1;
                }
            }
        }
    }
    assert_eq!(
        stray_px, 0,
        "wet tapered stroke must not spawn stray detached dots outside envelope, got {stray_px} px"
    );

    // ------------------------------------------------------------------
    // 4. 三色调墨（胡粉 + 胭脂）穿过已占 3 槽荷叶瓦片进入空瓦片：零 64×64 暗红方块突变
    // ------------------------------------------------------------------
    let mut sw2 = SpectralInkWorld::new(2027, 192, 192, 60.0, XuanPaperKind::XuanRaw);
    let dx2 = sw2.canvas.dx_mm();
    // 瓦片 (1, 0) 已有 3 种荷叶颜料（hua_qing + teng_huang + pine_soot），留 1 个空槽
    sw2.deposit_droplet_mm(74.0 * dx2, 20.0 * dx2, 2.0, 0.05, &[(p1, 0.45)]);
    sw2.deposit_droplet_mm(74.0 * dx2, 38.0 * dx2, 2.0, 0.05, &[(p2, 0.45)]);
    sw2.deposit_droplet_mm(118.0 * dx2, 24.0 * dx2, 2.0, 0.05, &[(stem_spec, 0.40)]);

    let hu_fen = TileSlotSpec::from_pigment_name("hu_fen");
    let yan_zhi = TileSlotSpec::from_pigment_name("yan_zhi");
    let mut petal_res = GridReservoirState::new(3.0, 2.0);
    petal_res.dip_three_tone(0.72, Some((hu_fen, 0.35)), None, Some((yan_zhi, 0.55)));
    let prof2 = BristleProfile::for_brush("maobi-zhongfeng", 18.0);
    let mut b2 = MultiTuftBristleState::from_profile(
        &prof2,
        sw2.canvas,
        BrushHandlePoseMm {
            root_x_mm: 96.0 * dx2,
            root_y_mm: 24.0 * dx2,
            root_z_mm: 1.0,
            tilt_x_rad: 0.0,
            tilt_y_rad: 0.0,
            roll_rad: 0.0,
            pressure: 0.78,
            dt_s: 0.015,
        },
    );
    let tz2 = (b2.segment_len_mm * 5.0 * 0.35).max(0.25);
    let petal_poses: Vec<BrushHandlePoseMm> = (0..=16)
        .map(|i| {
            let t = i as f32 / 16.0;
            BrushHandlePoseMm {
                root_x_mm: 96.0 * dx2,
                root_y_mm: (24.0 + 80.0 * t) * dx2,
                root_z_mm: tz2,
                tilt_x_rad: 0.0,
                tilt_y_rad: 0.0,
                roll_rad: 0.0,
                pressure: 0.78,
                dt_s: 0.015,
            }
        })
        .collect();
    sw2.apply_xpbd_stroke(&mut b2, &mut petal_res, &petal_poses, 3, 0.015, true);
    let p_above = sw2.sample_pixel_cielab(96, 61);
    let p_below = sw2.sample_pixel_cielab(96, 66);
    let dl = (p_above[0] - p_below[0]).abs();
    let da2 = (p_above[1] - p_below[1]).abs();
    assert!(
        dl < 6.0 && da2 < 6.0,
        "three-tone petal (hu_fen+yan_zhi) must not suffer 64x64 crimson square jump at y=64: above={p_above:?}, below={p_below:?}"
    );

    // ------------------------------------------------------------------
    // 5. 熟宣实心书法竖画（paper_bite=0）内部零白色细针孔噪点
    // ------------------------------------------------------------------
    let stem_pts = vec![
        StrokeSamplePoint {
            x: 160.0,
            y: 260.0,
            pressure: 0.80,
            width: Some(18.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 160.0,
            y: 420.0,
            pressure: 0.80,
            width: Some(18.0),
            ..Default::default()
        },
    ];
    let solid_req = InkStrokeRequest {
        layer_id: "solid_sized_stem",
        brush_name: "maobi-shufa",
        size_px: 20.0,
        points: &stem_pts,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanSized,
        fallback_tip_rgb: [18, 17, 16],
        fallback_belly_rgb: [22, 21, 20],
        fallback_tip_ink: 0.94,
        fallback_belly_ink: 0.88,
        fallback_water: 0.55,
        paper_bite: Some(0.0),
        preserve_stroke_width: true,
        evolve_steps: 2,
        ..Default::default()
    };
    let (s_out, s_rgba) = world.apply_stroke_spectral(&solid_req);
    let mut pinholes = 0usize;
    for y in 280..=400 {
        for x in 157..=163 {
            let rx = (x - s_out.dirty_rect.x0) as usize;
            let ry = (y - s_out.dirty_rect.y0) as usize;
            let rw = s_out.dirty_rect.width();
            let a = s_rgba[(ry * rw + rx) * 4 + 3];
            if a < 140 {
                pinholes += 1;
            }
        }
    }
    assert_eq!(
        pinholes, 0,
        "sized Xuan solid calligraphy stem must have zero interior white pinholes, got {pinholes}"
    );
}

/// 验收 15：湿浓墨块面内无指纹/木纹状白网纹 + 后落较干中墨细笔叠穿湿浓墨无白色锯齿裂纹（water_dilutes=0 与 0.72 双场景）。
#[test]
fn acceptance_15_wet_overlay_no_white_vein_or_fingerprint() {
    use yanshi_ink_physics::bristle3d::{EntryStyle, ExitStyle, StrokeSamplePoint};
    use yanshi_ink_physics::{InkPhysicsWorld, InkStrokeRequest};
    for &dilutes in &[0.0f32, 0.72f32] {
        let mut world = InkPhysicsWorld::new(42, 256, 256);
        world.set_canvas_width_mm(120.0);

        // 1. 湿浓墨短粗弧（复现齐白石虾腹节参数：water=0.68, paper_bite=0.14, side_ink_gradient=0.72）
        let body_pts = vec![
            StrokeSamplePoint {
                x: 80.0,
                y: 125.0,
                pressure: 0.48,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 92.0,
                y: 122.0,
                pressure: 0.72,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 105.0,
                y: 121.0,
                pressure: 0.94,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 118.0,
                y: 123.5,
                pressure: 0.62,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 128.0,
                y: 128.0,
                pressure: 0.30,
                ..Default::default()
            },
        ];
        let body_req = InkStrokeRequest {
            layer_id: "shrimp",
            brush_name: "maobi-zhongfeng",
            size_px: 48.0,
            points: &body_pts,
            pigment_type: "pine_soot",
            paper_kind: XuanPaperKind::XuanRaw,
            fallback_tip_rgb: [25, 22, 19],
            fallback_belly_rgb: [25, 22, 19],
            fallback_tip_ink: 0.90,
            fallback_belly_ink: 0.90,
            fallback_water: 0.68,
            evolve_steps: 4,
            paper_bite: Some(0.14),
            side_ink_gradient: 0.72,
            side_ink_min_ratio: 0.26,
            water_dilutes_ink: dilutes,
            entry_style: EntryStyle::CangFeng,
            exit_style: ExitStyle::ChuFeng,
            ..Default::default()
        };
        let _ = world.apply_stroke_spectral(&body_req);

        // 2. 紧接落较干中墨细笔（复现虾游足起笔埋在湿腹节内部）
        let foot_pts = vec![
            StrokeSamplePoint {
                x: 115.0,
                y: 124.0,
                pressure: 0.65,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 125.0,
                y: 128.0,
                pressure: 0.50,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 136.0,
                y: 133.0,
                pressure: 0.32,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 146.0,
                y: 136.0,
                pressure: 0.12,
                ..Default::default()
            },
        ];
        let foot_req = InkStrokeRequest {
            layer_id: "shrimp",
            brush_name: "maobi-jianhao",
            size_px: 5.8,
            points: &foot_pts,
            pigment_type: "pine_soot",
            paper_kind: XuanPaperKind::XuanRaw,
            fallback_tip_rgb: [43, 40, 37],
            fallback_belly_rgb: [43, 40, 37],
            fallback_tip_ink: 0.82,
            fallback_belly_ink: 0.82,
            fallback_water: 0.52,
            evolve_steps: 2,
            paper_bite: Some(0.14),
            water_dilutes_ink: dilutes,
            entry_style: EntryStyle::CangFeng,
            exit_style: ExitStyle::ChuFeng,
            ..Default::default()
        };
        let _ = world.apply_stroke_spectral(&foot_req);

        let sw = world.ensure_spectral_layer("shrimp", XuanPaperKind::XuanRaw);
        let rgba = sw.render_rect_srgb_rgba8(85, 110, 140, 140);
        let rw = 55usize;

        // 核验 A：腹节主体内部温润连续，无指纹状白网纹
        let mut body_lumas = Vec::new();
        for py in 116..=128u32 {
            for px in 95..=114u32 {
                let o = ((py - 110) as usize * rw + (px - 85) as usize) * 4;
                let luma = 0.2126 * rgba[o] as f32
                    + 0.7152 * rgba[o + 1] as f32
                    + 0.0722 * rgba[o + 2] as f32;
                body_lumas.push(luma);
            }
        }
        body_lumas.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let p10 = body_lumas[body_lumas.len() / 10];
        let p90 = body_lumas[body_lumas.len() * 9 / 10];
        let bmax = *body_lumas.last().unwrap();
        assert!(
            (p90 - p10) <= 12.0 && bmax <= 48.0,
            "dilutes={dilutes}: wet dark body must be velvet-smooth with no fingerprint white veins, got p10={p10:.1} p90={p90:.1} max={bmax:.1}"
        );

        // 核验 B：游足起笔埋入湿腹节内部区域（x=114..122, y=122..127）不得被刮出白裂纹
        let mut cross_max = 0.0f32;
        for py in 122..=127u32 {
            for px in 114..=121u32 {
                let o = ((py - 110) as usize * rw + (px - 85) as usize) * 4;
                let luma = 0.2126 * rgba[o] as f32
                    + 0.7152 * rgba[o + 1] as f32
                    + 0.0722 * rgba[o + 2] as f32;
                cross_max = cross_max.max(luma);
            }
        }
        assert!(
            cross_max <= 65.0,
            "dilutes={dilutes}: drier fine stroke crossing wet dark ink must not carve white crack, got cross_max={cross_max:.1}"
        );
    }
}

/// 验收项 16：WebGPU / wgpu 四条 Compute Shader 管线与自动 CPU 回退全面验证：
/// 1. 自动 CPU 回退：`Auto`（无硬件 GPU 时）与 `ForceCpu` 均零报错稳定执行于 CPU；
/// 2. 开启 `--features gpu` 且存在 Vulkan/Lavapipe 或硬件 GPU 时，四条管线（基底纤维烘焙、
///    4 色多步 PME 流体、8 波段 KM + Saunderson 渲染/透明增量导出、固着层烘焙）均与 CPU 高度一致。
#[test]
fn acceptance_16_gpu_compute_pipeline_parity_and_cpu_fallback() {
    use yanshi_ink_physics::spectral_engine::{
        ActiveComputeBackend, ComputeBackendPreference, SpectralInkWorld, TileSlotSpec,
    };
    use yanshi_ink_physics::tile_field::TileCoord;
    use yanshi_ink_physics::xuan_substrate::XuanPaperKind;

    // 1. 验证 Auto 与 ForceCpu 自动回退（无硬件 GPU 时必须无缝走 CPU 且物理结果完整）
    let mut w_auto = SpectralInkWorld::new(20261224, 256, 256, 120.0, XuanPaperKind::XuanRaw);
    w_auto.set_backend_preference(ComputeBackendPreference::Auto);
    w_auto.prebake_substrates_for_rect(0, 0, 256, 256);
    assert_eq!(w_auto.substrates.len(), 16);
    let ink = TileSlotSpec::from_pigment_name("pine_soot");
    w_auto.deposit_droplet_mm(60.0, 60.0, 12.0, 0.20, &[(ink, 0.75)]);
    w_auto.step_fluid(8, 0.02, false);
    let rgba_auto = w_auto.render_rect_srgb_rgba8(0, 0, 256, 256);
    assert_eq!(rgba_auto.len(), 256 * 256 * 4);
    let st_auto = w_auto.compute_status();
    if !st_auto.is_hardware_accelerated {
        assert_eq!(
            st_auto.last_backend,
            ActiveComputeBackend::Cpu,
            "无硬件 GPU 且未显式开启软件 GPU 时，Auto 必须自动回退 CPU，实际：{st_auto:?}"
        );
    }

    // 2. 构建纯 CPU 基准世界（覆盖生宣基底烘焙、多步 PME 演进、KM8 sRGB/透明增量导出与固着层烘焙）
    let mut w_cpu = SpectralInkWorld::new(20261224, 256, 256, 120.0, XuanPaperKind::XuanRaw);
    w_cpu.set_backend_preference(ComputeBackendPreference::ForceCpu);
    w_cpu.prebake_substrates_for_rect(0, 0, 256, 256);
    assert_eq!(
        w_cpu.compute_status().last_backend,
        ActiveComputeBackend::Cpu
    );

    let mut w_gpu = SpectralInkWorld::new(20261224, 256, 256, 120.0, XuanPaperKind::XuanRaw);
    w_gpu.set_backend_preference(ComputeBackendPreference::ForceGpu {
        allow_software: true,
    });
    w_gpu.prebake_substrates_for_rect(0, 0, 256, 256);

    let gpu_status = w_gpu.compute_status();
    if !gpu_status.gpu_available {
        eprintln!(
            "当前环境未启用 gpu feature 或无任何 GPU/软件 Vulkan 适配器（{}），自动回退 CPU 验证已通过",
            gpu_status.adapter_note
        );
        assert_eq!(gpu_status.last_backend, ActiveComputeBackend::Cpu);
        return;
    }

    assert_ne!(
        gpu_status.last_backend,
        ActiveComputeBackend::Cpu,
        "ForceGpu 模式下基底烘焙应命中 GPU 管线"
    );

    // 2a. 基底纤维张量烘焙逐像素一致性（生宣纤维网）
    let mut max_sub_diff = 0i32;
    for ty in 0..4 {
        for tx in 0..4 {
            let c = TileCoord { tx, ty };
            let a = &w_cpu.substrates[&c];
            let b = &w_gpu.substrates[&c];
            for i in 0..4096 {
                max_sub_diff = max_sub_diff
                    .max((a.d_xx_u8[i] as i32 - b.d_xx_u8[i] as i32).abs())
                    .max((a.d_yy_u8[i] as i32 - b.d_yy_u8[i] as i32).abs())
                    .max((a.d_xy_i8[i] as i32 - b.d_xy_i8[i] as i32).abs())
                    .max((a.height_u8[i] as i32 - b.height_u8[i] as i32).abs());
            }
        }
    }
    assert!(
        max_sub_diff <= 2,
        "GPU 与 CPU 生宣基底烘焙最大量化差应 <= 2 LSB，实际 {max_sub_diff}"
    );

    // 2b. 4 色多步 PME 流体演进质量守恒与状态一致性
    let pre_cpu = w_cpu.snapshot_rect_linear_srgb(0, 0, 256, 256);
    let pre_gpu = w_gpu.snapshot_rect_linear_srgb(0, 0, 256, 256);

    w_cpu.deposit_droplet_mm(60.0, 60.0, 14.0, 0.22, &[(ink, 0.85)]);
    w_gpu.deposit_droplet_mm(60.0, 60.0, 14.0, 0.22, &[(ink, 0.85)]);
    let water0 = w_gpu.total_water_volume_mm3();
    let mass0 = w_gpu.total_wet_pigment_mass();

    w_cpu.step_fluid(10, 0.02, false);
    w_gpu.step_fluid(10, 0.02, false);
    assert_ne!(
        w_gpu.compute_status().last_backend,
        ActiveComputeBackend::Cpu,
        "ForceGpu 模式下 PME 流体应命中 GPU 管线"
    );

    let water_gpu = w_gpu.total_water_volume_mm3();
    let mass_gpu = w_gpu.total_wet_pigment_mass();
    let water_rel_err = ((water_gpu - water0) / water0.max(1e-9)).abs();
    let mass_rel_err = ((mass_gpu - mass0) / mass0.max(1e-9)).abs();
    assert!(
        water_rel_err < 0.03,
        "GPU PME 无蒸发水量应守恒（<3%），实际相对误差 {:.4}",
        water_rel_err
    );
    assert!(
        mass_rel_err < 0.03,
        "GPU PME 颜料总质量应守恒（<3%），实际相对误差 {:.4}",
        mass_rel_err
    );

    // 2c. 8 波段 KM + Saunderson 渲染（不透明 sRGB & 透明增量 RGBA8）对同一世界逐像素比对
    let mut w_same_cpu = w_gpu.clone();
    w_same_cpu.set_backend_preference(ComputeBackendPreference::ForceCpu);

    let srgb_cpu = w_same_cpu.render_rect_srgb_rgba8(0, 0, 256, 256);
    let srgb_gpu = w_gpu.render_rect_srgb_rgba8(0, 0, 256, 256);
    assert_ne!(
        w_gpu.compute_status().last_backend,
        ActiveComputeBackend::Cpu
    );
    let max_srgb_diff = srgb_cpu
        .iter()
        .zip(srgb_gpu.iter())
        .map(|(&a, &b)| (a as i32 - b as i32).abs())
        .max()
        .unwrap_or(0);
    assert!(
        max_srgb_diff <= 2,
        "GPU 与 CPU KM8 sRGB 渲染最大通道差应 <= 2，实际 {max_srgb_diff}"
    );

    let delta_cpu =
        w_same_cpu.render_rect_transparent_delta_rgba8(0, 0, 256, 256, Some(&pre_cpu), false);
    let delta_gpu =
        w_gpu.render_rect_transparent_delta_rgba8(0, 0, 256, 256, Some(&pre_gpu), false);
    let max_delta_diff = delta_cpu
        .iter()
        .zip(delta_gpu.iter())
        .map(|(&a, &b)| (a as i32 - b as i32).abs())
        .max()
        .unwrap_or(0);
    assert!(
        max_delta_diff <= 2,
        "GPU 与 CPU 透明增量导出最大通道差应 <= 2，实际 {max_delta_diff}"
    );

    // 2c-extra. 第 5 条 GPU 管线：snapshot_rect_linear_srgb（笔触前线性 sRGB 快照）与 CPU 一致
    let snap_cpu = w_same_cpu.snapshot_rect_linear_srgb(0, 0, 256, 256);
    let snap_gpu = w_gpu.snapshot_rect_linear_srgb(0, 0, 256, 256);
    assert_ne!(
        w_gpu.compute_status().last_backend,
        ActiveComputeBackend::Cpu
    );
    let max_snap_diff = snap_cpu
        .pixels
        .iter()
        .zip(snap_gpu.pixels.iter())
        .map(|(a, b)| {
            (a[0] - b[0])
                .abs()
                .max((a[1] - b[1]).abs())
                .max((a[2] - b[2]).abs())
        })
        .fold(0.0f32, f32::max);
    assert!(
        max_snap_diff <= 2e-3,
        "GPU 与 CPU KM8 线性快照最大差应 <= 2e-3，实际 {max_snap_diff}"
    );

    // 2e. 端到端 InkPhysicsWorld::apply_stroke_spectral GPU 与 CPU 回退联调
    {
        use yanshi_ink_physics::bristle3d::StrokeSamplePoint;
        use yanshi_ink_physics::{InkPhysicsWorld, InkStrokeRequest};
        let pts = vec![
            StrokeSamplePoint {
                x: 48.0,
                y: 128.0,
                pressure: 0.72,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 208.0,
                y: 128.0,
                pressure: 0.78,
                ..Default::default()
            },
        ];
        let req = InkStrokeRequest {
            layer_id: "gpu_e2e",
            brush_name: "maobi-jianhao",
            size_px: 26.0,
            points: &pts,
            pigment_type: "pine_soot",
            paper_kind: XuanPaperKind::XuanRaw,
            fallback_water: 0.72,
            fallback_tip_ink: 0.88,
            fallback_belly_ink: 0.62,
            evolve_steps: 4,
            ..Default::default()
        };
        let mut ipw_gpu = InkPhysicsWorld::new(20261224, 256, 256);
        ipw_gpu.set_canvas_width_mm(120.0);
        ipw_gpu.set_spectral_backend_preference(ComputeBackendPreference::ForceGpu {
            allow_software: true,
        });
        let (out_g, rgba_g) = ipw_gpu.apply_stroke_spectral(&req);
        assert!(!out_g.dirty_rect.is_empty());
        assert!(rgba_g.chunks_exact(4).any(|px| px[3] > 60));
        assert_ne!(
            ipw_gpu.spectral_compute_status().last_backend,
            ActiveComputeBackend::Cpu
        );
    }

    // 2d. 干透固着层批量烘焙（dry_all_to_fixture）逐像素光谱比对
    w_same_cpu.dry_all_to_fixture(3.2);
    w_gpu.dry_all_to_fixture(3.2);
    assert_ne!(
        w_gpu.compute_status().last_backend,
        ActiveComputeBackend::Cpu
    );
    assert!(w_gpu.fluids.is_empty());
    let mut max_spec_diff = 0.0f32;
    for (c, f_cpu) in &w_same_cpu.fixtures {
        let f_gpu = &w_gpu.fixtures[c];
        for i in 0..4096 {
            let sa = f_cpu.read_pixel_spectrum(i);
            let sb = f_gpu.read_pixel_spectrum(i);
            for b in 0..8 {
                max_spec_diff = max_spec_diff.max((sa[b] - sb[b]).abs());
            }
        }
    }
    assert!(
        max_spec_diff <= 0.01,
        "GPU 与 CPU 固着层 8 波段光谱烘焙最大反射率差应 <= 0.01，实际 {max_spec_diff}"
    );
}
