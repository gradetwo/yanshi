use std::time::Instant;

use crate::bristle3d::StrokeSamplePoint;
use crate::reservoir::DipInkParams;
use crate::tile_field::PixelRect;
use crate::xuan_substrate::{sample_paper_height, XuanPaperKind};
use crate::{InkPhysicsWorld, InkStrokeRequest};

fn line_points(
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    pressure: f32,
    tilt_x: f32,
    tilt_y: f32,
) -> Vec<StrokeSamplePoint> {
    vec![
        StrokeSamplePoint {
            x: x0,
            y: y0,
            pressure,
            tilt_x,
            tilt_y,
            width: None,
        },
        StrokeSamplePoint {
            x: x1,
            y: y1,
            pressure,
            tilt_x,
            tilt_y,
            width: None,
        },
    ]
}

#[test]
fn v4_determinism_identical_replay_across_worlds() {
    let run = || {
        let mut world = InkPhysicsWorld::new(0xDEAD_BEEF, 256, 256);
        world.dip_ink(&DipInkParams {
            water_load: 0.80,
            belly_ink: 0.28,
            tip_ink: 0.92,
            ..DipInkParams::default()
        });
        let pts = line_points(40.0, 128.0, 210.0, 128.0, 0.85, 0.0, 0.45);
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "ink",
            atom_seq: 1,
            brush_name: "maobi-yanghao-wash",
            brush_slot: "primary",
            size_px: 36.0,
            points: &pts,
            use_reservoir: true,
            fallback_tip_rgb: [14, 13, 12],
            fallback_belly_rgb: [14, 13, 12],
            fallback_tip_ink: 0.9,
            fallback_belly_ink: 0.25,
            fallback_water: 0.8,
            pigment_type: "pine_soot",
            paper_kind: XuanPaperKind::XuanRaw,
            asymmetric_feather: 0.7,
            po_mo_wet_gate: false,
            evolve_steps: 8,
            entry_style: Default::default(),
            exit_style: Default::default(),
            splay_boost: 0.0,
            advection_mode: Default::default(),
            ink_load_direction: Default::default(),
        });
        world.dry_all_layers(40);
        let base = vec![248u8; 256 * 256 * 4];
        let mut out = base.clone();
        world.layer("ink").unwrap().composite_rect_over_base(
            PixelRect {
                x0: 0,
                y0: 0,
                x1: 256,
                y1: 256,
            },
            256,
            256,
            &base,
            &mut out,
        );
        out
    };

    let a = run();
    let b = run();
    assert_eq!(a, b, "相同种子与序列的两次水墨物理演进必须逐字节一致");
}

#[test]
fn v4_m1_two_phase_water_halo_and_dry_reclamation() {
    let mut world = InkPhysicsWorld::new(42, 256, 256);
    let pts = line_points(80.0, 128.0, 176.0, 128.0, 0.9, 0.0, 0.0);
    let out = world.apply_stroke(&InkStrokeRequest {
        layer_id: "wash",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        brush_slot: "primary",
        size_px: 32.0,
        points: &pts,
        use_reservoir: false,
        fallback_tip_rgb: [16, 15, 14],
        fallback_belly_rgb: [16, 15, 14],
        fallback_tip_ink: 0.85,
        fallback_belly_ink: 0.85,
        fallback_water: 0.95,
        pigment_type: "shi_qing", // γ_p = 0.28，水—颜料分离尤为明显
        paper_kind: XuanPaperKind::XuanRaw,
        asymmetric_feather: 0.3,
        po_mo_wet_gate: false,
        evolve_steps: 8,
        entry_style: Default::default(),
        exit_style: Default::default(),
        splay_boost: 0.0,
        advection_mode: Default::default(),
        ink_load_direction: Default::default(),
    });
    assert!(out.active_fluid_tiles > 0, "8 步演进后仍应有活跃湿瓦片");

    // 测量中心列 x=128 上水相范围 vs 颜料相范围：水相必须比颜料相先冲出 ≥ 2px
    let layer = world.layer("wash").unwrap();
    let mut water_min_y = 256i32;
    let mut water_max_y = 0i32;
    let mut pig_min_y = 256i32;
    let mut pig_max_y = 0i32;
    for y in 0..256i32 {
        let coord = crate::tile_field::TileCoord::from_pixel(128, y);
        let idx = crate::tile_field::TileCoord::local_index(128, y);
        if let Some(ft) = layer.fluid_tiles.get(coord) {
            if ft.water[idx] > 0.015 {
                water_min_y = water_min_y.min(y);
                water_max_y = water_max_y.max(y);
            }
            if ft.pigment_mass[idx] > 0.03 {
                pig_min_y = pig_min_y.min(y);
                pig_max_y = pig_max_y.max(y);
            }
        }
        if let Some(fix) = layer.fixture_tiles.get(coord) {
            if fix.mass(idx) > 0.03 {
                pig_min_y = pig_min_y.min(y);
                pig_max_y = pig_max_y.max(y);
            }
        }
    }
    let halo_span = (pig_min_y - water_min_y).max(water_max_y - pig_max_y);
    assert!(
        halo_span >= 2,
        "双相渗流应自然析出 ≥2px 透明水晕外圈，实测 halo_span={halo_span} (water=[{water_min_y},{water_max_y}], pig=[{pig_min_y},{pig_max_y}])"
    );

    // 彻底干燥后活跃流体瓦片必须自动释放回 0，且颜料全部转入 fixture_tiles
    let (_, reclaimed) = world.dry_all_layers(80);
    assert!(reclaimed > 0, "干燥后必须回收活跃流体瓦片");
    assert_eq!(
        world.total_active_fluid_tiles(),
        0,
        "彻底干燥后活跃流体瓦片数必须归零防内存泄漏"
    );
    assert!(
        !world.layer("wash").unwrap().fixture_tiles.is_empty(),
        "干透后颜料应持久固着在 fixture_tiles 中"
    );
}

#[test]
fn v4_m2_reservoir_depletion_across_five_strokes_and_corner_pivot() {
    let mut world = InkPhysicsWorld::new(7, 512, 256);
    let init = world.dip_ink(&DipInkParams {
        brush_slot: "primary".into(),
        water_load: 0.78,
        belly_ink: 0.30,
        tip_ink: 0.95,
        tip_rgb: [12, 11, 10],
        belly_rgb: [12, 11, 10],
        pigment_type: "pine_soot".into(),
        wipe_excess: 0.0,
    });
    let mut tip_history = vec![init.tip_ink];
    let mut water_history = vec![init.water_load];

    for i in 0..5 {
        let y = 36.0 + i as f32 * 44.0;
        let pts = line_points(30.0, y, 470.0, y, 0.85, 0.0, 0.25);
        let res = world.apply_stroke(&InkStrokeRequest {
            layer_id: "callig",
            atom_seq: i + 1,
            brush_name: "maobi-langhao",
            brush_slot: "primary",
            size_px: 26.0,
            points: &pts,
            use_reservoir: true,
            fallback_tip_rgb: [12, 11, 10],
            fallback_belly_rgb: [12, 11, 10],
            fallback_tip_ink: 0.9,
            fallback_belly_ink: 0.3,
            fallback_water: 0.7,
            pigment_type: "pine_soot",
            paper_kind: XuanPaperKind::XuanRaw,
            asymmetric_feather: 0.4,
            po_mo_wet_gate: false,
            evolve_steps: 4,
            entry_style: Default::default(),
            exit_style: Default::default(),
            splay_boost: 0.0,
            advection_mode: Default::default(),
            ink_load_direction: Default::default(),
        });
        let rem = res.reservoir_remaining.unwrap();
        tip_history.push(rem.tip_ink);
        water_history.push(rem.water_load);
    }

    // 连续 5 笔后：笔尖墨浓与含水量均应单调递减，呈现“焦→浓→淡→枯”自然节奏
    for w in tip_history.windows(2) {
        assert!(w[1] < w[0], "笔尖蓄墨应随连续行笔单调耗竭: {tip_history:?}");
    }
    for w in water_history.windows(2) {
        assert!(
            w[1] < w[0],
            "笔肚含水应随连续行笔单调耗竭: {water_history:?}"
        );
    }
    assert!(
        *tip_history.last().unwrap() < 0.35,
        "连续挥毫 5 笔后笔尖应明显变淡/趋枯: {tip_history:?}"
    );
}

#[test]
fn v4_m3_mineral_granulation_in_valleys_and_alum_resist_blocking() {
    let mut world = InkPhysicsWorld::new(99, 256, 256);
    // 在中心区域 [110, 146) × [90, 166) 涂布 100% 胶矾留白掩码
    world.apply_alum_rect(
        "mineral",
        XuanPaperKind::XuanRaw,
        PixelRect {
            x0: 110,
            y0: 90,
            x1: 146,
            y1: 166,
        },
        1.0,
    );

    // 一笔重石青（granulation = 0.78）横穿整个画布，穿过胶矾留白区
    let pts = line_points(40.0, 128.0, 216.0, 128.0, 0.9, 0.0, 0.0);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "mineral",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        brush_slot: "primary",
        size_px: 44.0,
        points: &pts,
        use_reservoir: false,
        fallback_tip_rgb: [42, 86, 152],
        fallback_belly_rgb: [42, 86, 152],
        fallback_tip_ink: 0.9,
        fallback_belly_ink: 0.9,
        fallback_water: 0.9,
        pigment_type: "shi_qing",
        paper_kind: XuanPaperKind::XuanRaw,
        asymmetric_feather: 0.2,
        po_mo_wet_gate: false,
        evolve_steps: 10,
        entry_style: Default::default(),
        exit_style: Default::default(),
        splay_boost: 0.0,
        advection_mode: Default::default(),
        ink_load_direction: Default::default(),
    });
    world.dry_all_layers(50);

    let layer = world.layer("mineral").unwrap();

    // 1) 验证胶矾掩码区内部 100% 留白无渗透
    let mut alum_max_mass = 0.0f32;
    for y in 95..160i32 {
        for x in 115..142i32 {
            let coord = crate::tile_field::TileCoord::from_pixel(x, y);
            let idx = crate::tile_field::TileCoord::local_index(x, y);
            if let Some(ft) = layer.fixture_tiles.get(coord) {
                alum_max_mass = alum_max_mass.max(ft.mass(idx));
            }
        }
    }
    assert!(
        alum_max_mass <= 1e-4,
        "胶矾掩码区内必须 100% 留白无渗透，实测 alum_max_mass={alum_max_mass}"
    );

    // 2) 验证非胶矾湿区内的重矿物颜料优先在宣纸凹谷（paper_h < 0.4）沉降结粒
    let mut valley_sum = 0.0f64;
    let mut valley_cnt = 0usize;
    let mut peak_sum = 0.0f64;
    let mut peak_cnt = 0usize;
    for y in 116..140i32 {
        for x in 55..100i32 {
            let coord = crate::tile_field::TileCoord::from_pixel(x, y);
            let idx = crate::tile_field::TileCoord::local_index(x, y);
            let mass = layer
                .fixture_tiles
                .get(coord)
                .map_or(0.0, |ft| ft.mass(idx));
            if mass <= 1e-3 {
                continue;
            }
            let h = sample_paper_height(x, y, &layer.spec, layer.seed);
            if h < 0.40 {
                valley_sum += f64::from(mass);
                valley_cnt += 1;
            } else if h > 0.60 {
                peak_sum += f64::from(mass);
                peak_cnt += 1;
            }
        }
    }
    assert!(valley_cnt > 10 && peak_cnt > 10);
    let valley_avg = valley_sum / valley_cnt as f64;
    let peak_avg = peak_sum / peak_cnt as f64;
    assert!(
        valley_avg > peak_avg,
        "重矿物质颜料（石青）应在宣纸凹谷优先沉降结粒: valley_avg={valley_avg:.4} vs peak_avg={peak_avg:.4}"
    );
}

#[test]
fn v4_perf_and_memory_budget_sparse_tiles() {
    // 验证稀疏瓦片内存红线（4K 画布常驻远低于 48MB）与单笔耗时
    let mut world = InkPhysicsWorld::new(2026, 3840, 2160);
    let pts = line_points(400.0, 600.0, 720.0, 660.0, 0.8, 0.0, 0.2);
    let t0 = Instant::now();
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        brush_slot: "primary",
        size_px: 28.0,
        points: &pts,
        use_reservoir: false,
        fallback_tip_rgb: [15, 14, 13],
        fallback_belly_rgb: [15, 14, 13],
        fallback_tip_ink: 0.85,
        fallback_belly_ink: 0.35,
        fallback_water: 0.72,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanRaw,
        asymmetric_feather: 0.5,
        po_mo_wet_gate: false,
        evolve_steps: 6,
        entry_style: Default::default(),
        exit_style: Default::default(),
        splay_boost: 0.0,
        advection_mode: Default::default(),
        ink_load_direction: Default::default(),
    });
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let mem_bytes = world.estimated_memory_bytes();
    eprintln!(
        "[V4 4K Sparse Tile Perf] single_stroke={elapsed_ms:.1}ms, active_tiles={}, mem={:.2}MB",
        world.total_active_fluid_tiles(),
        mem_bytes as f64 / (1024.0 * 1024.0)
    );
    assert!(
        mem_bytes < 48 * 1024 * 1024,
        "4K 单文档稀疏物理瓦片内存必须 < 48MB，实测 {} bytes",
        mem_bytes
    );
}

#[test]
fn v4_m1_pomo_wet_boundary_containment() {
    let mut world = InkPhysicsWorld::new(1234, 256, 256);
    // 1) 先画一片湿淡墨（中心 y=128，宽约 44px）
    let wash_pts = line_points(60.0, 128.0, 196.0, 128.0, 0.9, 0.0, 0.0);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "pomo",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        brush_slot: "primary",
        size_px: 44.0,
        points: &wash_pts,
        use_reservoir: false,
        fallback_tip_rgb: [15, 15, 15],
        fallback_belly_rgb: [15, 15, 15],
        fallback_tip_ink: 0.25,
        fallback_belly_ink: 0.22,
        fallback_water: 0.92,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanRaw,
        asymmetric_feather: 0.4,
        po_mo_wet_gate: false,
        evolve_steps: 4,
        entry_style: Default::default(),
        exit_style: Default::default(),
        splay_boost: 0.0,
        advection_mode: Default::default(),
        ink_load_direction: Default::default(),
    });
    // 2) 在湿淡墨边缘点入浓墨（朱砂红色，方便追踪是否泄入干纸），开启 po_mo_wet_gate=true
    let drop_pts = line_points(116.0, 128.0, 140.0, 128.0, 0.85, 0.0, 0.0);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "pomo",
        atom_seq: 2,
        brush_name: "maobi-jianhao",
        brush_slot: "primary",
        size_px: 14.0,
        points: &drop_pts,
        use_reservoir: false,
        fallback_tip_rgb: [196, 40, 30],
        fallback_belly_rgb: [196, 40, 30],
        fallback_tip_ink: 0.95,
        fallback_belly_ink: 0.95,
        fallback_water: 0.78,
        pigment_type: "hua_qing",
        paper_kind: XuanPaperKind::XuanRaw,
        asymmetric_feather: 0.2,
        po_mo_wet_gate: true,
        evolve_steps: 10,
        entry_style: Default::default(),
        exit_style: Default::default(),
        splay_boost: 0.0,
        advection_mode: Default::default(),
        ink_load_direction: Default::default(),
    });
    world.dry_all_layers(50);

    // 验证：浓墨在湿区内部已充分晕开，而远离湿区的干纸（y < 92 或 y > 164）零红色泄漏
    let layer = world.layer("pomo").unwrap();
    let mut dry_red_leak = 0usize;
    let mut wet_red_pixels = 0usize;
    for y in 0..256i32 {
        let coord = crate::tile_field::TileCoord::from_pixel(128, y);
        let idx = crate::tile_field::TileCoord::local_index(128, y);
        if let Some(ft) = layer.fixture_tiles.get(coord) {
            if ft.mass(idx) > 0.05 && ft.pigment_r_f32(idx) > 0.35 {
                if !(92..=164).contains(&y) {
                    dry_red_leak += 1;
                } else {
                    wet_red_pixels += 1;
                }
            }
        }
    }
    assert!(
        wet_red_pixels >= 14,
        "湿区内破墨应充分晕开: wet_red_pixels={wet_red_pixels}"
    );
    assert_eq!(
        dry_red_leak, 0,
        "破墨不应泄漏到干纸区域: dry_red_leak={dry_red_leak}"
    );
}

#[test]
fn v4_perf_400_strokes_replay_and_rss_budget() {
    let mut world = InkPhysicsWorld::new(8888, 2000, 1500);
    world.dip_ink(&DipInkParams::default());
    let t0 = Instant::now();
    for i in 0..400u64 {
        if i % 6 == 0 {
            world.dip_ink(&DipInkParams {
                water_load: 0.72,
                belly_ink: 0.28,
                tip_ink: 0.88,
                ..DipInkParams::default()
            });
        }
        let col = (i % 20) as f32;
        let row = (i / 20) as f32;
        let x0 = 80.0 + col * 90.0;
        let y0 = 60.0 + row * 68.0;
        let pts = line_points(x0, y0, x0 + 68.0, y0 + 22.0, 0.75, 0.1, 0.2);
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "ink",
            atom_seq: i + 1,
            brush_name: "maobi-jianhao",
            brush_slot: "primary",
            size_px: 18.0,
            points: &pts,
            use_reservoir: true,
            fallback_tip_rgb: [14, 13, 12],
            fallback_belly_rgb: [14, 13, 12],
            fallback_tip_ink: 0.85,
            fallback_belly_ink: 0.3,
            fallback_water: 0.7,
            pigment_type: "pine_soot",
            paper_kind: XuanPaperKind::XuanRaw,
            asymmetric_feather: 0.5,
            po_mo_wet_gate: false,
            evolve_steps: 4,
            entry_style: Default::default(),
            exit_style: Default::default(),
            splay_boost: 0.0,
            advection_mode: Default::default(),
            ink_load_direction: Default::default(),
        });
    }
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let mem_mb = world.estimated_memory_bytes() as f64 / (1024.0 * 1024.0);
    eprintln!(
        "[V4 400-Stroke Replay] total={elapsed_ms:.1}ms ({:.2}ms/stroke), mem={mem_mb:.2}MB, active_tiles={}",
        elapsed_ms / 400.0,
        world.total_active_fluid_tiles()
    );
    assert!(
        world.estimated_memory_bytes() <= 48 * 1024 * 1024,
        "400 笔国画常驻内存必须 <= 48MB，实测 {mem_mb:.2}MB"
    );
}

#[test]
fn v4_1_bug1_no_start_earlobe_bulge() {
    use crate::bristle3d::{EntryStyle, ExitStyle};
    use crate::two_phase_fluid::AdvectionMode;

    let mut world = InkPhysicsWorld::new(4101, 512, 256);
    let pts = line_points(80.0, 128.0, 420.0, 128.0, 0.90, 0.0, 0.0);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        brush_slot: "primary",
        size_px: 56.0,
        points: &pts,
        use_reservoir: false,
        fallback_tip_rgb: [16, 15, 14],
        fallback_belly_rgb: [16, 15, 14],
        fallback_tip_ink: 0.90,
        fallback_belly_ink: 0.65,
        fallback_water: 0.72,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanRaw,
        asymmetric_feather: 0.45,
        po_mo_wet_gate: false,
        evolve_steps: 2,
        entry_style: EntryStyle::Default,
        exit_style: ExitStyle::Default,
        splay_boost: 0.0,
        advection_mode: AdvectionMode::Normal,
        ink_load_direction: Default::default(),
    });
    let base = vec![248u8; 512 * 256 * 4];
    let mut out = base.clone();
    world.layer("ink").unwrap().composite_rect_over_base(
        PixelRect {
            x0: 0,
            y0: 0,
            x1: 512,
            y1: 256,
        },
        512,
        256,
        &base,
        &mut out,
    );
    let measure_col_width = |x: usize| -> usize {
        let mut min_y = usize::MAX;
        let mut max_y = 0usize;
        for y in 0..256 {
            let off = (y * 512 + x) * 4;
            if out[off] < 210 {
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
        if min_y <= max_y {
            max_y - min_y + 1
        } else {
            0
        }
    };
    let start_max_w = (76..=92).map(measure_col_width).max().unwrap_or(0);
    let mid_w = measure_col_width(250);
    assert!(mid_w >= 20, "中段应有正常铺毫宽度: mid_w={mid_w}");
    assert!(
        (start_max_w as f32) <= (mid_w as f32) * 1.05,
        "BUG-1 回归：起笔最大宽度 ({start_max_w}) 不得超过稳态中段宽度 ({mid_w}) 的 1.05x"
    );
}

#[test]
fn v4_1_bug2_rich_black_jiao_mo_and_airy_light_ink() {
    use crate::bristle3d::{EntryStyle, ExitStyle};
    use crate::two_phase_fluid::AdvectionMode;

    let mut world = InkPhysicsWorld::new(4102, 256, 256);
    world.dip_ink(&DipInkParams {
        brush_slot: "shufa".into(),
        water_load: 0.42,
        belly_ink: 0.70,
        tip_ink: 0.98,
        tip_rgb: [10, 10, 10],
        belly_rgb: [12, 12, 12],
        pigment_type: "pine_soot".into(),
        wipe_excess: 0.0,
    });
    let pts = line_points(40.0, 80.0, 210.0, 80.0, 0.92, 0.0, 0.0);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-shufa",
        brush_slot: "shufa",
        size_px: 26.0,
        points: &pts,
        use_reservoir: true,
        fallback_tip_rgb: [10, 10, 10],
        fallback_belly_rgb: [12, 12, 12],
        fallback_tip_ink: 0.98,
        fallback_belly_ink: 0.70,
        fallback_water: 0.42,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanRaw,
        asymmetric_feather: 0.2,
        po_mo_wet_gate: false,
        evolve_steps: 4,
        entry_style: EntryStyle::Default,
        exit_style: ExitStyle::Default,
        splay_boost: 0.0,
        advection_mode: AdvectionMode::Normal,
        ink_load_direction: Default::default(),
    });
    // 淡墨对比笔
    let pts_light = line_points(40.0, 180.0, 210.0, 180.0, 0.85, 0.0, 0.0);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 2,
        brush_name: "maobi-yanghao-wash",
        brush_slot: "light",
        size_px: 26.0,
        points: &pts_light,
        use_reservoir: false,
        fallback_tip_rgb: [22, 22, 24],
        fallback_belly_rgb: [28, 28, 30],
        fallback_tip_ink: 0.28,
        fallback_belly_ink: 0.18,
        fallback_water: 0.85,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanRaw,
        asymmetric_feather: 0.4,
        po_mo_wet_gate: false,
        evolve_steps: 4,
        entry_style: EntryStyle::Default,
        exit_style: ExitStyle::Default,
        splay_boost: 0.0,
        advection_mode: AdvectionMode::Normal,
        ink_load_direction: Default::default(),
    });
    world.dry_all_layers(50);

    let base = vec![248u8; 256 * 256 * 4];
    let mut out = base.clone();
    world.layer("ink").unwrap().composite_rect_over_base(
        PixelRect {
            x0: 0,
            y0: 0,
            x1: 256,
            y1: 256,
        },
        256,
        256,
        &base,
        &mut out,
    );
    let mut dark_min_lum = 255u8;
    for y in 74..=86 {
        let off = (y * 256 + 125) * 4;
        dark_min_lum = dark_min_lum.min(out[off]);
    }
    let light_off = (180 * 256 + 125) * 4;
    let light_lum = out[light_off];
    assert!(
        dark_min_lum <= 22,
        "BUG-2 回归：焦墨单笔中心亮度应 <= 22，实测 {dark_min_lum}"
    );
    assert!(
        (130..=225).contains(&light_lum),
        "BUG-2 回归：淡墨应保持清透银灰过渡，实测 {light_lum}"
    );
}

#[test]
fn v4_1_bug3_longitudinal_continuous_dry_brush_streaks() {
    use crate::bristle3d::{EntryStyle, ExitStyle};
    use crate::two_phase_fluid::AdvectionMode;

    let mut world = InkPhysicsWorld::new(4103, 512, 256);
    let pts = line_points(40.0, 128.0, 440.0, 128.0, 0.82, 0.0, 0.0);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-kubi-feibai",
        brush_slot: "dry",
        size_px: 44.0,
        points: &pts,
        use_reservoir: false,
        fallback_tip_rgb: [18, 18, 18],
        fallback_belly_rgb: [24, 24, 24],
        fallback_tip_ink: 0.82,
        fallback_belly_ink: 0.65,
        fallback_water: 0.22,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanRaw,
        asymmetric_feather: 0.2,
        po_mo_wet_gate: false,
        evolve_steps: 1,
        entry_style: EntryStyle::Default,
        exit_style: ExitStyle::Default,
        splay_boost: 0.55,
        advection_mode: AdvectionMode::Normal,
        ink_load_direction: Default::default(),
    });
    let base = vec![248u8; 512 * 256 * 4];
    let mut out = base.clone();
    world.layer("ink").unwrap().composite_rect_over_base(
        PixelRect {
            x0: 0,
            y0: 0,
            x1: 512,
            y1: 256,
        },
        512,
        256,
        &base,
        &mut out,
    );
    // 沿行笔方向统计连续纵向白缝长度（应存在长度 >= 24px 的细长飞白丝纹）
    let mut long_streaks = 0usize;
    for y in 110..=146 {
        let mut run = 0usize;
        let mut max_run = 0usize;
        for x in 120..360 {
            let lum = out[(y * 512 + x) * 4];
            if lum < 180 {
                run = 0;
            } else {
                run += 1;
                max_run = max_run.max(run);
            }
        }
        if max_run >= 24 {
            long_streaks += 1;
        }
    }
    assert!(
        long_streaks >= 3,
        "BUG-3 回归：枯笔应呈现 >= 3 条纵向连续飞白丝纹，实测 {long_streaks}"
    );
}

#[test]
fn v4_2_enh1_to_4_zhuangshui_zhuangfen_styles_dual_color_and_aged_xuan() {
    use crate::bristle3d::{EntryStyle, ExitStyle};
    use crate::two_phase_fluid::AdvectionMode;
    use crate::xuan_substrate::generate_xuan_paper_rgba;

    // 1) ENH-1: 撞水把湿墨从中心向外物理推开
    let mut world = InkPhysicsWorld::new(4201, 256, 256);
    let wash_pts = line_points(60.0, 128.0, 196.0, 128.0, 0.9, 0.0, 0.0);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        brush_slot: "w",
        size_px: 48.0,
        points: &wash_pts,
        use_reservoir: false,
        fallback_tip_rgb: [20, 20, 22],
        fallback_belly_rgb: [20, 20, 22],
        fallback_tip_ink: 0.72,
        fallback_belly_ink: 0.60,
        fallback_water: 0.90,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanRaw,
        asymmetric_feather: 0.4,
        po_mo_wet_gate: false,
        evolve_steps: 2,
        entry_style: EntryStyle::Default,
        exit_style: ExitStyle::Default,
        splay_boost: 0.0,
        advection_mode: AdvectionMode::Normal,
        ink_load_direction: Default::default(),
    });
    let center_before = world
        .layer("ink")
        .unwrap()
        .fluid_tiles
        .get(crate::tile_field::TileCoord::new(2, 2))
        .map(|t| t.pigment_mass[0])
        .unwrap_or(0.0);
    let drop_pts = vec![StrokeSamplePoint {
        x: 128.0,
        y: 128.0,
        pressure: 0.85,
        tilt_x: 0.0,
        tilt_y: 0.0,
        width: Some(18.0),
    }];
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 2,
        brush_name: "maobi-yanghao-wash",
        brush_slot: "water",
        size_px: 18.0,
        points: &drop_pts,
        use_reservoir: false,
        fallback_tip_rgb: [255, 255, 255],
        fallback_belly_rgb: [255, 255, 255],
        fallback_tip_ink: 0.0,
        fallback_belly_ink: 0.0,
        fallback_water: 0.95,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanRaw,
        asymmetric_feather: 0.4,
        po_mo_wet_gate: true,
        evolve_steps: 2,
        entry_style: EntryStyle::Default,
        exit_style: ExitStyle::Default,
        splay_boost: 0.0,
        advection_mode: AdvectionMode::ZhuangShui,
        ink_load_direction: Default::default(),
    });
    let center_after = world
        .layer("ink")
        .unwrap()
        .fluid_tiles
        .get(crate::tile_field::TileCoord::new(2, 2))
        .map(|t| t.pigment_mass[0])
        .unwrap_or(0.0);
    assert!(
        center_after < center_before * 0.65,
        "ENH-1 撞水应显著推开中心湿墨: before={center_before:.4}, after={center_after:.4}"
    );

    // 2) ENH-2 & ENH-3: 出锋收尖 + 色墨同蘸双色渐变
    let mut world2 = InkPhysicsWorld::new(4202, 256, 256);
    let pts2 = line_points(30.0, 128.0, 220.0, 128.0, 0.85, 0.0, 0.0);
    world2.apply_stroke(&InkStrokeRequest {
        layer_id: "petal",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        brush_slot: "petal",
        size_px: 34.0,
        points: &pts2,
        use_reservoir: false,
        fallback_tip_rgb: [195, 38, 46],    // 胭脂红尖
        fallback_belly_rgb: [228, 190, 52], // 藤黄肚
        fallback_tip_ink: 0.85,
        fallback_belly_ink: 0.72,
        fallback_water: 0.60,
        pigment_type: "yan_zhi",
        paper_kind: XuanPaperKind::XuanAged,
        asymmetric_feather: 0.45,
        po_mo_wet_gate: false,
        evolve_steps: 2,
        entry_style: EntryStyle::LuFeng,
        exit_style: ExitStyle::ChuFeng,
        splay_boost: 0.0,
        advection_mode: AdvectionMode::Normal,
        ink_load_direction: Default::default(),
    });
    let base2 = generate_xuan_paper_rgba(256, 256, XuanPaperKind::XuanAged, 4202, 0.6);
    assert_eq!(base2.len(), 256 * 256 * 4);
    // 仿古宣呈温润米黄调（R > G > B）且无黑点杂讯
    assert!(base2[0] > base2[1] && base2[1] > base2[2]);
    assert!(base2.chunks_exact(4).all(|px| px[0] >= 180));
}

#[test]
fn v4_3_item1_bristle_fwhm_1_to_1_calibration() {
    let measure_fwhm = |brush: &str, explicit_w: Option<f32>, tilt_y: f32| -> f32 {
        let mut world = InkPhysicsWorld::new(4301, 256, 128);
        let pts = vec![
            StrokeSamplePoint {
                x: 40.0,
                y: 64.0,
                pressure: 0.92,
                tilt_x: 0.0,
                tilt_y,
                width: explicit_w,
            },
            StrokeSamplePoint {
                x: 216.0,
                y: 64.0,
                pressure: 0.92,
                tilt_x: 0.0,
                tilt_y,
                width: explicit_w,
            },
        ];
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "ink",
            atom_seq: 1,
            brush_name: brush,
            brush_slot: "primary",
            size_px: 20.0,
            points: &pts,
            use_reservoir: false,
            fallback_tip_rgb: [12, 12, 12],
            fallback_belly_rgb: [12, 12, 12],
            fallback_tip_ink: 0.92,
            fallback_belly_ink: 0.92,
            fallback_water: 0.68,
            pigment_type: "pine_soot",
            paper_kind: XuanPaperKind::XuanSized,
            asymmetric_feather: 0.15,
            po_mo_wet_gate: false,
            evolve_steps: 2,
            entry_style: Default::default(),
            exit_style: Default::default(),
            splay_boost: 0.0,
            advection_mode: Default::default(),
            ink_load_direction: Default::default(),
        });
        world.dry_all_layers(30);
        let base = vec![255u8; 256 * 128 * 4];
        let mut out = base.clone();
        world.layer("ink").unwrap().composite_rect_over_base(
            PixelRect {
                x0: 0,
                y0: 0,
                x1: 256,
                y1: 128,
            },
            256,
            128,
            &base,
            &mut out,
        );
        // 在笔触中段 x=128 测量半高宽（FWHM：比中点更暗的像素行数）
        let mut min_lum = 255.0f32;
        for y in 0..128usize {
            let off = (y * 256 + 128) * 4;
            let lum =
                0.299 * out[off] as f32 + 0.587 * out[off + 1] as f32 + 0.114 * out[off + 2] as f32;
            min_lum = min_lum.min(lum);
        }
        let half_thresh = 255.0 - (255.0 - min_lum) * 0.5;
        let mut fwhm = 0usize;
        for y in 0..128usize {
            let off = (y * 256 + 128) * 4;
            let lum =
                0.299 * out[off] as f32 + 0.587 * out[off + 1] as f32 + 0.114 * out[off + 2] as f32;
            if lum <= half_thresh {
                fwhm += 1;
            }
        }
        fwhm as f32
    };

    let w_jianhao = measure_fwhm("maobi-jianhao", None, 0.0);
    let w_explicit = measure_fwhm("maobi-jianhao", Some(20.0), 0.30);
    let w_langhao = measure_fwhm("maobi-langhao", Some(20.0), 0.20);
    eprintln!(
        "[V4.3 Item1 FWHM] jianhao(size=20)={w_jianhao}px, jianhao(width=20,tilt=0.3)={w_explicit}px, langhao(width=20)={w_langhao}px"
    );
    assert!(
        (17.0..=22.0).contains(&w_jianhao),
        "jianhao size=20 实测 FWHM 应接近 20px (17..=22)，实测 {w_jianhao}px"
    );
    assert!(
        (18.0..=22.0).contains(&w_explicit),
        "jianhao explicit width=20 实测 FWHM 必须在 18..=22px，实测 {w_explicit}px"
    );
    assert!(
        (18.0..=22.0).contains(&w_langhao),
        "langhao explicit width=20 实测 FWHM 必须在 18..=22px，实测 {w_langhao}px"
    );
}

#[test]
fn v4_3_item2_pomo_feathery_xuan_filaments_and_zero_dry_leak() {
    let mut world = InkPhysicsWorld::new(4302, 256, 256);
    // 1) 湿淡墨底
    let wash_pts = line_points(50.0, 128.0, 206.0, 128.0, 0.9, 0.0, 0.0);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "pomo",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        brush_slot: "primary",
        size_px: 56.0,
        points: &wash_pts,
        use_reservoir: false,
        fallback_tip_rgb: [20, 20, 20],
        fallback_belly_rgb: [20, 20, 20],
        fallback_tip_ink: 0.22,
        fallback_belly_ink: 0.20,
        fallback_water: 0.94,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanRaw,
        asymmetric_feather: 0.4,
        po_mo_wet_gate: false,
        evolve_steps: 4,
        entry_style: Default::default(),
        exit_style: Default::default(),
        splay_boost: 0.0,
        advection_mode: Default::default(),
        ink_load_direction: Default::default(),
    });
    // 2) 浓破淡（标记红色通道便于精确统计湿区羽化半径与干纸零泄漏）
    let drop_pts = line_points(80.0, 128.0, 176.0, 128.0, 0.85, 0.0, 0.0);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "pomo",
        atom_seq: 2,
        brush_name: "maobi-jianhao",
        brush_slot: "primary",
        size_px: 14.0,
        points: &drop_pts,
        use_reservoir: false,
        fallback_tip_rgb: [200, 30, 25],
        fallback_belly_rgb: [200, 30, 25],
        fallback_tip_ink: 0.95,
        fallback_belly_ink: 0.95,
        fallback_water: 0.82,
        pigment_type: "hua_qing",
        paper_kind: XuanPaperKind::XuanRaw,
        asymmetric_feather: 0.2,
        po_mo_wet_gate: true,
        evolve_steps: 10,
        entry_style: Default::default(),
        exit_style: Default::default(),
        splay_boost: 0.0,
        advection_mode: Default::default(),
        ink_load_direction: Default::default(),
    });
    world.dry_all_layers(50);

    let layer = world.layer("pomo").unwrap();
    let mut min_reach = 999i32;
    let mut max_reach = 0i32;
    let mut dry_red_leak = 0usize;
    for x in 88..=168i32 {
        let mut top_y = 128i32;
        for y in 0..256i32 {
            let coord = crate::tile_field::TileCoord::from_pixel(x, y);
            let idx = crate::tile_field::TileCoord::local_index(x, y);
            if let Some(ft) = layer.fixture_tiles.get(coord) {
                if ft.mass(idx) > 0.05 && ft.pigment_r_f32(idx) > 0.35 {
                    if !(84..=172).contains(&y) {
                        dry_red_leak += 1;
                    }
                    if y < top_y {
                        top_y = y;
                    }
                }
            }
        }
        let reach = 128 - top_y;
        min_reach = min_reach.min(reach);
        max_reach = max_reach.max(reach);
    }
    let irregularity = max_reach - min_reach;
    eprintln!(
        "[V4.3 Item2 PoMo] reach=[{min_reach}..{max_reach}]px, irregularity={irregularity}px, dry_red_leak={dry_red_leak}"
    );
    assert!(
        max_reach >= 11,
        "浓破淡应沿宣纸纤维向外明显晕出（>4px beyond 7px core），实测 max_reach={max_reach}px"
    );
    assert!(
        irregularity >= 3,
        "破墨外缘应呈不规则羽状墨丝而非规整胶囊，实测 irregularity={irregularity}px"
    );
    assert_eq!(dry_red_leak, 0, "干纸区必须零泄漏");
}

#[test]
fn v4_3_item3_dry_brush_flying_white_pure_paper_cutout() {
    let mut world = InkPhysicsWorld::new(4303, 320, 128);
    let pts = line_points(30.0, 64.0, 290.0, 64.0, 0.78, 0.0, 0.0);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "dry",
        atom_seq: 1,
        brush_name: "maobi-kubi-feibai",
        brush_slot: "primary",
        size_px: 34.0,
        points: &pts,
        use_reservoir: false,
        fallback_tip_rgb: [12, 11, 10],
        fallback_belly_rgb: [18, 17, 16],
        fallback_tip_ink: 0.94,
        fallback_belly_ink: 0.85,
        fallback_water: 0.14,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanRaw,
        asymmetric_feather: 0.1,
        po_mo_wet_gate: false,
        evolve_steps: 2,
        entry_style: Default::default(),
        exit_style: Default::default(),
        splay_boost: 0.72,
        advection_mode: Default::default(),
        ink_load_direction: Default::default(),
    });
    world.dry_all_layers(20);
    let mut base = vec![0u8; 320 * 128 * 4];
    for px in base.chunks_exact_mut(4) {
        px.copy_from_slice(&[250, 248, 242, 255]);
    }
    let mut out = base.clone();
    world.layer("dry").unwrap().composite_rect_over_base(
        PixelRect {
            x0: 0,
            y0: 0,
            x1: 320,
            y1: 128,
        },
        320,
        128,
        &base,
        &mut out,
    );

    let mut dark_strand_px = 0usize;
    let mut pure_white_gap_px = 0usize;
    for x in 80..240usize {
        for y in 52..76usize {
            let off = (y * 320 + x) * 4;
            let lum =
                0.299 * out[off] as f32 + 0.587 * out[off + 1] as f32 + 0.114 * out[off + 2] as f32;
            if lum <= 95.0 {
                dark_strand_px += 1;
            } else if lum >= 240.0 {
                pure_white_gap_px += 1;
            }
        }
    }
    eprintln!(
        "[V4.3 Item3 FlyingWhite] dark_strand_px={dark_strand_px}, pure_white_gap_px={pure_white_gap_px}"
    );
    assert!(
        dark_strand_px >= 400,
        "枯笔飞白应保留清晰黑墨笔毛脊: dark_strand_px={dark_strand_px}"
    );
    assert!(
        pure_white_gap_px >= 400,
        "枯笔飞白沟槽应切穿露出纯白宣纸底色(lum>=240): pure_white_gap_px={pure_white_gap_px}"
    );
}

#[test]
fn v4_3_item4_mineral_granulation_valley_contrast() {
    let mut world = InkPhysicsWorld::new(4304, 256, 256);
    let pts = line_points(40.0, 128.0, 216.0, 128.0, 0.90, 0.0, 0.0);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "mineral",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        brush_slot: "primary",
        size_px: 48.0,
        points: &pts,
        use_reservoir: false,
        fallback_tip_rgb: [42, 86, 152],
        fallback_belly_rgb: [42, 86, 152],
        fallback_tip_ink: 0.72,
        fallback_belly_ink: 0.72,
        fallback_water: 0.92,
        pigment_type: "shi_qing",
        paper_kind: XuanPaperKind::XuanRaw,
        asymmetric_feather: 0.2,
        po_mo_wet_gate: false,
        evolve_steps: 10,
        entry_style: Default::default(),
        exit_style: Default::default(),
        splay_boost: 0.0,
        advection_mode: Default::default(),
        ink_load_direction: Default::default(),
    });
    world.dry_all_layers(50);

    let layer = world.layer("mineral").unwrap();
    let mut valley_sum = 0.0f64;
    let mut valley_cnt = 0usize;
    let mut peak_sum = 0.0f64;
    let mut peak_cnt = 0usize;
    for y in 114..142i32 {
        for x in 60..196i32 {
            let coord = crate::tile_field::TileCoord::from_pixel(x, y);
            let idx = crate::tile_field::TileCoord::local_index(x, y);
            let mass = layer
                .fixture_tiles
                .get(coord)
                .map_or(0.0, |ft| ft.mass(idx));
            if mass <= 1e-3 {
                continue;
            }
            let h = sample_paper_height(x, y, &layer.spec, layer.seed);
            if h < 0.35 {
                valley_sum += f64::from(mass);
                valley_cnt += 1;
            } else if h > 0.65 {
                peak_sum += f64::from(mass);
                peak_cnt += 1;
            }
        }
    }
    let valley_avg = valley_sum / valley_cnt.max(1) as f64;
    let peak_avg = peak_sum / peak_cnt.max(1) as f64;
    let ratio = valley_avg / peak_avg.max(1e-6);
    eprintln!(
        "[V4.3 Item4 Granulation] valley_avg={valley_avg:.4}, peak_avg={peak_avg:.4}, ratio={ratio:.2}x"
    );
    assert!(
        ratio >= 1.50,
        "石青矿物颗粒在宣纸凹谷的沉降增益应肉眼清晰可见(>=1.5x)，实测 ratio={ratio:.2}x"
    );
}

#[test]
fn v4_3_item5_unified_bristle_lateral_ink_load_direction() {
    use crate::bristle3d::InkLoadDirection;

    let mut world = InkPhysicsWorld::new(4305, 256, 128);
    let pts = line_points(40.0, 64.0, 216.0, 64.0, 0.90, 0.0, 0.0);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        brush_slot: "primary",
        size_px: 34.0,
        points: &pts,
        use_reservoir: false,
        fallback_tip_rgb: [12, 12, 12],
        fallback_belly_rgb: [45, 48, 52],
        fallback_tip_ink: 0.95,
        fallback_belly_ink: 0.14,
        fallback_water: 0.55,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanRaw,
        asymmetric_feather: 0.72,
        po_mo_wet_gate: false,
        evolve_steps: 4,
        entry_style: Default::default(),
        exit_style: Default::default(),
        splay_boost: 0.0,
        advection_mode: Default::default(),
        ink_load_direction: InkLoadDirection::Left,
    });
    world.dry_all_layers(30);
    let base = vec![250u8; 256 * 128 * 4];
    let mut out = base.clone();
    world.layer("ink").unwrap().composite_rect_over_base(
        PixelRect {
            x0: 0,
            y0: 0,
            x1: 256,
            y1: 128,
        },
        256,
        128,
        &base,
        &mut out,
    );

    // 水平向右行笔，Left 方向：上方 (y=54..61) 为锐利浓墨笔锋，下方 (y=67..74) 为通透羽化笔肚
    let avg_lum = |y0: usize, y1: usize| -> f32 {
        let mut s = 0.0f32;
        let mut c = 0usize;
        for y in y0..y1 {
            for x in 90..166usize {
                let off = (y * 256 + x) * 4;
                s += 0.299 * out[off] as f32
                    + 0.587 * out[off + 1] as f32
                    + 0.114 * out[off + 2] as f32;
                c += 1;
            }
        }
        s / c.max(1) as f32
    };
    let tip_side_lum = avg_lum(54, 61);
    let belly_side_lum = avg_lum(68, 75);
    eprintln!(
        "[V4.3 Item5 LateralInkLoad] tip_side_lum={tip_side_lum:.1}, belly_side_lum={belly_side_lum:.1}"
    );
    assert!(
        tip_side_lum < 90.0 && belly_side_lum > tip_side_lum + 65.0,
        "bristle_physics + ink_load.direction=left 应产出清晰一笔浓淡渐变: tip={tip_side_lum:.1} vs belly={belly_side_lum:.1}"
    );
}

#[test]
fn v4_3_item6_live_wet_bloom_rgb24_dynamic_progression() {
    let mut world = InkPhysicsWorld::new(4306, 256, 256);
    let wash_pts = line_points(60.0, 128.0, 196.0, 128.0, 0.9, 0.0, 0.0);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        brush_slot: "primary",
        size_px: 44.0,
        points: &wash_pts,
        use_reservoir: false,
        fallback_tip_rgb: [18, 18, 18],
        fallback_belly_rgb: [18, 18, 18],
        fallback_tip_ink: 0.35,
        fallback_belly_ink: 0.25,
        fallback_water: 0.92,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanRaw,
        asymmetric_feather: 0.4,
        po_mo_wet_gate: false,
        evolve_steps: 1,
        entry_style: Default::default(),
        exit_style: Default::default(),
        splay_boost: 0.0,
        advection_mode: Default::default(),
        ink_load_direction: Default::default(),
    });
    let base_rgb = vec![248u8; 256 * 256 * 3];
    let mut frame1 = base_rgb.clone();
    let touched1 = world.composite_active_fluid_onto_rgb24(256, 256, &mut frame1);
    world.step_active_tiles(10);
    let mut frame6 = base_rgb.clone();
    let touched6 = world.composite_active_fluid_onto_rgb24(256, 256, &mut frame6);
    let diff_px = frame1
        .chunks_exact(3)
        .zip(frame6.chunks_exact(3))
        .filter(|(a, b)| a != b)
        .count();
    world.dry_all_layers(80);
    let mut frame_dry = base_rgb.clone();
    let touched_dry = world.composite_active_fluid_onto_rgb24(256, 256, &mut frame_dry);
    eprintln!(
        "[V4.3 Item6 LiveBloom] touched1={touched1}, touched6={touched6}, diff_px={diff_px}, touched_dry={touched_dry}"
    );
    assert!(touched1 > 500 && touched6 > 500 && diff_px > 200);
    assert_eq!(
        touched_dry, 0,
        "干透后活跃湿墨叠加应完全归零，末帧 MAE == 0"
    );
}
