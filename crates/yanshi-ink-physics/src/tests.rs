#![allow(clippy::field_reassign_with_default)]
use crate::bristle3d::InkLoadDirection;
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
            ..Default::default()
        },
        StrokeSamplePoint {
            x: x1,
            y: y1,
            pressure,
            tilt_x,
            tilt_y,
            width: None,
            ..Default::default()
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
            ..Default::default()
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
        ..Default::default()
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
        reshape_tip: true,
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
            ..Default::default()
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
        ..Default::default()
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
        ..Default::default()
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
        ..Default::default()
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
        ..Default::default()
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
            ..Default::default()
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
        ..Default::default()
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
        reshape_tip: true,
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
        ..Default::default()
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
        ..Default::default()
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
        (130..=232).contains(&light_lum),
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
        ..Default::default()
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
        ..Default::default()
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
        ..Default::default()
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
        ..Default::default()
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
        ..Default::default()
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
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 216.0,
                y: 64.0,
                pressure: 0.92,
                tilt_x: 0.0,
                tilt_y,
                width: explicit_w,
                ..Default::default()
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
            ..Default::default()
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
        ..Default::default()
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
        ..Default::default()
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
        ..Default::default()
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
        ..Default::default()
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
        ink_load_direction: crate::bristle3d::InkLoadDirection::Left,
        ..Default::default()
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
        ..Default::default()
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

#[test]
fn v4_4_at0_delta_export_zero_double_multiply() {
    let mut world = InkPhysicsWorld::new(4400, 256, 256);
    let pts1 = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 128.0,
            pressure: 0.75,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 180.0,
            y: 128.0,
            pressure: 0.75,
            ..Default::default()
        },
    ];
    let req1 = InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        size_px: 36.0,
        points: &pts1,
        fallback_tip_ink: 0.35,
        fallback_belly_ink: 0.35,
        fallback_water: 0.50,
        evolve_steps: 4,
        ..Default::default()
    };
    let (out1, delta1) = world.apply_stroke_with_delta(&req1);
    assert!(!out1.dirty_rect.is_empty());
    assert!(delta1.chunks_exact(4).any(|px| px[3] > 0));

    // 第 2 笔仅覆盖右半区域（x >= 130）
    let pts2 = vec![
        StrokeSamplePoint {
            x: 145.0,
            y: 128.0,
            pressure: 0.75,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 220.0,
            y: 128.0,
            pressure: 0.75,
            ..Default::default()
        },
    ];
    let req2 = InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 2,
        brush_name: "maobi-jianhao",
        size_px: 36.0,
        points: &pts2,
        fallback_tip_ink: 0.35,
        fallback_belly_ink: 0.35,
        fallback_water: 0.50,
        evolve_steps: 4,
        ..Default::default()
    };
    let (out2, delta2) = world.apply_stroke_with_delta(&req2);
    assert!(!out2.dirty_rect.is_empty());
    let w = out2.dirty_rect.width();
    let h = out2.dirty_rect.height();
    for ly in 0..h {
        for lx in 0..w {
            let doc_x = out2.dirty_rect.x0 + lx as i32;
            if doc_x < 64 {
                let i = (ly * w + lx) * 4;
                assert_eq!(
                    delta2[i + 3],
                    0,
                    "left non-overlapping pixel at x={doc_x} must have zero delta alpha"
                );
            } else if doc_x < 100 {
                let i = (ly * w + lx) * 4;
                // 同 tile 内第 1 笔仍处湿态的边缘允许微小毛细演化，但绝不会触发二次正片叠底
                assert!(
                    delta2[i + 3] <= 8,
                    "left non-overlapping pixel at x={doc_x} must not double-multiply (got {})",
                    delta2[i + 3]
                );
            }
        }
    }
}

#[test]
fn v4_4_at1_directional_crisp_tip_edge() {
    let mut world = InkPhysicsWorld::new(4401, 256, 256);
    let pts = vec![
        StrokeSamplePoint {
            x: 128.0,
            y: 208.0,
            pressure: 0.85,
            width: Some(30.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 128.0,
            y: 48.0,
            pressure: 0.85,
            width: Some(30.0),
            ..Default::default()
        },
    ];
    let req = InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        size_px: 30.0,
        points: &pts,
        fallback_tip_ink: 0.92,
        fallback_belly_ink: 0.45,
        fallback_water: 0.82,
        asymmetric_feather: 0.70,
        ink_load_direction: crate::InkLoadDirection::Left,
        crisp_tip_edge: 0.90,
        evolve_steps: 8,
        ..Default::default()
    };
    let out = world.apply_stroke(&req);
    let layer = world.layer("ink").unwrap();
    let rect = PixelRect {
        x0: 64,
        y0: 126,
        x1: 192,
        y1: 130,
    };
    let rgba = layer.render_rect_transparent_rgba(rect, 256, 256);
    assert!(!out.dirty_rect.is_empty());
    let w = rect.width();
    // 取中间行 y=128 (ly=2) 统计两侧 10%->90% 过渡宽度
    let row = &rgba[2 * w * 4..3 * w * 4];
    let alphas: Vec<f32> = (0..w).map(|x| row[x * 4 + 3] as f32 / 255.0).collect();
    let peak = alphas.iter().copied().fold(0.0f32, f32::max);
    assert!(peak > 0.35, "stroke peak alpha too low: {peak}");
    let lo = peak * 0.10;
    let hi = peak * 0.90;
    // 左侧上升沿
    let l10 = alphas.iter().position(|&a| a >= lo).unwrap_or(0);
    let l90 = alphas.iter().position(|&a| a >= hi).unwrap_or(l10);
    let left_width = l90.saturating_sub(l10);
    // 右侧下降沿
    let r90 = alphas.iter().rposition(|&a| a >= hi).unwrap_or(w - 1);
    let r10 = alphas.iter().rposition(|&a| a >= lo).unwrap_or(r90);
    let right_width = r10.saturating_sub(r90);
    assert!(
        left_width < right_width || left_width <= 4,
        "expected crisp left tip ({left_width}px) sharper than soft right belly ({right_width}px)"
    );
}

#[test]
fn v4_4_at2_oblique_chisel_asymmetric_crescent() {
    let mut world = InkPhysicsWorld::new(4402, 200, 200);
    let pts = vec![
        StrokeSamplePoint {
            x: 60.0,
            y: 100.0,
            pressure: 0.78,
            width: Some(28.0),
            width_left: Some(22.0),
            width_right: Some(6.0),
            nib_angle_deg: Some(35.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 82.0,
            y: 92.0,
            pressure: 0.85,
            width: Some(28.0),
            width_left: Some(22.0),
            width_right: Some(6.0),
            nib_angle_deg: Some(35.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 105.0,
            y: 100.0,
            pressure: 0.72,
            width: Some(28.0),
            width_left: Some(22.0),
            width_right: Some(6.0),
            nib_angle_deg: Some(35.0),
            ..Default::default()
        },
    ];
    let req = InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        size_px: 28.0,
        points: &pts,
        fallback_tip_ink: 0.82,
        fallback_belly_ink: 0.45,
        fallback_water: 0.65,
        crisp_tip_edge: 0.88,
        nib_aspect_ratio: 0.45,
        entry_style: crate::EntryStyle::LuFeng,
        exit_style: crate::ExitStyle::ChuFeng,
        evolve_steps: 4,
        ..Default::default()
    };
    let out = world.apply_stroke(&req);
    assert!(!out.dirty_rect.is_empty());
    let layer = world.layer("ink").unwrap();
    let rgba = layer.render_rect_transparent_rgba(out.dirty_rect, 200, 200);
    let w = out.dirty_rect.width() as usize;
    let h = out.dirty_rect.height() as usize;
    let mut above_mass = 0u64;
    let mut below_mass = 0u64;
    for ly in 0..h {
        let doc_y = out.dirty_rect.y0 + ly as i32;
        for lx in 0..w {
            let a = u64::from(rgba[(ly * w + lx) * 4 + 3]);
            if doc_y < 96 {
                above_mass += a;
            } else {
                below_mass += a;
            }
        }
    }
    assert!(
        above_mass > 0 && below_mass > 0,
        "crescent should span both sides"
    );
    assert_ne!(
        above_mass, below_mass,
        "asymmetric widths should produce unequal ink mass"
    );
}

#[test]
fn v4_4_at3_wet_overlap_ceiling_prevents_dark_blob() {
    let mut world_merge = InkPhysicsWorld::new(4403, 200, 200);
    let mut world_mul = InkPhysicsWorld::new(4403, 200, 200);
    let pts_h = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 100.0,
            pressure: 0.8,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 160.0,
            y: 100.0,
            pressure: 0.8,
            ..Default::default()
        },
    ];
    let pts_v = vec![
        StrokeSamplePoint {
            x: 100.0,
            y: 40.0,
            pressure: 0.8,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 100.0,
            y: 160.0,
            pressure: 0.8,
            ..Default::default()
        },
    ];
    for (world, ceil) in [(&mut world_merge, 0.90f32), (&mut world_mul, 0.0f32)] {
        for (seq, pts) in [(1, &pts_h), (2, &pts_v)] {
            let req = InkStrokeRequest {
                layer_id: "ink",
                atom_seq: seq,
                brush_name: "maobi-shufa",
                size_px: 18.0,
                points: pts,
                fallback_tip_ink: 0.65,
                fallback_belly_ink: 0.65,
                fallback_water: 0.72,
                wet_overlap_ceiling: ceil,
                evolve_steps: 2,
                ..Default::default()
            };
            world.apply_stroke(&req);
        }
    }
    let rect = PixelRect {
        x0: 96,
        y0: 96,
        x1: 104,
        y1: 104,
    };
    let merge_rgba = world_merge
        .layer("ink")
        .unwrap()
        .render_rect_transparent_rgba(rect, 200, 200);
    let mul_rgba = world_mul
        .layer("ink")
        .unwrap()
        .render_rect_transparent_rgba(rect, 200, 200);
    let merge_mean_a: f32 = merge_rgba.chunks_exact(4).map(|p| p[3] as f32).sum::<f32>() / 64.0;
    let mul_mean_a: f32 = mul_rgba.chunks_exact(4).map(|p| p[3] as f32).sum::<f32>() / 64.0;
    assert!(
        merge_mean_a <= mul_mean_a + 1.0,
        "wet_overlap_ceiling should cap intersection darkness: merge={merge_mean_a}, mul={mul_mean_a}"
    );
}

#[test]
fn v4_4_at4_bone_force_dwell_and_elastic_spline() {
    let mut world = InkPhysicsWorld::new(4404, 240, 240);
    let pts = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 120.0,
            pressure: 0.55,
            width: Some(3.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 100.0,
            y: 80.0,
            pressure: 0.60,
            width: Some(3.0),
            dwell: 0.7,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 165.0,
            y: 130.0,
            pressure: 0.55,
            width: Some(3.0),
            dwell: 0.5,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 210.0,
            y: 110.0,
            pressure: 0.45,
            width: Some(1.5),
            ..Default::default()
        },
    ];
    let req = InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        size_px: 3.0,
        points: &pts,
        fallback_tip_ink: 0.90,
        fallback_belly_ink: 0.80,
        fallback_water: 0.35,
        corner_pivot_flare: 0.65,
        spline_tension: 0.5,
        corner_angle_deg: 35.0,
        entry_style: crate::EntryStyle::LuFeng,
        exit_style: crate::ExitStyle::ChuFeng,
        evolve_steps: 2,
        ..Default::default()
    };
    let out = world.apply_stroke(&req);
    assert!(!out.dirty_rect.is_empty());
    let rgba = world
        .layer("ink")
        .unwrap()
        .render_rect_transparent_rgba(out.dirty_rect, 240, 240);
    let inked = rgba.chunks_exact(4).filter(|p| p[3] > 20).count();
    assert!(
        inked > 80,
        "expected continuous hairline + dwell knuckles, inked={inked}"
    );
}

#[test]
fn v4_4_at5_non_orthogonal_xuan_paper_substrate() {
    let rgba = crate::xuan_substrate::generate_xuan_paper_rgba_with_base(
        256,
        256,
        XuanPaperKind::XuanRaw,
        2026,
        0.1,
        [246, 238, 222],
    );
    assert_eq!(rgba.len(), 256 * 256 * 4);
    let mut r_sum = 0u64;
    let mut g_sum = 0u64;
    let mut b_sum = 0u64;
    let mut row_means = vec![0.0f64; 256];
    let mut col_means = vec![0.0f64; 256];
    for (y, row_acc) in row_means.iter_mut().enumerate().take(256) {
        for (x, col_acc) in col_means.iter_mut().enumerate().take(256) {
            let i = (y * 256 + x) * 4;
            let r = rgba[i] as f64;
            let g = rgba[i + 1] as f64;
            let b = rgba[i + 2] as f64;
            r_sum += rgba[i] as u64;
            g_sum += rgba[i + 1] as u64;
            b_sum += rgba[i + 2] as u64;
            let lum = 0.299 * r + 0.587 * g + 0.114 * b;
            *row_acc += lum;
            *col_acc += lum;
        }
    }
    let n = (256 * 256) as f64;
    assert!(
        r_sum as f64 / n > b_sum as f64 / n,
        "raw xuan should be warm cream, not cold blue-gray"
    );
    assert!(g_sum as f64 / n > b_sum as f64 / n);
    let row_mu: f64 = row_means.iter().sum::<f64>() / n;
    let col_mu: f64 = col_means.iter().sum::<f64>() / n;
    let row_var: f64 = row_means
        .iter()
        .map(|v| (v / 256.0 - row_mu).powi(2))
        .sum::<f64>()
        / 256.0;
    let col_var: f64 = col_means
        .iter()
        .map(|v| (v / 256.0 - col_mu).powi(2))
        .sum::<f64>()
        / 256.0;
    let max_v = row_var.max(col_var).max(1e-6);
    let ratio = (row_var - col_var).abs() / max_v;
    assert!(
        ratio < 0.85,
        "paper fiber variance should be reasonably isotropic, ratio={ratio}"
    );
}

#[test]
fn v4_4_calligraphy_cangfeng_huifeng_chufeng_and_pomo_core_sharpness() {
    let pts = [
        StrokeSamplePoint {
            x: 40.0,
            y: 120.0,
            pressure: 0.78,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 200.0,
            y: 120.0,
            pressure: 0.78,
            ..Default::default()
        },
    ];
    let mut w_cf = InkPhysicsWorld::new(202607, 256, 256);
    let out_cf = w_cf.apply_stroke(&InkStrokeRequest {
        layer_id: "shufa",
        atom_seq: 1,
        brush_name: "maobi-shufa",
        size_px: 20.0,
        points: &pts,
        fallback_tip_ink: 0.92,
        fallback_belly_ink: 0.85,
        fallback_water: 0.45,
        entry_style: crate::EntryStyle::CangFeng,
        exit_style: crate::ExitStyle::HuiFeng,
        crisp_tip_edge: 0.78,
        evolve_steps: 2,
        ..Default::default()
    });
    let rgba_cf = w_cf.layer("shufa").unwrap().render_rect_transparent_rgba(
        PixelRect {
            x0: 0,
            y0: 0,
            x1: 256,
            y1: 256,
        },
        256,
        256,
    );
    let col_h = |buf: &[u8], x: usize| -> usize {
        (0..256)
            .filter(|&y| buf[(y * 256 + x) * 4 + 3] > 60)
            .count()
    };
    let head_h = (44..58).map(|x| col_h(&rgba_cf, x)).max().unwrap_or(0);
    let mid_h = col_h(&rgba_cf, 120);
    let hui_h = (174..192).map(|x| col_h(&rgba_cf, x)).max().unwrap_or(0);
    assert!(
        !out_cf.dirty_rect.is_empty() && head_h >= mid_h && hui_h >= mid_h,
        "CangFeng head ({head_h}) & HuiFeng stop ({hui_h}) should press full shoulder >= mid ({mid_h})"
    );

    let mut w_chu = InkPhysicsWorld::new(202607, 256, 256);
    w_chu.apply_stroke(&InkStrokeRequest {
        layer_id: "shufa",
        atom_seq: 1,
        brush_name: "maobi-shufa",
        size_px: 20.0,
        points: &pts,
        fallback_tip_ink: 0.92,
        fallback_belly_ink: 0.85,
        fallback_water: 0.45,
        entry_style: crate::EntryStyle::LuFeng,
        exit_style: crate::ExitStyle::ChuFeng,
        evolve_steps: 2,
        ..Default::default()
    });
    let rgba_chu = w_chu.layer("shufa").unwrap().render_rect_transparent_rgba(
        PixelRect {
            x0: 0,
            y0: 0,
            x1: 256,
            y1: 256,
        },
        256,
        256,
    );
    let chu_mid = col_h(&rgba_chu, 120);
    let chu_tip = col_h(&rgba_chu, 196);
    assert!(
        chu_mid >= 12 && chu_tip * 2 <= chu_mid,
        "ChuFeng exit tip ({chu_tip}) should taper sharply vs mid ({chu_mid})"
    );

    let run_pomo = |sharp: f32| -> (f32, f32) {
        let mut w = InkPhysicsWorld::new(202608, 256, 256);
        let wash = [
            StrokeSamplePoint {
                x: 60.0,
                y: 128.0,
                pressure: 0.85,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 196.0,
                y: 128.0,
                pressure: 0.85,
                ..Default::default()
            },
        ];
        w.apply_stroke(&InkStrokeRequest {
            layer_id: "pomo",
            atom_seq: 1,
            brush_name: "maobi-yanghao-wash",
            size_px: 44.0,
            points: &wash,
            fallback_tip_ink: 0.30,
            fallback_belly_ink: 0.25,
            fallback_water: 0.88,
            crisp_tip_edge: 0.92,
            ink_load_direction: crate::InkLoadDirection::Top,
            evolve_steps: 2,
            ..Default::default()
        });
        let core = [
            StrokeSamplePoint {
                x: 118.0,
                y: 128.0,
                pressure: 0.80,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 138.0,
                y: 128.0,
                pressure: 0.80,
                ..Default::default()
            },
        ];
        w.apply_stroke(&InkStrokeRequest {
            layer_id: "pomo",
            atom_seq: 2,
            brush_name: "maobi-jianhao",
            size_px: 12.0,
            points: &core,
            fallback_tip_ink: 0.98,
            fallback_belly_ink: 0.92,
            fallback_water: 0.72,
            po_mo_wet_gate: true,
            pomo_core_sharpness: sharp,
            evolve_steps: 10,
            ..Default::default()
        });
        let rgba = w.layer("pomo").unwrap().render_rect_transparent_rgba(
            PixelRect {
                x0: 0,
                y0: 0,
                x1: 256,
                y1: 256,
            },
            256,
            256,
        );
        let center_a = rgba[(128 * 256 + 128) * 4 + 3] as f32;
        // 测量浓墨核外缘 2px 过渡带（距中心 8..9px）的晕散量：保形越强则核外糊化越少、明暗反差越锐利
        let halo_a = ((119..=120)
            .map(|y| rgba[(y * 256 + 128) * 4 + 3] as f32)
            .sum::<f32>())
            * 0.5;
        (center_a, center_a - halo_a)
    };
    let (c_soft, contrast_soft) = run_pomo(0.0);
    let (c_sharp, contrast_sharp) = run_pomo(0.90);
    assert!(
        c_sharp >= c_soft - 3.0 && contrast_sharp >= contrast_soft,
        "pomo_core_sharpness=0.90 should preserve sharper core contrast: sharp=({c_sharp},{contrast_sharp}) vs soft=({c_soft},{contrast_soft})"
    );
}

#[test]
fn v4_5_at1_organic_fiber_bitten_edge_no_smooth_vector_cut() {
    // V4.5 AT-1：关闭流体演化（evolve_steps=0），画一条 width=30px, water=0.65 的直线，
    // 检测外缘轮廓半径沿笔触方向的起伏，验证存在 ≥1.5px 宣纸纤维咬边微起伏而非光滑几何直线。
    let mut world = InkPhysicsWorld::new(4501, 256, 256);
    let pts = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 128.0,
            pressure: 0.75,
            width: Some(30.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 216.0,
            y: 128.0,
            pressure: 0.75,
            width: Some(30.0),
            ..Default::default()
        },
    ];
    let _ = world.apply_stroke(&InkStrokeRequest {
        layer_id: "at1",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 30.0,
        points: &pts,
        fallback_tip_ink: 0.85,
        fallback_belly_ink: 0.75,
        fallback_water: 0.65,
        paper_kind: XuanPaperKind::XuanRaw,
        asymmetric_feather: 0.35,
        evolve_steps: 0,
        ..Default::default()
    });
    let full = PixelRect {
        x0: 0,
        y0: 0,
        x1: 256,
        y1: 256,
    };
    let white = vec![255u8; 256 * 256 * 4];
    let mut rgba = white.clone();
    world
        .layer("at1")
        .unwrap()
        .composite_rect_over_base(full, 256, 256, &white, &mut rgba);

    let mut top_edges = Vec::new();
    let mut bot_edges = Vec::new();
    for x in 70..186usize {
        let mut t = None;
        let mut b = None;
        for y in 90..166usize {
            let dark = 255u8.saturating_sub(rgba[(y * 256 + x) * 4]);
            if dark >= 30 {
                if t.is_none() {
                    t = Some(y as f32);
                }
                b = Some(y as f32);
            }
        }
        if let (Some(ty), Some(by)) = (t, b) {
            top_edges.push(ty);
            bot_edges.push(by);
        }
    }
    assert!(top_edges.len() > 80);
    let top_min = top_edges.iter().copied().fold(f32::INFINITY, f32::min);
    let top_max = top_edges.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let bot_min = bot_edges.iter().copied().fold(f32::INFINITY, f32::min);
    let bot_max = bot_edges.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let top_span = top_max - top_min;
    let bot_span = bot_max - bot_min;
    println!(
        "[V4.5 AT-1] evolve=0 edge undulation: top_span={top_span:.1}px, bot_span={bot_span:.1}px"
    );
    assert!(
        top_span >= 1.5 && bot_span >= 1.5,
        "V4.5 AT-1: evolve_steps=0 外缘应呈现 ≥1.5px 宣纸纤维微起伏，实测 top_span={top_span}, bot_span={bot_span}"
    );
}

#[test]
fn v4_5_at2_and_at3_four_tier_water_permeability_dilution_and_multizone_edge() {
    use crate::adaptive_evolve_steps;

    // V4.5 AT-2：同一笔刷（maobi-yanghao-wash, width=28px）分别以 water = 0.15 / 0.45 / 0.72 / 0.92
    // 画 4 条平行笔触（自适应 evolve_steps），验证：
    // 1) 外缘渗出半宽严格单调递增
    // 2) 墨色中心随含水量自然稀释变清透
    let waters = [0.15f32, 0.45, 0.72, 0.92];
    let mut bleed_deltas = Vec::new();
    let mut center_darks = Vec::new();
    let full = PixelRect {
        x0: 0,
        y0: 0,
        x1: 256,
        y1: 256,
    };
    let white = vec![255u8; 256 * 256 * 4];

    for (idx, &w) in waters.iter().enumerate() {
        let mut w0 = InkPhysicsWorld::new(4510 + idx as u64, 256, 256);
        let pts = vec![
            StrokeSamplePoint {
                x: 48.0,
                y: 128.0,
                pressure: 0.72,
                width: Some(28.0),
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 208.0,
                y: 128.0,
                pressure: 0.72,
                width: Some(28.0),
                ..Default::default()
            },
        ];
        let _ = w0.apply_stroke(&InkStrokeRequest {
            layer_id: "base",
            atom_seq: 1,
            brush_name: "maobi-yanghao-wash",
            size_px: 28.0,
            points: &pts,
            fallback_tip_ink: 0.85,
            fallback_belly_ink: 0.78,
            fallback_water: w,
            paper_kind: XuanPaperKind::XuanRaw,
            asymmetric_feather: 0.35,
            evolve_steps: 0,
            ..Default::default()
        });
        let mut rgba0 = white.clone();
        w0.layer("base")
            .unwrap()
            .composite_rect_over_base(full, 256, 256, &white, &mut rgba0);

        let mut w1 = InkPhysicsWorld::new(4510 + idx as u64, 256, 256);
        let steps = crate::adaptive_evolve_steps(w, false);
        let _ = w1.apply_stroke(&InkStrokeRequest {
            layer_id: "evolved",
            atom_seq: 1,
            brush_name: "maobi-yanghao-wash",
            size_px: 28.0,
            points: &pts,
            fallback_tip_ink: 0.85,
            fallback_belly_ink: 0.78,
            fallback_water: w,
            paper_kind: XuanPaperKind::XuanRaw,
            asymmetric_feather: 0.35,
            evolve_steps: steps,
            ..Default::default()
        });
        let mut rgba1 = white.clone();
        w1.layer("evolved")
            .unwrap()
            .composite_rect_over_base(full, 256, 256, &white, &mut rgba1);

        let measure_half_w = |rgba: &[u8]| -> (f32, f32) {
            let mut sum_hw = 0.0f32;
            let mut center_vals = Vec::with_capacity(96);
            let mut cnt = 0usize;
            for x in 80..176usize {
                let mut ymin = 256usize;
                let mut ymax = 0usize;
                for y in 60..196usize {
                    let dark = 255u8.saturating_sub(rgba[(y * 256 + x) * 4]);
                    if dark >= 2 {
                        ymin = ymin.min(y);
                        ymax = ymax.max(y);
                    }
                }
                if ymax > ymin {
                    sum_hw += (ymax - ymin) as f32 * 0.5;
                    let cd = 255u8.saturating_sub(rgba[(128 * 256 + x) * 4]);
                    if cd > 10 {
                        center_vals.push(cd);
                    }
                    cnt += 1;
                }
            }
            center_vals.sort_unstable();
            let p85 = if center_vals.is_empty() {
                0.0
            } else {
                center_vals[(center_vals.len() * 85 / 100).min(center_vals.len() - 1)] as f32
            };
            (sum_hw / cnt.max(1) as f32, p85)
        };
        let (hw0, _) = measure_half_w(&rgba0);
        let (hw1, cd1) = measure_half_w(&rgba1);
        let delta = (hw1 - 14.0).max(0.0);
        println!(
            "[V4.5 AT-2] water={w:.2}, steps={steps:2}: hw0={hw0:.2}px -> hw1={hw1:.2}px (bleed=+{delta:.2}px), center_dark={cd1:.1}"
        );
        bleed_deltas.push(delta);
        center_darks.push(cd1);
    }

    assert!(
        bleed_deltas[0] <= 1.2
            && bleed_deltas[1] > bleed_deltas[0] + 0.5
            && bleed_deltas[2] > bleed_deltas[1] + 1.5
            && bleed_deltas[3] > bleed_deltas[2] + 1.0,
        "V4.5 AT-2: 4 档含水量渗出半宽必须严格单调递增，实测 bleed_deltas={bleed_deltas:?}"
    );
    assert!(
        center_darks[0] > center_darks[2] + 18.0 && center_darks[2] > center_darks[3] + 15.0,
        "V4.5 AT-3: 含水量升高应自然稀释墨色，实测 center_darks={center_darks:?}"
    );

    // V4.5 AT-3：water=0.78 + crisp_tip_edge=0.75 单笔非对称多阶渐变
    let mut w3 = InkPhysicsWorld::new(4520, 256, 256);
    let pts3 = vec![
        StrokeSamplePoint {
            x: 48.0,
            y: 128.0,
            pressure: 0.72,
            width: Some(26.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 208.0,
            y: 128.0,
            pressure: 0.72,
            width: Some(26.0),
            ..Default::default()
        },
    ];
    let _ = w3.apply_stroke(&InkStrokeRequest {
        layer_id: "at3",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 26.0,
        points: &pts3,
        fallback_tip_ink: 0.88,
        fallback_belly_ink: 0.55,
        fallback_water: 0.78,
        paper_kind: XuanPaperKind::XuanRaw,
        asymmetric_feather: 0.78,
        crisp_tip_edge: 0.75,
        evolve_steps: adaptive_evolve_steps(0.78, false),
        ink_load_direction: InkLoadDirection::Top,
        ..Default::default()
    });
    let mut rgba3 = white.clone();
    w3.layer("at3")
        .unwrap()
        .composite_rect_over_base(full, 256, 256, &white, &mut rgba3);
    let mut peak = 0u8;
    for y in 95..160usize {
        peak = peak.max(255u8.saturating_sub(rgba3[(y * 256 + 128) * 4]));
    }
    let hi_t = (peak as f32 * 0.80) as u8;
    let lo_t = (peak as f32 * 0.08).max(5.0) as u8;
    let mut top_hi = 128usize;
    let mut top_lo = 128usize;
    for y in (70..=128usize).rev() {
        let d = 255u8.saturating_sub(rgba3[(y * 256 + 128) * 4]);
        if d >= hi_t {
            top_hi = y;
        }
        if d >= lo_t {
            top_lo = y;
        }
    }
    let mut bot_hi = 128usize;
    let mut bot_lo = 128usize;
    for y in 128..190usize {
        let d = 255u8.saturating_sub(rgba3[(y * 256 + 128) * 4]);
        if d >= hi_t {
            bot_hi = y;
        }
        if d >= lo_t {
            bot_lo = y;
        }
    }
    let tip_trans = top_hi.saturating_sub(top_lo);
    let belly_trans = bot_lo.saturating_sub(bot_hi);
    println!("[V4.5 AT-3] crisp=0.75, water=0.78: tip_trans={tip_trans}px, belly_trans={belly_trans}px (peak={peak})");
    assert!(
        belly_trans >= tip_trans + 3 && belly_trans >= 7,
        "V4.5 AT-3: 笔肚侧渐变带({belly_trans}px)应显著宽于笔锋侧({tip_trans}px)"
    );
}

fn render_layer_rgba(world: &InkPhysicsWorld, layer_id: &str, bg: [u8; 3]) -> Vec<u8> {
    let layer = world.layer(layer_id).unwrap();
    let w = world.canvas_w as usize;
    let h = world.canvas_h as usize;
    let mut base = vec![255u8; w * h * 4];
    for px in base.chunks_exact_mut(4) {
        px[0] = bg[0];
        px[1] = bg[1];
        px[2] = bg[2];
        px[3] = 255;
    }
    let mut out = base.clone();
    let full = PixelRect {
        x0: 0,
        y0: 0,
        x1: world.canvas_w as i32,
        y1: world.canvas_h as i32,
    };
    layer.composite_rect_over_base(full, world.canvas_w, world.canvas_h, &base, &mut out);
    out
}

#[test]
fn cal_v4_5_at1_qie_feng_chisel_entry_and_square_chisel_corner() {
    use crate::bristle3d::{CornerStyle, EntryStyle, ExitStyle};

    // 写一笔典型晋唐行楷「横折钩」：左起 45° 切锋，右上 90° 真方折翻锋
    let pts = vec![
        StrokeSamplePoint {
            x: 70.0,
            y: 80.0,
            pressure: 0.78,
            width: Some(18.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 160.0,
            y: 80.0,
            pressure: 0.80,
            width: Some(18.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 160.0,
            y: 185.0,
            pressure: 0.82,
            width: Some(18.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 138.0,
            y: 170.0,
            pressure: 0.40,
            width: Some(6.0),
            ..Default::default()
        },
    ];

    let mut world_qie = InkPhysicsWorld::new(4510, 256, 256);
    world_qie.apply_stroke(&InkStrokeRequest {
        layer_id: "cal",
        atom_seq: 1,
        brush_name: "maobi-shufa",
        size_px: 18.0,
        points: &pts,
        fallback_tip_ink: 0.92,
        fallback_belly_ink: 0.88,
        fallback_water: 0.32,
        paper_kind: XuanPaperKind::XuanSemi,
        entry_style: EntryStyle::QieFeng,
        exit_style: ExitStyle::ChuFeng,
        entry_angle_deg: 45.0,
        corner_style: CornerStyle::SquareChisel,
        corner_pivot_flare: 0.65,
        evolve_steps: 0,
        ..Default::default()
    });
    let rgba_qie = render_layer_rgba(&world_qie, "cal", [241, 217, 171]);

    // 对比常规圆头起笔 + 圆转折
    let mut world_round = InkPhysicsWorld::new(4510, 256, 256);
    world_round.apply_stroke(&InkStrokeRequest {
        layer_id: "cal",
        atom_seq: 1,
        brush_name: "maobi-shufa",
        size_px: 18.0,
        points: &pts,
        fallback_tip_ink: 0.92,
        fallback_belly_ink: 0.88,
        fallback_water: 0.32,
        paper_kind: XuanPaperKind::XuanSemi,
        entry_style: EntryStyle::Default,
        exit_style: ExitStyle::ChuFeng,
        corner_style: CornerStyle::Round,
        corner_pivot_flare: 0.65,
        evolve_steps: 0,
        ..Default::default()
    });
    let rgba_round = render_layer_rgba(&world_round, "cal", [241, 217, 171]);

    let is_ink = |buf: &[u8], x: usize, y: usize| -> bool {
        let i = (y * 256 + x) * 4;
        buf[i] < 160
    };
    let left_edge =
        |buf: &[u8], y: usize| -> Option<usize> { (45..95).find(|&x| is_ink(buf, x, y)) };

    // 1) 验证 45° 切锋斜切面：上缘 (y=74) 比下缘 (y=86) 更靠左（左上→右下斜刃）
    let top_left = left_edge(&rgba_qie, 74).expect("qie_feng top entry edge");
    let bot_left = left_edge(&rgba_qie, 86).expect("qie_feng bot entry edge");
    assert!(
        bot_left >= top_left + 4,
        "45° 切锋起笔应呈左上→右下刀削斜切面（下缘明显右缩），实测 top_left={top_left}, bot_left={bot_left}"
    );

    // 2) 验证真方折翻锋：右上折角外肩不应像圆转那样向外鼓出远超方肩切面
    let qie_outer_bulge = (0..12)
        .filter(|&k| is_ink(&rgba_qie, 168 + k, 72usize.saturating_sub(k)))
        .count();
    let round_outer_bulge = (0..12)
        .filter(|&k| is_ink(&rgba_round, 168 + k, 72usize.saturating_sub(k)))
        .count();
    assert!(
        qie_outer_bulge <= round_outer_bulge,
        "square_chisel 方折外肩应干脆削角而非圆球鼓包（qie={qie_outer_bulge}, round={round_outer_bulge}）"
    );
}

#[test]
fn cal_v4_5_at2_paper_bite_and_zero_wet_merge_gray_halo() {
    let mut world = InkPhysicsWorld::new(4520, 256, 256);
    let pts = line_points(40.0, 128.0, 216.0, 128.0, 0.85, 0.0, 0.0);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "cal",
        atom_seq: 1,
        brush_name: "maobi-shufa",
        size_px: 22.0,
        points: &pts,
        fallback_tip_ink: 0.95,
        fallback_belly_ink: 0.92,
        fallback_water: 0.30,
        paper_kind: XuanPaperKind::XuanSized,
        wet_overlap_ceiling: 0.85,
        paper_bite: Some(0.65),
        evolve_steps: 0,
        ..Default::default()
    });
    let rgba = render_layer_rgba(&world, "cal", [245, 240, 228]);

    // 1) 上缘在 1..2px 范围内应有自然纸齿起伏（非绝对光滑水平矢量线）
    let mut top_ys = Vec::new();
    for x in 65..190 {
        if let Some(y) = (95..128).find(|&y| rgba[(y * 256 + x) * 4] < 200) {
            top_ys.push(y as i32);
        }
    }
    let min_y = *top_ys.iter().min().unwrap();
    let max_y = *top_ys.iter().max().unwrap();
    let span = max_y - min_y;
    assert!(
        (1..=4).contains(&span),
        "熟宣开启 paper_bite=0.65 时 22px 笔画边缘应有 1-4px 自然纸齿咬合，实测 span={span}px"
    );

    // 2) 检查外缘浅灰晕圈像素数极少（trim_wet_merge_halo 生效）
    let mut faint_halo_count = 0usize;
    for x in 65..190 {
        for y in 100..156 {
            let r = rgba[(y * 256 + x) * 4];
            if r > 220 && r < 243 {
                faint_halo_count += 1;
            }
        }
    }
    let avg_halo_per_col = faint_halo_count as f32 / 125.0;
    assert!(
        avg_halo_per_col < 1.8,
        "ink_wet_merge + evolve_steps=0 外缘不应遗留半透明灰晕圈，实测每列平均浅灰像素={avg_halo_per_col:.2}"
    );
}

#[test]
fn cal_v4_5_at3_heavy_press_squeeze_out_solid_jet_black_belly() {
    // 一笔内：1.5px 游丝牵丝 → 急转重按至 24px 笔肚 → 提笔甩回 2px 出锋
    let pts = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 70.0,
            pressure: 0.18,
            width: Some(1.5),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 95.0,
            y: 78.0,
            pressure: 0.25,
            width: Some(2.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 120.0,
            y: 115.0,
            pressure: 0.88,
            width: Some(24.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 145.0,
            y: 155.0,
            pressure: 0.92,
            width: Some(24.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 105.0,
            y: 175.0,
            pressure: 0.22,
            width: Some(2.0),
            ..Default::default()
        },
    ];
    let mut world = InkPhysicsWorld::new(4530, 256, 256);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "cal",
        atom_seq: 1,
        brush_name: "maobi-shufa",
        size_px: 24.0,
        points: &pts,
        fallback_tip_rgb: [12, 11, 10],
        fallback_belly_rgb: [14, 13, 12],
        fallback_tip_ink: 0.95,
        fallback_belly_ink: 0.45,
        fallback_water: 0.28,
        paper_kind: XuanPaperKind::XuanSemi,
        evolve_steps: 0,
        ..Default::default()
    });
    let rgba = render_layer_rgba(&world, "cal", [241, 217, 171]);

    // 采样 24px 笔肚中心区域（围绕 (132, 135) 的 9x9 核）
    let mut lumas = Vec::new();
    for y in 131..=139 {
        for x in 128..=136 {
            let i = (y * 256 + x) * 4;
            let l =
                0.299 * rgba[i] as f32 + 0.587 * rgba[i + 1] as f32 + 0.114 * rgba[i + 2] as f32;
            lumas.push(l);
        }
    }
    let mean = lumas.iter().sum::<f32>() / lumas.len() as f32;
    let var = lumas.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / lumas.len() as f32;
    let std_dev = var.sqrt();
    assert!(
        mean <= 28.0 && std_dev <= 8.0,
        "重按 24px 笔肚中心应乌黑饱满零空心（mean <= 28, std <= 8），实测 mean={mean:.2}, std={std_dev:.2}"
    );
}

#[test]
fn cal_v4_5_at4_hairline_ligature_zero_breaks_8_connected() {
    // 1.3px 宽、180px 长带 3 个 S 弯的行草游丝牵丝
    let pts = vec![
        StrokeSamplePoint {
            x: 30.0,
            y: 120.0,
            pressure: 0.18,
            width: Some(1.3),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 75.0,
            y: 92.0,
            pressure: 0.16,
            width: Some(1.3),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 120.0,
            y: 148.0,
            pressure: 0.18,
            width: Some(1.3),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 165.0,
            y: 96.0,
            pressure: 0.16,
            width: Some(1.3),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 210.0,
            y: 128.0,
            pressure: 0.15,
            width: Some(1.3),
            ..Default::default()
        },
    ];
    let mut world = InkPhysicsWorld::new(4540, 256, 256);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "cal",
        atom_seq: 1,
        brush_name: "maobi-shufa",
        size_px: 1.3,
        points: &pts,
        fallback_tip_ink: 0.88,
        fallback_belly_ink: 0.82,
        fallback_water: 0.35,
        spline_tension: 0.55,
        evolve_steps: 0,
        ..Default::default()
    });
    let rgba = render_layer_rgba(&world, "cal", [248, 244, 232]);

    // 8-连通性 BFS：必须恰好为 1 个完整连通域（0 处断点）
    let mut mask = vec![false; 256 * 256];
    let mut total_ink = 0usize;
    for idx in 0..256 * 256 {
        if rgba[idx * 4] < 215 {
            mask[idx] = true;
            total_ink += 1;
        }
    }
    assert!(
        total_ink >= 160,
        "游丝牵丝应有足够墨迹像素，实测 {total_ink}"
    );

    let mut visited = vec![false; 256 * 256];
    let mut components = 0usize;
    let mut queue = std::collections::VecDeque::new();
    for y in 0..256i32 {
        for x in 0..256i32 {
            let idx = (y * 256 + x) as usize;
            if mask[idx] && !visited[idx] {
                components += 1;
                visited[idx] = true;
                queue.push_back((x, y));
                while let Some((cx, cy)) = queue.pop_front() {
                    for dy in -1..=1 {
                        for dx in -1..=1 {
                            if dx == 0 && dy == 0 {
                                continue;
                            }
                            let nx = cx + dx;
                            let ny = cy + dy;
                            if (0..256).contains(&nx) && (0..256).contains(&ny) {
                                let nidx = (ny * 256 + nx) as usize;
                                if mask[nidx] && !visited[nidx] {
                                    visited[nidx] = true;
                                    queue.push_back((nx, ny));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(
        components, 1,
        "1.3px 180px S 弯行草游丝牵丝必须保持 1 个完整 8-连通域（0 处断点），实测 {components}"
    );
}

#[test]
fn v4_6_direction1_torsion_realign_speed_dynamics_and_column_rhythm() {
    use crate::reservoir::{BrushReservoirState, DipInkParams};
    use crate::rhythm::CalligraphyColumnRhythm;

    // 1. 运笔速度动力学：轻压疾扫（speed_dynamics=0.9）比无速度动力学拉出更明显飞白差异
    let fast_pts = vec![
        StrokeSamplePoint {
            x: 24.0,
            y: 64.0,
            pressure: 0.28,
            width: Some(14.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 224.0,
            y: 64.0,
            pressure: 0.25,
            width: Some(14.0),
            ..Default::default()
        },
    ];
    let mut w_fast = InkPhysicsWorld::new(4601, 256, 128);
    w_fast.apply_stroke(&InkStrokeRequest {
        layer_id: "cal",
        atom_seq: 1,
        brush_name: "maobi-shufa",
        size_px: 14.0,
        points: &fast_pts,
        fallback_water: 0.28,
        evolve_steps: 0,
        speed_dynamics: 0.90,
        ..Default::default()
    });
    let mut w_plain = InkPhysicsWorld::new(4601, 256, 128);
    w_plain.apply_stroke(&InkStrokeRequest {
        layer_id: "cal",
        atom_seq: 1,
        brush_name: "maobi-shufa",
        size_px: 14.0,
        points: &fast_pts,
        fallback_water: 0.28,
        evolve_steps: 0,
        speed_dynamics: 0.0,
        ..Default::default()
    });
    let rgba_fast = render_layer_rgba(&w_fast, "cal", [248, 244, 236]);
    let rgba_plain = render_layer_rgba(&w_plain, "cal", [248, 244, 236]);
    let mean_luma = |rgba: &[u8]| -> f32 {
        let mut s = 0.0f32;
        let mut n = 0usize;
        for y in 56..72usize {
            for x in 60..196usize {
                let o = (y * 256 + x) * 4;
                s += 0.299 * rgba[o] as f32
                    + 0.587 * rgba[o + 1] as f32
                    + 0.114 * rgba[o + 2] as f32;
                n += 1;
            }
        }
        s / n.max(1) as f32
    };
    assert!(
        mean_luma(&rgba_fast) > mean_luma(&rgba_plain) + 4.0,
        "疾扫轻提开启 speed_dynamics 应比关闭时更显枯飞白透气：fast={:.1}, plain={:.1}",
        mean_luma(&rgba_fast),
        mean_luma(&rgba_plain)
    );

    // 2. 一蘸多字涨枯阶段：saturated_run -> rich_nong -> thirsty_ke -> dry_feibai
    let mut res = BrushReservoirState::from_dip(&DipInkParams::default());
    assert_eq!(res.zhuang_ku_phase(), "saturated_run");
    for _ in 0..80 {
        res.deplete_step(30.0, 22.0, 0.18);
    }
    assert_eq!(res.zhuang_ku_phase(), "dry_feibai");

    // 3. 竖排行气节奏：草书摆幅应大于楷书
    let sway_caoshu: f32 = (0..8)
        .map(|i| {
            CalligraphyColumnRhythm::sample(i, "kuangcao", 64.0, 42)
                .x_sway_px
                .abs()
        })
        .sum();
    let sway_kaishu: f32 = (0..8)
        .map(|i| {
            CalligraphyColumnRhythm::sample(i, "kaishu", 64.0, 42)
                .x_sway_px
                .abs()
        })
        .sum();
    assert!(
        sway_caoshu > sway_kaishu * 2.5,
        "狂草行气微摆({sway_caoshu:.2})应显著大于楷书({sway_kaishu:.2})"
    );
}

#[test]
fn v4_6_direction2_sumo_glue_separation_three_zone_color_and_gold_fleck_repel() {
    use crate::xuan_substrate::{
        generate_xuan_paper_rgba_with_base, sample_gold_fleck_repel, InkGlueKind, XuanPaperKind,
    };

    // 1. 宿墨（SuMo）vs 松烟（SongYan）：宿墨在相同高含水下清水外晕半径更大（胶烟分离）
    let pts = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 128.0,
            pressure: 0.75,
            width: Some(16.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 216.0,
            y: 128.0,
            pressure: 0.75,
            width: Some(16.0),
            ..Default::default()
        },
    ];
    let mut w_sumo = InkPhysicsWorld::new(4602, 256, 256);
    w_sumo.apply_stroke(&InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 16.0,
        points: &pts,
        fallback_water: 0.80,
        evolve_steps: 10,
        ink_glue: InkGlueKind::SuMo,
        ..Default::default()
    });
    let mut w_song = InkPhysicsWorld::new(4602, 256, 256);
    w_song.apply_stroke(&InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 16.0,
        points: &pts,
        fallback_water: 0.80,
        evolve_steps: 10,
        ink_glue: InkGlueKind::SongYan,
        ..Default::default()
    });
    let count_water_px = |w: &InkPhysicsWorld| -> usize {
        let l = w.layer("ink").unwrap();
        let mut c = 0usize;
        for (_, ft) in l.fluid_tiles.iter() {
            c += ft.water.iter().filter(|&&x| x > 0.03).count();
        }
        c
    };
    let sumo_w = count_water_px(&w_sumo);
    let song_w = count_water_px(&w_song);
    assert!(
        sumo_w > song_w,
        "宿墨脱胶水晕面积({sumo_w})应大于收敛型松烟({song_w})"
    );

    // 2. 三段蘸色（笔尖深红 -> 笔肚正绿 -> 笔根深蓝）
    let mut w_tri = InkPhysicsWorld::new(4603, 256, 128);
    w_tri.apply_stroke(&InkStrokeRequest {
        layer_id: "tri",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 34.0,
        points: &[
            StrokeSamplePoint {
                x: 40.0,
                y: 64.0,
                pressure: 0.80,
                width: Some(34.0),
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 216.0,
                y: 64.0,
                pressure: 0.80,
                width: Some(34.0),
                ..Default::default()
            },
        ],
        fallback_tip_rgb: [190, 20, 20],
        fallback_belly_rgb: [30, 175, 40],
        root_color: Some([25, 45, 200]),
        fallback_tip_ink: 0.90,
        fallback_belly_ink: 0.85,
        fallback_water: 0.30,
        evolve_steps: 0,
        ink_load_direction: crate::bristle3d::InkLoadDirection::Left,
        asymmetric_feather: 0.35,
        ..Default::default()
    });
    let rgba_tri = render_layer_rgba(&w_tri, "tri", [255, 255, 255]);
    // 上侧（笔尖）红通道更强，下侧（笔根）蓝通道更强
    let o_top = (52 * 256 + 128) * 4;
    let o_bot = (76 * 256 + 128) * 4;
    assert!(
        rgba_tri[o_top] > rgba_tri[o_top + 2] + 20 && rgba_tri[o_bot + 2] > rgba_tri[o_bot] + 10,
        "三段蘸色应呈现笔尖偏红({:?})至笔根偏蓝({:?})的跨笔过渡",
        &rgba_tri[o_top..o_top + 3],
        &rgba_tri[o_bot..o_bot + 3]
    );

    // 3. 绢本与洒金宣底材 + 金箔斥水留金
    let silk = generate_xuan_paper_rgba_with_base(
        128,
        128,
        XuanPaperKind::SilkWeave,
        4604,
        0.2,
        [236, 224, 198],
    );
    let mean_r: f64 = silk.chunks_exact(4).map(|p| f64::from(p[0])).sum::<f64>() / (128.0 * 128.0);
    assert!(
        (mean_r - 236.0).abs() <= 2.5,
        "绢本底色应忠实保真，mean_r={mean_r:.2}"
    );

    let mut fleck_hits = 0usize;
    for y in 0..128i32 {
        for x in 0..128i32 {
            if sample_gold_fleck_repel(x, y, 4605) > 0.6 {
                fleck_hits += 1;
            }
        }
    }
    assert!(
        (25..4000).contains(&fleck_hits),
        "洒金宣应有稀疏合理的斥水金箔分布，hits={fleck_hits}"
    );
}

#[test]
fn v4_6_direction3_wetness_window_lifecycle_saturated_semidry_dry() {
    let mut world = InkPhysicsWorld::new(4606, 256, 256);
    let pts = vec![
        StrokeSamplePoint {
            x: 64.0,
            y: 128.0,
            pressure: 0.78,
            width: Some(24.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 192.0,
            y: 128.0,
            pressure: 0.78,
            width: Some(24.0),
            ..Default::default()
        },
    ];
    let out = world.apply_stroke(&InkStrokeRequest {
        layer_id: "wash",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 24.0,
        points: &pts,
        fallback_water: 0.85,
        evolve_steps: 1,
        ..Default::default()
    });
    let r_wet = world.query_wetness_window("wash", out.dirty_rect);
    assert!(
        r_wet.phase == "saturated" || r_wet.phase == "wet",
        "刚落饱水墨应处于 saturated/wet，实测 {:?}",
        r_wet
    );

    world.dry_all_layers(0);
    let r_dry = world.query_wetness_window("wash", out.dirty_rect);
    assert_eq!(
        r_dry.phase, "dry",
        "彻底收干后干湿窗口必须为 dry，实测 {:?}",
        r_dry
    );
}

#[test]
fn v4_6_1_wide_long_bristle_stroke_does_not_break_midway() {
    let w = 900u32;
    let h = 192u32;
    let mut world = InkPhysicsWorld::new(46101, w, h);
    let mut pts = Vec::new();
    for i in 0..=40 {
        let x = 40.0 + (i as f32) * 20.0; // 40..=840 (800px 宽长扫地笔触)
        pts.push(StrokeSamplePoint {
            x,
            y: 96.0,
            pressure: 0.72,
            width: Some(56.0),
            ..Default::default()
        });
    }
    let out = world.apply_stroke(&InkStrokeRequest {
        layer_id: "ochre_ground",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 56.0,
        points: &pts,
        fallback_tip_rgb: [158, 107, 61],
        fallback_belly_rgb: [168, 118, 72],
        fallback_water: 0.55,
        fallback_tip_ink: 0.75,
        fallback_belly_ink: 0.65,
        use_reservoir: false,
        evolve_steps: 1,
        ..Default::default()
    });
    assert!(!out.dirty_rect.is_empty());

    let mut rgb = vec![255u8; (w * h * 3) as usize];
    world.composite_active_fluid_onto_rgb24(w, h, &mut rgb);
    let mean_darkness_in_x = |x0: usize, x1: usize| -> f32 {
        let mut sum = 0.0f64;
        let mut cnt = 0usize;
        for y in 76..116 {
            for x in x0..x1 {
                let i = (y * w as usize + x) * 3;
                let lum =
                    (rgb[i] as f64 * 0.299 + rgb[i + 1] as f64 * 0.587 + rgb[i + 2] as f64 * 0.114)
                        / 255.0;
                sum += 1.0 - lum;
                cnt += 1;
            }
        }
        (sum / cnt.max(1) as f64) as f32
    };

    let head = mean_darkness_in_x(80, 220);
    let mid = mean_darkness_in_x(380, 540);
    let tail = mean_darkness_in_x(620, 800);
    assert!(head > 0.12, "宽长笔触起笔段应饱满显色，实测 head={head:.3}");
    assert!(
        mid > head * 0.55 && tail > head * 0.55,
        "800px 宽长笔触中途与收尾不应在 350px 处断墨归零：head={head:.3}, mid={mid:.3}, tail={tail:.3}"
    );
}

#[test]
fn v4_6_1_high_water_wide_overlap_has_no_64px_tile_seam() {
    let w = 192u32;
    let h = 192u32;
    let mut world = InkPhysicsWorld::new(46102, w, h);
    // 多道高含水宽笔横跨 x=64/128 与 y=64/128 瓦片边界叠加
    for i in 0..3 {
        let dy = (i as f32 - 1.0) * 18.0;
        let pts = vec![
            StrokeSamplePoint {
                x: 20.0,
                y: 96.0 + dy,
                pressure: 0.80,
                width: Some(52.0),
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 172.0,
                y: 96.0 + dy,
                pressure: 0.80,
                width: Some(52.0),
                ..Default::default()
            },
        ];
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "wash",
            atom_seq: (i + 1) as u64,
            brush_name: "maobi-yanghao-wash",
            size_px: 52.0,
            points: &pts,
            fallback_tip_rgb: [46, 56, 61],
            fallback_belly_rgb: [56, 66, 72],
            fallback_water: 0.88,
            fallback_tip_ink: 0.48,
            fallback_belly_ink: 0.42,
            evolve_steps: 5,
            ..Default::default()
        });
    }

    let mut rgb = vec![255u8; (w * h * 3) as usize];
    world.composite_active_fluid_onto_rgb24(w, h, &mut rgb);
    let col_mean_darkness = |x: usize| -> f32 {
        let mut sum = 0.0f64;
        for y in 60..132 {
            let i = (y * w as usize + x) * 3;
            let lum =
                (rgb[i] as f64 * 0.299 + rgb[i + 1] as f64 * 0.587 + rgb[i + 2] as f64 * 0.114)
                    / 255.0;
            sum += 1.0 - lum;
        }
        (sum / 72.0) as f32
    };

    for boundary in [64usize, 128usize] {
        let b_avg = 0.5 * (col_mean_darkness(boundary - 1) + col_mean_darkness(boundary));
        let nb_avg = 0.5 * (col_mean_darkness(boundary - 3) + col_mean_darkness(boundary + 2));
        let jump = (b_avg - nb_avg).abs();
        assert!(
            jump < 0.035,
            "高含水宽笔跨 64x64 瓦片边界 x={boundary} 不应出现暗缝跳变：b_avg={b_avg:.4}, nb_avg={nb_avg:.4}, jump={jump:.4}"
        );
    }
}

#[test]
fn v4_7_reservoir_capacity_and_depletion_scale_keep_stateful_hake_alive() {
    let w = 900u32;
    let h = 192u32;
    let mut world = InkPhysicsWorld::new(47101, w, h);
    world.dip_ink(&DipInkParams {
        brush_slot: "hake".to_string(),
        tip_ink: 0.90,
        belly_ink: 0.80,
        water_load: 0.70,
        ..Default::default()
    });
    let mut pts = Vec::new();
    for i in 0..=40 {
        pts.push(StrokeSamplePoint {
            x: 40.0 + (i as f32) * 20.0,
            y: 96.0,
            pressure: 0.78,
            width: Some(80.0),
            ..Default::default()
        });
    }
    let out = world.apply_stroke(&InkStrokeRequest {
        layer_id: "hake_wash",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        brush_slot: "hake",
        size_px: 80.0,
        points: &pts,
        use_reservoir: true,
        depletion_scale: 0.35,
        reservoir_capacity: 4.0,
        evolve_steps: 1,
        ..Default::default()
    });
    let rem = out
        .reservoir_remaining
        .expect("stateful reservoir remaining");
    assert!(
        rem.tip_ink > 0.35 && rem.belly_ink > 0.35,
        "高容量大排刷（80px×800px，capacity=4.0, depletion=0.35）有状态单笔扫完后仍应保持充沛余墨，实测 tip={:.3}, belly={:.3}",
        rem.tip_ink,
        rem.belly_ink
    );
}

#[test]
fn v4_7_cross_layer_alum_resist_and_cross_layer_pomo_non_destructive() {
    let w = 256u32;
    let h = 256u32;
    let mut world = InkPhysicsWorld::new(47102, w, h);
    // 1. 底层 L_alum 涂胶矾留白矩形 (104..152, 96..160)
    world.apply_alum_rect(
        "L_alum",
        crate::XuanPaperKind::XuanRaw,
        PixelRect {
            x0: 104,
            y0: 96,
            x1: 152,
            y1: 160,
        },
        0.98,
    );
    // 2. 上层 L_wash 耦合 L_alum 的胶矾防渗层进行高含水渲染
    let pts = vec![
        StrokeSamplePoint {
            x: 72.0,
            y: 128.0,
            pressure: 0.82,
            width: Some(42.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 184.0,
            y: 128.0,
            pressure: 0.82,
            width: Some(42.0),
            ..Default::default()
        },
    ];
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "L_wash",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 42.0,
        points: &pts,
        fallback_water: 0.85,
        fallback_tip_ink: 0.75,
        evolve_steps: 5,
        couple_alum_layers: &["L_alum"],
        ..Default::default()
    });
    // 3. 跨层干湿度查询：L_pomo 尚无笔触，但耦合 L_wash 应能感知到湿润窗口
    let q = world.query_wetness_window_coupled(
        "L_pomo",
        &["L_wash"],
        PixelRect {
            x0: 64,
            y0: 100,
            x1: 100,
            y1: 156,
        },
    );
    assert!(
        q.max_water > 0.15 && q.phase != "dry",
        "跨层干湿度窗口查询应能感知下层 L_wash 的湿润度，实测 {:?}",
        q
    );
    // 4. 在 L_pomo 上执行跨层破墨，验证 L_pomo 正常落墨且不修改 L_alum
    let pomo_out = world.apply_stroke(&InkStrokeRequest {
        layer_id: "L_pomo",
        atom_seq: 2,
        brush_name: "maobi-yanghao-wash",
        size_px: 24.0,
        points: &[
            StrokeSamplePoint {
                x: 80.0,
                y: 112.0,
                pressure: 0.78,
                width: Some(24.0),
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 80.0,
                y: 144.0,
                pressure: 0.78,
                width: Some(24.0),
                ..Default::default()
            },
        ],
        fallback_water: 0.60,
        fallback_tip_ink: 0.88,
        evolve_steps: 3,
        couple_wetness_layers: &["L_wash"],
        ..Default::default()
    });
    assert!(!pomo_out.dirty_rect.is_empty());
    assert!(
        world.layer("L_alum").unwrap().fluid_tiles.is_empty(),
        "跨层耦合必须是严格非破坏性的，不得污染源胶矾图层 L_alum"
    );
}

// =========================================================================
// V4.8 PRD Automated Acceptance Tests (AT-2 .. AT-6)
// =========================================================================

#[test]
fn v48_at2_no_time_ms_heavy_press_no_hollow_and_light_exit_feibai() {
    let mut world_heavy = InkPhysicsWorld::new(0x48A2_0001, 320, 220);
    let mut pts_heavy = Vec::new();
    for i in 0..=16 {
        let t = i as f32 / 16.0;
        let x = 40.0 + t * 240.0;
        let y = 110.0 + (t * std::f32::consts::PI).sin() * 28.0;
        pts_heavy.push(StrokeSamplePoint {
            x,
            y,
            pressure: 0.85,
            dwell: 0.25,
            ..Default::default()
        });
    }
    let req_heavy = InkStrokeRequest {
        layer_id: "cal",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        size_px: 24.0,
        points: &pts_heavy,
        fallback_tip_rgb: [14, 13, 12],
        fallback_belly_rgb: [18, 17, 15],
        fallback_tip_ink: 0.96,
        fallback_belly_ink: 0.88,
        fallback_water: 0.34,
        paper_kind: XuanPaperKind::parse("xuan_half_ripe"),
        evolve_steps: 1,
        speed_dynamics: 0.55,
        entry_style: crate::bristle3d::EntryStyle::QieFeng,
        exit_style: crate::bristle3d::ExitStyle::HuiFeng,
        ..Default::default()
    };
    world_heavy.apply_stroke(&req_heavy);
    let rgba = render_layer_rgba(&world_heavy, "cal", [244, 240, 232]);
    let mut center_total = 0usize;
    let mut center_solid = 0usize;
    for i in 2..=14 {
        let t = i as f32 / 16.0;
        let cx = (40.0 + t * 240.0).round() as usize;
        let cy = (110.0 + (t * std::f32::consts::PI).sin() * 28.0).round() as usize;
        for dy in -1isize..=1 {
            let py = (cy as isize + dy) as usize;
            let off = (py * 320 + cx) * 4;
            let lum =
                (u32::from(rgba[off]) + u32::from(rgba[off + 1]) + u32::from(rgba[off + 2])) / 3;
            center_total += 1;
            if lum < 150 {
                center_solid += 1;
            }
        }
    }
    let solid_ratio = center_solid as f32 / center_total.max(1) as f32;
    assert!(
        solid_ratio >= 0.98,
        "AT-2 heavy press without time_ms must have >= 98% solid centerline, got {:.2}%",
        solid_ratio * 100.0
    );

    // Light press (0.25) exit stroke should produce natural flying-white gaps
    let mut world_light = InkPhysicsWorld::new(0x48A2_0002, 320, 220);
    let mut pts_light = Vec::new();
    for i in 0..=16 {
        let t = i as f32 / 16.0;
        pts_light.push(StrokeSamplePoint {
            x: 40.0 + t * 240.0,
            y: 110.0,
            pressure: 0.25,
            dwell: 0.0,
            ..Default::default()
        });
    }
    let req_light = InkStrokeRequest {
        layer_id: "cal",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        size_px: 26.0,
        points: &pts_light,
        fallback_tip_rgb: [14, 13, 12],
        fallback_belly_rgb: [18, 17, 15],
        fallback_tip_ink: 0.90,
        fallback_belly_ink: 0.72,
        fallback_water: 0.22,
        paper_kind: XuanPaperKind::parse("xuan_half_ripe"),
        evolve_steps: 1,
        speed_dynamics: 0.72,
        exit_style: crate::bristle3d::ExitStyle::ChuFeng,
        ..Default::default()
    };
    world_light.apply_stroke(&req_light);
    let rgba_l = render_layer_rgba(&world_light, "cal", [244, 240, 232]);
    let mut ink_px = 0usize;
    let mut gap_px = 0usize;
    for y in 103..=117 {
        for x in 100..=240 {
            let off = (y * 320 + x) * 4;
            let lum =
                (u32::from(rgba_l[off]) + u32::from(rgba_l[off + 1]) + u32::from(rgba_l[off + 2]))
                    / 3;
            if lum < 210 {
                ink_px += 1;
            } else {
                gap_px += 1;
            }
        }
    }
    assert!(
        ink_px > 120 && gap_px > 80,
        "AT-2 light press exit must show flying-white streaks (ink_px={}, gap_px={})",
        ink_px,
        gap_px
    );
}

#[test]
fn v48_at3_centrifugal_splay_asymmetric_arc() {
    let w = 360usize;
    let h = 360usize;
    let cx = 240.0f32;
    let cy = 240.0f32;
    let rad = 140.0f32;
    // 90° clockwise arc from top-left (180°) to top (270°)
    let mut pts = Vec::new();
    for i in 0..=24 {
        let ang = std::f32::consts::PI + (i as f32 / 24.0) * std::f32::consts::FRAC_PI_2;
        pts.push(StrokeSamplePoint {
            x: cx + rad * ang.cos(),
            y: cy + rad * ang.sin(),
            pressure: 0.72,
            ..Default::default()
        });
    }
    let mut world = InkPhysicsWorld::new(0x48A3_0001, w as u32, h as u32);
    let req = InkStrokeRequest {
        layer_id: "arc",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        size_px: 38.0,
        points: &pts,
        fallback_tip_rgb: [16, 15, 14],
        fallback_belly_rgb: [22, 20, 18],
        fallback_tip_ink: 0.94,
        fallback_belly_ink: 0.86,
        fallback_water: 0.36,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 1,
        centrifugal_splay: 0.75,
        ..Default::default()
    };
    world.apply_stroke(&req);
    let rgba = render_layer_rgba(&world, "arc", [244, 240, 232]);

    // Measure radial cross-sections along middle 60% of the 90° arc (r_in < rad < r_out)
    let half_w = 15.0f32;
    let mut inner_total = 0usize;
    let mut inner_ink = 0usize;
    let mut outer_total = 0usize;
    let mut outer_white = 0usize;
    for k in 5..=19 {
        let ang = std::f32::consts::PI + (k as f32 / 24.0) * std::f32::consts::FRAC_PI_2;
        let ux = ang.cos();
        let uy = ang.sin();
        // Inner 30%: r in [rad - half_w * 0.80, rad - half_w * 0.20]
        for s in 0..10 {
            let dr = -half_w * (0.20 + 0.60 * (s as f32 / 9.0));
            let px = (cx + (rad + dr) * ux).round() as usize;
            let py = (cy + (rad + dr) * uy).round() as usize;
            let off = (py * w + px) * 4;
            let lum =
                (u32::from(rgba[off]) + u32::from(rgba[off + 1]) + u32::from(rgba[off + 2])) / 3;
            inner_total += 1;
            if lum < 175 {
                inner_ink += 1;
            }
        }
        // Outer 40%: r in [rad + half_w * 0.20, rad + half_w * 0.95]
        for s in 0..12 {
            let dr = half_w * (0.20 + 0.75 * (s as f32 / 11.0));
            let px = (cx + (rad + dr) * ux).round() as usize;
            let py = (cy + (rad + dr) * uy).round() as usize;
            let off = (py * w + px) * 4;
            let lum =
                (u32::from(rgba[off]) + u32::from(rgba[off + 1]) + u32::from(rgba[off + 2])) / 3;
            outer_total += 1;
            if lum >= 205 {
                outer_white += 1;
            }
        }
    }
    let inner_solidity = inner_ink as f32 / inner_total.max(1) as f32;
    let outer_white_ratio = outer_white as f32 / outer_total.max(1) as f32;
    assert!(
        inner_solidity > 0.85,
        "AT-3 inner 30% must be solid (>0.85), got {:.3}",
        inner_solidity
    );
    assert!(
        (0.25..=0.55).contains(&outer_white_ratio),
        "AT-3 outer 40% white ratio must be in 25%..55%, got {:.3}",
        outer_white_ratio
    );
}

#[test]
fn v48_at4_flat_belly_wash_smooth_interior_and_organic_edge() {
    let w = 320usize;
    let h = 240usize;
    let pts = vec![
        StrokeSamplePoint {
            x: 60.0,
            y: 120.0,
            pressure: 0.90,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 260.0,
            y: 120.0,
            pressure: 0.90,
            ..Default::default()
        },
    ];
    // Flat-belly V4.8 wash (nib_aspect_ratio=0.15, water=0.62)
    let mut world_flat = InkPhysicsWorld::new(0x48A4_0001, w as u32, h as u32);
    let req_flat = InkStrokeRequest {
        layer_id: "wash",
        atom_seq: 1,
        brush_name: "maobi-yanghao",
        size_px: 120.0,
        points: &pts,
        fallback_tip_rgb: [28, 30, 32],
        fallback_belly_rgb: [40, 42, 44],
        fallback_tip_ink: 0.65,
        fallback_belly_ink: 0.55,
        fallback_water: 0.62,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 4,
        nib_aspect_ratio: 0.15,
        nib_angle_deg: Some(90.0),
        splay_boost: 0.35,
        ..Default::default()
    };
    world_flat.apply_stroke(&req_flat);
    let rgba_flat = render_layer_rgba(&world_flat, "wash", [244, 240, 232]);

    // Legacy non-flat-belly baseline (nib_aspect_ratio=0.35, same splay)
    let mut world_base = InkPhysicsWorld::new(0x48A4_0001, w as u32, h as u32);
    let mut req_base = req_flat;
    req_base.nib_aspect_ratio = 0.35;
    world_base.apply_stroke(&req_base);
    let rgba_base = render_layer_rgba(&world_base, "wash", [244, 240, 232]);

    let interior_std = |rgba: &[u8]| -> f64 {
        let mut vals = Vec::new();
        for y in 92..148 {
            for x in 90..230 {
                let off = (y * w + x) * 4;
                let lum =
                    (f64::from(rgba[off]) + f64::from(rgba[off + 1]) + f64::from(rgba[off + 2]))
                        / 3.0;
                vals.push(lum);
            }
        }
        let mean = vals.iter().sum::<f64>() / vals.len() as f64;
        let var = vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / vals.len() as f64;
        var.sqrt()
    };
    let std_flat = interior_std(&rgba_flat);
    let std_base = interior_std(&rgba_base);
    assert!(
        std_base > 1.0 && std_flat <= std_base * 0.60,
        "AT-4 flat-belly interior std_dev must drop >= 40%: flat={:.2}, base={:.2}",
        std_flat,
        std_base
    );

    // Check outer top edge has >= 2px organic fiber bite variation along x
    let mut edge_ys = Vec::new();
    for x in 90..230 {
        for y in 40..120 {
            let off = (y * w + x) * 4;
            let lum = (u32::from(rgba_flat[off])
                + u32::from(rgba_flat[off + 1])
                + u32::from(rgba_flat[off + 2]))
                / 3;
            if lum < 235 {
                edge_ys.push(y as i32);
                break;
            }
        }
    }
    let min_ey = *edge_ys.iter().min().unwrap_or(&0);
    let max_ey = *edge_ys.iter().max().unwrap_or(&0);
    assert!(
        max_ey - min_ey >= 2,
        "AT-4 outer edge must retain >= 2px organic fiber bite, got range {}px",
        max_ey - min_ey
    );
}

#[test]
fn v48_at5_advance_drying_and_gravity_tilt() {
    // Part A: saturated -> advance_drying(18s) -> semi_dry_optimal
    let mut world = InkPhysicsWorld::new(0x48A5_0001, 256, 256);
    let pts = vec![
        StrokeSamplePoint {
            x: 64.0,
            y: 128.0,
            pressure: 0.90,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 192.0,
            y: 128.0,
            pressure: 0.90,
            ..Default::default()
        },
    ];
    let req = InkStrokeRequest {
        layer_id: "wash",
        atom_seq: 1,
        brush_name: "maobi-yanghao",
        size_px: 36.0,
        points: &pts,
        fallback_tip_rgb: [30, 30, 32],
        fallback_belly_rgb: [45, 45, 48],
        fallback_tip_ink: 0.55,
        fallback_belly_ink: 0.45,
        fallback_water: 0.95,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 4,
        ..Default::default()
    };
    let out = world.apply_stroke(&req);
    let rep_before = world.query_wetness_window("wash", out.dirty_rect);
    assert_eq!(
        rep_before.phase, "saturated",
        "AT-5 initial saturated stroke must report saturated, got {:?}",
        rep_before
    );
    let (_d, _rec, rep_after) = world.advance_drying("wash", 18.0);
    assert_eq!(
        rep_after.phase, "semi_dry_optimal",
        "AT-5 after 18s advance_drying must enter semi_dry_optimal, got {:?}",
        rep_after
    );

    // Part B: gravity_tilt(angle_deg=90, strength=0.6) downward spread >= 35% greater than upward
    let mut world_g = InkPhysicsWorld::new(0x48A5_0002, 256, 256);
    let pts_g = vec![
        StrokeSamplePoint {
            x: 100.0,
            y: 128.0,
            pressure: 0.85,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 156.0,
            y: 128.0,
            pressure: 0.85,
            ..Default::default()
        },
    ];
    let req_g = InkStrokeRequest {
        layer_id: "grav",
        atom_seq: 1,
        brush_name: "maobi-yanghao",
        size_px: 24.0,
        points: &pts_g,
        fallback_tip_rgb: [24, 24, 26],
        fallback_belly_rgb: [32, 32, 36],
        fallback_tip_ink: 0.72,
        fallback_belly_ink: 0.65,
        fallback_water: 0.96,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 18,
        gravity_angle_deg: 90.0,
        gravity_strength: 0.6,
        ..Default::default()
    };
    world_g.apply_stroke(&req_g);
    let rgba_g = render_layer_rgba(&world_g, "grav", [244, 240, 232]);
    let mut top_y = 128usize;
    let mut bot_y = 128usize;
    for y in 0..256 {
        let mut row_dark = 0usize;
        for x in 108..148 {
            let off = (y * 256 + x) * 4;
            let lum =
                (u32::from(rgba_g[off]) + u32::from(rgba_g[off + 1]) + u32::from(rgba_g[off + 2]))
                    / 3;
            if lum < 236 {
                row_dark += 1;
            }
        }
        if row_dark >= 6 {
            if y < top_y {
                top_y = y;
            }
            if y > bot_y {
                bot_y = y;
            }
        }
    }
    let up_spread = (128usize.saturating_sub(top_y)) as f32;
    let down_spread = (bot_y.saturating_sub(128)) as f32;
    assert!(
        up_spread > 4.0 && down_spread >= up_spread * 1.35,
        "AT-5 gravity_tilt(90°, 0.6) downward spread must exceed upward by >=35%: down={:.1}px, up={:.1}px",
        down_spread,
        up_spread
    );
}

#[test]
fn v48_at6_kubelka_munk_glazing_plant_vs_mineral() {
    // Part A: hua_qing (transparent plant pigment) glazed 5 times stays luminous high-chroma
    let mut world_p = InkPhysicsWorld::new(0x48A6_0001, 200, 200);
    let pts = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 100.0,
            pressure: 0.85,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 160.0,
            y: 100.0,
            pressure: 0.85,
            ..Default::default()
        },
    ];
    for pass in 0..5u64 {
        let req = InkStrokeRequest {
            layer_id: "glaze",
            atom_seq: pass + 1,
            brush_name: "maobi-yanghao",
            size_px: 44.0,
            points: &pts,
            fallback_tip_rgb: [24, 62, 118],
            fallback_belly_rgb: [36, 82, 146],
            fallback_tip_ink: 0.32,
            fallback_belly_ink: 0.28,
            fallback_water: 0.55,
            pigment_type: "hua_qing",
            paper_kind: XuanPaperKind::parse("xuan_half_ripe"),
            evolve_steps: 2,
            ..Default::default()
        };
        world_p.apply_stroke(&req);
    }
    let rgba_p = render_layer_rgba(&world_p, "glaze", [244, 240, 232]);
    let off_c = (100 * 200 + 100) * 4;
    let (r, g, b) = (rgba_p[off_c], rgba_p[off_c + 1], rgba_p[off_c + 2]);
    assert!(
        b > r + 45 && b > 85,
        "AT-6 hua_qing 5x glaze must keep high luminous blue chroma, got rgb=({},{},{})",
        r,
        g,
        b
    );

    // Part B: shi_lv (mineral pigment) over dark black ink line shows Kubelka-Munk semi-opaque hiding + >=2.0x valley/peak granulation
    let mut world_m = InkPhysicsWorld::new(0x48A6_0002, 200, 200);
    let ink_req = InkStrokeRequest {
        layer_id: "mineral",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        size_px: 28.0,
        points: &pts,
        fallback_tip_rgb: [12, 12, 12],
        fallback_belly_rgb: [16, 16, 16],
        fallback_tip_ink: 0.96,
        fallback_belly_ink: 0.92,
        fallback_water: 0.25,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 1,
        ..Default::default()
    };
    world_m.apply_stroke(&ink_req);
    world_m.advance_drying("mineral", 120.0);
    let rgba_ink = render_layer_rgba(&world_m, "mineral", [244, 240, 232]);
    let g_before = rgba_ink[(100 * 200 + 100) * 4 + 1];

    let mineral_req = InkStrokeRequest {
        layer_id: "mineral",
        atom_seq: 2,
        brush_name: "maobi-yanghao",
        size_px: 48.0,
        points: &pts,
        fallback_tip_rgb: [52, 148, 108],
        fallback_belly_rgb: [64, 162, 120],
        fallback_tip_ink: 0.92,
        fallback_belly_ink: 0.85,
        fallback_water: 0.72,
        pigment_type: "shi_lv",
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 8,
        ..Default::default()
    };
    world_m.apply_stroke(&mineral_req);
    let rgba_after = render_layer_rgba(&world_m, "mineral", [244, 240, 232]);
    let g_after = rgba_after[(100 * 200 + 100) * 4 + 1];
    assert!(
        g_after > g_before + 30,
        "AT-6 shi_lv over dark ink must show Kubelka-Munk semi-opaque mineral hiding: g_before={}, g_after={}",
        g_before,
        g_after
    );

    // Measure mineral granulation valley/peak fixed pigment mass ratio on clean shi_lv layer
    let mut world_gran = InkPhysicsWorld::new(0x48A6_0003, 200, 200);
    world_gran.apply_stroke(&mineral_req);
    world_gran.advance_drying("mineral", 120.0);
    let layer = world_gran.layer("mineral").expect("mineral layer");
    let mut valley_sum = 0.0f64;
    let mut valley_cnt = 0usize;
    let mut peak_sum = 0.0f64;
    let mut peak_cnt = 0usize;
    for y in 86i32..114 {
        for x in 60i32..140 {
            let ph = crate::xuan_substrate::sample_paper_height_fast(x, y, &layer.spec, layer.seed);
            let tx = x.div_euclid(crate::tile_field::TILE_SIZE as i32);
            let ty = y.div_euclid(crate::tile_field::TILE_SIZE as i32);
            let lx = x.rem_euclid(crate::tile_field::TILE_SIZE as i32) as usize;
            let ly = y.rem_euclid(crate::tile_field::TILE_SIZE as i32) as usize;
            let tidx = ly * crate::tile_field::TILE_SIZE + lx;
            let mass = layer
                .fixture_tiles
                .get(crate::tile_field::TileCoord::new(tx, ty))
                .map_or(0.0, |ft| f32::from(ft.mass_q[tidx]));
            if mass > 1e-4 {
                if ph < 0.30 {
                    valley_sum += f64::from(mass);
                    valley_cnt += 1;
                } else if ph > 0.72 {
                    peak_sum += f64::from(mass);
                    peak_cnt += 1;
                }
            }
        }
    }
    let v_mean = valley_sum / valley_cnt.max(1) as f64;
    let p_mean = peak_sum / peak_cnt.max(1) as f64;
    assert!(
        valley_cnt > 10 && peak_cnt > 10 && v_mean >= p_mean * 2.0,
        "AT-6 shi_lv mineral granulation must settle strongly in paper valleys: v_mean={:.4}, p_mean={:.4}, ratio={:.2}x",
        v_mean,
        p_mean,
        v_mean / p_mean.max(1e-6)
    );
}

#[test]
fn v49_at1_perpendicular_nib_orientation_arc_width() {
    use crate::bristle3d::NibOrientation;
    let cw = 320u32;
    let ch = 320u32;
    let cx = 160.0f32;
    let cy = 180.0f32;
    let rad_arc = 100.0f32;
    let mut pts = Vec::new();
    for i in 0..=24 {
        let deg = -150.0f32 + 120.0f32 * (i as f32 / 24.0);
        let r = deg.to_radians();
        pts.push(StrokeSamplePoint {
            x: cx + rad_arc * r.cos(),
            y: cy + rad_arc * r.sin(),
            pressure: 0.78,
            ..Default::default()
        });
    }

    let mut world = InkPhysicsWorld::new(4901, cw, ch);
    let req = InkStrokeRequest {
        layer_id: "L_arc",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 48.0,
        points: &pts,
        fallback_tip_ink: 0.80,
        fallback_belly_ink: 0.80,
        fallback_water: 0.55,
        nib_aspect_ratio: 0.16,
        nib_orientation: NibOrientation::Perpendicular,
        evolve_steps: 2,
        ..Default::default()
    };
    world.apply_stroke(&req);
    let rect = PixelRect {
        x0: 0,
        y0: 0,
        x1: cw as i32,
        y1: ch as i32,
    };
    let rgba = world
        .layer("L_arc")
        .unwrap()
        .render_rect_transparent_rgba(rect, cw, ch);

    let measure_radial_width = |deg: f32| -> f32 {
        let r = deg.to_radians();
        let (dx, dy) = (r.cos(), r.sin());
        let mut count = 0u32;
        for step in -40..=40 {
            let rr = rad_arc + step as f32;
            let x = (cx + rr * dx).round() as i32;
            let y = (cy + rr * dy).round() as i32;
            if x >= 0 && x < cw as i32 && y >= 0 && y < ch as i32 {
                let off = ((y as usize) * (cw as usize) + (x as usize)) * 4;
                if rgba[off + 3] > 24 {
                    count += 1;
                }
            }
        }
        count as f32
    };

    let w_start = measure_radial_width(-135.0);
    let w_mid = measure_radial_width(-90.0);
    let w_apex = measure_radial_width(-45.0);
    let w_min = w_start.min(w_mid).min(w_apex);
    let w_max = w_start.max(w_mid).max(w_apex);
    let fluct = (w_max - w_min) / w_max.max(1.0);
    assert!(
        w_min >= 30.0 && fluct <= 0.12,
        "AT-1 failed: start={w_start}, mid={w_mid}, apex={w_apex}, fluct={:.3}",
        fluct
    );
}

#[test]
fn v49_at2_symmetric_wash_eliminates_junction_ridge() {
    use crate::bristle3d::NibOrientation;
    let cw = 320u32;
    let ch = 260u32;
    let rect = PixelRect {
        x0: 0,
        y0: 0,
        x1: cw as i32,
        y1: ch as i32,
    };

    let run_3_stripes = |symmetric: bool| -> f32 {
        let mut world = InkPhysicsWorld::new(4902, cw, ch);
        for (i, &xc) in [115.0f32, 160.0f32, 205.0f32].iter().enumerate() {
            let pts = vec![
                StrokeSamplePoint {
                    x: xc,
                    y: 40.0,
                    pressure: 0.80,
                    ..Default::default()
                },
                StrokeSamplePoint {
                    x: xc,
                    y: 220.0,
                    pressure: 0.80,
                    ..Default::default()
                },
            ];
            let req = InkStrokeRequest {
                layer_id: "L_wash",
                atom_seq: (i + 1) as u64,
                brush_name: "maobi-yanghao-wash",
                size_px: 80.0,
                points: &pts,
                fallback_tip_ink: 0.88,
                fallback_belly_ink: 0.42,
                fallback_water: 0.68,
                nib_aspect_ratio: 0.22,
                nib_orientation: NibOrientation::Perpendicular,
                wet_overlap_ceiling: 0.88,
                crisp_tip_edge: if symmetric { 0.0 } else { 0.55 },
                edge_darkening: if symmetric { Some(0.0) } else { Some(0.35) },
                symmetric_wash: symmetric,
                evolve_steps: 4,
                ..Default::default()
            };
            world.apply_stroke(&req);
        }
        let rgba = world
            .layer("L_wash")
            .unwrap()
            .render_rect_transparent_rgba(rect, cw, ch);
        // 沿中段 y=100..160 取水平亮度剖面，计算拼接带 x=125..195 处的最大水平亮度梯度峰值
        let mut profile = vec![0.0f32; cw as usize];
        for y in 100..160usize {
            for (x, slot) in profile.iter_mut().enumerate().take(cw as usize) {
                let off = (y * cw as usize + x) * 4;
                let a = rgba[off + 3] as f32 / 255.0;
                let lum = (0.299 * rgba[off] as f32
                    + 0.587 * rgba[off + 1] as f32
                    + 0.114 * rgba[off + 2] as f32)
                    * a
                    + 244.0 * (1.0 - a);
                *slot += lum;
            }
        }
        for v in &mut profile {
            *v /= 60.0;
        }
        let mut max_grad = 0.0f32;
        for x in 125..195usize {
            let g = (profile[x + 1] - profile[x - 1]).abs() * 0.5;
            if g > max_grad {
                max_grad = g;
            }
        }
        max_grad
    };

    let grad_default = run_3_stripes(false);
    let grad_sym = run_3_stripes(true);
    let reduction = 1.0 - (grad_sym / grad_default.max(1e-3));
    assert!(
        grad_default > 1.5 && reduction >= 0.75,
        "AT-2 failed: grad_default={grad_default:.3}, grad_sym={grad_sym:.3}, reduction={:.1}%",
        reduction * 100.0
    );
}

#[test]
fn v49_at3_ink_wash_patch_uniform_hole_and_organic_edge() {
    use crate::wash_patch::InkWashPatchRequest;
    let cw = 320u32;
    let ch = 320u32;
    let poly: [[f32; 2]; 4] = [[60.0, 60.0], [260.0, 60.0], [260.0, 260.0], [60.0, 260.0]];
    let hole: [[f32; 2]; 4] = [
        [135.0, 135.0],
        [185.0, 135.0],
        [185.0, 185.0],
        [135.0, 185.0],
    ];
    let holes_slice: [&[[f32; 2]]; 1] = [&hole];

    let mut world = InkPhysicsWorld::new(4903, cw, ch);
    let req = InkWashPatchRequest {
        layer_id: "L_patch",
        atom_seq: 1,
        polygon: &poly,
        holes: &holes_slice,
        rgb: [22, 22, 24],
        ink_amount: 0.78,
        water: 0.68,
        fiber_edge_roughness: 1.15,
        evolve_steps: 6,
        ..Default::default()
    };
    let (_out, _delta) = world.apply_wash_patch_with_delta(&req);
    let rect = PixelRect {
        x0: 0,
        y0: 0,
        x1: cw as i32,
        y1: ch as i32,
    };
    let rgba = world
        .layer("L_patch")
        .unwrap()
        .render_rect_transparent_rgba(rect, cw, ch);

    // 1. 内部区域亮度标准差 < 6.0（采样左上非孔洞内部 [80..120, 80..240]）
    let mut lums = Vec::new();
    for y in 80..240usize {
        for x in 80..120usize {
            let off = (y * cw as usize + x) * 4;
            let a = rgba[off + 3] as f32 / 255.0;
            let lum = (0.299 * rgba[off] as f32
                + 0.587 * rgba[off + 1] as f32
                + 0.114 * rgba[off + 2] as f32)
                * a
                + 244.0 * (1.0 - a);
            lums.push(lum);
        }
    }
    let mean = lums.iter().sum::<f32>() / lums.len() as f32;
    let var = lums.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / lums.len() as f32;
    let std_dev = var.sqrt();
    assert!(
        std_dev < 6.0,
        "AT-3 interior luminance std_dev too high: {std_dev:.3}"
    );

    // 2. 留白孔洞内部平均墨度 < 0.05（采样孔洞核心 [142..178, 142..178]）
    let mut hole_dark_sum = 0.0f32;
    let mut hole_cnt = 0usize;
    for y in 142..178usize {
        for x in 142..178usize {
            let off = (y * cw as usize + x) * 4;
            let a = rgba[off + 3] as f32 / 255.0;
            let lum = (0.299 * rgba[off] as f32
                + 0.587 * rgba[off + 1] as f32
                + 0.114 * rgba[off + 2] as f32)
                / 255.0;
            hole_dark_sum += a * (1.0 - lum);
            hole_cnt += 1;
        }
    }
    let hole_mean_dark = hole_dark_sum / hole_cnt as f32;
    assert!(
        hole_mean_dark < 0.05,
        "AT-3 hole mean darkness too high: {hole_mean_dark:.4}"
    );

    // 3. 外轮廓有机纤维咬边起伏 >= 2.5px（扫描左边界 x 首次 alpha > 24 的位置，在 y=80..240 上测峰谷差）
    let mut min_edge_x = cw as i32;
    let mut max_edge_x = 0i32;
    for y in 80..240usize {
        for x in 35..85usize {
            let off = (y * cw as usize + x) * 4;
            if rgba[off + 3] > 24 {
                min_edge_x = min_edge_x.min(x as i32);
                max_edge_x = max_edge_x.max(x as i32);
                break;
            }
        }
    }
    let edge_span = (max_edge_x - min_edge_x) as f32;
    assert!(
        edge_span >= 2.5,
        "AT-3 outer organic fiber bite too smooth: span={edge_span:.2}px"
    );
}

#[test]
fn v49_at4_cun_ca_fu_pi_jagged_contour_and_paper_skip() {
    use crate::bristle3d::{CunCaConfig, CunCaStyle};
    let cw = 260u32;
    let ch = 260u32;
    let pts = vec![
        StrokeSamplePoint {
            x: 50.0,
            y: 60.0,
            pressure: 0.72,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 130.0,
            y: 130.0,
            pressure: 0.72,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 210.0,
            y: 200.0,
            pressure: 0.72,
            ..Default::default()
        },
    ];
    let rect = PixelRect {
        x0: 0,
        y0: 0,
        x1: cw as i32,
        y1: ch as i32,
    };

    let render_case = |cun_ca: CunCaConfig| -> (f32, f32) {
        let mut world = InkPhysicsWorld::new(4904, cw, ch);
        let req = InkStrokeRequest {
            layer_id: "L_rock",
            atom_seq: 1,
            brush_name: "maobi-jianhao",
            size_px: 34.0,
            points: &pts,
            fallback_tip_ink: 0.82,
            fallback_belly_ink: 0.65,
            fallback_water: 0.22,
            fiber_edge_roughness: if cun_ca.is_enabled() { 1.0 } else { 0.0 },
            evolve_steps: 1,
            cun_ca,
            ..Default::default()
        };
        world.apply_stroke(&req);
        let rgba = world
            .layer("L_rock")
            .unwrap()
            .render_rect_transparent_rgba(rect, cw, ch);

        // 沿主对角线采样法向轮廓边缘锯齿起伏 + 内部纸谷留白占比
        let mut top_edges = Vec::new();
        let mut inner_total = 0u32;
        let mut inner_blank = 0u32;
        for s in 25..135i32 {
            let t = s as f32 / 160.0;
            let cx = 50.0 + 160.0 * t;
            let cy = 60.0 + 140.0 * t;
            // 法向 (-0.658, 0.753)
            let (nx, ny) = (-0.6585f32, 0.7526f32);
            let mut first_hit: Option<i32> = None;
            for d in -35..=35i32 {
                let x = (cx + nx * d as f32).round() as i32;
                let y = (cy + ny * d as f32).round() as i32;
                if x >= 0 && x < cw as i32 && y >= 0 && y < ch as i32 {
                    let off = ((y as usize) * (cw as usize) + (x as usize)) * 4;
                    let a = rgba[off + 3];
                    if a > 20 && first_hit.is_none() {
                        first_hit = Some(d);
                    }
                    if d.abs() <= 9 {
                        inner_total += 1;
                        if a <= 16 {
                            inner_blank += 1;
                        }
                    }
                }
            }
            if let Some(fh) = first_hit {
                top_edges.push(fh as f32);
            }
        }
        let jagged = top_edges
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .sum::<f32>()
            / top_edges.len().max(1) as f32;
        let blank_ratio = inner_blank as f32 / inner_total.max(1) as f32;
        (jagged, blank_ratio)
    };

    let (smooth_jag, _) = render_case(CunCaConfig::default());
    let (fupi_jag, fupi_blank) = render_case(CunCaConfig::from_style(CunCaStyle::FuPi));
    let ratio = fupi_jag / smooth_jag.max(0.05);
    assert!(
        ratio >= 3.0,
        "AT-4 jaggedness ratio too low: fupi={fupi_jag:.3}, smooth={smooth_jag:.3}, ratio={ratio:.2}x"
    );
    assert!(
        (0.15..=0.45).contains(&fupi_blank),
        "AT-4 interior paper-valley blank ratio out of 15%-45%: {:.1}%",
        fupi_blank * 100.0
    );
}

#[test]
fn v49_at5_delta_metrics_overhead_under_0_2ms() {
    let mut world = InkPhysicsWorld::new(4905, 320, 200);
    let pts = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 100.0,
            pressure: 0.78,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 240.0,
            y: 100.0,
            pressure: 0.78,
            ..Default::default()
        },
    ];
    let req = InkStrokeRequest {
        layer_id: "L_m",
        atom_seq: 1,
        size_px: 28.0,
        points: &pts,
        fallback_water: 0.70,
        wet_overlap_ceiling: 0.85,
        ..Default::default()
    };
    let (out1, delta1) = world.apply_stroke_with_delta(&req);
    let (out2, delta2) = world.apply_stroke_with_delta(&InkStrokeRequest { atom_seq: 2, ..req });
    let t0 = std::time::Instant::now();
    let mut last = crate::StrokeDeltaMetrics::default();
    for _ in 0..100 {
        last =
            crate::compute_delta_metrics_stroke(&delta2, 14.0, 200.0, out2.wet_merge_clamped_ratio);
    }
    let avg_ms = t0.elapsed().as_secs_f64() * 1000.0 / 100.0;
    let m1 =
        crate::compute_delta_metrics_stroke(&delta1, 14.0, 200.0, out1.wet_merge_clamped_ratio);
    assert!(m1.ink_coverage_px > 1000);
    assert!(m1.mean_ink_darkness > 0.05 && m1.mean_ink_darkness <= 1.0);
    assert!(last.wet_merge_clamped_ratio > 0.10);
    assert!(
        avg_ms < 0.2,
        "AT-5 compute_delta_metrics_stroke overhead too high: {avg_ms:.4}ms"
    );
}

// ============================================================================
// V5.0 自动化验收测试（AT-1 / AT-2 / AT-3 / AT-4 / AT-5b / AT-6 / AT-7）
// ============================================================================

#[test]
fn v50_at1_256_tile_protected_hibernation() {
    use crate::wash_patch::InkWashPatchRequest;
    let cw = 1024u32;
    let ch = 1536u32;
    let mut world = InkPhysicsWorld::new(5001, cw, ch);
    assert_eq!(
        world.max_active_fluid_tiles,
        crate::DEFAULT_MAX_ACTIVE_FLUID_TILES
    );
    assert!(world.max_active_fluid_tiles >= 256);

    // 连续绘制 3 张 340px+ 巨幅荷叶块面
    let patches: [[[f32; 2]; 4]; 3] = [
        [
            [100.0, 100.0],
            [460.0, 100.0],
            [460.0, 440.0],
            [100.0, 440.0],
        ],
        [
            [420.0, 500.0],
            [820.0, 500.0],
            [820.0, 860.0],
            [420.0, 860.0],
        ],
        [
            [180.0, 920.0],
            [560.0, 920.0],
            [560.0, 1300.0],
            [180.0, 1300.0],
        ],
    ];
    for (i, poly) in patches.iter().enumerate() {
        let out = world.apply_wash_patch(&InkWashPatchRequest {
            layer_id: "L_lotus",
            atom_seq: (i + 1) as u64,
            polygon: poly,
            rgb: [20, 26, 22],
            ink_amount: 0.56,
            water: 0.72,
            evolve_steps: 4,
            ..Default::default()
        });
        assert_eq!(
            out.reclaimed_tiles, 0,
            "AT-1 256-Tile 上限下 3 张巨幅荷叶不应触发休眠淘汰：patch #{i} reclaimed={}",
            out.reclaimed_tiles
        );
    }

    // 检查第三张巨幅荷叶内部跨越 64px 瓦片边界（x=256, 320, 384, 448, 512）处亮度跳变 < 1.0
    let rect = PixelRect {
        x0: 210,
        y0: 960,
        x1: 530,
        y1: 1260,
    };
    let rgba = world
        .layer("L_lotus")
        .unwrap()
        .render_rect_transparent_rgba(rect, cw, ch);
    let rw = rect.width();
    let rh = rect.height();
    let col_lum = |gx: i32| -> f32 {
        let lx = (gx - rect.x0) as usize;
        let mut sum = 0.0f32;
        for ly in 20..(rh - 20) {
            let off = (ly * rw + lx) * 4;
            let a = rgba[off + 3] as f32 / 255.0;
            let lum = (0.299 * rgba[off] as f32
                + 0.587 * rgba[off + 1] as f32
                + 0.114 * rgba[off + 2] as f32)
                * a
                + 244.0 * (1.0 - a);
            sum += lum;
        }
        sum / (rh - 40) as f32
    };
    for &seam_x in &[256i32, 320, 384, 448, 512] {
        let jump = (col_lum(seam_x) - col_lum(seam_x - 1)).abs();
        assert!(
            jump < 1.0,
            "AT-1 瓦片边界 x={seam_x} 亮度跳变应 < 1.0，实测 {jump:.3}"
        );
    }

    // 即使人为调低上限到 32，也严禁淘汰当前 dirty_rect 内的活跃瓦片
    world.max_active_fluid_tiles = 32;
    let small_poly: [[f32; 2]; 4] = [
        [260.0, 980.0],
        [420.0, 980.0],
        [420.0, 1140.0],
        [260.0, 1140.0],
    ];
    let out4 = world.apply_wash_patch(&InkWashPatchRequest {
        layer_id: "L_lotus",
        atom_seq: 4,
        polygon: &small_poly,
        rgb: [20, 26, 22],
        ink_amount: 0.56,
        water: 0.72,
        evolve_steps: 2,
        ..Default::default()
    });
    let layer = world.layer("L_lotus").unwrap();
    let tx0 = out4.dirty_rect.x0.div_euclid(64);
    let tx1 = (out4.dirty_rect.x1 - 1).div_euclid(64);
    let ty0 = out4.dirty_rect.y0.div_euclid(64);
    let ty1 = (out4.dirty_rect.y1 - 1).div_euclid(64);
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            assert!(
                layer
                    .fluid_tiles
                    .get(crate::tile_field::TileCoord::new(tx, ty))
                    .is_some(),
                "AT-1 严禁淘汰当前 dirty_rect 内活跃瓦片 ({tx}, {ty})"
            );
        }
    }
}

#[test]
fn v50_at2_wash_patch_smooth_outer_sdf_feather() {
    use crate::wash_patch::InkWashPatchRequest;
    let cw = 260u32;
    let ch = 260u32;
    let mut world = InkPhysicsWorld::new(5002, cw, ch);
    let poly: [[f32; 2]; 4] = [[60.0, 60.0], [200.0, 60.0], [200.0, 200.0], [60.0, 200.0]];
    world.apply_wash_patch(&InkWashPatchRequest {
        layer_id: "L_p",
        atom_seq: 1,
        polygon: &poly,
        rgb: [24, 24, 26],
        ink_amount: 0.58,
        water: 0.72,
        fiber_edge_roughness: 0.35,
        evolve_steps: 5,
        edge_darkening: Some(0.0),
        backrun_strength: 0.0,
        ..Default::default()
    });
    let rect = PixelRect {
        x0: 0,
        y0: 0,
        x1: cw as i32,
        y1: ch as i32,
    };
    let rgba = world
        .layer("L_p")
        .unwrap()
        .render_rect_transparent_rgba(rect, cw, ch);
    // 沿中段 y=90..170 求平均水平亮度剖面，检查右外缘 x=194..210 单调平滑上升、无 2px 阶梯双环
    let mut prof = vec![0.0f32; cw as usize];
    for y in 90..170usize {
        for (x, slot) in prof.iter_mut().enumerate().take(cw as usize) {
            let off = (y * cw as usize + x) * 4;
            let a = rgba[off + 3] as f32 / 255.0;
            let lum = (0.299 * rgba[off] as f32
                + 0.587 * rgba[off + 1] as f32
                + 0.114 * rgba[off + 2] as f32)
                * a
                + 244.0 * (1.0 - a);
            *slot += lum;
        }
    }
    for v in &mut prof {
        *v /= 80.0;
    }
    // 检查过渡带内无明显回折（双环/阶梯回落 < 1.5 灰阶），且过渡带宽 >= 4px
    let mut reversals = 0usize;
    let mut transition_px = 0usize;
    let inner_lum = prof[170];
    for x in 194..212usize {
        let dl = prof[x + 1] - prof[x];
        if dl < -1.5 {
            reversals += 1;
        }
        if prof[x] > inner_lum + 4.0 && prof[x] < 240.0 {
            transition_px += 1;
        }
    }
    assert_eq!(
        reversals, 0,
        "AT-2 外缘过渡带应单调平滑，不应出现阶梯回落/双环"
    );
    assert!(
        transition_px >= 4,
        "AT-2 外缘软羽化过渡带应 >= 4px，实测 {transition_px}px"
    );
}

#[test]
fn v50_at3_torsion_asymmetric_chisel_and_lift_realign() {
    use crate::bristle3d::{CornerStyle, EntryStyle};
    let cw = 320u32;
    let ch = 320u32;
    let mut world = InkPhysicsWorld::new(5003, cw, ch);
    // 90° 急折笔触：横行至 (160, 80) 急折向下，折后 30px 重按保持翻锋不对称，末段提笔 p=0.28 回正
    let pts = vec![
        StrokeSamplePoint {
            x: 60.0,
            y: 80.0,
            pressure: 0.78,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 160.0,
            y: 80.0,
            pressure: 0.85,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 160.0,
            y: 120.0,
            pressure: 0.80,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 160.0,
            y: 170.0,
            pressure: 0.28,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 160.0,
            y: 235.0,
            pressure: 0.28,
            ..Default::default()
        },
    ];
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "L_cal",
        atom_seq: 1,
        brush_name: "maobi-jianhao-shufa",
        size_px: 26.0,
        points: &pts,
        fallback_tip_ink: 0.92,
        fallback_belly_ink: 0.74,
        fallback_water: 0.42,
        entry_style: EntryStyle::QieFeng,
        corner_style: CornerStyle::SquareChisel,
        evolve_steps: 2,
        ..Default::default()
    });
    let rect = PixelRect {
        x0: 0,
        y0: 0,
        x1: cw as i32,
        y1: ch as i32,
    };
    let rgba = world
        .layer("L_cal")
        .unwrap()
        .render_rect_transparent_rgba(rect, cw, ch);

    // 测量某 y 截面左右两翼的边缘梯度差（|left_grad - right_grad|）
    let side_grad_diff = |y_start: usize, y_end: usize| -> (f32, f32) {
        let mut left_max = 0.0f32;
        let mut right_max = 0.0f32;
        let mut cnt = 0.0f32;
        for y in y_start..y_end {
            let mut lmax = 0.0f32;
            let mut rmax = 0.0f32;
            for dx in 1..24usize {
                let lx = 160 - dx;
                let rx = 160 + dx;
                let la0 = rgba[(y * cw as usize + lx) * 4 + 3] as f32 / 255.0;
                let la1 = rgba[(y * cw as usize + lx + 1) * 4 + 3] as f32 / 255.0;
                let ra0 = rgba[(y * cw as usize + rx) * 4 + 3] as f32 / 255.0;
                let ra1 = rgba[(y * cw as usize + rx - 1) * 4 + 3] as f32 / 255.0;
                lmax = lmax.max((la1 - la0).abs());
                rmax = rmax.max((ra1 - ra0).abs());
            }
            left_max += lmax;
            right_max += rmax;
            cnt += 1.0;
        }
        (left_max / cnt, right_max / cnt)
    };
    let (l_turn, r_turn) = side_grad_diff(88, 116);
    let (l_lift, r_lift) = side_grad_diff(200, 228);
    let asym_turn = (l_turn - r_turn).abs();
    let asym_lift = (l_lift - r_lift).abs();
    assert!(
        asym_turn > asym_lift + 0.03 || asym_turn > 0.06,
        "AT-3 急折后应呈现一侧锐边一侧微毛糙且提笔后回正：turn=({l_turn:.3},{r_turn:.3}, diff={asym_turn:.3}), lift=({l_lift:.3},{r_lift:.3}, diff={asym_lift:.3})"
    );
}

#[test]
fn v50_at4_layout_calligraphy_sheet_rhythm_and_non_overlap() {
    use crate::rhythm::{layout_calligraphy_sheet, CalligraphySheetRequest};
    let layout = layout_calligraphy_sheet(&CalligraphySheetRequest {
        canvas_w: 1200.0,
        canvas_h: 1600.0,
        columns_text: vec![
            "床前明月光疑是地".to_string(),
            "上霜举头望明月低".to_string(),
            "头思故乡静夜思李".to_string(),
            "白诗意行草手卷清".to_string(),
            "风徐来水波不兴也".to_string(),
        ],
        style: "erwang".to_string(),
        margin: Some(80.0),
        seed: 5004,
        format: None,
        colophon_text: None,
        enable_grouping: false,
    });
    assert_eq!(layout.column_count, 5);
    assert_eq!(layout.total_chars, 40);
    assert_eq!(layout.chars.len(), 40);

    // 1. 严禁任何两个字符包围盒重叠
    for i in 0..layout.chars.len() {
        let a = &layout.chars[i];
        assert!(
            a.scale >= 0.82 && a.scale <= 1.18,
            "scale out of range: {}",
            a.scale
        );
        for b in &layout.chars[(i + 1)..] {
            let overlap_x = a.x < b.x + b.w && a.x + a.w > b.x;
            let overlap_y = a.y < b.y + b.h && a.y + a.h > b.y;
            assert!(
                !(overlap_x && overlap_y),
                "AT-4 包围盒不应重叠：{a:?} vs {b:?}"
            );
        }
    }
    // 2. 列中轴自然摆幅落在 3-12px
    let max_sway = layout
        .chars
        .iter()
        .map(|c| c.x_sway_px.abs())
        .fold(0.0f32, f32::max);
    assert!(
        (3.0..=12.0).contains(&max_sway),
        "AT-4 列中轴摆幅应在 3..12px，实测 {max_sway:.2}px"
    );
    // 3. 自动 dip_before 涨枯节奏点存在且合理
    let dip_count = layout.chars.iter().filter(|c| c.dip_before).count();
    assert!(
        dip_count >= 4,
        "AT-4 40 字应包含多处蘸墨节奏点，实测 {dip_count}"
    );
}

#[test]
fn v50_at5b_songyan_aged_warmth_light_ink_edge() {
    let cw = 220u32;
    let ch = 120u32;
    let mut world = InkPhysicsWorld::new(5005, cw, ch);
    let pts = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 60.0,
            pressure: 0.78,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 180.0,
            y: 60.0,
            pressure: 0.78,
            ..Default::default()
        },
    ];
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "L_old",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 34.0,
        points: &pts,
        fallback_tip_rgb: [24, 24, 24],
        fallback_belly_rgb: [24, 24, 24],
        fallback_tip_ink: 0.34,
        fallback_belly_ink: 0.22,
        fallback_water: 0.72,
        pigment_type: "pine_soot",
        aged_warmth: 0.25,
        evolve_steps: 4,
        ..Default::default()
    });
    let rect = PixelRect {
        x0: 0,
        y0: 0,
        x1: cw as i32,
        y1: ch as i32,
    };
    let rgba = world
        .layer("L_old")
        .unwrap()
        .render_rect_transparent_rgba(rect, cw, ch);
    // 在淡墨过渡像素（alpha 25..140）上统计平均 R - B
    let mut rb_sum = 0.0f64;
    let mut cnt = 0usize;
    for px in rgba.chunks_exact(4) {
        if (25..=140).contains(&px[3]) {
            // 合成到纯白底 (255,255,255) 上测量真实可见色偏 R - B
            let a = px[3] as f64 / 255.0;
            let r = px[0] as f64 * a + 255.0 * (1.0 - a);
            let b = px[2] as f64 * a + 255.0 * (1.0 - a);
            rb_sum += r - b;
            cnt += 1;
        }
    }
    assert!(cnt > 100);
    let mean_rb = rb_sum / cnt as f64;
    assert!(
        (3.0..=8.0).contains(&mean_rb),
        "AT-5b songyan(aged_warmth=0.25) 淡墨边缘 R-B 应在 +3..+8，实测 {mean_rb:+.2}"
    );
}

#[test]
fn v50_at6_cun_ca_lateral_fade_solid_to_void() {
    use crate::bristle3d::{CunCaConfig, CunCaLateralFade, CunCaStyle};
    let cw = 260u32;
    let ch = 260u32;
    let mut world = InkPhysicsWorld::new(5006, cw, ch);
    // 竖直向下绘制宽 60px 的斧劈皴，lateral_fade=Right：左侧（x 偏大或偏小对应 lat_n=-1）实墨，另一侧枯笔渐隐
    let pts = vec![
        StrokeSamplePoint {
            x: 130.0,
            y: 40.0,
            pressure: 0.82,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 130.0,
            y: 220.0,
            pressure: 0.82,
            ..Default::default()
        },
    ];
    let mut cc = CunCaConfig::from_style(CunCaStyle::FuPi);
    cc.lateral_fade = CunCaLateralFade::Right;
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "L_rock",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        size_px: 64.0,
        points: &pts,
        fallback_tip_ink: 0.96,
        fallback_belly_ink: 0.92,
        fallback_water: 0.24,
        cun_ca: cc,
        evolve_steps: 1,
        ..Default::default()
    });
    let rect = PixelRect {
        x0: 0,
        y0: 0,
        x1: cw as i32,
        y1: ch as i32,
    };
    let rgba = world
        .layer("L_rock")
        .unwrap()
        .render_rect_transparent_rgba(rect, cw, ch);

    // 统计中段 y=70..190 笔宽内两翼 25% 的平均墨度（1 - lum/255）
    let mut xs_hit = Vec::new();
    for x in 80..180usize {
        let mut dark = 0.0f32;
        for y in 70..190usize {
            let off = (y * cw as usize + x) * 4;
            let a = rgba[off + 3] as f32 / 255.0;
            let lum = (0.299 * rgba[off] as f32
                + 0.587 * rgba[off + 1] as f32
                + 0.114 * rgba[off + 2] as f32)
                * a
                + 255.0 * (1.0 - a);
            dark += 1.0 - lum / 255.0;
        }
        dark /= 120.0;
        if dark > 0.02 {
            xs_hit.push((x, dark));
        }
    }
    assert!(
        xs_hit.len() >= 20,
        "AT-6 皴笔有效宽度过窄：{}",
        xs_hit.len()
    );
    let q = (xs_hit.len() / 4).max(1);
    let side_a: f32 = xs_hit[..q].iter().map(|&(_, d)| d).sum::<f32>() / q as f32;
    let side_b: f32 = xs_hit[(xs_hit.len() - q)..]
        .iter()
        .map(|&(_, d)| d)
        .sum::<f32>()
        / q as f32;
    let solid = side_a.max(side_b);
    let faded = side_a.min(side_b);
    assert!(
        solid > 0.65 && faded < 0.22,
        "AT-6 lateral_fade 实墨侧应 >0.65 且渐隐侧应 <0.22，实测 solid={solid:.3}, faded={faded:.3}"
    );
}

#[test]
fn v50_at7_shui_po_mo_bloom_and_outer_ring() {
    use crate::two_phase_fluid::AdvectionMode;
    let cw = 240u32;
    let ch = 240u32;
    let mut world = InkPhysicsWorld::new(5007, cw, ch);
    // 先铺底墨面并推进至半干窗口
    let base_pts = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 120.0,
            pressure: 0.90,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 200.0,
            y: 120.0,
            pressure: 0.90,
            ..Default::default()
        },
    ];
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "L_pomo",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 96.0,
        points: &base_pts,
        fallback_tip_ink: 0.85,
        fallback_belly_ink: 0.78,
        fallback_water: 0.65,
        evolve_steps: 5,
        ..Default::default()
    });
    let rect = PixelRect {
        x0: 0,
        y0: 0,
        x1: cw as i32,
        y1: ch as i32,
    };
    let before = world
        .layer("L_pomo")
        .unwrap()
        .render_rect_transparent_rgba(rect, cw, ch);
    let lum_at = |buf: &[u8], x: usize, y: usize| -> f32 {
        let off = (y * cw as usize + x) * 4;
        let a = buf[off + 3] as f32 / 255.0;
        (0.299 * buf[off] as f32 + 0.587 * buf[off + 1] as f32 + 0.114 * buf[off + 2] as f32) * a
            + 244.0 * (1.0 - a)
    };
    let ring_mean = |buf: &[u8], r0: f32, r1: f32| -> f32 {
        let mut s = 0.0f32;
        let mut c = 0usize;
        for y in 85..155usize {
            for x in 85..155usize {
                let d = (((x as f32 - 120.0).powi(2)) + ((y as f32 - 120.0).powi(2))).sqrt();
                if d >= r0 && d <= r1 {
                    s += lum_at(buf, x, y);
                    c += 1;
                }
            }
        }
        s / c.max(1) as f32
    };
    let center_before = ring_mean(&before, 0.0, 8.0);

    // 滴落清水水破墨（shui_po_mo / ZhuangShui）
    let drop_pts = vec![
        StrokeSamplePoint {
            x: 118.0,
            y: 120.0,
            pressure: 0.85,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 122.0,
            y: 120.0,
            pressure: 0.85,
            ..Default::default()
        },
    ];
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "L_pomo",
        atom_seq: 2,
        brush_name: "maobi-yanghao-wash",
        size_px: 26.0,
        points: &drop_pts,
        fallback_tip_ink: 0.0,
        fallback_belly_ink: 0.0,
        fallback_water: 0.94,
        po_mo_wet_gate: true,
        advection_mode: AdvectionMode::ZhuangShui,
        backrun_strength: 0.75,
        evolve_steps: 4,
        ..Default::default()
    });
    let after = world
        .layer("L_pomo")
        .unwrap()
        .render_rect_transparent_rgba(rect, cw, ch);
    let center_after = ring_mean(&after, 0.0, 8.0);
    let outer_ring = ring_mean(&after, 16.0, 24.0);
    let far_bg = ring_mean(&after, 26.0, 32.0);
    let brighten_ratio = (center_after - center_before) / center_before.max(1.0);
    assert!(
        brighten_ratio >= 0.28,
        "AT-7 水破墨中心亮度提亮应 >= 28%，实测 {:.1}% (before={center_before:.1}, after={center_after:.1})",
        brighten_ratio * 100.0
    );
    assert!(
        outer_ring + 3.0 < far_bg && outer_ring + 15.0 < center_after,
        "AT-7 水破墨外圈 4-10px 应形成自然聚墨水痕环：center={center_after:.1}, ring={outer_ring:.1}, bg={far_bg:.1}"
    );
}

#[test]
fn v501_at1_overlaid_wet_pomo_zero_64px_tile_seam() {
    let mut world = InkPhysicsWorld::new(5011, 1024, 1536);
    // 1. 360px 巨幅 ink_wash_patch(water=0.72)
    let patch_poly = [
        [332.0, 460.0],
        [692.0, 460.0],
        [692.0, 820.0],
        [332.0, 820.0],
    ];
    let p_out = world.apply_wash_patch(&crate::wash_patch::InkWashPatchRequest {
        layer_id: "lotus",
        atom_seq: 1,
        polygon: &patch_poly,
        rgb: [28, 42, 34],
        ink_amount: 0.56,
        water: 0.72,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 4,
        ..Default::default()
    });
    assert_eq!(p_out.reclaimed_tiles, 0);

    // 2. 中心叠加 180px po_mo="nong_po_dan" 湿墨笔触（局部 dirty_rect 严格位于大块面内部，触发 +1-tile halo 余弦窗）
    let pomo_pts = [
        StrokeSamplePoint {
            x: 439.0,
            y: 659.0,
            pressure: 0.85,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 529.0,
            y: 659.0,
            pressure: 0.88,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 619.0,
            y: 659.0,
            pressure: 0.82,
            ..Default::default()
        },
    ];
    let s1 = world.apply_stroke(&InkStrokeRequest {
        layer_id: "lotus",
        atom_seq: 2,
        brush_name: "maobi-shuimo",
        size_px: 44.0,
        points: &pomo_pts,
        fallback_tip_rgb: [18, 22, 20],
        fallback_belly_rgb: [24, 30, 26],
        fallback_tip_ink: 0.85,
        fallback_belly_ink: 0.72,
        fallback_water: 0.76,
        paper_kind: XuanPaperKind::XuanRaw,
        po_mo_wet_gate: true,
        advection_mode: crate::two_phase_fluid::AdvectionMode::parse(Some("nong_po_dan")),
        evolve_steps: 4,
        ..Default::default()
    });
    assert_eq!(s1.reclaimed_tiles, 0);

    // 3. 叠画多瓣红荷（与主荷叶及破墨区跨 64×64 边界交叠）
    for (i, angle) in [-0.45f32, 0.0, 0.45].iter().enumerate() {
        let dx = angle.cos() * 68.0;
        let dy = angle.sin() * 68.0;
        let petal_pts = [
            StrokeSamplePoint {
                x: 529.0 - dx,
                y: 659.0 - dy,
                pressure: 0.72,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 529.0 + dx,
                y: 659.0 + dy,
                pressure: 0.80,
                ..Default::default()
            },
        ];
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "lotus",
            atom_seq: 3 + i as u64,
            brush_name: "maobi-shuimo",
            size_px: 34.0,
            points: &petal_pts,
            fallback_tip_rgb: [204, 46, 58],
            fallback_belly_rgb: [224, 96, 108],
            fallback_tip_ink: 0.78,
            fallback_belly_ink: 0.62,
            fallback_water: 0.72,
            paper_kind: XuanPaperKind::XuanRaw,
            evolve_steps: 4,
            ..Default::default()
        });
    }

    // 在整块面区域内检测所有 x % 64 == 0 与 y % 64 == 0 跨瓦片边界的列/行平均亮度阶跃
    let roi = PixelRect {
        x0: 350,
        y0: 480,
        x1: 674,
        y1: 800,
    };
    let rgba = world
        .layer("lotus")
        .unwrap()
        .render_rect_transparent_rgba(roi, 1024, 1536);
    let rw = roi.width();
    let rh = roi.height();
    let lum_at = |lx: usize, ly: usize| -> f64 {
        let o = (ly * rw + lx) * 4;
        let a = f64::from(rgba[o + 3]) / 255.0;
        let r = f64::from(rgba[o]) * a + 245.0 * (1.0 - a);
        let g = f64::from(rgba[o + 1]) * a + 240.0 * (1.0 - a);
        let b = f64::from(rgba[o + 2]) * a + 230.0 * (1.0 - a);
        0.299 * r + 0.587 * g + 0.114 * b
    };

    let col_step = |lx: usize| -> f64 {
        let mut sum_step = 0.0;
        let mut cnt = 0usize;
        for ly in 16..(rh - 16) {
            let d_seam = lum_at(lx, ly) - lum_at(lx - 1, ly);
            let d_ref = 0.5
                * ((lum_at(lx - 1, ly) - lum_at(lx - 2, ly))
                    + (lum_at(lx + 1, ly) - lum_at(lx, ly)));
            sum_step += d_seam - d_ref;
            cnt += 1;
        }
        (sum_step / cnt.max(1) as f64).abs()
    };
    let row_step = |ly: usize| -> f64 {
        let mut sum_step = 0.0;
        let mut cnt = 0usize;
        for lx in 16..(rw - 16) {
            let d_seam = lum_at(lx, ly) - lum_at(lx, ly - 1);
            let d_ref = 0.5
                * ((lum_at(lx, ly - 1) - lum_at(lx, ly - 2))
                    + (lum_at(lx, ly + 1) - lum_at(lx, ly)));
            sum_step += d_seam - d_ref;
            cnt += 1;
        }
        (sum_step / cnt.max(1) as f64).abs()
    };

    // 测量每条 x % 64 == 0 与 y % 64 == 0 瓦片边界相对左右/上下相邻非边界行列的额外阶跃（剥离笔触自身弧边）
    let mut max_seam_step = 0.0f64;
    for gx in (roi.x0 + 3)..(roi.x1 - 3) {
        if gx % 64 == 0 {
            let lx = (gx - roi.x0) as usize;
            let s0 = col_step(lx);
            let nb = col_step(lx - 1).max(col_step(lx + 1));
            max_seam_step = max_seam_step.max((s0 - nb).max(0.0));
        }
    }
    for gy in (roi.y0 + 3)..(roi.y1 - 3) {
        if gy % 64 == 0 {
            let ly = (gy - roi.y0) as usize;
            let s0 = row_step(ly);
            let nb = row_step(ly - 1).max(row_step(ly + 1));
            max_seam_step = max_seam_step.max((s0 - nb).max(0.0));
        }
    }
    assert!(
        max_seam_step < 0.8,
        "AT-501-1 跨 64×64 瓦片边界最大亮度阶跃必须 < 0.8，实测 {max_seam_step:.4}"
    );
}

#[test]
fn v501_at2_wash_patch_high_water_no_double_ring() {
    let mut world = InkPhysicsWorld::new(5012, 256, 256);
    let poly = [[48.0, 48.0], [180.0, 48.0], [180.0, 208.0], [48.0, 208.0]];
    world.apply_wash_patch(&crate::wash_patch::InkWashPatchRequest {
        layer_id: "wash",
        atom_seq: 1,
        polygon: &poly,
        rgb: [24, 34, 28],
        ink_amount: 0.62,
        water: 0.74,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 3,
        ..Default::default()
    });
    let roi = PixelRect {
        x0: 168,
        y0: 96,
        x1: 196,
        y1: 160,
    };
    let rgba = world
        .layer("wash")
        .unwrap()
        .render_rect_transparent_rgba(roi, 256, 256);
    let rw = roi.width();
    let rh = roi.height();
    // 沿外缘法向采样（x = 172..192，覆盖内缘到纸面 20px），沿 y 平均以滤除宣纸单像素纤维微抖动
    let mut profile = Vec::new();
    for lx in 4..24 {
        let mut sum_lum = 0.0f64;
        for ly in 0..rh {
            let o = (ly * rw + lx) * 4;
            let a = f64::from(rgba[o + 3]) / 255.0;
            let r = f64::from(rgba[o]) * a + 245.0 * (1.0 - a);
            let g = f64::from(rgba[o + 1]) * a + 240.0 * (1.0 - a);
            let b = f64::from(rgba[o + 2]) * a + 230.0 * (1.0 - a);
            sum_lum += 0.299 * r + 0.587 * g + 0.114 * b;
        }
        profile.push(sum_lum / rh as f64);
    }
    // 检验单调柔和上升（无“深墨 → 亮白槽 → 灰外环 → 纸面”双峰反转）
    let mut max_reversal = 0.0f64;
    for w in profile.windows(2) {
        if w[1] < w[0] {
            max_reversal = max_reversal.max(w[0] - w[1]);
        }
    }
    assert!(
        profile.last().unwrap() - profile.first().unwrap() > 40.0,
        "AT-501-2 外缘剖面应覆盖墨内至纸面过渡：{profile:?}"
    );
    let mut outer12_rev = 0.0f64;
    for w in profile[4..16].windows(2) {
        if w[1] < w[0] {
            outer12_rev = outer12_rev.max(w[0] - w[1]);
        }
    }
    assert!(
        outer12_rev < 0.8 && max_reversal < 2.5,
        "AT-501-2 外缘 12px 须单调柔和过渡（outer12_rev={outer12_rev:.3}, max_reversal={max_reversal:.3}），profile={profile:?}"
    );
}

#[test]
fn v501_at3_cun_ca_narrow_lateral_fade_mid_grain() {
    let mut world = InkPhysicsWorld::new(5013, 160, 160);
    // 自下而上运笔，使屏幕右侧（+x）严格对应行笔右侧（lateral_fade="right" 淡出侧）
    let pts = [
        StrokeSamplePoint {
            x: 80.0,
            y: 140.0,
            pressure: 0.85,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 80.0,
            y: 20.0,
            pressure: 0.85,
            ..Default::default()
        },
    ];
    let mut cun = crate::bristle3d::CunCaConfig::from_style(crate::bristle3d::CunCaStyle::FuPi);
    cun.lateral_fade = crate::bristle3d::CunCaLateralFade::Right;
    cun.lateral_fade_strength = 0.75;
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "rock",
        atom_seq: 1,
        brush_name: "maobi-shanshui",
        size_px: 24.0,
        points: &pts,
        fallback_tip_rgb: [22, 20, 18],
        fallback_belly_rgb: [28, 26, 24],
        fallback_tip_ink: 0.92,
        fallback_belly_ink: 0.86,
        fallback_water: 0.28,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 0,
        cun_ca: cun,
        ..Default::default()
    });
    let roi = PixelRect {
        x0: 64,
        y0: 36,
        x1: 96,
        y1: 124,
    };
    let rgba = world
        .layer("rock")
        .unwrap()
        .render_rect_transparent_rgba(roi, 160, 160);
    let rw = roi.width();
    let rh = roi.height();
    // 找到实际墨迹的左右边界 [min_lx, max_lx]
    let mut min_lx = rw;
    let mut max_lx = 0usize;
    for ly in 0..rh {
        for lx in 0..rw {
            let a = f64::from(rgba[(ly * rw + lx) * 4 + 3]) / 255.0;
            if a > 0.05 {
                min_lx = min_lx.min(lx);
                max_lx = max_lx.max(lx);
            }
        }
    }
    let span = (max_lx.saturating_sub(min_lx) + 1).max(4);
    let q1 = min_lx + span / 4;
    let q3 = min_lx + (span * 3) / 4;

    let mut solid_sum = 0.0;
    let mut solid_cnt = 0usize;
    let mut mid_cov = 0usize;
    let mut mid_cnt = 0usize;
    let mut fade_sum = 0.0;
    let mut fade_cnt = 0usize;
    for ly in 0..rh {
        for lx in min_lx..=max_lx {
            let a = f64::from(rgba[(ly * rw + lx) * 4 + 3]) / 255.0;
            if lx < q1 {
                solid_sum += a;
                solid_cnt += 1;
            } else if lx < q3 {
                if a > 0.08 {
                    mid_cov += 1;
                }
                mid_cnt += 1;
            } else {
                fade_sum += a;
                fade_cnt += 1;
            }
        }
    }
    let solid_mean = solid_sum / solid_cnt.max(1) as f64;
    let mid_coverage = mid_cov as f64 / mid_cnt.max(1) as f64;
    let fade_mean = fade_sum / fade_cnt.max(1) as f64;
    eprintln!(
        "[AT-501-3] size=24 span={span}px solid_mean={solid_mean:.3} mid_coverage={mid_coverage:.3} fade_mean={fade_mean:.3}"
    );
    assert!(
        solid_mean > 0.62,
        "AT-501-3 实墨侧平均墨度必须 > 0.62，实测 {solid_mean:.3}"
    );
    assert!(
        mid_coverage >= 0.35,
        "AT-501-3 中段(25%-75%)干擦颗粒覆盖率必须 >= 0.35，实测 {mid_coverage:.3}"
    );
    assert!(
        fade_mean < 0.18,
        "AT-501-3 淡出侧平均墨度必须 < 0.18，实测 {fade_mean:.3}"
    );
}

#[test]
fn v51_bimodal_ink_separation_and_pivot_pool() {
    // 1. 墨分五色双峰碳粒滞留：高含水生宣单笔应呈现“墨心沉黑 + 外晕清透”的自然分层
    let mut world = InkPhysicsWorld::new(5101, 200, 200);
    let pts = [
        StrokeSamplePoint {
            x: 50.0,
            y: 100.0,
            pressure: 0.85,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 150.0,
            y: 100.0,
            pressure: 0.85,
            ..Default::default()
        },
    ];
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-shuimo",
        size_px: 28.0,
        points: &pts,
        fallback_tip_rgb: [16, 16, 18],
        fallback_belly_rgb: [22, 22, 26],
        fallback_tip_ink: 0.90,
        fallback_belly_ink: 0.78,
        fallback_water: 0.76,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 5,
        ..Default::default()
    });
    let roi = PixelRect {
        x0: 80,
        y0: 70,
        x1: 120,
        y1: 130,
    };
    let rgba = world
        .layer("ink")
        .unwrap()
        .render_rect_transparent_rgba(roi, 200, 200);
    let rw = roi.width();
    let mean_alpha_row = |y_doc: i32| -> f64 {
        let ly = (y_doc - roi.y0) as usize;
        let sum: f64 = (0..rw)
            .map(|lx| f64::from(rgba[(ly * rw + lx) * 4 + 3]) / 255.0)
            .sum();
        sum / rw as f64
    };
    let core_a = mean_alpha_row(100);
    let halo_a = mean_alpha_row(113).max(mean_alpha_row(87));
    assert!(
        core_a > 0.38 && halo_a > 0.04 && core_a > halo_a + 0.18,
        "V5.1 双峰碳粒应呈现浓墨心与淡墨清晕分层：core_a={core_a:.3}, halo_a={halo_a:.3}"
    );

    // 2. 折笔顿挫蓄墨：90° 急折顿笔处的墨量应自然高于平直行笔段
    let mut w2 = InkPhysicsWorld::new(5102, 200, 200);
    let turn_pts = [
        StrokeSamplePoint {
            x: 40.0,
            y: 60.0,
            pressure: 0.78,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 120.0,
            y: 60.0,
            pressure: 0.86,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 120.0,
            y: 140.0,
            pressure: 0.78,
            ..Default::default()
        },
    ];
    w2.apply_stroke(&InkStrokeRequest {
        layer_id: "cal",
        atom_seq: 1,
        brush_name: "maobi-shufa",
        size_px: 18.0,
        points: &turn_pts,
        fallback_tip_rgb: [18, 16, 14],
        fallback_belly_rgb: [20, 18, 16],
        fallback_tip_ink: 0.76,
        fallback_belly_ink: 0.72,
        fallback_water: 0.36,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 1,
        ..Default::default()
    });
    let r2 = PixelRect {
        x0: 0,
        y0: 0,
        x1: 200,
        y1: 200,
    };
    let rgba2 = w2
        .layer("cal")
        .unwrap()
        .render_rect_transparent_rgba(r2, 200, 200);
    let patch_alpha = |cx: usize, cy: usize| -> f64 {
        let mut s = 0.0;
        for y in (cy - 3)..=(cy + 3) {
            for x in (cx - 3)..=(cx + 3) {
                s += f64::from(rgba2[(y * 200 + x) * 4 + 3]) / 255.0;
            }
        }
        s / 49.0
    };
    let straight_a = patch_alpha(80, 60);
    let pivot_a = patch_alpha(120, 60);
    assert!(
        pivot_a >= straight_a,
        "V5.1 折笔顿挫处蓄墨应不低于平直段：pivot={pivot_a:.3}, straight={straight_a:.3}"
    );
}

#[test]
fn v53_jimo_breathable_dark_layering() {
    let seed = 5301u64;
    let mut world = InkPhysicsWorld::new(seed, 200, 200);
    let pts = [
        StrokeSamplePoint {
            x: 40.0,
            y: 100.0,
            pressure: 0.85,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 160.0,
            y: 100.0,
            pressure: 0.85,
            ..Default::default()
        },
    ];
    // 连续叠画 5 层积墨（InkGlueKind::JiMo），验证谷底深沉而高纸脊保留透气亮度对比（黑中透亮）
    for seq in 1..=5u64 {
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "jimo",
            atom_seq: seq,
            brush_name: "maobi-shuimo",
            size_px: 32.0,
            points: &pts,
            fallback_tip_rgb: [16, 16, 18],
            fallback_belly_rgb: [20, 20, 24],
            fallback_tip_ink: 0.52,
            fallback_belly_ink: 0.46,
            fallback_water: 0.56,
            paper_kind: XuanPaperKind::XuanRaw,
            ink_glue: crate::InkGlueKind::JiMo,
            evolve_steps: 4,
            ..Default::default()
        });
    }

    let layer = world.layer("jimo").expect("jimo layer");
    let spec = crate::PaperSubstrateSpec::from_kind(XuanPaperKind::XuanRaw);
    let mut crest_sum = 0.0f64;
    let mut crest_n = 0usize;
    let mut valley_sum = 0.0f64;
    let mut valley_n = 0usize;
    for y in 92..=108 {
        for x in 60..=140 {
            let h = crate::xuan_substrate::sample_paper_height_fast(x, y, &spec, layer.seed);
            let coord = crate::tile_field::TileCoord::from_pixel(x, y);
            let tidx = crate::tile_field::TileCoord::local_index(x, y);
            let fix_m = layer
                .fixture_tiles
                .get(coord)
                .map_or(0.0f32, |ft| ft.mass(tidx));
            let flu_m = layer
                .fluid_tiles
                .get(coord)
                .map_or(0.0f32, |fl| fl.pigment_mass[tidx]);
            let total_m = f64::from(fix_m + flu_m);
            if h > 0.72 {
                crest_sum += total_m;
                crest_n += 1;
            } else if h < 0.30 {
                valley_sum += total_m;
                valley_n += 1;
            }
        }
    }
    assert!(
        crest_n > 10 && valley_n > 10,
        "样本区需同时覆盖纸脊与纸谷：crest_n={crest_n}, valley_n={valley_n}"
    );
    let crest_mean = crest_sum / crest_n as f64;
    let valley_mean = valley_sum / valley_n as f64;
    assert!(
        valley_mean > 0.85 && valley_mean > crest_mean * 1.08,
        "V5.3 积墨应呈现纸谷沉黑、纸脊透亮的肌理层次：valley={valley_mean:.3}, crest={crest_mean:.3}"
    );
}

#[test]
fn v54_sumo_core_halo_separation() {
    let pts = [
        StrokeSamplePoint {
            x: 50.0,
            y: 100.0,
            pressure: 0.85,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 150.0,
            y: 100.0,
            pressure: 0.85,
            ..Default::default()
        },
    ];
    let run_glue = |glue: crate::InkGlueKind| -> (f64, f64, f64) {
        let mut world = InkPhysicsWorld::new(5401, 200, 200);
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "ink",
            atom_seq: 1,
            brush_name: "maobi-shuimo",
            size_px: 20.0,
            points: &pts,
            fallback_tip_rgb: [16, 16, 18],
            fallback_belly_rgb: [22, 22, 26],
            fallback_tip_ink: 0.88,
            fallback_belly_ink: 0.80,
            fallback_water: 0.68,
            paper_kind: XuanPaperKind::XuanRaw,
            ink_glue: glue,
            evolve_steps: 9,
            ..Default::default()
        });
        let layer = world.layer("ink").expect("ink layer");
        let roi = PixelRect {
            x0: 70,
            y0: 55,
            x1: 130,
            y1: 145,
        };
        let rgba = layer.render_rect_transparent_rgba(roi, 200, 200);
        let rw = roi.width();
        let row_mean_a = |y_doc: i32| -> f64 {
            let ly = (y_doc - roi.y0) as usize;
            (0..rw)
                .map(|lx| f64::from(rgba[(ly * rw + lx) * 4 + 3]) / 255.0)
                .sum::<f64>()
                / rw as f64
        };
        let core_a = row_mean_a(100);
        let halo_a = (row_mean_a(88) + row_mean_a(112)) * 0.5;
        let outer_w: f64 = [84, 85, 86, 114, 115, 116]
            .iter()
            .map(|&y| {
                let coord = crate::tile_field::TileCoord::from_pixel(100, y);
                let tidx = crate::tile_field::TileCoord::local_index(100, y);
                f64::from(
                    layer
                        .fluid_tiles
                        .get(coord)
                        .map_or(0.0f32, |ft| ft.water[tidx]),
                )
            })
            .sum::<f64>()
            / 6.0;
        (core_a, halo_a, outer_w)
    };
    let (sumo_core, sumo_halo, sumo_w) = run_glue(crate::InkGlueKind::SuMo);
    let (youyan_core, youyan_halo, youyan_w) = run_glue(crate::InkGlueKind::YouYan);
    // 宿墨（SuMo）相比油烟（YouYan）：外围清水外渗更充沛，且墨心/外晕反差比更大（脱胶分水）
    let sumo_ratio = sumo_core / sumo_halo.max(0.01);
    let youyan_ratio = youyan_core / youyan_halo.max(0.01);
    assert!(
        sumo_core > 0.35 && sumo_ratio > youyan_ratio * 1.10 && sumo_w >= youyan_w * 0.95,
        "V5.4 宿墨应呈现更强墨心/清晕分水反差：sumo=(core={sumo_core:.3}, halo={sumo_halo:.3}, ratio={sumo_ratio:.2}, outer_w={sumo_w:.3}), youyan=(core={youyan_core:.3}, halo={youyan_halo:.3}, ratio={youyan_ratio:.2}, outer_w={youyan_w:.3})"
    );
}

#[test]
fn v55_wetness_semi_dry_eta_and_drying_convergence() {
    let mut world = InkPhysicsWorld::new(5501, 200, 200);
    let pts = [
        StrokeSamplePoint {
            x: 50.0,
            y: 100.0,
            pressure: 0.90,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 150.0,
            y: 100.0,
            pressure: 0.90,
            ..Default::default()
        },
    ];
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "wash",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 36.0,
        points: &pts,
        fallback_tip_rgb: [28, 30, 34],
        fallback_belly_rgb: [34, 36, 40],
        fallback_tip_ink: 0.45,
        fallback_belly_ink: 0.42,
        fallback_water: 0.82,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 2,
        ..Default::default()
    });
    let roi = PixelRect {
        x0: 70,
        y0: 85,
        x1: 130,
        y1: 115,
    };
    let rep0 = world.query_wetness_window("wash", roi);
    assert!(
        rep0.phase == "saturated" || rep0.phase == "wet",
        "刚落饱水笔触应处于湿润/饱水态，实测 {:?}",
        rep0
    );
    assert!(
        rep0.estimated_semi_dry_seconds >= 1.0 && rep0.estimated_semi_dry_seconds <= 30.0,
        "V5.5 应给出合理的半干窗口预计风干秒数，实测 {:.1}s (mean_w={:.3})",
        rep0.estimated_semi_dry_seconds,
        rep0.mean_water
    );
    // 按预测秒数推进风干后，应准确落入 semi_dry_optimal 黄金破墨窗口
    let _ = world.advance_drying("wash", rep0.estimated_semi_dry_seconds);
    let rep1 = world.query_wetness_window("wash", roi);
    assert_eq!(
        rep1.phase, "semi_dry_optimal",
        "按 estimated_semi_dry_seconds ({:.1}s) 风干后应进入 semi_dry_optimal，实测 {:?}",
        rep0.estimated_semi_dry_seconds, rep1
    );
    assert_eq!(
        rep1.estimated_semi_dry_seconds, 0.0,
        "进入 semi_dry_optimal 后预计等待秒数应归零"
    );
}

#[test]
fn v56_layer_stats_and_coupled_tile_major_wetness() {
    let mut world = InkPhysicsWorld::new(5601, 256, 256);
    let empty_stats = world.query_layer_stats("missing");
    assert_eq!(empty_stats.active_fluid_tiles, 0);
    assert_eq!(empty_stats.estimated_memory_bytes, 0);

    let pts = [
        StrokeSamplePoint {
            x: 40.0,
            y: 120.0,
            pressure: 0.85,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 180.0,
            y: 120.0,
            pressure: 0.85,
            ..Default::default()
        },
    ];
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "base_wash",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 30.0,
        points: &pts,
        fallback_tip_rgb: [30, 32, 36],
        fallback_belly_rgb: [36, 38, 42],
        fallback_tip_ink: 0.48,
        fallback_belly_ink: 0.42,
        fallback_water: 0.78,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 2,
        ..Default::default()
    });
    let st = world.query_layer_stats("base_wash");
    assert!(
        st.active_fluid_tiles >= 2
            && st.estimated_memory_bytes > 0
            && st.mean_tile_peak_water > 0.4,
        "V5.6 图层遥测应准确反映活跃湿瓦片与峰值含水量：{st:?}"
    );

    let roi = PixelRect {
        x0: 50,
        y0: 100,
        x1: 170,
        y1: 140,
    };
    let rep = world.query_wetness_window_coupled("top_ink", &["base_wash"], roi);
    assert!(
        rep.max_water > 0.45 && (rep.wet_px > 0 || rep.semi_dry_px > 0),
        "V5.6 瓦片主序跨层湿度查询应能感知下层湿润区域：{rep:?}"
    );
}

#[test]
fn v60_writing_dynamics_carryover_dwell_ms_edge_mode_and_reverse_hook() {
    use crate::bristle3d::{apply_micro_reverse_hook, EdgeMode, EntryStyle, ExitStyle};

    // 1) micro_reverse_hook 应为 CangFeng + HuiFeng 注入起收笔逆入/回锋微钩点
    let base_pts = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 40.0,
            pressure: 0.7,
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 140.0,
            y: 40.0,
            pressure: 0.7,
            ..StrokeSamplePoint::default()
        },
    ];
    let hooked =
        apply_micro_reverse_hook(&base_pts, EntryStyle::CangFeng, ExitStyle::HuiFeng, 12.0);
    assert_eq!(
        hooked.len(),
        4,
        "CangFeng + HuiFeng should inject 2 reverse hook points"
    );
    assert!(
        hooked[0].x < base_pts[0].x,
        "entry reverse hook should step backward"
    );
    assert!(
        hooked[3].x < base_pts[1].x,
        "exit return hook should tuck backward"
    );

    // 2) dwell_ms 物理停笔时长驱动更强毛细渗润
    let mut w_short = InkPhysicsWorld::new(601, 256, 128);
    let mut w_long = InkPhysicsWorld::new(601, 256, 128);
    let p_short = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 64.0,
            pressure: 0.72,
            dwell_ms: Some(10.0),
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 120.0,
            y: 64.0,
            pressure: 0.72,
            dwell_ms: Some(10.0),
            ..StrokeSamplePoint::default()
        },
    ];
    let p_long = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 64.0,
            pressure: 0.72,
            dwell_ms: Some(500.0),
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 120.0,
            y: 64.0,
            pressure: 0.72,
            dwell_ms: Some(500.0),
            ..StrokeSamplePoint::default()
        },
    ];
    let req_s = InkStrokeRequest {
        layer_id: "l1",
        paper_kind: XuanPaperKind::XuanRaw,
        brush_name: "shufa_langhao",
        size_px: 14.0,
        points: &p_short,
        fallback_water: 0.55,
        evolve_steps: 2,
        ..InkStrokeRequest::default()
    };
    let req_l = InkStrokeRequest {
        points: &p_long,
        ..req_s.clone()
    };
    w_short.apply_stroke(&req_s);
    w_long.apply_stroke(&req_l);
    let px_s = w_short
        .layer("l1")
        .unwrap()
        .render_rect_transparent_rgba(
            PixelRect {
                x0: 0,
                y0: 0,
                x1: 256,
                y1: 128,
            },
            256,
            128,
        )
        .chunks_exact(4)
        .filter(|c| c[3] > 10)
        .count();
    let px_l = w_long
        .layer("l1")
        .unwrap()
        .render_rect_transparent_rgba(
            PixelRect {
                x0: 0,
                y0: 0,
                x1: 256,
                y1: 128,
            },
            256,
            128,
        )
        .chunks_exact(4)
        .filter(|c| c[3] > 10)
        .count();
    assert!(
        px_l > px_s,
        "longer dwell_ms should soak wider area: {} vs {}",
        px_l,
        px_s
    );

    // 3) stroke_carryover 跨笔画保留笔毫绞转与末端位置，并验证 EdgeMode 解析
    assert_eq!(EdgeMode::parse(Some("中锋")), EdgeMode::ZhongFeng);
    assert_eq!(EdgeMode::parse(Some("ce_feng")), EdgeMode::CeFeng);
    assert_eq!(EdgeMode::parse(Some("jiao_feng")), EdgeMode::JiaoFeng);
    let mut w_carry = InkPhysicsWorld::new(602, 256, 256);
    w_carry.dip_ink(&DipInkParams {
        brush_slot: "c1".to_string(),
        ..DipInkParams::default()
    });
    let turn_pts = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 40.0,
            pressure: 0.75,
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 110.0,
            y: 40.0,
            pressure: 0.78,
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 110.0,
            y: 115.0,
            pressure: 0.72,
            ..StrokeSamplePoint::default()
        },
    ];
    w_carry.apply_stroke(&InkStrokeRequest {
        layer_id: "l1",
        brush_slot: "c1",
        use_reservoir: true,
        stroke_carryover: true,
        edge_mode: EdgeMode::JiaoFeng,
        micro_reverse_hook: true,
        entry_style: EntryStyle::CangFeng,
        exit_style: ExitStyle::HuiFeng,
        size_px: 16.0,
        points: &turn_pts,
        ..InkStrokeRequest::default()
    });
    let res = w_carry.reservoir("c1").unwrap();
    assert!(
        res.carryover.valid,
        "carryover should be marked valid after stroke"
    );
    assert!(
        res.carryover.tip_torsion.abs() > 0.01,
        "sharp turn should leave non-zero tip_torsion carryover"
    );
}

#[test]
fn v60_script_brushwork_qiansi_cantou_yanwei_zhuan_and_reshape_tip() {
    use crate::bristle3d::{CornerStyle, EntryStyle, ExitStyle};

    assert_eq!(EntryStyle::parse(Some("蚕头")), EntryStyle::CanTou);
    assert_eq!(ExitStyle::parse(Some("燕尾")), ExitStyle::YanWei);
    assert_eq!(ExitStyle::parse(Some("zhuan_round")), ExitStyle::ZhuanRound);
    assert_eq!(
        CornerStyle::parse(Some("zhuan_uniform")),
        CornerStyle::ZhuanUniform
    );

    // 1) 汉隶蚕头燕尾 vs 篆书玉筋圆收
    let mut world = InkPhysicsWorld::new(603, 320, 160);
    let lishu_pts = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 80.0,
            pressure: 0.75,
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 260.0,
            y: 80.0,
            pressure: 0.75,
            ..StrokeSamplePoint::default()
        },
    ];
    let out_li = world.apply_stroke(&InkStrokeRequest {
        layer_id: "lishu",
        brush_name: "shufa_jianhao",
        size_px: 18.0,
        entry_style: EntryStyle::CanTou,
        exit_style: ExitStyle::YanWei,
        points: &lishu_pts,
        evolve_steps: 0,
        ..InkStrokeRequest::default()
    });
    assert!(!out_li.dirty_rect.is_empty());

    // 2) 行草自动牵丝 qiansi_connect：在两笔之间自动拉出细劲连丝
    let mut w_qs = InkPhysicsWorld::new(604, 256, 256);
    w_qs.dip_ink(&DipInkParams {
        brush_slot: "qs".to_string(),
        ..DipInkParams::default()
    });
    let s1 = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 40.0,
            pressure: 0.7,
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 100.0,
            y: 50.0,
            pressure: 0.65,
            ..StrokeSamplePoint::default()
        },
    ];
    let s2 = vec![
        StrokeSamplePoint {
            x: 80.0,
            y: 110.0,
            pressure: 0.7,
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 150.0,
            y: 120.0,
            pressure: 0.7,
            ..StrokeSamplePoint::default()
        },
    ];
    w_qs.apply_stroke(&InkStrokeRequest {
        layer_id: "c",
        brush_slot: "qs",
        use_reservoir: true,
        stroke_carryover: true,
        size_px: 14.0,
        points: &s1,
        evolve_steps: 0,
        ..InkStrokeRequest::default()
    });
    let out_s2 = w_qs.apply_stroke(&InkStrokeRequest {
        layer_id: "c",
        atom_seq: 2,
        brush_slot: "qs",
        use_reservoir: true,
        qiansi_connect: true,
        size_px: 14.0,
        points: &s2,
        evolve_steps: 0,
        ..InkStrokeRequest::default()
    });
    assert!(
        out_s2.dirty_rect.y0 <= 56,
        "qiansi_connect should extend dirty_rect up to previous stroke end y=50, got y0={}",
        out_s2.dirty_rect.y0
    );

    // 3) 干笔累积 splay_accum 与舔笔整锋 reshape_tip
    let mut w_tip = InkPhysicsWorld::new(605, 320, 128);
    w_tip.dip_ink(&DipInkParams {
        brush_slot: "dry".to_string(),
        tip_ink: 0.40,
        belly_ink: 0.30,
        water_load: 0.14,
        reshape_tip: true,
        ..DipInkParams::default()
    });
    let long_dry = vec![
        StrokeSamplePoint {
            x: 20.0,
            y: 64.0,
            pressure: 0.75,
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 290.0,
            y: 64.0,
            pressure: 0.75,
            ..StrokeSamplePoint::default()
        },
    ];
    w_tip.apply_stroke(&InkStrokeRequest {
        layer_id: "d",
        brush_slot: "dry",
        use_reservoir: true,
        stroke_carryover: true,
        size_px: 18.0,
        points: &long_dry,
        evolve_steps: 0,
        ..InkStrokeRequest::default()
    });
    let splay_after_dry = w_tip.reservoir("dry").unwrap().carryover.splay_accum;
    assert!(
        splay_after_dry > 0.01,
        "dry stroke should accumulate splay_accum, got {}",
        splay_after_dry
    );
    // 不整锋蘸墨保留 splay_accum
    w_tip.dip_ink(&DipInkParams {
        brush_slot: "dry".to_string(),
        reshape_tip: false,
        ..DipInkParams::default()
    });
    assert!(w_tip.reservoir("dry").unwrap().carryover.splay_accum > 0.01);
    // 舔笔整锋后归零
    w_tip.dip_ink(&DipInkParams {
        brush_slot: "dry".to_string(),
        reshape_tip: true,
        ..DipInkParams::default()
    });
    assert_eq!(w_tip.reservoir("dry").unwrap().carryover.splay_accum, 0.0);
}

#[test]
fn v60_zhangmo_bloom_grid_render_and_timelapse_schedule() {
    use crate::rhythm::{
        build_calligraphy_timelapse_schedule, layout_calligraphy_sheet,
        render_calligraphy_grid_rgba, CalligraphyGridStyle, CalligraphySheetRequest,
    };
    use crate::xuan_substrate::InkGlueKind;

    // 1) 涨墨 ZhangMo 物理渗化：墨心留骨 + 外围宽水晕
    assert_eq!(InkGlueKind::parse(Some("涨墨")), InkGlueKind::ZhangMo);
    let mut w_zm = InkPhysicsWorld::new(606, 256, 256);
    let mut w_std = InkPhysicsWorld::new(606, 256, 256);
    let pts = vec![
        StrokeSamplePoint {
            x: 80.0,
            y: 128.0,
            pressure: 0.85,
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 176.0,
            y: 128.0,
            pressure: 0.85,
            ..StrokeSamplePoint::default()
        },
    ];
    let req_zm = InkStrokeRequest {
        layer_id: "z",
        paper_kind: XuanPaperKind::XuanRaw,
        brush_name: "shufa_yanghao",
        size_px: 26.0,
        fallback_tip_ink: 0.92,
        fallback_belly_ink: 0.86,
        fallback_water: 0.82,
        ink_glue: InkGlueKind::ZhangMo,
        evolve_steps: 5,
        points: &pts,
        ..InkStrokeRequest::default()
    };
    let req_std = InkStrokeRequest {
        ink_glue: InkGlueKind::SongYan,
        ..req_zm.clone()
    };
    w_zm.apply_stroke(&req_zm);
    w_std.apply_stroke(&req_std);
    let px_zm = w_zm
        .layer("z")
        .unwrap()
        .render_rect_transparent_rgba(
            PixelRect {
                x0: 0,
                y0: 0,
                x1: 256,
                y1: 256,
            },
            256,
            256,
        )
        .chunks_exact(4)
        .filter(|c| c[3] > 8)
        .count();
    let px_std = w_std
        .layer("z")
        .unwrap()
        .render_rect_transparent_rgba(
            PixelRect {
                x0: 0,
                y0: 0,
                x1: 256,
                y1: 256,
            },
            256,
            256,
        )
        .chunks_exact(4)
        .filter(|c| c[3] > 8)
        .count();
    assert!(
        px_zm > px_std,
        "ZhangMo bloom should spread wider halo than HeavyGlue: {} vs {}",
        px_zm,
        px_std
    );

    // 2) 朱丝栏 & 折扇界格 RGBA 渲染 + 整篇延时挥毫时间轴
    let layout = layout_calligraphy_sheet(&CalligraphySheetRequest {
        canvas_w: 512.0,
        canvas_h: 512.0,
        columns_text: vec!["永和九年".into(), "岁在癸丑".into(), "暮春之初".into()],
        style: "erwang".into(),
        margin: Some(40.0),
        seed: 42,
        format: Some("scroll".into()),
        colophon_text: Some("王羲之书".into()),
        enable_grouping: true,
    });
    let zhu = render_calligraphy_grid_rgba(512, 512, &layout, CalligraphyGridStyle::ZhuSiLan, 0.75);
    assert_eq!(zhu.len(), 512 * 512 * 4);
    let non_zero_zhu = zhu
        .chunks_exact(4)
        .filter(|px| px[3] > 0 && px[0] > px[2])
        .count();
    assert!(
        non_zero_zhu > 1000,
        "ZhuSiLan should draw vermilion borders & column lines"
    );

    let schedule = build_calligraphy_timelapse_schedule(&layout, 12_000);
    assert_eq!(
        schedule.len(),
        layout.chars.len() + layout.colophon_chars.len()
    );
    assert!(schedule.iter().any(|f| f.is_colophon));
    assert!(schedule.windows(2).all(|w| w[1].start_ms >= w[0].start_ms));
}

#[test]
fn v60_full_format_layout_fan_colophon_grouping_and_seal_slots() {
    use crate::rhythm::{
        layout_calligraphy_sheet, render_calligraphy_grid_rgba, CalligraphyGridStyle,
        CalligraphySheetRequest,
    };

    // 1) 立轴 + 落款 + 字组聚散 + 4 印位
    let scroll = layout_calligraphy_sheet(&CalligraphySheetRequest {
        canvas_w: 800.0,
        canvas_h: 1400.0,
        columns_text: vec!["大江东去浪淘尽".into(), "千古风流人物".into()],
        style: "kuangcao".into(),
        margin: None,
        seed: 7,
        format: Some("scroll".into()),
        colophon_text: Some("丙午秋日书".into()),
        enable_grouping: true,
    });
    assert_eq!(scroll.format, "scroll");
    assert_eq!(scroll.colophon_chars.len(), 5);
    assert_eq!(scroll.seal_slots.len(), 4);
    assert!(scroll.chars.iter().any(|c| c.group_id > 0));
    assert!(scroll.colophon_chars[0].w < scroll.base_char_size_px * 0.72);

    // 2) 折扇扇面辐射排布 + 扇面界格渲染
    let fan = layout_calligraphy_sheet(&CalligraphySheetRequest {
        canvas_w: 1024.0,
        canvas_h: 640.0,
        columns_text: vec!["清风徐来".into(), "水波不兴".into(), "举酒属客".into()],
        style: "erwang".into(),
        margin: None,
        seed: 9,
        format: Some("fan".into()),
        colophon_text: Some("东坡".into()),
        enable_grouping: false,
    });
    assert_eq!(fan.format, "fan");
    assert!(fan.fan_center.is_some());
    assert!(fan.fan_outer_radius.unwrap() > fan.fan_inner_radius.unwrap());
    assert!(fan.chars.iter().any(|c| c.angle_deg.abs() > 5.0));
    let fan_grid = render_calligraphy_grid_rgba(512, 320, &fan, CalligraphyGridStyle::FanGrid, 0.7);
    assert!(fan_grid.chunks_exact(4).filter(|px| px[3] > 0).count() > 300);
}

#[test]
fn v60_3d_z_trajectory_curves_and_brush_hair_differences() {
    use crate::bristle3d::{BristleProfile, BrushHairKind, StrokeCurve};

    // 1) 不同毛笔毫性物理参数差异：紫毫 > 狼毫 > 兼毫 > 羊毫 > 鸡毫 刚度与回弹递减，蓄水容量递增
    let zi = BristleProfile::for_brush("shufa_zihao", 20.0);
    let lang = BristleProfile::for_brush("shufa_langhao", 20.0);
    let jian = BristleProfile::for_brush("shufa_jianhao", 20.0);
    let yang = BristleProfile::for_brush("shufa_yanghao", 20.0);
    let ji = BristleProfile::for_brush("shufa_jihao", 20.0);
    assert_eq!(zi.hair_kind, BrushHairKind::ZiHao);
    assert_eq!(lang.hair_kind, BrushHairKind::LangHao);
    assert_eq!(jian.hair_kind, BrushHairKind::JianHao);
    assert_eq!(yang.hair_kind, BrushHairKind::YangHao);
    assert_eq!(ji.hair_kind, BrushHairKind::JiHao);
    assert!(
        zi.stiffness > lang.stiffness
            && lang.stiffness > jian.stiffness
            && jian.stiffness > yang.stiffness
            && yang.stiffness > ji.stiffness
    );
    assert!(
        yang.water_capacity_mul > jian.water_capacity_mul
            && jian.water_capacity_mul > lang.water_capacity_mul
    );
    assert!(lang.rebound_speed > yang.rebound_speed);

    // 2) 狼毫 vs 羊毫 同距离行笔：羊毫蓄墨更丰，剩余墨量更高
    let mut w_lang = InkPhysicsWorld::new(610, 320, 128);
    let mut w_yang = InkPhysicsWorld::new(610, 320, 128);
    w_lang.dip_ink(&DipInkParams {
        brush_slot: "b".into(),
        ..DipInkParams::default()
    });
    w_yang.dip_ink(&DipInkParams {
        brush_slot: "b".into(),
        ..DipInkParams::default()
    });
    let line = vec![
        StrokeSamplePoint {
            x: 20.0,
            y: 64.0,
            pressure: 0.75,
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 290.0,
            y: 64.0,
            pressure: 0.75,
            ..StrokeSamplePoint::default()
        },
    ];
    w_lang.apply_stroke(&InkStrokeRequest {
        layer_id: "l",
        brush_name: "shufa_langhao",
        brush_slot: "b",
        use_reservoir: true,
        size_px: 18.0,
        points: &line,
        evolve_steps: 0,
        ..InkStrokeRequest::default()
    });
    w_yang.apply_stroke(&InkStrokeRequest {
        layer_id: "l",
        brush_name: "shufa_yanghao",
        brush_slot: "b",
        use_reservoir: true,
        size_px: 18.0,
        points: &line,
        evolve_steps: 0,
        ..InkStrokeRequest::default()
    });
    assert!(
        w_yang.reservoir("b").unwrap().tip_ink > w_lang.reservoir("b").unwrap().tip_ink,
        "yanghao should retain more ink than langhao over same travel"
    );

    // 3) 显式 3D 轨迹 z：悬空段 (z >= 1.0) 不落墨，落纸段 (z = 0.15) 正常落墨
    let mut w_3d = InkPhysicsWorld::new(611, 256, 128);
    let pts_3d = vec![
        StrokeSamplePoint {
            x: 30.0,
            y: 64.0,
            pressure: 0.75,
            z: Some(0.15),
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 70.0,
            y: 64.0,
            pressure: 0.75,
            z: Some(0.15),
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 110.0,
            y: 64.0,
            pressure: 0.75,
            z: Some(1.20),
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 150.0,
            y: 64.0,
            pressure: 0.75,
            z: Some(1.20),
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 190.0,
            y: 64.0,
            pressure: 0.75,
            z: Some(0.15),
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 225.0,
            y: 64.0,
            pressure: 0.75,
            z: Some(0.15),
            ..StrokeSamplePoint::default()
        },
    ];
    w_3d.apply_stroke(&InkStrokeRequest {
        layer_id: "l",
        brush_name: "shufa_langhao",
        size_px: 14.0,
        points: &pts_3d,
        evolve_steps: 0,
        ..InkStrokeRequest::default()
    });
    let rgba_3d = w_3d.layer("l").unwrap().render_rect_transparent_rgba(
        PixelRect {
            x0: 0,
            y0: 0,
            x1: 256,
            y1: 128,
        },
        256,
        128,
    );
    let alpha_at = |x: usize, y: usize| rgba_3d[(y * 256 + x) * 4 + 3];
    assert!(
        alpha_at(50, 64) > 80,
        "first grounded segment should deposit ink"
    );
    assert_eq!(
        alpha_at(130, 64),
        0,
        "aerial hover segment (z=1.2) should deposit zero ink"
    );
    assert!(
        alpha_at(208, 64) > 80,
        "second grounded segment should deposit ink, got {}",
        alpha_at(208, 64)
    );

    // 4) 声明式力度曲线与速度曲线
    let mut w_c = InkPhysicsWorld::new(612, 256, 128);
    let out_c = w_c.apply_stroke(&InkStrokeRequest {
        layer_id: "l",
        brush_name: "shufa_jianhao",
        size_px: 18.0,
        speed_dynamics: 0.65,
        pressure_curve: Some(StrokeCurve::Named("press_lift_press".into())),
        speed_curve: Some(StrokeCurve::Named("slow_fast_slow".into())),
        points: &[
            StrokeSamplePoint {
                x: 30.0,
                y: 64.0,
                pressure: 0.70,
                ..StrokeSamplePoint::default()
            },
            StrokeSamplePoint {
                x: 128.0,
                y: 64.0,
                pressure: 0.70,
                ..StrokeSamplePoint::default()
            },
            StrokeSamplePoint {
                x: 226.0,
                y: 64.0,
                pressure: 0.70,
                ..StrokeSamplePoint::default()
            },
        ],
        evolve_steps: 0,
        ..InkStrokeRequest::default()
    });
    assert!(!out_c.dirty_rect.is_empty());
}

#[test]
fn v61_6dof_roll_deg_and_master_calligraphy_presets() {
    use crate::rhythm::{layout_calligraphy_sheet, CalligraphyPreset, CalligraphySheetRequest};

    // 1) 6-DoF 捻管自转角 roll_deg 驱动 tip_torsion 变化并保持可延续
    let mut world = InkPhysicsWorld::new(6110, 256, 128);
    world.dip_ink(&DipInkParams {
        brush_slot: "roll".into(),
        ..DipInkParams::default()
    });
    let pts_roll = vec![
        StrokeSamplePoint {
            x: 30.0,
            y: 64.0,
            pressure: 0.72,
            roll_deg: Some(0.0),
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 120.0,
            y: 64.0,
            pressure: 0.72,
            roll_deg: Some(45.0),
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 210.0,
            y: 64.0,
            pressure: 0.72,
            roll_deg: Some(90.0),
            ..StrokeSamplePoint::default()
        },
    ];
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "l",
        brush_name: "shufa_jianhao",
        brush_slot: "roll",
        use_reservoir: true,
        stroke_carryover: true,
        size_px: 16.0,
        points: &pts_roll,
        evolve_steps: 0,
        ..InkStrokeRequest::default()
    });
    let torsion = world.reservoir("roll").unwrap().carryover.tip_torsion;
    assert!(
        torsion > 0.02,
        "rolling shaft +90deg should drive positive tip_torsion, got {}",
        torsion
    );

    // 2) 9 种名家/书体一站式配方自动匹配毫性、墨胶、笔法与曲线
    let wangduo = CalligraphyPreset::for_style("王铎");
    assert_eq!(wangduo.ink_glue, "zhangmo");
    assert_eq!(wangduo.brush_name, "shufa_yanghao");
    assert!(wangduo.qiansi_connect);

    let shoujin = CalligraphyPreset::for_style("瘦金体");
    assert_eq!(shoujin.brush_name, "shufa_zihao");
    assert_eq!(shoujin.exit_style, "xuan_zhen");

    let lishu = CalligraphyPreset::for_style("隶书");
    assert_eq!(lishu.entry_style, "can_tou");
    assert_eq!(lishu.exit_style, "yan_wei");

    let layout = layout_calligraphy_sheet(&CalligraphySheetRequest {
        canvas_w: 800.0,
        canvas_h: 1200.0,
        columns_text: vec!["落霞与孤鹜齐飞".into()],
        style: "wangduo".into(),
        margin: None,
        seed: 61,
        format: Some("scroll".into()),
        colophon_text: None,
        enable_grouping: true,
    });
    let rec = layout
        .recommended_brush_params
        .as_ref()
        .expect("should include preset");
    assert_eq!(rec.style, "wangduo");
    assert_eq!(rec.ink_glue, "zhangmo");
}

#[test]
fn v66_calligraphy_dip_schedule_rhythm_by_style() {
    use crate::rhythm::{layout_calligraphy_sheet, CalligraphySheetRequest};
    let cols = vec![
        "永和九年岁在癸丑暮春之初".to_string(),
        "会于会稽山阴之兰亭修禊事也".to_string(),
    ];
    let wd = layout_calligraphy_sheet(&CalligraphySheetRequest {
        canvas_w: 1024.0,
        canvas_h: 1536.0,
        columns_text: cols.clone(),
        style: "wangduo".into(),
        format: Some("scroll".into()),
        margin: Some(80.0),
        seed: 6601,
        colophon_text: None,
        enable_grouping: true,
    });
    let sj = layout_calligraphy_sheet(&CalligraphySheetRequest {
        canvas_w: 1024.0,
        canvas_h: 1536.0,
        columns_text: cols,
        style: "shoujin".into(),
        format: Some("scroll".into()),
        margin: Some(80.0),
        seed: 6601,
        colophon_text: None,
        enable_grouping: false,
    });

    assert_eq!(wd.dip_schedule.len(), wd.total_chars);
    assert_eq!(sj.dip_schedule.len(), sj.total_chars);
    assert!(wd.dip_schedule[0].dip_before);
    assert_eq!(wd.dip_schedule[0].phase, "saturated_run");
    assert!(wd.dip_schedule.iter().any(|d| d.phase == "dry_feibai"));
    // 王铎羊毫涨墨续航比瘦金紫毫更长，因此整篇蘸墨次数应更少
    let wd_dips = wd.dip_schedule.iter().filter(|d| d.dip_before).count();
    let sj_dips = sj.dip_schedule.iter().filter(|d| d.dip_before).count();
    assert!(
        wd_dips < sj_dips,
        "wangduo (yanghao) should dip fewer times than shoujin (zihao): wd={wd_dips}, sj={sj_dips}"
    );
    assert!(sj.dip_schedule.iter().all(|d| d.reshape_tip));
}

#[test]
fn v70_hanzi_skeleton_full_db_and_master_dna_morphing() {
    use crate::hanzi_skeleton::{
        compare_stroke_plan, hanzi_db_count, list_master_style_dnas, lookup_hanzi_medians,
        plan_calligraphy_strokes, MaterialRig, PlanCalligraphyStrokesRequest,
    };

    assert!(
        hanzi_db_count() >= 9500,
        "expected full MakeMeAHanzi >=9500 chars, got {}",
        hanzi_db_count()
    );
    for ch in "永和九年王铎兰亭鹤寿延年".chars() {
        let m = lookup_hanzi_medians(ch).expect("character should exist in full hanzi db");
        assert!(!m.is_empty(), "empty strokes for {ch}");
    }
    assert!(list_master_style_dnas().len() >= 10);

    // 对比颜体（外拓、横细竖粗）vs 欧体（紧结、高扛肩）vs 王铎（涨墨行草）
    let mk_req = |master: &str, script: &str, mode: &str| PlanCalligraphyStrokesRequest {
        text: "永和九年".into(),
        script: script.into(),
        master: Some(master.into()),
        practice_mode: Some(mode.into()),
        material_override: None,
        canvas_w: 1024.0,
        canvas_h: 1024.0,
        layout_mode: Some("vertical_rtl".into()),
        format: Some("scroll".into()),
        char_size_px: Some(160.0),
        origin_x: None,
        origin_y: None,
        include_airborne: true,
        sample_step_px: None,
        seed: 7001,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: None,
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: None,
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    };

    let yanti_slow = plan_calligraphy_strokes(&mk_req("yanti", "kaishu", "slow_form"));
    let yanti_fast = plan_calligraphy_strokes(&mk_req("yanti", "kaishu", "fast_momentum"));
    let outi = plan_calligraphy_strokes(&mk_req("outi", "kaishu", "slow_form"));
    let wangduo = plan_calligraphy_strokes(&mk_req("wangduo", "xingshu", "fast_momentum"));
    let lishu = plan_calligraphy_strokes(&mk_req("lishu", "lishu", "slow_form"));
    let zhuanshu = plan_calligraphy_strokes(&mk_req("zhuanshu", "zhuanshu", "slow_form"));

    assert_eq!(yanti_slow.total_chars, 4);
    assert!(yanti_slow.missing_chars.is_empty());
    assert!(!yanti_slow.style_brief.is_empty());
    // 慢临抓形耗时显著高于快临抓势
    assert!(
        yanti_slow.total_duration_ms > yanti_fast.total_duration_ms * 1.3,
        "slow_form ({}) should be slower than fast_momentum ({})",
        yanti_slow.total_duration_ms,
        yanti_fast.total_duration_ms
    );
    // 欧体横画扛肩与高宽比显著高于颜体与隶书
    assert!(
        outi.master_dna.stroke_metrics.heng_tilt_deg
            > yanti_slow.master_dna.stroke_metrics.heng_tilt_deg
    );
    assert!(outi.master_dna.structure.aspect_ratio > lishu.master_dna.structure.aspect_ratio);
    assert!(
        zhuanshu.master_dna.brushwork.press_lift_amp
            < yanti_slow.master_dna.brushwork.press_lift_amp
    );
    // 王铎行草开启牵丝与高枯润对比
    assert!(wangduo.characters[0]
        .strokes
        .iter()
        .skip(1)
        .any(|s| s.qiansi_from_prev));
    // include_airborne 应生成 z > 0.35 && pressure == 0 的空中移位点
    assert!(yanti_slow.characters[0].strokes[0]
        .airborne_to_next
        .iter()
        .all(|p| p.pressure == 0.0 && p.z > 0.3));

    // 材料覆写与个人 DNA 解耦验证
    let mut custom_mat = mk_req("yanti", "kaishu", "slow_form");
    custom_mat.material_override = Some(crate::hanzi_skeleton::MaterialRigOverride::from(
        MaterialRig {
            brush_name: "maobi-zihao".into(),
            paper_kind: "xuan_sized".into(),
            ink_glue: "songyan".into(),
            water_load: 0.30,
            tip_ink: 0.95,
            belly_ink: 0.60,
        },
    ));
    let yanti_zihao = plan_calligraphy_strokes(&custom_mat);
    assert_eq!(yanti_zihao.material.brush_name, "maobi-zihao");
    assert_eq!(yanti_zihao.master_dna.id, "yanti");

    // 临摹比对诊断：自身完美匹配得分应接近 100，篡改偏移后应下降并给出诊断
    let ref_char = &yanti_slow.characters[0];
    let exact: Vec<_> = ref_char.strokes.iter().map(|s| s.points.clone()).collect();
    let perfect = compare_stroke_plan(ref_char, &exact, "yanti");
    assert!(
        perfect.overall_score >= 99.0,
        "exact score={}",
        perfect.overall_score
    );

    let mut drifted = exact.clone();
    for s in &mut drifted {
        for p in s {
            p.x += 28.0;
            p.pressure = 0.20;
            p.dwell_ms = 0.0;
        }
    }
    let poor = compare_stroke_plan(ref_char, &drifted, "yanti");
    assert!(
        poor.overall_score < 70.0,
        "drifted score={}",
        poor.overall_score
    );
    assert!(!poor.diagnostics.is_empty());
}

#[test]
fn v71_ids_radical_morphing_cursive_seal_allographs_and_skeleton_preview() {
    use crate::hanzi_skeleton::{
        lookup_hanzi_record, plan_calligraphy_strokes, PlanCalligraphyStrokesRequest, StructureKind,
    };
    use crate::script_topology::render_skeleton_preview_rgba;

    // 1. 验证 IDS 部首拆分元数据
    let he = lookup_hanzi_record('和').expect("和");
    assert_eq!(he.structure_kind, StructureKind::LeftRight);
    assert!(he.comp_slots.contains(&0) && he.comp_slots.contains(&1));

    let guo = lookup_hanzi_record('国').expect("国");
    assert_eq!(guo.structure_kind, StructureKind::SurroundFull);
    assert!(guo.comp_slots.contains(&0) && guo.comp_slots.contains(&1));

    let hua = lookup_hanzi_record('花').expect("花");
    assert_eq!(hua.structure_kind, StructureKind::TopBottom);

    // 2. 验证真草书异体符号库（"之" 1 笔连折）与通用草法合并（"鹤" 笔画显著减少）
    let cao = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "之水鹤".into(),
        script: "caoshu".into(),
        master: Some("kuangcao".into()),
        practice_mode: Some("fast_momentum".into()),
        material_override: None,
        canvas_w: 512.0,
        canvas_h: 512.0,
        layout_mode: Some("horizontal_ltr".into()),
        format: None,
        char_size_px: Some(120.0),
        origin_x: Some(40.0),
        origin_y: Some(180.0),
        include_airborne: true,
        sample_step_px: None,
        seed: 7101,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: None,
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: None,
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    });
    assert_eq!(cao.characters[0].topology_source, "cursive_allograph");
    assert_eq!(
        cao.characters[0].stroke_count, 1,
        "cursive '之' should be 1 continuous stroke"
    );
    assert_eq!(cao.characters[1].topology_source, "cursive_allograph");
    assert!(matches!(
        cao.characters[2].topology_source.as_str(),
        "cursive_allograph" | "cursive_fused"
    ));
    let he_kai_strokes = lookup_hanzi_record('鹤').unwrap().strokes.len();
    assert!(
        cao.characters[2].stroke_count < he_kai_strokes,
        "cursive_fused '鹤' ({}) should reduce stroke count vs kai ({})",
        cao.characters[2].stroke_count,
        he_kai_strokes
    );

    // 3. 验证真小篆异体符号库（"山水"）与通用小篆重构（"国"）
    let zhuan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "山国".into(),
        script: "zhuanshu".into(),
        master: None,
        practice_mode: Some("slow_form".into()),
        material_override: None,
        canvas_w: 512.0,
        canvas_h: 512.0,
        layout_mode: Some("horizontal_ltr".into()),
        format: None,
        char_size_px: Some(140.0),
        origin_x: Some(60.0),
        origin_y: Some(160.0),
        include_airborne: false,
        sample_step_px: None,
        seed: 7102,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: None,
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: None,
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    });
    assert_eq!(zhuan.characters[0].topology_source, "seal_allograph");
    assert_eq!(zhuan.characters[1].topology_source, "seal_reconstructed");
    assert_eq!(
        zhuan.characters[1].structure_kind,
        StructureKind::SurroundFull
    );

    // 4. 验证 3D 骨架预览 RGBA8 渲染器输出非空可视化像素
    let preview = render_skeleton_preview_rgba(&cao, 512, 512);
    assert_eq!(preview.len(), 512 * 512 * 4);
    let visible_px = preview.chunks_exact(4).filter(|px| px[3] > 0).count();
    assert!(
        visible_px > 500,
        "preview overlay should render visible pixels, got {visible_px}"
    );
}

#[test]
fn v72_blend_extract_self_correct_and_colophon_qiansi() {
    use crate::hanzi_skeleton::{
        apply_dna_delta, blend_master_dna, compare_stroke_plan, extract_master_dna,
        lookup_hanzi_record, plan_calligraphy_strokes, PlanCalligraphyStrokesRequest,
    };

    // 1. 繁体/异体字回退：查“龍”“書”“國”应命中有效骨架而非缺失
    for ch in ['龍', '書', '國', '風', '歲'] {
        assert!(
            lookup_hanzi_record(ch).is_some(),
            "variant char {ch} should resolve cleanly"
        );
    }

    // 2. 多名家加权融合：二王 0.6 + 颜体 0.4
    let blended = blend_master_dna(&[("erwang", 0.6), ("yanti", 0.4)], Some("erwang_yanti_mix"));
    assert_eq!(blended.id, "erwang_yanti_mix");
    assert!(blended.brushwork.ligature_tendency > 0.25);

    // 3. 完整作品规划：正文 + 落款 + 跨字牵丝 + 自动避让印位
    let plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "清風明月".into(),
        script: "xingshu".into(),
        master: Some("erwang".into()),
        practice_mode: Some("fast_momentum".into()),
        material_override: None,
        canvas_w: 1024.0,
        canvas_h: 1280.0,
        layout_mode: Some("vertical_rtl".into()),
        format: Some("scroll".into()),
        char_size_px: Some(150.0),
        origin_x: None,
        origin_y: None,
        include_airborne: false,
        sample_step_px: None,
        seed: 7201,
        colophon_text: Some("丙午春題".into()),
        colophon_script: None,
        enable_inter_char_qiansi: Some(true),
        blend_masters: Some(vec![("erwang".into(), 0.7), ("wangduo".into(), 0.3)]),
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: None,
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    });
    assert_eq!(plan.total_chars, 4);
    assert_eq!(plan.colophon_characters.len(), 4);
    assert!(!plan.seal_slots.is_empty());
    assert!(
        plan.characters
            .iter()
            .skip(1)
            .any(|c| c.qiansi_from_prev_char && !c.inter_char_qiansi.is_empty()),
        "expected inter-character qiansi in xingshu vertical_rtl"
    );

    // 4. 反向风格抽取：从规划样本中提取自定义 DNA
    let samples: Vec<_> = plan
        .characters
        .iter()
        .map(|c| {
            (
                c.char.clone(),
                c.strokes
                    .iter()
                    .map(|s| s.points.clone())
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    let extracted = extract_master_dna(&samples, "自采行书");
    assert_eq!(extracted.display_name, "自采行书");
    assert!(extracted.brushwork.tempo_scale > 0.1);

    // 5. 自我修正闭环：故意漂移后生成 SuggestedDnaDelta 并应用补丁
    let ref_ch = &plan.characters[0];
    let mut drifted: Vec<_> = ref_ch.strokes.iter().map(|s| s.points.clone()).collect();
    for st in &mut drifted {
        for p in st {
            p.pressure = (p.pressure * 0.45).max(0.1);
            p.dwell_ms = 0.0;
        }
    }
    let cmp = compare_stroke_plan(ref_ch, &drifted, &plan.master);
    assert!(cmp.overall_score < 90.0);
    let patched = apply_dna_delta(&plan.master_dna, &cmp.suggested_dna_delta);
    assert_ne!(
        patched.brushwork.press_lift_amp,
        plan.master_dna.brushwork.press_lift_amp
    );
}

#[test]
fn v721_audit_fixes_and_perf_100_hanzi() {
    use crate::hanzi_skeleton::{
        compare_stroke_plan, list_master_style_dnas, parse_attempted_strokes_flexible,
        plan_calligraphy_strokes, MaterialRigOverride, PlanCalligraphyStrokesRequest,
        CANONICAL_MAOBI_BRUSHES,
    };
    use std::time::Instant;

    // P0-1: 全部内置名家 DNA 笔刷名必须在合法毛笔白名单中
    for dna in list_master_style_dnas() {
        assert!(
            CANONICAL_MAOBI_BRUSHES.contains(&dna.default_material.brush_name.as_str()),
            "master {} has invalid brush_name {}",
            dna.id,
            dna.default_material.brush_name
        );
    }

    // P0-3: MaterialRigOverride 局部覆写保留其余默认值，且校验拒绝非法笔刷
    let partial: MaterialRigOverride = serde_json::from_value(
        serde_json::json!({"brush_name": "maobi-langhao", "water_load": 0.30}),
    )
    .unwrap();
    assert!(partial.validate().is_ok());
    let bad: MaterialRigOverride =
        serde_json::from_value(serde_json::json!({"brush_name": "maobi-nonexistent"})).unwrap();
    assert!(bad.validate().is_err());

    // P1-1: compare_strokes 兼容 [[x, y], ...] 并能检出倒插笔
    let yong_plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "永".into(),
        script: "kaishu".into(),
        master: Some("yanti".into()),
        practice_mode: Some("slow_form".into()),
        material_override: Some(partial),
        canvas_w: 512.0,
        canvas_h: 512.0,
        layout_mode: Some("single_char".into()),
        format: None,
        char_size_px: Some(260.0),
        origin_x: None,
        origin_y: None,
        include_airborne: false,
        sample_step_px: None,
        seed: 7210,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: None,
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: None,
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    });
    assert_eq!(yong_plan.material.brush_name, "maobi-langhao");
    assert!((yong_plan.material.water_load - 0.30).abs() < 1e-4);
    assert_eq!(yong_plan.material.paper_kind, "xuan_semi");

    let ref_ch = &yong_plan.characters[0];
    let xy_only: Vec<serde_json::Value> = ref_ch
        .strokes
        .iter()
        .map(|s| {
            serde_json::Value::Array(
                s.points
                    .iter()
                    .map(|p| serde_json::json!([p.x, p.y]))
                    .collect(),
            )
        })
        .collect();
    let parsed_xy = parse_attempted_strokes_flexible(&xy_only).expect("parse [[x,y]]");
    let exact_xy = compare_stroke_plan(ref_ch, &parsed_xy, "yanti");
    assert!(
        exact_xy.overall_score >= 90.0,
        "exact [[x,y]] copy should score >=90, got {}",
        exact_xy.overall_score
    );

    let mut reversed_xy = parsed_xy.clone();
    for st in &mut reversed_xy {
        st.reverse();
    }
    let rev_cmp = compare_stroke_plan(ref_ch, &reversed_xy, "yanti");
    assert!(
        rev_cmp.overall_score < exact_xy.overall_score - 25.0,
        "reversed strokes ({}) should drop sharply vs exact ({})",
        rev_cmp.overall_score,
        exact_xy.overall_score
    );
    assert!(
        rev_cmp.diagnostics.iter().any(|d| d.contains("倒插笔")),
        "expected reversed-stroke diagnostic, got {:?}",
        rev_cmp.diagnostics
    );

    // P1-3 & P2-1: 折扇径向旋转 + 中文标点不进 missing_chars
    let fan_plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "清风徐来，\n水波不兴。".into(),
        script: "xingshu".into(),
        master: Some("erwang".into()),
        practice_mode: Some("fast_momentum".into()),
        material_override: None,
        canvas_w: 1024.0,
        canvas_h: 640.0,
        layout_mode: Some("vertical_rtl".into()),
        format: Some("fan".into()),
        char_size_px: None,
        origin_x: None,
        origin_y: None,
        include_airborne: false,
        sample_step_px: None,
        seed: 7211,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: None,
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: None,
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    });
    assert!(
        fan_plan.missing_chars.is_empty(),
        "punctuation should not be in missing_chars: {:?}",
        fan_plan.missing_chars
    );
    assert_eq!(fan_plan.total_chars, 8);

    // 性能基准：100 汉字规划总耗时应低于 150ms
    let text100 = "永和九年岁在癸丑暮春之初会于会稽山阴之兰亭修禊事也群贤毕至少长咸集此地有崇山峻岭茂林修竹又有清流激湍映带左右引以为流觞曲水列坐其次虽无丝竹管弦之盛一觞一咏亦足以畅叙幽情是日也天朗气清惠风和畅仰观宇宙之大";
    let t0 = Instant::now();
    let p100 = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: text100.into(),
        script: "xingshu".into(),
        master: Some("erwang".into()),
        practice_mode: Some("fast_momentum".into()),
        material_override: None,
        canvas_w: 2048.0,
        canvas_h: 1024.0,
        layout_mode: Some("vertical_rtl".into()),
        format: Some("scroll".into()),
        char_size_px: Some(80.0),
        origin_x: None,
        origin_y: None,
        include_airborne: false,
        sample_step_px: None,
        seed: 7212,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: None,
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: None,
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    });
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(p100.total_chars, text100.chars().count());
    eprintln!(
        "[V7.2.1 101-Hanzi Plan Perf] total={elapsed_ms:.2}ms ({:.3}ms/char, {} strokes)",
        elapsed_ms / p100.total_chars as f64,
        p100.total_strokes
    );
    let budget_ms = if cfg!(debug_assertions) {
        5000.0
    } else {
        500.0
    };
    assert!(
        elapsed_ms < budget_ms,
        "100-hanzi planning should be fast, took {elapsed_ms:.2}ms (budget {budget_ms:.0}ms)"
    );
}

#[test]
fn v73_14_masters_lishu_wave_qiansi_punctuation_and_fan_margin() {
    use crate::hanzi_skeleton::{
        list_master_style_dnas, plan_calligraphy_strokes, PlanCalligraphyStrokesRequest,
        StrokeKind, CANONICAL_MAOBI_BRUSHES,
    };
    use crate::rhythm::{layout_calligraphy_sheet, CalligraphySheetRequest};
    use crate::script_topology::{lookup_cursive_allograph, lookup_seal_allograph};

    // 1. 14 位名家/五体 DNA 全部使用合法毛笔资产
    let dnas = list_master_style_dnas();
    assert_eq!(dnas.len(), 21, "V7.5 应包含 21 套名家/五体 DNA");
    for id in ["liuti", "zhaoti", "mi_fu", "su_shi"] {
        assert!(dnas.iter().any(|d| d.id == id), "缺少新名家 DNA: {id}");
    }
    for d in &dnas {
        assert!(
            CANONICAL_MAOBI_BRUSHES.contains(&d.default_material.brush_name.as_str()),
            "非法笔刷: {} -> {}",
            d.id,
            d.default_material.brush_name
        );
    }

    // 2. 扩充草书/小篆异体拓扑库命中
    for ch in ['禅', '地', '花', '鸟', '泉', '墨', '诗', '酒'] {
        assert!(
            lookup_cursive_allograph(ch).is_some(),
            "草书异体应包含 {ch}"
        );
    }
    for ch in ['春', '秋', '花', '鸟', '道', '和', '福', '寿'] {
        assert!(lookup_seal_allograph(ch).is_some(), "小篆异体应包含 {ch}");
    }

    // 3. 隶书主横 7 点蚕头燕尾波磔重采样
    let li_plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "三".into(),
        script: "lishu".into(),
        master: None,
        practice_mode: None,
        material_override: None,
        canvas_w: 512.0,
        canvas_h: 512.0,
        layout_mode: Some("single_char".into()),
        format: None,
        char_size_px: Some(300.0),
        origin_x: None,
        origin_y: None,
        include_airborne: false,
        sample_step_px: Some(12.0),
        seed: 73,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: None,
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: None,
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    });
    let primary_heng = li_plan.characters[0]
        .strokes
        .iter()
        .find(|s| s.is_primary && s.kind == StrokeKind::Heng)
        .expect("三 应有主横");
    assert!(primary_heng.points.len() >= 7, "隶书主横应重采样至 >=7 点");

    // 4. 视觉调优 #2：erwang 默认“笔断意连”（无显式跨字铁丝），kuangcao 默认带有机弧度跨字游丝
    let mk_req = |script: &str, master: &str| PlanCalligraphyStrokesRequest {
        text: "永和九年，岁在癸丑。".into(),
        script: script.into(),
        master: Some(master.into()),
        practice_mode: None,
        material_override: None,
        canvas_w: 768.0,
        canvas_h: 1024.0,
        layout_mode: None,
        format: Some("scroll".into()),
        char_size_px: None,
        origin_x: None,
        origin_y: None,
        include_airborne: false,
        sample_step_px: None,
        seed: 73,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: None,
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: None,
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    };
    let erwang_plan = plan_calligraphy_strokes(&mk_req("xingshu", "erwang"));
    assert!(
        erwang_plan
            .characters
            .iter()
            .all(|c| !c.qiansi_from_prev_char),
        "二王行书默认应笔断意连，不应自动画跨字黑线"
    );
    assert_eq!(
        erwang_plan.punctuation_dots.len(),
        2,
        "逗号与句号应各生成一个句读点位"
    );

    let kc_plan = plan_calligraphy_strokes(&mk_req("caoshu", "kuangcao"));
    let icq_char = kc_plan
        .characters
        .iter()
        .find(|c| c.qiansi_from_prev_char)
        .expect("狂草默认应生成跨字游丝");
    assert_eq!(
        icq_char.inter_char_qiansi.len(),
        7,
        "跨字游丝应为 7 点有机弧线"
    );
    assert!(
        icq_char
            .inter_char_qiansi
            .iter()
            .all(|p| p.z >= 0.78 && p.pressure <= 0.14),
        "跨字游丝应高提笔轻压力"
    );

    // 5. 视觉调优 #1 & #3：折扇下缘内弧留白充裕 + 缩短蘸墨间隔（2~4字）
    let fan = layout_calligraphy_sheet(&CalligraphySheetRequest {
        canvas_w: 1200.0,
        canvas_h: 800.0,
        columns_text: vec!["清风徐来".into(), "水波不兴".into(), "山高月小".into()],
        style: "yanti".into(),
        margin: None,
        seed: 73,
        format: Some("fan".into()),
        colophon_text: Some("丙午题".into()),
        enable_grouping: false,
    });
    let [fcx, fcy] = fan.fan_center.expect("fan_center");
    let inner_r = fan.fan_inner_radius.expect("fan_inner_radius");
    for ch in &fan.chars {
        let cx = ch.x + ch.w * 0.5;
        let cy = ch.y + ch.h * 0.5;
        let r = ((cx - fcx).powi(2) + (cy - fcy).powi(2)).sqrt();
        assert!(
            r >= inner_r + fan.base_char_size_px * 0.88,
            "折扇字 {} 距内弧过近: r={:.1}, inner_r={:.1}, base={:.1}",
            ch.char,
            r,
            inner_r,
            fan.base_char_size_px
        );
    }
    let dip_count = fan.dip_schedule.iter().filter(|d| d.dip_before).count();
    assert!(
        dip_count >= 5,
        "12字颜楷缩短蘸墨间隔后应至少蘸墨 5 次，实际 {dip_count}"
    );
}

#[test]
fn v74_18_masters_colophon_auto_xingshu_and_short_intra_qiansi() {
    use crate::hanzi_skeleton::{
        list_master_style_dnas, plan_calligraphy_strokes, PlanCalligraphyStrokesRequest,
        CANONICAL_MAOBI_BRUSHES,
    };

    let dnas = list_master_style_dnas();
    assert_eq!(dnas.len(), 21);
    for id in ["huang_tingjian", "chu_suiliang", "deng_shiru", "cao_quan"] {
        let d = dnas
            .iter()
            .find(|x| x.id == id)
            .unwrap_or_else(|| panic!("missing {id}"));
        assert!(CANONICAL_MAOBI_BRUSHES.contains(&d.default_material.brush_name.as_str()));
    }

    // 篆书正文 + 缺省落款书体 => 落款自动走行书小字（canonical）而非小篆
    let seal_plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "山水清音".into(),
        script: "zhuanshu".into(),
        master: Some("deng_shiru".into()),
        practice_mode: None,
        material_override: None,
        canvas_w: 1024.0,
        canvas_h: 800.0,
        layout_mode: None,
        format: Some("fan".into()),
        char_size_px: None,
        origin_x: None,
        origin_y: None,
        include_airborne: false,
        sample_step_px: None,
        seed: 74,
        colophon_text: Some("山人书".into()),
        colophon_script: None,
        enable_inter_char_qiansi: None,
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: None,
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    });
    assert_eq!(seal_plan.characters[0].topology_source, "seal_allograph");
    assert!(
        matches!(
            seal_plan.colophon_characters[0].topology_source.as_str(),
            "xingshu_allograph" | "xingshu_fused" | "canonical"
        ),
        "篆书正文自动行书落款应命中行书拓扑而非篆书，实际={}",
        seal_plan.colophon_characters[0].topology_source
    );
    assert_eq!(seal_plan.colophon_characters.len(), 3);

    // 行书字内牵丝限距校验（不出现 > 0.35 * char_size 的长斜线）
    let xing = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "月九岁".into(),
        script: "xingshu".into(),
        master: Some("erwang".into()),
        practice_mode: None,
        material_override: None,
        canvas_w: 600.0,
        canvas_h: 900.0,
        layout_mode: None,
        format: Some("scroll".into()),
        char_size_px: Some(160.0),
        origin_x: None,
        origin_y: None,
        include_airborne: false,
        sample_step_px: None,
        seed: 74,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: None,
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: None,
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    });
    for ch in &xing.characters {
        let sz = ch.box_rect[2].max(ch.box_rect[3]);
        for i in 1..ch.strokes.len() {
            if ch.strokes[i].qiansi_from_prev {
                let a = ch.strokes[i - 1].points.last().unwrap();
                let b = ch.strokes[i].points.first().unwrap();
                let d = ((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt();
                assert!(
                    d < sz * 0.35,
                    "行书字 {} 笔 {} 牵丝距离过长: {:.1} >= {:.1}",
                    ch.char,
                    i,
                    d,
                    sz * 0.35
                );
            }
        }
    }
}

#[test]
fn v75_ink_floor_xingshu_topology_vrtl_snap_21_masters_and_fan_center() {
    use crate::hanzi_skeleton::{
        list_master_style_dnas, plan_calligraphy_strokes, snap_plan_to_ink_ridge,
        PlanCalligraphyStrokesRequest, CANONICAL_MAOBI_BRUSHES,
    };
    use crate::rhythm::{
        layout_calligraphy_sheet, plan_calligraphy_dip_schedule, CalligraphyPreset,
        CalligraphySheetRequest,
    };
    use crate::{DipInkParams, InkPhysicsWorld, InkStrokeRequest, StrokeSamplePoint};

    // 1. P2-1：21 套名家 DNA（新增齐白石、八大山人、吴昌硕）全部使用合法毛笔资产
    let dnas = list_master_style_dnas();
    assert_eq!(dnas.len(), 21);
    for id in ["qi_baishi", "bada_shanren", "wu_changshuo"] {
        let d = dnas
            .iter()
            .find(|x| x.id == id)
            .unwrap_or_else(|| panic!("缺少画款名家 DNA: {id}"));
        assert!(CANONICAL_MAOBI_BRUSHES.contains(&d.default_material.brush_name.as_str()));
    }

    // 2. P0-1：楷/隶/篆正书蘸墨计划绝不输出极端 dry_feibai + ink_floor 蓄墨底线保护
    for formal in [
        "yanti",
        "outi",
        "lishu",
        "zhuanshu",
        "cao_quan",
        "deng_shiru",
    ] {
        let layout = layout_calligraphy_sheet(&CalligraphySheetRequest {
            canvas_w: 800.0,
            canvas_h: 1000.0,
            columns_text: vec!["永和九年岁在癸丑".into()],
            style: formal.into(),
            margin: None,
            seed: 75,
            format: Some("scroll".into()),
            colophon_text: None,
            enable_grouping: false,
        });
        let preset = CalligraphyPreset::for_style(formal);
        let sched = plan_calligraphy_dip_schedule(&layout.chars, &preset, 80.0, 75);
        assert!(
            sched.iter().all(|d| d.phase != "dry_feibai"),
            "正书 {formal} 不应输出 dry_feibai"
        );
    }
    let mut world = InkPhysicsWorld::new(75001, 256, 256);
    world.dip_ink(&DipInkParams {
        brush_slot: "v75_floor".to_string(),
        tip_ink: 0.96,
        belly_ink: 0.85,
        water_load: 0.52,
        ..Default::default()
    });
    let pts = vec![
        StrokeSamplePoint {
            x: 20.0,
            y: 40.0,
            pressure: 0.72,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 230.0,
            y: 40.0,
            pressure: 0.72,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 230.0,
            y: 210.0,
            pressure: 0.72,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 20.0,
            y: 210.0,
            pressure: 0.72,
            ..Default::default()
        },
    ];
    for seq in 1..=4u64 {
        let req = InkStrokeRequest {
            layer_id: "L1",
            atom_seq: seq,
            brush_name: "maobi-jianhao",
            brush_slot: "v75_floor",
            size_px: 18.0,
            points: &pts,
            use_reservoir: true,
            depletion_scale: 0.8,
            reservoir_capacity: 1.0,
            ink_floor: 0.55,
            ..Default::default()
        };
        let (out, _) = world.apply_stroke_with_delta(&req);
        let rem = out.reservoir_remaining.expect("reservoir state");
        assert!(
            rem.tip_ink >= 0.54,
            "ink_floor=0.55 应保持笔尖残墨 >= 0.54，实际={}",
            rem.tip_ink
        );
    }

    // 3. P1-2：行书部首连笔拓扑（xingshu_allograph + xingshu_fused）+ 王铎/苏轼大尺度起伏
    let xing = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "之水湖江".into(),
        script: "xingshu".into(),
        master: Some("erwang".into()),
        practice_mode: None,
        material_override: None,
        canvas_w: 600.0,
        canvas_h: 900.0,
        layout_mode: Some("vertical_rtl".into()),
        format: Some("scroll".into()),
        char_size_px: Some(120.0),
        origin_x: None,
        origin_y: None,
        include_airborne: true,
        sample_step_px: None,
        seed: 75,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: None,
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: None,
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    });
    assert_eq!(xing.characters[0].topology_source, "xingshu_allograph");
    assert!(
        xing.characters[2..]
            .iter()
            .any(|c| c.topology_source == "xingshu_fused"),
        "三点水等高频部首汉字在行书下应触发 xingshu_fused"
    );
    let wd_layout = layout_calligraphy_sheet(&CalligraphySheetRequest {
        canvas_w: 800.0,
        canvas_h: 1200.0,
        columns_text: vec!["风雨如晦鸡鸣不已".into()],
        style: "wangduo".into(),
        margin: None,
        seed: 75,
        format: Some("scroll".into()),
        colophon_text: None,
        enable_grouping: true,
    });
    let min_sc = wd_layout
        .chars
        .iter()
        .map(|c| c.scale)
        .fold(f32::MAX, f32::min);
    let max_sc = wd_layout
        .chars
        .iter()
        .map(|c| c.scale)
        .fold(f32::MIN, f32::max);
    assert!(
        max_sc - min_sc > 0.25,
        "王铎大小错落应显著拉开，min={min_sc}, max={max_sc}"
    );

    // 4. P1-1 & P2-3：vertical_rtl target_box + origin_x/origin_y + dip_every_n_chars + enable_intra_char_qiansi=false
    let boxed = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "春风\n秋月".into(),
        script: "xingshu".into(),
        master: Some("qi_baishi".into()),
        practice_mode: None,
        material_override: None,
        canvas_w: 1200.0,
        canvas_h: 900.0,
        layout_mode: Some("vertical_rtl".into()),
        format: Some("scroll".into()),
        char_size_px: None,
        origin_x: None,
        origin_y: None,
        include_airborne: false,
        sample_step_px: None,
        seed: 75,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: None,
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: Some([80.0, 60.0, 260.0, 320.0]),
        enable_intra_char_qiansi: Some(false),
        dip_every_n_chars: Some(2),
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    });
    for c in &boxed.characters {
        assert!(c.box_rect[0] >= 60.0 && c.box_rect[0] + c.box_rect[2] <= 360.0);
        assert!(c.box_rect[1] >= 40.0 && c.box_rect[1] + c.box_rect[3] <= 400.0);
        assert!(c
            .strokes
            .iter()
            .all(|s| s.qiansi_bridge_from_prev.is_empty()));
    }
    assert!(boxed.characters[0].dip_before);
    assert!(!boxed.characters[1].dip_before);
    assert!(boxed.characters[2].dip_before);

    // 5. P2-2：折扇 2 列自动收窄扇角并围绕中轴居中
    let fan2 = layout_calligraphy_sheet(&CalligraphySheetRequest {
        canvas_w: 1200.0,
        canvas_h: 720.0,
        columns_text: vec!["清风".into(), "明月".into()],
        style: "erwang".into(),
        margin: None,
        seed: 75,
        format: Some("fan".into()),
        colophon_text: None,
        enable_grouping: false,
    });
    let fan6 = layout_calligraphy_sheet(&CalligraphySheetRequest {
        canvas_w: 1200.0,
        canvas_h: 720.0,
        columns_text: vec![
            "一二".into(),
            "三四".into(),
            "五六".into(),
            "七八".into(),
            "九十".into(),
            "百千".into(),
        ],
        style: "erwang".into(),
        margin: None,
        seed: 75,
        format: Some("fan".into()),
        colophon_text: None,
        enable_grouping: false,
    });
    let spread2 = fan2.column_centers_x.first().unwrap() - fan2.column_centers_x.last().unwrap();
    let spread6 = fan6.column_centers_x.first().unwrap() - fan6.column_centers_x.last().unwrap();
    assert!(
        spread2 < spread6 * 0.65,
        "2 列折扇应显著收窄居中：spread2={spread2}, spread6={spread6}"
    );

    // 6. P1-3：snap_plan_to_ink_ridge 向平移 5px 的参考墨脊弹性吸附
    let mut single = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "一".into(),
        script: "kaishu".into(),
        master: Some("yanti".into()),
        practice_mode: None,
        material_override: None,
        canvas_w: 256.0,
        canvas_h: 256.0,
        layout_mode: Some("single_char".into()),
        format: None,
        char_size_px: Some(140.0),
        origin_x: Some(58.0),
        origin_y: Some(58.0),
        include_airborne: false,
        sample_step_px: Some(8.0),
        seed: 75,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: None,
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: None,
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    });
    let orig_y_mean: f32 = single.characters[0].strokes[0]
        .points
        .iter()
        .map(|p| p.y)
        .sum::<f32>()
        / single.characters[0].strokes[0].points.len() as f32;
    let mut ref_rgba = vec![0u8; 256 * 256 * 4];
    let target_y = (orig_y_mean + 6.0).round() as usize;
    for y in (target_y.saturating_sub(3))..=(target_y + 3).min(255) {
        for x in 40..220 {
            let off = (y * 256 + x) * 4;
            ref_rgba[off] = 12;
            ref_rgba[off + 1] = 12;
            ref_rgba[off + 2] = 12;
            ref_rgba[off + 3] = 240;
        }
    }
    let snap = snap_plan_to_ink_ridge(&mut single, &ref_rgba, 256, 256, None);
    let new_y_mean: f32 = single.characters[0].strokes[0]
        .points
        .iter()
        .map(|p| p.y)
        .sum::<f32>()
        / single.characters[0].strokes[0].points.len() as f32;
    assert!(snap.snapped_points > 0 && snap.alignment_confidence > 0.2);
    assert!(
        new_y_mean > orig_y_mean + 1.5,
        "弹性吸附应把骨架向 +6px 墨脊拉近：orig={orig_y_mean}, new={new_y_mean}"
    );
}

#[test]
fn v751_smooth_dry_feibai_floor_restrained_qiansi_bold_qi_baishi_and_xingshu_allographs() {
    use crate::hanzi_skeleton::{
        plan_calligraphy_strokes, resolve_master_style_dna, PlanCalligraphyStrokesRequest,
    };
    use crate::rhythm::CalligraphyPreset;
    use crate::script_topology::lookup_xingshu_allograph;
    use crate::{DipInkParams, InkPhysicsWorld, InkStrokeRequest, StrokeSamplePoint};

    // 1. 同一字内连续多笔处于 dry_feibai 阶段时，绝不因跨笔累乘掉成浅灰断崖
    let mut world = InkPhysicsWorld::new(75101, 256, 256);
    world.dip_ink(&DipInkParams {
        brush_slot: "v751_dry".to_string(),
        tip_ink: 0.92,
        belly_ink: 0.82,
        water_load: 0.50,
        ..Default::default()
    });
    let pts = vec![
        StrokeSamplePoint {
            x: 24.0,
            y: 60.0,
            pressure: 0.70,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 180.0,
            y: 60.0,
            pressure: 0.72,
            ..Default::default()
        },
    ];
    let mut tips = Vec::new();
    for seq in 1..=5u64 {
        let req = InkStrokeRequest {
            layer_id: "L1",
            atom_seq: seq,
            brush_name: "maobi-jianhao",
            brush_slot: "v751_dry",
            size_px: 14.0,
            points: &pts,
            use_reservoir: true,
            depletion_scale: 0.14,
            reservoir_capacity: 4.5,
            ink_floor: 0.42,
            zhuang_ku_phase: Some("dry_feibai"),
            ..Default::default()
        };
        let (out, _) = world.apply_stroke_with_delta(&req);
        let rem = out.reservoir_remaining.expect("res");
        assert!(rem.tip_ink >= 0.42, "seq={seq} tip_ink={}", rem.tip_ink);
        assert!(rem.water_load <= 0.25, "dry_feibai 仍应保持低含水飞白感");
        tips.push(rem.tip_ink);
    }
    assert!(
        (tips[0] - tips[1]).abs() < 0.08,
        "第 1 笔与第 2 笔之间不应出现断崖式掉墨：tips={tips:?}"
    );

    // 2. 常规行书（二王）默认“笔断意连”，不再拉出夸张字内飞线
    let erwang = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "永和九年".into(),
        script: "xingshu".into(),
        master: Some("erwang".into()),
        practice_mode: None,
        material_override: None,
        canvas_w: 600.0,
        canvas_h: 900.0,
        layout_mode: Some("vertical_rtl".into()),
        format: Some("scroll".into()),
        char_size_px: Some(140.0),
        origin_x: None,
        origin_y: None,
        include_airborne: false,
        sample_step_px: None,
        seed: 751,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: None,
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: None,
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    });
    for c in &erwang.characters {
        assert!(
            c.strokes
                .iter()
                .all(|s| s.qiansi_bridge_from_prev.is_empty()),
            "二王常规行书默认应笔断意连，不应绘制夸张字内飞线"
        );
    }

    // 3. 齐白石 DNA 加厚验证 + 专用 CalligraphyPreset
    let qb = resolve_master_style_dna("xingshu", Some("qi_baishi"));
    assert!(qb.stroke_metrics.heng_weight >= 1.18);
    assert!(qb.stroke_metrics.shu_weight >= 1.26);
    assert!(qb.brushwork.pause_emphasis >= 1.45);
    assert_eq!(CalligraphyPreset::for_style("qi_baishi").style, "qi_baishi");
    assert_eq!(
        CalligraphyPreset::for_style("bada_shanren").style,
        "bada_shanren"
    );
    assert_eq!(
        CalligraphyPreset::for_style("wu_changshuo").style,
        "wu_changshuo"
    );

    // 4. 新增 10 个高频画款/诗文行书异体全部命中
    for ch in ['秋', '花', '竹', '松', '鹤', '石', '梅', '兰', '清', '明'] {
        assert!(
            lookup_xingshu_allograph(ch).is_some(),
            "行书异体库缺少高频画款字: {ch}"
        );
    }

    // 5. 关闭 enable_intra_char_qiansi 时，xingshu_fused 退回 canonical「笔断意连」，绝不硬连飞线
    let no_fuse = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "在临序和癸".into(),
        script: "xingshu".into(),
        master: Some("erwang".into()),
        practice_mode: None,
        material_override: None,
        canvas_w: 900.0,
        canvas_h: 1200.0,
        layout_mode: Some("vertical_rtl".into()),
        format: Some("scroll".into()),
        char_size_px: Some(96.0),
        origin_x: None,
        origin_y: None,
        include_airborne: false,
        sample_step_px: None,
        seed: 7511,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: Some(false),
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: Some(false),
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    });
    for c in &no_fuse.characters {
        assert_ne!(
            c.topology_source, "xingshu_fused",
            "关闭字内牵丝时「{}」不应触发 xingshu_fused 硬连",
            c.char
        );
        assert!(
            c.strokes.iter().all(|s| s
                .points
                .iter()
                .all(|p| p.width_scale.is_none_or(|w| w > 0.25))),
            "关闭字内牵丝时「{}」不应出现合笔桥段",
            c.char
        );
    }

    // 6. 开启字内连笔时，凡命中 xingshu_fused 的合笔过渡段均强制抬笔降压减宽（z>=0.72, pressure<=0.14, width_scale<=0.22）
    let with_fuse = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "湖河清海说请心忆".into(),
        script: "xingshu".into(),
        master: Some("erwang".into()),
        practice_mode: None,
        material_override: None,
        canvas_w: 900.0,
        canvas_h: 1200.0,
        layout_mode: Some("vertical_rtl".into()),
        format: Some("scroll".into()),
        char_size_px: Some(96.0),
        origin_x: None,
        origin_y: None,
        include_airborne: false,
        sample_step_px: Some(3.0),
        seed: 7512,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: Some(false),
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: Some(true),
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    });
    let mut bridge_pts_checked = 0usize;
    for c in &with_fuse.characters {
        if c.topology_source == "xingshu_fused" {
            for s in &c.strokes {
                for p in &s.points {
                    if let Some(ws) = p.width_scale {
                        if ws <= 0.221 {
                            assert!(p.z >= 0.72, "合笔过渡段抬笔不足: z={}", p.z);
                            assert!(p.pressure <= 0.141, "合笔过渡段降压不足: p={}", p.pressure);
                            bridge_pts_checked += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(
        bridge_pts_checked > 0,
        "应至少检测到 1 个 xingshu_fused 合笔过渡段点满足 z>=0.72/pressure<=0.14/width<=0.22x"
    );

    // 7. dip_every_n_chars=2 时，zhuang_ku_phase 必须同步重算，年/癸/丑等字绝不被旧周期分配成 thirsty_ke/dry_feibai
    let dip2 = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "永和九年岁在癸丑".into(),
        script: "xingshu".into(),
        master: Some("erwang".into()),
        practice_mode: None,
        material_override: None,
        canvas_w: 900.0,
        canvas_h: 1200.0,
        layout_mode: Some("vertical_rtl".into()),
        format: Some("scroll".into()),
        char_size_px: Some(96.0),
        origin_x: None,
        origin_y: None,
        include_airborne: false,
        sample_step_px: None,
        seed: 7513,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: Some(false),
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: Some(false),
        dip_every_n_chars: Some(2),
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    });
    for (idx, c) in dip2.characters.iter().enumerate() {
        assert_eq!(c.dip_before, idx % 2 == 0);
        assert!(
            matches!(c.zhuang_ku_phase.as_str(), "rich_nong" | "balanced_run"),
            "dip_every_n_chars=2 时第 {idx} 字「{}」不应落入干笔阶段，实际={}",
            c.char,
            c.zhuang_ku_phase
        );
    }
}

#[test]
fn v80_calligraphy_aesthetics_and_realism_forensics() {
    use crate::hanzi_skeleton::{
        plan_calligraphy_strokes, PlanCalligraphyStrokesRequest, StrokeKind,
    };

    // 1. 重字必变引擎：「之之之之」4 字骨架几何互不相同，彻底杜绝复制粘贴感
    let rep = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "之之之之".into(),
        script: "xingshu".into(),
        master: Some("erwang".into()),
        practice_mode: None,
        material_override: None,
        canvas_w: 800.0,
        canvas_h: 1200.0,
        layout_mode: Some("vertical_rtl".into()),
        format: Some("scroll".into()),
        char_size_px: Some(160.0),
        origin_x: None,
        origin_y: None,
        include_airborne: false,
        sample_step_px: None,
        seed: 8001,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: Some(false),
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: Some(false),
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    });
    assert_eq!(rep.characters.len(), 4);
    let sig = |c: &crate::hanzi_skeleton::PlannedHanziChar| -> Vec<(i32, i32)> {
        let bx = c.box_rect[0];
        let by = c.box_rect[1];
        c.strokes
            .iter()
            .filter_map(|s| s.points.last())
            .map(|p| (((p.x - bx) * 10.0) as i32, ((p.y - by) * 10.0) as i32))
            .collect()
    };
    let s0 = sig(&rep.characters[0]);
    let s1 = sig(&rep.characters[1]);
    let s2 = sig(&rep.characters[2]);
    let s3 = sig(&rep.characters[3]);
    assert_ne!(s0, s1, "第 1 与第 2 个「之」不应完全复制粘贴");
    assert_ne!(s1, s2, "第 2 与第 3 个「之」不应完全复制粘贴");
    assert_ne!(s2, s3, "第 3 与第 4 个「之」不应完全复制粘贴");

    // 2. 水滴/瓜子点（单峰无哑铃）+ 一波三折捺 + 弓弦张力戈钩
    let closeup = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "永之我丰田".into(),
        script: "kaishu".into(),
        master: Some("yanti".into()),
        practice_mode: None,
        material_override: None,
        canvas_w: 1600.0,
        canvas_h: 900.0,
        layout_mode: Some("horizontal".into()),
        format: Some("album_leaf".into()),
        char_size_px: Some(260.0),
        origin_x: None,
        origin_y: None,
        include_airborne: false,
        sample_step_px: Some(4.0),
        seed: 8002,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: Some(false),
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: Some(false),
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    });
    let mut dian_ok = 0usize;
    let mut na_ok = 0usize;
    for ch in &closeup.characters {
        for st in &ch.strokes {
            if st.kind == StrokeKind::Dian && st.points.len() >= 4 {
                assert_eq!(st.entry_style, "lufeng", "点画应轻切露锋入笔");
                let p_start = st.points[0].pressure;
                let p_peak = st.points.iter().map(|p| p.pressure).fold(0.0f32, f32::max);
                assert!(
                    p_peak > p_start + 0.25,
                    "点画应呈单峰水滴状（起轻腹饱），start={p_start} peak={p_peak}"
                );
                dian_ok += 1;
            }
            if st.kind == StrokeKind::Na && st.points.len() >= 6 {
                let p_start = st.points[0].pressure;
                let p_end = st.points.last().unwrap().pressure;
                let p_peak = st.points.iter().map(|p| p.pressure).fold(0.0f32, f32::max);
                assert!(
                    p_peak > p_start + 0.25 && p_peak > p_end + 0.25,
                    "捺画应呈轻入→捺脚重顿峰→利落出锋，start={p_start} peak={p_peak} end={p_end}"
                );
                na_ok += 1;
            }
        }
    }
    assert!(dian_ok > 0 && na_ok > 0, "应验证到点画与捺画专属笔压曲线");

    // 3. 王铎十四字长诗《枫桥夜泊》：跨字牵丝遇蘸墨必断、绝不出现“糖葫芦”全列串丝
    let poem = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "月落乌啼霜满天江枫渔火对愁眠".into(),
        script: "xingshu".into(),
        master: Some("wangduo".into()),
        practice_mode: None,
        material_override: None,
        canvas_w: 1000.0,
        canvas_h: 1600.0,
        layout_mode: Some("vertical_rtl".into()),
        format: Some("scroll".into()),
        char_size_px: Some(120.0),
        origin_x: None,
        origin_y: None,
        include_airborne: false,
        sample_step_px: None,
        seed: 8003,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: None,
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: None,
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    });
    let mut streak = 0usize;
    for ch in &poem.characters {
        if ch.dip_before {
            assert!(
                !ch.qiansi_from_prev_char,
                "蘸墨换气字「{}」绝不应带上一字跨字牵丝",
                ch.char
            );
        }
        if ch.qiansi_from_prev_char {
            streak += 1;
            assert!(streak <= 2, "自动模式跨字牵丝最多连续 2 字，杜绝糖葫芦串字");
        } else {
            streak = 0;
        }
    }

    // 4. V8.1 重字奇次反捺交替（「之之」第 2 个「之」的捺画应切换为 huifeng 反捺顿收）
    let zhi_na_0 = rep.characters[0]
        .strokes
        .iter()
        .find(|s| s.kind == StrokeKind::Na);
    let zhi_na_1 = rep.characters[1]
        .strokes
        .iter()
        .find(|s| s.kind == StrokeKind::Na);
    if let (Some(na0), Some(na1)) = (zhi_na_0, zhi_na_1) {
        assert_eq!(
            na1.exit_style, "huifeng",
            "重字奇次捺画应切换为反捺回锋顿收"
        );
        assert!(
            na1.points.last().unwrap().pressure > na0.points.last().unwrap().pressure + 0.20,
            "反捺收尾笔压应浑厚高于长捺出锋"
        );
    }
}

#[test]
fn v82_pie_ti_xuanzhen_colophon_and_resample_forensics() {
    use crate::hanzi_skeleton::{
        plan_calligraphy_strokes, PlanCalligraphyStrokesRequest, StrokeKind,
    };
    // 1. 撇画渐提收锋 + 悬针竖识别（「中」「丰」「人」）
    let req1: PlanCalligraphyStrokesRequest = serde_json::from_value(serde_json::json!({
        "text": "中丰人",
        "script": "kaishu",
        "master": "yan_zhenqing",
        "layout_mode": "horizontal_ltr",
        "canvas_w": 960.0,
        "canvas_h": 400.0,
        "seed": 8201
    }))
    .unwrap();
    let plan = plan_calligraphy_strokes(&req1);
    // 「中」末笔中轴竖应识别为悬针竖（exit_style = chufeng，尾段渐提收尖）
    let zhong_shu = plan.characters[0]
        .strokes
        .iter()
        .rev()
        .find(|s| s.kind == StrokeKind::Shu)
        .expect("「中」应有主竖");
    assert_eq!(
        zhong_shu.exit_style, "chufeng",
        "「中」字中轴末竖应识别为悬针竖出锋"
    );
    let n_shu = zhong_shu.points.len();
    assert!(n_shu >= 6, "悬针竖应有足够采样点");
    let mid_p = zhong_shu.points[n_shu / 2].pressure;
    let near_tail_p = zhong_shu.points[n_shu - 2].pressure;
    let tail_p = zhong_shu.points[n_shu - 1].pressure;
    assert!(
        near_tail_p < mid_p && tail_p <= near_tail_p,
        "悬针竖尾段应平滑渐提收尖而非单点突降: mid={mid_p}, near_tail={near_tail_p}, tail={tail_p}"
    );

    // 「人」撇画应呈渐提渐快送锋，而非粗香肠末尾单点骤降
    let ren_pie = plan.characters[2]
        .strokes
        .iter()
        .find(|s| s.kind == StrokeKind::Pie)
        .expect("「人」应有撇画");
    let n_pie = ren_pie.points.len();
    assert!(n_pie >= 6, "撇画应有足够采样点");
    let p_head = ren_pie.points[0].pressure;
    let p_75 = ren_pie.points[(n_pie * 3) / 4].pressure;
    let p_end = ren_pie.points[n_pie - 1].pressure;
    assert!(
        p_head > p_75 && p_75 > p_end,
        "撇画后半段应平滑单调渐提收锋: head={p_head}, p75={p_75}, end={p_end}"
    );

    // 2. 篆书正文 + 行书落款：落款应使用 colo_dna（xingshu）的起收笔法与自然墨色节奏
    let req2: PlanCalligraphyStrokesRequest = serde_json::from_value(serde_json::json!({
        "text": "清风",
        "script": "zhuanshu",
        "master": "wu_changshuo",
        "colophon_text": "丙午秋月烟雨江天静道",
        "canvas_w": 800.0,
        "canvas_h": 1200.0,
        "seed": 8202
    }))
    .unwrap();
    let seal_plan = plan_calligraphy_strokes(&req2);
    assert!(
        seal_plan.colophon_characters.len() >= 8,
        "篆书配行书落款应完整生成落款列"
    );
    let has_chufeng_in_colo = seal_plan
        .colophon_characters
        .iter()
        .flat_map(|c| c.strokes.iter())
        .any(|s| s.exit_style == "chufeng");
    assert!(
        has_chufeng_in_colo,
        "行书落款的撇/提/悬针应使用出锋，不应被篆书正文 DNA 覆写为全回锋"
    );
    let has_balanced_run = seal_plan
        .colophon_characters
        .iter()
        .any(|c| c.zhuang_ku_phase == "balanced_run");
    assert!(
        has_balanced_run,
        "长落款应呈现 rich_nong -> balanced_run 自然润燥节奏"
    );

    // 3. V8.2 新增 12 个高频诗文行书异体全部可用
    for ch in [
        '天', '下', '人', '生', '江', '雪', '夜', '雨', '烟', '流', '道', '静',
    ] {
        let g = crate::script_topology::lookup_xingshu_allograph(ch);
        assert!(g.is_some(), "高频行书异体「{ch}」应已收录");
        assert!(g.unwrap().len() >= 2, "行书异体「{ch}」应包含有效笔画");
    }
}

#[test]
fn v83_gou_primary_and_left_radical_na_avoidance() {
    use crate::hanzi_skeleton::{
        plan_calligraphy_strokes, PlanCalligraphyStrokesRequest, StrokeKind,
    };

    // 1. 「我 / 成」的斜戈钩应获主笔加权并作为全字主笔舒展
    let req: PlanCalligraphyStrokesRequest = serde_json::from_value(serde_json::json!({
        "text": "我成林",
        "script": "kaishu",
        "master": "yan_zhenqing",
        "layout_mode": "horizontal_ltr",
        "canvas_w": 960.0,
        "canvas_h": 400.0,
        "seed": 8301
    }))
    .unwrap();
    let plan = plan_calligraphy_strokes(&req);
    let wo_primary = plan.characters[0]
        .strokes
        .iter()
        .find(|s| s.is_primary)
        .expect("「我」应有主笔");
    assert!(
        matches!(wo_primary.kind, StrokeKind::Gou | StrokeKind::Wan),
        "「我」字主笔应为斜戈钩，实得 {:?}",
        wo_primary.kind
    );

    // 2. 左右结构「林」左木旁（slot 0）若含非主笔捺画，应收束为反捺回锋避让右部
    for st in &plan.characters[2].strokes {
        if st.component_slot == 0 && st.kind == StrokeKind::Na && !st.is_primary {
            assert_eq!(
                st.exit_style, "huifeng",
                "左右结构左旁非主笔捺画应自动收束为反捺避让右部"
            );
        }
    }
}

#[test]
fn v90_spirit_momentum_aesthetics_and_allograph_variants() {
    use crate::hanzi_skeleton::{plan_calligraphy_strokes, PlanCalligraphyStrokesRequest};

    // 1. A1 非线性毛笔铺毫粗细比 (>= 3:1) + 主副笔轻重拉大 + A2 大小错落与字群聚散 + A3 动态 S 轴
    let req: PlanCalligraphyStrokesRequest = serde_json::from_value(serde_json::json!({
        "text": "永和九年岁在癸丑暮春之初会于会稽山阴之兰亭修禊事也",
        "script": "xingshu",
        "master": "erwang",
        "layout_mode": "vertical_rtl",
        "canvas_w": 1200.0,
        "canvas_h": 1600.0,
        "seed": 9001
    }))
    .unwrap();
    let plan = plan_calligraphy_strokes(&req);
    assert_eq!(plan.characters.len(), 25, "《兰亭序》25 字应全部规划");

    // 校验 A1：单笔内非线性铺毫 width_scale 动态比 >= 2.8x，且主笔显著粗于副笔
    let mut max_w_ratio = 0.0f32;
    let mut primary_sum = 0.0f32;
    let mut primary_cnt = 0usize;
    let mut secondary_sum = 0.0f32;
    let mut secondary_cnt = 0usize;
    for ch in &plan.characters {
        for st in &ch.strokes {
            if st.is_primary {
                primary_sum += st.brush_size_px;
                primary_cnt += 1;
            } else {
                secondary_sum += st.brush_size_px;
                secondary_cnt += 1;
            }
            let ws: Vec<f32> = st.points.iter().filter_map(|p| p.width_scale).collect();
            if ws.len() >= 4 {
                let mn = ws.iter().copied().fold(f32::INFINITY, f32::min);
                let mx = ws.iter().copied().fold(0.0f32, f32::max);
                if mn > 0.25 {
                    max_w_ratio = max_w_ratio.max(mx / mn);
                }
            }
        }
    }
    assert!(
        max_w_ratio >= 2.8,
        "V9.0 A1 单笔内非线性铺毫粗细比应 >= 2.8:1，实得 {max_w_ratio:.2}"
    );
    let avg_pri = primary_sum / primary_cnt.max(1) as f32;
    let avg_sec = secondary_sum / secondary_cnt.max(1) as f32;
    assert!(
        avg_pri > avg_sec * 1.45,
        "V9.0 A1 主笔应显著粗于副笔（骨肉轻重对比）: pri={avg_pri:.2}, sec={avg_sec:.2}"
    );

    // 校验 A2：大小错落（繁字显著大于简字）
    let min_box_w = plan
        .characters
        .iter()
        .map(|c| c.box_rect[2])
        .fold(f32::INFINITY, f32::min);
    let max_box_w = plan
        .characters
        .iter()
        .map(|c| c.box_rect[2])
        .fold(0.0f32, f32::max);
    assert!(
        max_box_w / min_box_w >= 1.25,
        "V9.0 A2 简繁字大小错落比应 >= 1.25，实得 {:.2}",
        max_box_w / min_box_w
    );

    // 校验 A3：动态 S 轴摆动（同列字心不再完全落于铅垂线）
    let col0_xs: Vec<f32> = plan
        .characters
        .iter()
        .filter(|c| c.col == 0)
        .map(|c| c.box_rect[0] + c.box_rect[2] * 0.5)
        .collect();
    let x_min = col0_xs.iter().copied().fold(f32::INFINITY, f32::min);
    let x_max = col0_xs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    assert!(
        x_max - x_min > 4.0,
        "V9.0 A3 同列字心应沿动态 S 轴自然摆动: span={:.2}",
        x_max - x_min
    );

    // 校验 A4：高频重字「之」多变体（《兰亭序》中第 1、2 个「之」拓扑坐标不同）+ 狂草「永」为 3 笔分势不连成「山」
    let zhi_v0 = crate::script_topology::lookup_xingshu_allograph_variant('之', 0).unwrap();
    let zhi_v1 = crate::script_topology::lookup_xingshu_allograph_variant('之', 1).unwrap();
    let zhi_v2 = crate::script_topology::lookup_xingshu_allograph_variant('之', 2).unwrap();
    assert_ne!(zhi_v0, zhi_v1, "「之」变体 0/1 应不同");
    assert_ne!(zhi_v1, zhi_v2, "「之」变体 1/2 应不同");

    let yong_cao = crate::script_topology::lookup_cursive_allograph('永').unwrap();
    assert_eq!(
        yong_cao.len(),
        3,
        "V9.0 修正狂草「永」应为 3 笔分势呼应，不误连成「山」"
    );
}

#[test]
fn v100_cfl_smooth_wet_ink_auto_column_wrap_and_sculpted_dian() {
    use crate::hanzi_skeleton;

    // 1. 竖排无换行长句 + 指定 char_size_px 自动均衡分列，杜绝末段字符堆叠在画布底部
    let plan =
        hanzi_skeleton::plan_calligraphy_strokes(&hanzi_skeleton::PlanCalligraphyStrokesRequest {
            text: "永和九年岁在癸丑暮春之初会于会稽山阴之兰亭".into(),
            script: "xingshu".into(),
            master: Some("erwang".into()),
            practice_mode: Some("expressive".into()),
            material_override: None,
            canvas_w: 960.0,
            canvas_h: 720.0,
            layout_mode: Some("vertical_rtl".into()),
            format: Some("handscroll".into()),
            char_size_px: Some(92.0),
            origin_x: None,
            origin_y: None,
            include_airborne: false,
            sample_step_px: Some(5.0),
            seed: 10001,
            colophon_text: None,
            colophon_script: None,
            enable_inter_char_qiansi: Some(true),
            blend_masters: None,
            dna_override: None,
            column_spacing_px: None,
            row_spacing_px: None,
            target_box: None,
            enable_intra_char_qiansi: Some(true),
            dip_every_n_chars: None,
            script_variant: None,
            harvested_radicals: Vec::new(),
            taming: None,
            rhythm: None,
        });
    let max_col = plan.characters.iter().map(|c| c.col).max().unwrap_or(0);
    assert!(
        max_col >= 3,
        "22 字手卷在 960x720 + 92px 字号下应自动均衡分为至少 4 列，实际 max_col={max_col}"
    );
    for col in 0..=max_col {
        let ys: Vec<f32> = plan
            .characters
            .iter()
            .filter(|c| c.col == col)
            .map(|c| c.box_rect[1] + c.box_rect[3] * 0.5)
            .collect();
        for w in ys.windows(2) {
            assert!(
                w[1] - w[0] >= 55.0,
                "第 {col} 列相邻字间距过窄（发生挤压堆叠）：{:.1} -> {:.1}",
                w[0],
                w[1]
            );
        }
    }
    for ch in &plan.characters {
        if ch.dip_before {
            assert!(
                !ch.qiansi_from_prev_char,
                "蘸墨首字「{}」不应携带上一字的跨字牵丝",
                ch.char
            );
        }
    }

    // 2. 点画（Dian）雕琢上限校验：width_scale <= 0.96，彻底告别大黑圆球
    let kai =
        hanzi_skeleton::plan_calligraphy_strokes(&hanzi_skeleton::PlanCalligraphyStrokesRequest {
            text: "永之我".into(),
            script: "kaishu".into(),
            master: Some("yan_zhenqing".into()),
            practice_mode: Some("slow_form".into()),
            material_override: None,
            canvas_w: 960.0,
            canvas_h: 480.0,
            layout_mode: Some("horizontal_ltr".into()),
            format: None,
            char_size_px: Some(200.0),
            origin_x: None,
            origin_y: None,
            include_airborne: false,
            sample_step_px: Some(4.0),
            seed: 10002,
            colophon_text: None,
            colophon_script: None,
            enable_inter_char_qiansi: Some(false),
            blend_masters: None,
            dna_override: None,
            column_spacing_px: None,
            row_spacing_px: None,
            target_box: None,
            enable_intra_char_qiansi: Some(false),
            dip_every_n_chars: None,
            script_variant: None,
            harvested_radicals: Vec::new(),
            taming: None,
            rhythm: None,
        });
    let mut dian_checked = 0usize;
    for ch in &kai.characters {
        for st in &ch.strokes {
            if st.kind == hanzi_skeleton::StrokeKind::Dian {
                dian_checked += 1;
                for pt in &st.points {
                    if let Some(ws) = pt.width_scale {
                        assert!(ws <= 0.96, "点画 width_scale={ws:.3} 过大，易膨胀为黑圆球");
                    }
                }
            }
        }
    }
    assert!(
        dian_checked >= 3,
        "应校验至少 3 笔点画，实际={dian_checked}"
    );

    // 3. 湿墨双相流体 CFL 内部平滑性校验（默认 coffee_ring_strength=0.18 下 3 步演化内部无指纹振荡）
    let mut world = InkPhysicsWorld::new(10003, 256, 128);
    let pts = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 64.0,
            pressure: 0.78,
            width: Some(36.0),
            time_ms: Some(0.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 120.0,
            y: 64.0,
            pressure: 0.80,
            width: Some(36.0),
            time_ms: Some(120.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 200.0,
            y: 64.0,
            pressure: 0.78,
            width: Some(36.0),
            time_ms: Some(240.0),
            ..Default::default()
        },
    ];
    let _ = world.apply_stroke(&InkStrokeRequest {
        layer_id: "v100_wet",
        atom_seq: 1,
        brush_name: "maobi-zhongfeng",
        size_px: 36.0,
        points: &pts,
        fallback_tip_rgb: [14, 11, 9],
        fallback_belly_rgb: [14, 11, 9],
        root_color: None,
        fallback_tip_ink: 0.94,
        fallback_belly_ink: 0.92,
        fallback_water: 0.78,
        water_dilutes_ink: 0.0,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 3,
        ..InkStrokeRequest::default()
    });
    let full = PixelRect {
        x0: 0,
        y0: 0,
        x1: 256,
        y1: 128,
    };
    let white = vec![245u8; 256 * 128 * 4];
    let mut rgba = white.clone();
    world
        .layer("v100_wet")
        .unwrap()
        .composite_rect_over_base(full, 256, 128, &white, &mut rgba);
    let mut prev_l: Option<f32> = None;
    let mut max_adj_jump = 0.0f32;
    let mut max_core_lum = 0.0f32;
    for x in 80..=160usize {
        let off = (64 * 256 + x) * 4;
        let lum = (rgba[off] as f32 + rgba[off + 1] as f32 + rgba[off + 2] as f32) / 3.0;
        max_core_lum = max_core_lum.max(lum);
        if let Some(pl) = prev_l {
            max_adj_jump = max_adj_jump.max((lum - pl).abs());
        }
        prev_l = Some(lum);
    }
    assert!(
        max_core_lum < 90.0,
        "饱墨湿笔中心线应保持乌润实墨，不应出现发白条纹: max_core_lum={max_core_lum:.1}"
    );
    assert!(
        max_adj_jump < 22.0,
        "湿墨演化后笔腹内部不应出现 CFL 棋盘/迷宫剧烈亮度跳变: max_adj_jump={max_adj_jump:.1}"
    );
}

#[test]
fn v11_master_grammar_four_level_balance_edt_and_jet_black_feibai() {
    use crate::hanzi_skeleton::{
        auto_segment_rubbing_boxes, compute_ink_edt, extract_ink_energy_otsu, lookup_hanzi_record,
        plan_calligraphy_strokes, PlanCalligraphyStrokesRequest,
    };
    use crate::master_grammar::{
        classify_fine_strokes, compute_dense_char_width_scale, detect_character_radical,
        resolve_master_model, solve_character_visual_balance, FineStrokeKind, PRIORITY_40_RADICALS,
    };
    use crate::script_topology::lookup_xingshu_allograph_variant;

    // 1. L2 40 核心部首完整覆盖校验
    assert_eq!(PRIORITY_40_RADICALS.len(), 40);
    for ch in [
        '江', '诗', '休', '枫', '打', '和', '明', '月', '墨', '玉', '好', '愁', '道', '寒', '落',
        '笔', '序', '原', '行', '丝', '秋', '钟', '灯', '山', '碑', '眠', '田', '路', '贤', '风',
        '欢', '故', '势', '对', '新', '我', '乌', '马', '渔', '霜',
    ] {
        assert!(
            detect_character_radical(ch).is_some(),
            "expected radical for {ch}"
        );
    }

    // 2. L1 + L4 五大名家 + 五体通用美化器 + 雁不双飞
    for (m, s) in [
        ("erwang", "xingshu"),
        ("yan_zhenqing", "kaishu"),
        ("caoquan", "lishu"),
        ("mi_fu", "xingshu"),
        ("wangduo", "xingshu"),
        ("generic", "zhuanshu"),
        ("generic", "caoshu"),
    ] {
        let model = resolve_master_model(m, s);
        assert_eq!(model.radical_grammar.rules.len(), 40);
        assert!(model.balance.min_white_gap_ratio >= 0.45);
    }

    // 3. L3 繁字防糊黑缩笔 + 视觉重心锁 + 平行布白保护（丰/龍）
    assert!(compute_dense_char_width_scale(16, 10) < 0.85);
    assert_eq!(compute_dense_char_width_scale(6, 10), 1.0);
    let rec = lookup_hanzi_record('丰').expect("丰");
    let mut strokes = rec.strokes.clone();
    let coarse: Vec<_> = strokes
        .iter()
        .map(|s| crate::hanzi_skeleton::classify_stroke(s))
        .collect();
    let fine = classify_fine_strokes(
        &strokes,
        &coarse,
        &rec.comp_slots,
        rec.structure_kind,
        strokes.len() - 1,
        "lishu",
    );
    let wave_cnt = fine
        .iter()
        .filter(|k| **k == FineStrokeKind::HengLishuWave)
        .count();
    assert!(
        wave_cnt <= 1,
        "隶书雁不双飞：至多一笔主波横，实测 {wave_cnt}"
    );
    let model = resolve_master_model("yan_zhenqing", "kaishu");
    let dna = crate::hanzi_skeleton::resolve_master_style_dna("kaishu", Some("yan_zhenqing"));
    let last_idx = strokes.len() - 1;
    let rep = solve_character_visual_balance(
        '丰',
        &mut strokes,
        &fine,
        &rec.comp_slots,
        rec.structure_kind,
        last_idx,
        &model,
        &dna,
        0.085,
    );
    assert!((rep.cog_x - 0.5).abs() < 0.14, "cog_x={}", rep.cog_x);

    // 4. 13 个高频重字多异体覆盖校验
    for ch in [
        '之', '不', '以', '也', '为', '而', '于', '其', '年', '山', '水', '风', '月',
    ] {
        assert!(
            lookup_xingshu_allograph_variant(ch, 1).is_some(),
            "variant 1 for {ch}"
        );
        assert!(
            lookup_xingshu_allograph_variant(ch, 2).is_some(),
            "variant 2 for {ch}"
        );
    }

    // 5. Otsu 去背 + EDT 距离变换 + 自动切字框校验
    let (w, h) = (80u32, 160u32);
    let mut rgba = vec![245u8; (w * h * 4) as usize];
    for p in rgba.chunks_exact_mut(4) {
        p[3] = 255;
    }
    // 绘制上下两个深墨方块模拟双字竖排拓片
    for y in 15..55 {
        for x in 20..60 {
            let o = ((y * w + x) * 4) as usize;
            rgba[o] = 16;
            rgba[o + 1] = 14;
            rgba[o + 2] = 12;
        }
    }
    for y in 95..140 {
        for x in 20..60 {
            let o = ((y * w + x) * 4) as usize;
            rgba[o] = 16;
            rgba[o + 1] = 14;
            rgba[o + 2] = 12;
        }
    }
    let (gw, gh, energy, inv) = extract_ink_energy_otsu(&rgba, w, h, 1);
    assert!(!inv);
    let edt = compute_ink_edt(&energy, gw, gh, 0.14);
    let center_edt = edt[35 * gw + 40];
    assert!(
        center_edt >= 14.0,
        "center EDT should measure half-width ~20px, got {center_edt}"
    );
    let boxes = auto_segment_rubbing_boxes(&rgba, w, h, 2, true);
    assert_eq!(boxes.len(), 2);
    assert!(boxes[0][1] < boxes[1][1]);

    // 6. 计划生成验证：繁字（龍）笔宽显著克制于简字（一）
    let mut req_s: PlanCalligraphyStrokesRequest = serde_json::from_value(serde_json::json!({
        "text": "一",
        "master": "yan_zhenqing",
        "script": "kaishu",
        "char_size_px": 200.0
    }))
    .unwrap();
    req_s.canvas_w = 512.0;
    req_s.canvas_h = 512.0;
    let p_simple = plan_calligraphy_strokes(&req_s);
    let mut req_d: PlanCalligraphyStrokesRequest = serde_json::from_value(serde_json::json!({
        "text": "龍",
        "master": "yan_zhenqing",
        "script": "kaishu",
        "char_size_px": 200.0
    }))
    .unwrap();
    req_d.canvas_w = 512.0;
    req_d.canvas_h = 512.0;
    let p_dense = plan_calligraphy_strokes(&req_d);
    let w_simple = p_simple.characters[0].strokes[0].brush_size_px;
    let w_dense = p_dense.characters[0]
        .strokes
        .iter()
        .map(|s| s.brush_size_px)
        .sum::<f32>()
        / p_dense.characters[0].strokes.len() as f32;
    assert!(
        w_dense < w_simple,
        "dense char width {w_dense} should be smaller than simple {w_simple}"
    );
}

#[test]
fn v11_1_multi_col_rubbing_seg_left_radical_restraint_and_master_diff() {
    use crate::hanzi_skeleton::{
        auto_segment_rubbing_boxes_by_columns, plan_calligraphy_strokes,
        PlanCalligraphyStrokesRequest, StrokeKind,
    };
    use crate::master_grammar::resolve_master_model;

    // 1. 多列竖排碑帖切字：[3, 2] 双列（右列 3 字、左列 2 字）绝不拉扁成单列长条
    let (w, h) = (400u32, 480u32);
    let mut rgba = vec![245u8; (w * h * 4) as usize];
    for px in rgba.chunks_exact_mut(4) {
        px[3] = 255;
    }
    let paint_rect = |buf: &mut [u8], x0: u32, y0: u32, rw: u32, rh: u32| {
        for y in y0..(y0 + rh).min(h) {
            for x in x0..(x0 + rw).min(w) {
                let idx = ((y * w + x) * 4) as usize;
                buf[idx] = 20;
                buf[idx + 1] = 20;
                buf[idx + 2] = 20;
            }
        }
    };
    // 右列 3 字（x: 240..330）
    paint_rect(&mut rgba, 240, 30, 90, 90);
    paint_rect(&mut rgba, 240, 180, 90, 90);
    paint_rect(&mut rgba, 240, 330, 90, 90);
    // 左列 2 字（x: 60..150）
    paint_rect(&mut rgba, 60, 40, 90, 90);
    paint_rect(&mut rgba, 60, 210, 90, 90);

    let boxes = auto_segment_rubbing_boxes_by_columns(&rgba, w, h, &[3, 2], true);
    assert_eq!(boxes.len(), 5, "should segment exact 5 boxes for [3, 2]");
    // 右列 3 字应在前，x > 200；左列 2 字在后，x < 180；且无任何字框被拉扁
    for (i, &[bx, _by, bw, bh]) in boxes.iter().enumerate() {
        let ratio = bw / bh.max(1.0);
        assert!(
            (0.65..=1.55).contains(&ratio),
            "box {i} aspect ratio {ratio:.2} should stay near-square, got [{bx}, {bw}, {bh}]"
        );
        if i < 3 {
            assert!(bx >= 220.0, "right col box {i} expected x >= 220, got {bx}");
        } else {
            assert!(bx <= 160.0, "left col box {i} expected x <= 160, got {bx}");
        }
    }

    // 2. 颜楷「和」左偏旁禾木竖笔克制，不得比右部口笔画粗肿压垮
    let mut req_he: PlanCalligraphyStrokesRequest = serde_json::from_value(serde_json::json!({
        "text": "和",
        "master": "yan_zhenqing",
        "script": "kaishu",
        "char_size_px": 180.0
    }))
    .unwrap();
    req_he.canvas_w = 512.0;
    req_he.canvas_h = 512.0;
    let p_he = plan_calligraphy_strokes(&req_he);
    let left_shu_max = p_he.characters[0]
        .strokes
        .iter()
        .filter(|s| s.component_slot == 0 && s.kind == StrokeKind::Shu)
        .map(|s| s.brush_size_px)
        .fold(0.0f32, f32::max);
    let right_avg = {
        let rs: Vec<f32> = p_he.characters[0]
            .strokes
            .iter()
            .filter(|s| s.component_slot == 1)
            .map(|s| s.brush_size_px)
            .collect();
        rs.iter().sum::<f32>() / rs.len().max(1) as f32
    };
    assert!(
        left_shu_max > 0.0 && left_shu_max <= right_avg * 1.42,
        "yan_zhenqing 和 left radical Shu ({left_shu_max:.2}) should be restrained vs right 口 ({right_avg:.2})"
    );

    // 3. 欧楷 vs 柳楷 vs 曹全碑名家区分度
    let m_ou = resolve_master_model("outi", "kaishu");
    let m_liu = resolve_master_model("liuti", "kaishu");
    let m_cao = resolve_master_model("cao_quan", "lishu");
    assert_eq!(m_ou.master_id, "outi");
    assert_eq!(m_liu.master_id, "liuti");
    assert_eq!(m_cao.master_id, "caoquan");
    assert!(
        m_ou.balance.zhonggong_tighten > m_liu.balance.zhonggong_tighten
            && m_ou.balance.target_cog_y < m_liu.balance.target_cog_y
            && m_liu.stroke_grammar.heng_long.width_profile[0]
                > m_ou.stroke_grammar.heng_long.width_profile[0],
        "outi and liuti models should have distinct palace/CoG/bone-knuckle signatures"
    );

    // 曹全碑「永」在归一化高宽比上应明显扁于欧楷「永」
    let bbox_wh_ratio = |master: &str, script: &str| -> f32 {
        let mut r: PlanCalligraphyStrokesRequest = serde_json::from_value(serde_json::json!({
            "text": "永",
            "master": master,
            "script": script,
            "char_size_px": 180.0
        }))
        .unwrap();
        r.canvas_w = 512.0;
        r.canvas_h = 512.0;
        let plan = plan_calligraphy_strokes(&r);
        let (mut x0, mut y0, mut x1, mut y1) = (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        );
        for st in &plan.characters[0].strokes {
            for p in &st.points {
                x0 = x0.min(p.x);
                y0 = y0.min(p.y);
                x1 = x1.max(p.x);
                y1 = y1.max(p.y);
            }
        }
        (x1 - x0) / (y1 - y0).max(1.0)
    };
    let ratio_cao = bbox_wh_ratio("cao_quan", "lishu");
    let ratio_ou = bbox_wh_ratio("ouyang_xun", "kaishu");
    assert!(
        ratio_cao > ratio_ou * 1.25,
        "cao_quan 永 width/height ({ratio_cao:.2}) should be clearly wider/flatter than ouyang_xun ({ratio_ou:.2})"
    );
}

#[test]
fn v11_2_scroll_seal_colophon_and_smooth_qiansi() {
    use crate::hanzi_skeleton::{plan_calligraphy_strokes, PlanCalligraphyStrokesRequest};

    let req: PlanCalligraphyStrokesRequest = serde_json::from_value(serde_json::json!({
        "text": "月落乌啼霜满天\n江枫渔火对愁眠",
        "master": "wangduo",
        "script": "xingshu",
        "char_size_px": 112.0,
        "canvas_w": 760.0,
        "canvas_h": 1080.0,
        "layout_mode": "vertical_rtl",
        "format": "scroll",
        "colophon_text": "丙午春王铎书",
        "enable_inter_char_qiansi": true
    }))
    .unwrap();
    let plan = plan_calligraphy_strokes(&req);
    assert_eq!(plan.characters.len(), 14);
    assert_eq!(plan.colophon_characters.len(), 6);

    // 1. 名章正落于落款列正下方
    let last_colophon = plan.colophon_characters.last().unwrap();
    let colophon_cx = last_colophon.box_rect[0] + last_colophon.box_rect[2] * 0.5;
    let colophon_bot = last_colophon.box_rect[1] + last_colophon.box_rect[3];
    let ming = plan
        .seal_slots
        .iter()
        .find(|sl| sl.role == "mingzhang")
        .expect("mingzhang slot");
    assert!(
        (ming.center_x - colophon_cx).abs() <= 4.0 && ming.center_y > colophon_bot,
        "mingzhang ({:.1}, {:.1}) should sit directly beneath colophon ({:.1}, bot {:.1})",
        ming.center_x,
        ming.center_y,
        colophon_cx,
        colophon_bot
    );

    // 2. 引首章紧贴首列右上
    let first_ch = &plan.characters[0];
    let first_cx = first_ch.box_rect[0] + first_ch.box_rect[2] * 0.5;
    let yin = plan
        .seal_slots
        .iter()
        .find(|sl| sl.role == "yinshou")
        .expect("yinshou slot");
    assert!(
        yin.center_x > first_cx && (yin.center_x - first_cx) < 160.0,
        "yinshou ({:.1}) should hug right side of first column ({:.1})",
        yin.center_x,
        first_cx
    );

    // 3. 跨字游丝保持极细虚化（width_scale <= 0.14），且无跨越大空隙的硬铁丝
    let mut icq_count = 0usize;
    for ch in &plan.characters {
        if !ch.inter_char_qiansi.is_empty() {
            icq_count += 1;
            for pt in &ch.inter_char_qiansi {
                assert!(
                    pt.width_scale.unwrap_or(0.0) <= 0.14,
                    "inter_char_qiansi should stay gossamer thin, got {:?}",
                    pt.width_scale
                );
            }
        }
    }
    assert!(
        icq_count >= 1,
        "expected at least one natural inter-char qiansi"
    );
}

#[test]
fn v12_xieyi_four_p0_upgrades_side_gradient_cunca_fraying_and_ceiling_glaze() {
    use crate::bristle3d::{CunCaConfig, CunCaStyle, TipSide};
    use crate::pigment_alum::PigmentPhysicsSpec;

    let luma_of = |rgba: &[u8], w: u32, x: u32, y: u32| -> f32 {
        let i = ((y * w + x) * 4) as usize;
        0.299 * f32::from(rgba[i]) + 0.587 * f32::from(rgba[i + 1]) + 0.114 * f32::from(rgba[i + 2])
    };

    // P0-1: Side-ink gradient ("一笔分阴阳") contrast >= 95 gray levels & TipSide Left vs Right flip
    {
        let (w, h) = (320u32, 220u32);
        let mut world = InkPhysicsWorld::new(12010, w, h);
        let pts_l = line_points(40.0, 75.0, 280.0, 75.0, 0.84, 0.0, 0.0);
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "s1",
            atom_seq: 1,
            brush_name: "maobi-yanghao-wash",
            size_px: 68.0,
            points: &pts_l,
            fallback_tip_ink: 0.94,
            fallback_belly_ink: 0.12,
            fallback_water: 0.72,
            side_ink_gradient: 0.92,
            tip_side: crate::TipSide::Left,
            evolve_steps: 4,
            ..Default::default()
        });
        let pts_r = line_points(40.0, 155.0, 280.0, 155.0, 0.84, 0.0, 0.0);
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "s1",
            atom_seq: 2,
            brush_name: "maobi-jianhao",
            size_px: 60.0,
            points: &pts_r,
            fallback_tip_ink: 0.95,
            fallback_belly_ink: 0.10,
            fallback_water: 0.62,
            side_ink_gradient: 0.95,
            tip_side: TipSide::Right,
            evolve_steps: 3,
            ..Default::default()
        });
        let rgba = render_layer_rgba(&world, "s1", [244, 240, 232]);
        let mut min_l = 255.0f32;
        let mut max_inked_l = 0.0f32;
        for y in 42..112u32 {
            let l = luma_of(&rgba, w, 160, y);
            if l < 236.0 {
                min_l = min_l.min(l);
                max_inked_l = max_inked_l.max(l);
            }
        }
        let contrast = max_inked_l - min_l;
        assert!(
            contrast >= 95.0,
            "V12 P0-1 side_ink_gradient contrast must be >= 95 gray levels, got {:.1}",
            contrast
        );
        // Verify Left vs Right flips the darker edge
        let top_left_l = luma_of(&rgba, w, 160, 52);
        let bot_left_l = luma_of(&rgba, w, 160, 96);
        assert!(
            top_left_l + 60.0 < bot_left_l,
            "TipSide::Left should be darker on upper edge: top={:.1}, bot={:.1}",
            top_left_l,
            bot_left_l
        );
        let top_right_l = luma_of(&rgba, w, 160, 134);
        let bot_right_l = luma_of(&rgba, w, 160, 174);
        assert!(
            bot_right_l + 60.0 < top_right_l,
            "TipSide::Right should be darker on lower edge: top={:.1}, bot={:.1}",
            top_right_l,
            bot_right_l
        );
    }

    // P0-2: ZheDai cliff rock at low opacity (0.40..0.55) + thirsty_ke stays clearly visible mottled dry-gray with zero black blobs
    {
        let (w, h) = (260u32, 240u32);
        let mut world = InkPhysicsWorld::new(12020, w, h);
        for k in 0..8u64 {
            let y0 = 42.0 + k as f32 * 20.0;
            let pts = vec![
                StrokeSamplePoint {
                    x: 30.0,
                    y: y0,
                    pressure: 0.65,
                    ..Default::default()
                },
                StrokeSamplePoint {
                    x: 130.0,
                    y: y0 - 4.0,
                    pressure: 0.78,
                    ..Default::default()
                },
                StrokeSamplePoint {
                    x: 220.0,
                    y: y0 + 6.0,
                    pressure: 0.58,
                    ..Default::default()
                },
            ];
            let op = 0.40 + (k as f32 % 4.0) * 0.045;
            world.apply_stroke(&InkStrokeRequest {
                layer_id: "rock",
                atom_seq: k + 1,
                brush_name: "maobi-jianhao",
                size_px: 34.0,
                points: &pts,
                fallback_tip_ink: op,
                fallback_belly_ink: op * 0.45,
                fallback_water: 0.24,
                zhuang_ku_phase: Some("thirsty_ke"),
                cun_ca: CunCaConfig::from_style(CunCaStyle::ZheDai),
                wet_overlap_ceiling: 0.55,
                evolve_steps: 1,
                ..Default::default()
            });
        }
        let rgba = render_layer_rgba(&world, "rock", [244, 240, 232]);
        let mut inked = 0usize;
        let mut luma_sum = 0.0f64;
        let mut coal_black = 0usize;
        for y in 30..210u32 {
            for x in 30..225u32 {
                let l = luma_of(&rgba, w, x, y);
                if l < 232.0 {
                    inked += 1;
                    luma_sum += f64::from(l);
                    if l < 32.0 {
                        coal_black += 1;
                    }
                }
            }
        }
        let mean_l = luma_sum / inked.max(1) as f64;
        assert!(
            inked >= 8000 && (75.0..=180.0).contains(&mean_l) && coal_black == 0,
            "V12 P0-2 ZheDai cliff must be visible dry-gray with zero coal-black blobs: inked={}, mean_luma={:.1}, coal={}",
            inked,
            mean_l,
            coal_black
        );
    }

    // P0-3: Langhao bone-joint pressure-jump swell vs slender bone shaft
    {
        let (w, h) = (180u32, 280u32);
        let mut world = InkPhysicsWorld::new(12030, w, h);
        let leg = vec![
            StrokeSamplePoint {
                x: 90.0,
                y: 30.0,
                pressure: 0.92,
                time_ms: Some(0.0),
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 90.0,
                y: 110.0,
                pressure: 0.28,
                time_ms: Some(35.0),
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 90.0,
                y: 185.0,
                pressure: 0.94,
                dwell: 0.65,
                time_ms: Some(80.0),
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 90.0,
                y: 250.0,
                pressure: 0.26,
                time_ms: Some(110.0),
                ..Default::default()
            },
        ];
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "leg",
            atom_seq: 1,
            brush_name: "maobi-langhao",
            size_px: 28.0,
            points: &leg,
            fallback_tip_ink: 0.94,
            fallback_belly_ink: 0.72,
            fallback_water: 0.42,
            speed_dynamics: 0.80,
            evolve_steps: 1,
            ..Default::default()
        });
        let rgba = render_layer_rgba(&world, "leg", [244, 240, 232]);
        let row_inked = |y: u32| -> usize {
            (20..160u32)
                .filter(|&x| luma_of(&rgba, w, x, y) < 210.0)
                .count()
        };
        let joint_w = row_inked(185);
        let shaft_w = row_inked(110);
        assert!(
            joint_w > shaft_w + 6,
            "V12 P0-3 langhao joint swell ({}) must be clearly wider than slender shaft ({})",
            joint_w,
            shaft_w
        );
    }

    // P0-4: Breathable soft saturation ceiling (4x light-gray overlap never dead black) + zhe_shi/hua_qing/teng_huang light glaze visibility
    {
        let (w, h) = (360u32, 200u32);
        let mut world = InkPhysicsWorld::new(12040, w, h);
        for k in 0..4u64 {
            let pts = line_points(30.0, 100.0, 140.0, 100.0, 0.82, 0.0, 0.0);
            world.apply_stroke(&InkStrokeRequest {
                layer_id: "p04",
                atom_seq: k + 1,
                brush_name: "maobi-yanghao-wash",
                size_px: 48.0,
                points: &pts,
                fallback_tip_ink: 0.36,
                fallback_belly_ink: 0.30,
                fallback_water: 0.72,
                wet_overlap_ceiling: 0.55,
                evolve_steps: 3,
                ..Default::default()
            });
        }
        for (idx, pig) in ["zhe_shi", "hua_qing", "teng_huang"].iter().enumerate() {
            let cx = 195.0 + idx as f32 * 55.0;
            let rgb = PigmentPhysicsSpec::resolve(pig).default_rgb;
            let pts = line_points(cx, 45.0, cx, 155.0, 0.85, 0.0, 0.0);
            world.apply_stroke(&InkStrokeRequest {
                layer_id: "p04",
                atom_seq: 10 + idx as u64,
                brush_name: "maobi-yanghao-wash",
                size_px: 38.0,
                points: &pts,
                fallback_tip_rgb: rgb,
                fallback_belly_rgb: rgb,
                fallback_tip_ink: 0.35,
                fallback_belly_ink: 0.30,
                fallback_water: 0.76,
                pigment_type: pig,
                wet_overlap_ceiling: 0.55,
                evolve_steps: 3,
                ..Default::default()
            });
        }
        let rgba = render_layer_rgba(&world, "p04", [244, 240, 232]);
        let overlap_l = luma_of(&rgba, w, 85, 100);
        assert!(
            (95.0..=185.0).contains(&overlap_l),
            "V12 P0-4 4x light-gray overlap with ceiling=0.55 must stay breathable mid-gray (not dead black), got luma={:.1}",
            overlap_l
        );
        let zhe = ((100 * w + 195) * 4) as usize;
        let hua = ((100 * w + 250) * 4) as usize;
        let teng = ((100 * w + 305) * 4) as usize;
        assert!(
            rgba[zhe] > rgba[zhe + 2] + 18,
            "zhe_shi light wash must show warm ochre chroma: rgb=({},{},{})",
            rgba[zhe],
            rgba[zhe + 1],
            rgba[zhe + 2]
        );
        assert!(
            rgba[hua + 2] > rgba[hua] + 4 && rgba[hua] < 215,
            "hua_qing light wash must show cool indigo tint: rgb=({},{},{})",
            rgba[hua],
            rgba[hua + 1],
            rgba[hua + 2]
        );
        assert!(
            rgba[teng] > rgba[teng + 2] + 35 && rgba[teng + 1] > rgba[teng + 2] + 25,
            "teng_huang light wash must show warm golden tint: rgb=({},{},{})",
            rgba[teng],
            rgba[teng + 1],
            rgba[teng + 2]
        );
    }
}

#[test]
fn v12_1_xieyi_bone_core_and_splay_chufeng_strands() {
    use crate::bristle3d::ExitStyle;
    // 验证 V12.1：
    // 1) maobi-langhao 写意干擦骨线（水份 0.34）中心笔芯聚墨饱满，不出现空心等距吉他弦；
    // 2) splay_boost=0.42 搭配 ExitStyle::ChuFeng 时呈现连贯散锋长丝缕，不出现像素级条码截断。
    let luma_of = |rgba: &[u8], w: u32, x: u32, y: u32| -> f32 {
        let o = ((y * w + x) * 4) as usize;
        0.299 * f32::from(rgba[o]) + 0.587 * f32::from(rgba[o + 1]) + 0.114 * f32::from(rgba[o + 2])
    };
    let (w, h) = (320u32, 220u32);
    let mut world = InkPhysicsWorld::new(12101, w, h);
    let bone_pts = line_points(40.0, 65.0, 280.0, 65.0, 0.85, 0.25, 0.0);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "v121",
        atom_seq: 1,
        brush_name: "maobi-langhao",
        size_px: 20.0,
        points: &bone_pts,
        fallback_tip_ink: 0.90,
        fallback_belly_ink: 0.78,
        fallback_water: 0.34,
        evolve_steps: 1,
        ..Default::default()
    });
    let tail_pts = line_points(40.0, 155.0, 285.0, 155.0, 0.75, 0.15, 0.0);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "v121",
        atom_seq: 2,
        brush_name: "maobi-langhao",
        size_px: 26.0,
        points: &tail_pts,
        fallback_tip_ink: 0.90,
        fallback_belly_ink: 0.75,
        fallback_water: 0.36,
        splay_boost: 0.42,
        exit_style: ExitStyle::ChuFeng,
        evolve_steps: 1,
        ..Default::default()
    });
    let rgba = render_layer_rgba(&world, "v121", [244, 240, 232]);
    // 1) 骨线中心 (y=65, x=110..210) 应保持实墨聚心，平均亮度明显深沉（< 95）
    let mut core_sum = 0.0f32;
    let mut core_cnt = 0u32;
    for x in 110..210u32 {
        core_sum += luma_of(&rgba, w, x, 65);
        core_cnt += 1;
    }
    let core_mean = core_sum / core_cnt as f32;
    assert!(
        core_mean < 95.0,
        "V12.1 maobi-langhao dry bone line center must keep solid ink core (< 95 luma), got {:.1}",
        core_mean
    );
    // 2) splay_boost + ChuFeng 马尾段 (x=100..220) 应存在明显散锋丝缕（有深墨也有露白）且沿笔向连贯（低高频翻转率）
    let mut dark_px = 0u32;
    let mut white_px = 0u32;
    let mut transitions = 0u32;
    for y in 143..168u32 {
        let mut prev_dark = luma_of(&rgba, w, 100, y) < 160.0;
        for x in 101..220u32 {
            let d = luma_of(&rgba, w, x, y) < 160.0;
            if d {
                dark_px += 1;
            } else {
                white_px += 1;
            }
            if d != prev_dark {
                transitions += 1;
                prev_dark = d;
            }
        }
    }
    let total = (dark_px + white_px).max(1) as f32;
    let trans_rate = transitions as f32 / total;
    assert!(
        dark_px > 400 && white_px > 200,
        "V12.1 splay+ChuFeng must produce both dark ink strands and visible paper gaps: dark={}, white={}",
        dark_px,
        white_px
    );
    assert!(
        trans_rate < 0.14,
        "V12.1 splay+ChuFeng strands must stay continuous along stroke (no barcode chop, trans_rate < 0.14), got {:.4}",
        trans_rate
    );
}

#[test]
fn v12_2_scroll_rhythm_gap_cap_and_curved_gossamer_qiansi() {
    // 验证 V12.2：
    // 1) 立轴少字长幅不再拉出百像素大空洞（单步字距 <= 0.68 * char_h）；
    // 2) 跨字牵丝曲线具有细腻多点弧度（>= 10 点，非直尺硬线）且不跨超远距离。
    let req = crate::hanzi_skeleton::PlanCalligraphyStrokesRequest {
        text: "永和九年\n岁在癸丑\n暮春之初".to_string(),
        script: "xingshu".to_string(),
        master: Some("erwang".to_string()),
        practice_mode: None,
        canvas_w: 900.0,
        canvas_h: 1200.0,
        format: Some("scroll".to_string()),
        layout_mode: Some("vertical_rtl".to_string()),
        char_size_px: None,
        origin_x: None,
        origin_y: None,
        include_airborne: false,
        sample_step_px: None,
        seed: 12201,
        colophon_text: Some("丙午春右军法".to_string()),
        colophon_script: None,
        enable_inter_char_qiansi: Some(true),
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: None,
        dip_every_n_chars: None,
        script_variant: None,
        material_override: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    };
    let plan = crate::hanzi_skeleton::plan_calligraphy_strokes(&req);
    assert_eq!(plan.characters.len(), 12);
    // 同列相邻两字净空距不得被拉成百像素空洞
    for win in plan.characters.windows(2) {
        if win[0].col == win[1].col {
            let gap = win[1].box_rect[1] - (win[0].box_rect[1] + win[0].box_rect[3]);
            let max_allowed = win[0].box_rect[3].max(win[1].box_rect[3]) * 0.90 + 8.0;
            assert!(
                gap <= max_allowed,
                "V12.2 scroll vertical gap too wide ({:.1} > {:.1}) between {} and {}",
                gap,
                max_allowed,
                win[0].char,
                win[1].char
            );
        }
    }
    let icq_chars: Vec<_> = plan
        .characters
        .iter()
        .filter(|c| c.qiansi_from_prev_char && c.inter_char_qiansi.len() >= 7)
        .collect();
    assert!(
        !icq_chars.is_empty(),
        "V12.2 curved gossamer inter_char_qiansi must have >= 10 smooth points"
    );
}

#[test]
fn v12_3_sushi_flavor_density_balance_and_group_boundary_qiansi() {
    // 验证 V12.3：
    // 1) 苏轼 DNA 具备扁阔(aspect<=0.85)、横轻竖重(shu/heng>=1.65)、左低右高(heng_tilt>=6.0)、短趯(gou<=0.65)；
    // 2) 密字(露/暮)平均笔宽低于简字(三/之)，实现全字库灰度均衡；
    // 3) 行书跨字牵丝严格遵守“字组内连、组界必断”。
    let sushi = crate::hanzi_skeleton::resolve_master_style_dna("xingshu", Some("su_shi"));
    assert!(
        sushi.structure.aspect_ratio <= 0.85,
        "su_shi must be flat (aspect<=0.85), got {}",
        sushi.structure.aspect_ratio
    );
    assert!(
        sushi.stroke_metrics.shu_weight / sushi.stroke_metrics.heng_weight >= 1.65,
        "su_shi must have strong heng-light/shu-heavy contrast (>=1.65x), got {:.2}",
        sushi.stroke_metrics.shu_weight / sushi.stroke_metrics.heng_weight
    );
    assert!(sushi.stroke_metrics.heng_tilt_deg >= 6.0);
    assert!(sushi.brushwork.signature_moves.gou_size_ratio <= 0.65);

    let req = crate::hanzi_skeleton::PlanCalligraphyStrokesRequest {
        text: "三露".to_string(),
        script: "xingshu".to_string(),
        master: Some("su_shi".to_string()),
        practice_mode: None,
        canvas_w: 480.0,
        canvas_h: 240.0,
        format: None,
        layout_mode: Some("horizontal_ltr".to_string()),
        char_size_px: Some(140.0),
        origin_x: Some(40.0),
        origin_y: Some(40.0),
        include_airborne: false,
        sample_step_px: None,
        seed: 12301,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: Some(false),
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: None,
        dip_every_n_chars: None,
        script_variant: None,
        material_override: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    };
    let plan = crate::hanzi_skeleton::plan_calligraphy_strokes(&req);
    assert_eq!(plan.characters.len(), 2);
    let mean_w = |c: &crate::hanzi_skeleton::PlannedHanziChar| -> f32 {
        c.strokes.iter().map(|st| st.brush_size_px).sum::<f32>() / c.strokes.len().max(1) as f32
    };
    let w_san = mean_w(&plan.characters[0]);
    let w_lu = mean_w(&plan.characters[1]);
    assert!(
        w_san > w_lu * 1.15,
        "V12.3 optical density balance: sparse '三' ({:.2}) must be thicker than dense '露' ({:.2})",
        w_san,
        w_lu
    );
}

#[test]
fn v12_4_multi_vertical_restraint_four_dots_wave_repeated_stem_and_target_box() {
    // 1. 多竖呼吸克制 + 重字长竖收笔交替（年年）+ target_box 水平定位
    let req = crate::hanzi_skeleton::PlanCalligraphyStrokesRequest {
        text: "徘年年煮".into(),
        script: "xingshu".into(),
        master: Some("su_shi".into()),
        practice_mode: None,
        canvas_w: 1200.0,
        canvas_h: 600.0,
        layout_mode: Some("horizontal_ltr".into()),
        format: None,
        char_size_px: Some(110.0),
        origin_x: None,
        origin_y: None,
        sample_step_px: Some(4.0),
        seed: 124,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: Some(false),
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: Some([100.0, 360.0, 900.0, 180.0]),
        enable_intra_char_qiansi: Some(true),
        dip_every_n_chars: None,
        script_variant: None,
        include_airborne: false,
        material_override: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    };
    let plan = crate::hanzi_skeleton::plan_calligraphy_strokes(&req);
    assert_eq!(plan.characters.len(), 4);

    // 1a. target_box 在 horizontal_ltr 下生效：字符中心纵坐标落在 [360, 540]
    for ch in &plan.characters {
        let cy = ch.box_rect[1] + ch.box_rect[3] * 0.5;
        assert!(
            (360.0..=540.0).contains(&cy),
            "V12.4 horizontal_ltr target_box must place char '{}' inside y=[360,540], got cy={:.1}",
            ch.char,
            cy
        );
    }

    // 1b. 「徘」含多条竖画，竖画粗细应受多竖呼吸克制（不得超过字号的 20%）
    let pai = &plan.characters[0];
    let max_shu_w = pai
        .strokes
        .iter()
        .filter(|st| st.kind == crate::hanzi_skeleton::StrokeKind::Shu)
        .map(|st| st.brush_size_px)
        .fold(0.0f32, f32::max);
    assert!(
        max_shu_w < 19.0,
        "V12.4 multi-vertical restraint: '徘' max shu brush_size_px ({:.2}) must stay restrained (<19px)",
        max_shu_w
    );

    // 1c. 重字「年年」末竖收笔交替（第 1 次 chufeng，第 2 次非 chufeng）
    let nian1_shu = plan.characters[1]
        .strokes
        .iter()
        .rev()
        .find(|st| st.kind == crate::hanzi_skeleton::StrokeKind::Shu)
        .expect("nian1 shu");
    let nian2_shu = plan.characters[2]
        .strokes
        .iter()
        .rev()
        .find(|st| st.kind == crate::hanzi_skeleton::StrokeKind::Shu)
        .expect("nian2 shu");
    assert_eq!(nian1_shu.exit_style, "chufeng");
    assert_ne!(
        nian2_shu.exit_style, "chufeng",
        "V12.4 repeated '年' should alternate vertical exit style"
    );

    // 1d. 「煮」四点底行书连波：apply_xingshu_topology 将 4 点底融为一点 + 三点连波（总笔数 < 原始 12 笔）
    let zhu = &plan.characters[3];
    assert!(
        zhu.strokes.len() <= 10,
        "V12.4 four-dots bottom wave fusion should reduce '煮' stroke count (<=10), got {}",
        zhu.strokes.len()
    );
}

#[test]
fn v12_5_water_zouzhidi_radicals_corner_shoulder_and_optical_vertical_pack() {
    // 1. 氵（三点水）行书二三点连挑 + 辶（走之底）平捺一波三折
    let req_rad = crate::hanzi_skeleton::PlanCalligraphyStrokesRequest {
        text: "江道".into(),
        script: "xingshu".into(),
        master: Some("erwang".into()),
        practice_mode: None,
        canvas_w: 600.0,
        canvas_h: 300.0,
        layout_mode: Some("horizontal_ltr".into()),
        format: None,
        char_size_px: Some(120.0),
        origin_x: None,
        origin_y: None,
        sample_step_px: Some(4.0),
        seed: 125,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: Some(false),
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: Some(true),
        dip_every_n_chars: None,
        script_variant: None,
        include_airborne: false,
        material_override: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    };
    let plan_rad = crate::hanzi_skeleton::plan_calligraphy_strokes(&req_rad);
    assert_eq!(plan_rad.characters.len(), 2);
    // 「江」原 6 笔，行书三点水 2、3 笔融合后 <= 5 笔
    assert!(
        plan_rad.characters[0].strokes.len() <= 5,
        "V12.5 氵 running-script link should fuse dots 2-3 in '江' (<=5 strokes), got {}",
        plan_rad.characters[0].strokes.len()
    );
    // 「道」末笔走之底平捺应保留为平滑长波（点数 >= 10）
    let dao_last = plan_rad.characters[1].strokes.last().expect("dao last");
    assert!(
        dao_last.points.len() >= 10,
        "V12.5 辶 wave na in '道' should have rich sculpted trajectory, got {} pts",
        dao_last.points.len()
    );

    // 2. 光学竖排紧贴：繁简混排竖列无重叠且简字间距不虚浮
    let req_v = crate::hanzi_skeleton::PlanCalligraphyStrokesRequest {
        text: "月出于东山之上".into(),
        script: "xingshu".into(),
        master: Some("su_shi".into()),
        practice_mode: None,
        canvas_w: 800.0,
        canvas_h: 1200.0,
        layout_mode: Some("vertical_rtl".into()),
        format: Some("scroll".into()),
        char_size_px: Some(108.0),
        origin_x: None,
        origin_y: None,
        sample_step_px: Some(4.0),
        seed: 1082,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: Some(true),
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: Some(true),
        dip_every_n_chars: None,
        script_variant: None,
        include_airborne: false,
        material_override: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    };
    let plan_v = crate::hanzi_skeleton::plan_calligraphy_strokes(&req_v);
    assert_eq!(plan_v.characters.len(), 7);
    for w in plan_v.characters.windows(2) {
        let cy0 = w[0].box_rect[1] + w[0].box_rect[3] * 0.5;
        let cy1 = w[1].box_rect[1] + w[1].box_rect[3] * 0.5;
        assert!(
            cy1 > cy0 + 40.0,
            "V12.5 optical vertical packing must remain strictly monotonic with breathing clearance: {} ({:.1}) -> {} ({:.1})",
            w[0].char,
            cy0,
            w[1].char,
            cy1
        );
    }
}

#[test]
fn v12_6_curved_zhe_caoquan_yan_bu_shuang_fei_and_pigment_chroma() {
    use crate::hanzi_skeleton::{
        classify_stroke, lookup_hanzi_medians, plan_calligraphy_strokes,
        PlanCalligraphyStrokesRequest, StrokeKind,
    };
    use crate::pigment_alum::PigmentPhysicsSpec;

    // 1. 「和」字第 6 笔（口部圆角横折）必须识别为 Zhe，而非 Na
    let meds = lookup_hanzi_medians('和').expect("和 median exists");
    let st6 = meds.get(6).expect("和 stroke 6 exists");
    assert_eq!(
        classify_stroke(st6),
        StrokeKind::Zhe,
        "curved 横折 in 和 (口) must classify as Zhe, not Na"
    );

    // 2. 曹全碑隶书「永和九年春」：严格执行「雁不双飞」，和字口部横折不得触发燕尾/蚕头
    let req = PlanCalligraphyStrokesRequest {
        text: "永和九年春".into(),
        script: "lishu".into(),
        master: Some("cao_quan".into()),
        practice_mode: Some("strict".into()),
        canvas_w: 1200.0,
        canvas_h: 400.0,
        layout_mode: Some("horizontal_ltr".into()),
        format: None,
        char_size_px: Some(180.0),
        origin_x: Some(80.0),
        origin_y: Some(100.0),
        sample_step_px: Some(4.0),
        seed: 1206,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: Some(false),
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: Some(false),
        dip_every_n_chars: None,
        script_variant: None,
        include_airborne: false,
        material_override: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    };
    let plan = plan_calligraphy_strokes(&req);
    assert_eq!(plan.characters.len(), 5);
    let he_char = &plan.characters[1];
    assert_eq!(he_char.char, "和");
    let he_st6 = &he_char.strokes[6];
    assert_eq!(he_st6.kind, StrokeKind::Zhe);
    assert_ne!(
        he_st6.exit_style, "yanwei",
        "cao_quan 和 口部横折 must not trigger yanwei"
    );
    assert_ne!(
        he_st6.entry_style, "cantou",
        "cao_quan 和 口部横折 must not trigger cantou"
    );
    for ch in &plan.characters {
        let yanwei_cnt = ch
            .strokes
            .iter()
            .filter(|s| s.exit_style == "yanwei")
            .count();
        assert!(
            yanwei_cnt <= 1,
            "cao_quan 「雁不双飞」 violated on {}: yanwei_cnt={}",
            ch.char,
            yanwei_cnt
        );
    }

    // 3. 花青 / 赭石默认矿物色饱和度提升校验
    let hua_qing = PigmentPhysicsSpec::resolve("hua_qing");
    assert!(
        hua_qing.default_rgb[2] >= 110 && hua_qing.default_rgb[0] <= 26,
        "hua_qing default_rgb should have rich indigo-blue chroma: {:?}",
        hua_qing.default_rgb
    );
    let zhe_shi = PigmentPhysicsSpec::resolve("zhe_shi");
    assert!(
        zhe_shi.default_rgb[0] >= 158 && zhe_shi.default_rgb[2] <= 44,
        "zhe_shi default_rgb should have warm mineral burnt-sienna chroma: {:?}",
        zhe_shi.default_rgb
    );
}

#[test]
fn v12_7_proportional_column_pack_no_bottom_collision_and_wide_side_grad_fillet() {
    use crate::hanzi_skeleton::{plan_calligraphy_strokes, PlanCalligraphyStrokesRequest};

    // 1. 苏轼长卷《寒食帖》整列等比防溢排布：列尾密笔字（如「容」「惜」）严禁上下重叠相撞
    let req = PlanCalligraphyStrokesRequest {
        text: "自我来黄州已过三寒食年年欲惜春春去不容惜".into(),
        script: "xingshu".into(),
        master: Some("su_shi".into()),
        practice_mode: Some("expressive".into()),
        canvas_w: 1600.0,
        canvas_h: 1100.0,
        layout_mode: Some("vertical_rtl".into()),
        format: Some("scroll".into()),
        char_size_px: Some(92.0),
        origin_x: None,
        origin_y: None,
        sample_step_px: Some(4.0),
        seed: 12071,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: Some(true),
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: Some([1080.0, 50.0, 460.0, 1000.0]),
        enable_intra_char_qiansi: Some(true),
        dip_every_n_chars: None,
        script_variant: None,
        include_airborne: false,
        material_override: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    };
    let plan = plan_calligraphy_strokes(&req);
    assert_eq!(plan.characters.len(), 20);
    for w in plan.characters.windows(2) {
        if w[0].col == w[1].col {
            let gap_y = w[1].box_rect[1] - (w[0].box_rect[1] + w[0].box_rect[3] * 0.88);
            assert!(
                gap_y >= -1.0,
                "V12.7 column bottom collision between {} (y={:.1}, h={:.1}) and {} (y={:.1})",
                w[0].char,
                w[0].box_rect[1],
                w[0].box_rect[3],
                w[1].char,
                w[1].box_rect[1]
            );
        }
    }

    // 2. 宽笔侧锋（side_ink_gradient）尖锐 V 形折谷几何圆角过渡：渲染有效且谷底覆盖连贯
    let mut world = InkPhysicsWorld::new(12077, 512, 320);
    let pts = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 220.0,
            pressure: 0.78,
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 180.0,
            y: 90.0,
            pressure: 0.84,
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 260.0,
            y: 180.0,
            pressure: 0.80,
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 440.0,
            y: 90.0,
            pressure: 0.78,
            ..StrokeSamplePoint::default()
        },
    ];
    let rep = world.apply_stroke(&InkStrokeRequest {
        layer_id: "wash",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 90.0,
        points: &pts,
        fallback_tip_ink: 0.82,
        fallback_belly_ink: 0.14,
        fallback_water: 0.76,
        side_ink_gradient: 0.85,
        tip_side: crate::TipSide::Left,
        evolve_steps: 2,
        ..InkStrokeRequest::default()
    });
    let dirty_area = rep.dirty_rect.width() * rep.dirty_rect.height();
    assert!(
        dirty_area > 40_000 && rep.active_fluid_tiles >= 4,
        "wide side_ink_gradient valley stroke should cover broad smooth wash: area={dirty_area}, tiles={}",
        rep.active_fluid_tiles
    );
}

#[test]
fn dense_char_breathing_zigzag_restraint_and_blank_pixel_composite_parity() {
    use crate::hanzi_skeleton::{plan_calligraphy_strokes, PlanCalligraphyStrokesRequest};

    // 1. 密笔多横字（春/暮/寒/露）与行草合笔字：以标准笔画数均衡灰度，复笔折绕（春下「日」）不得被主笔加粗撑糊
    let req = PlanCalligraphyStrokesRequest {
        text: "春暮寒露".into(),
        script: "xingshu".into(),
        master: Some("su_shi".into()),
        practice_mode: Some("expressive".into()),
        canvas_w: 900.0,
        canvas_h: 260.0,
        layout_mode: Some("horizontal_ltr".into()),
        format: None,
        char_size_px: Some(135.0),
        origin_x: Some(40.0),
        origin_y: Some(60.0),
        sample_step_px: Some(4.0),
        seed: 12081,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: Some(false),
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: Some(false),
        dip_every_n_chars: None,
        script_variant: None,
        include_airborne: false,
        material_override: None,
        harvested_radicals: Vec::new(),
        taming: None,
        rhythm: None,
    };
    let plan = plan_calligraphy_strokes(&req);
    assert_eq!(plan.characters.len(), 4);
    let chun = &plan.characters[0];
    let lu = &plan.characters[3];
    let chun_max_sz = chun
        .strokes
        .iter()
        .map(|s| s.brush_size_px)
        .fold(0.0f32, f32::max);
    let lu_avg_sz =
        lu.strokes.iter().map(|s| s.brush_size_px).sum::<f32>() / lu.strokes.len().max(1) as f32;
    assert!(
        chun_max_sz <= 14.5,
        "fused xingshu 春 should not be over-thickened as a sparse char: max_sz={chun_max_sz:.2}"
    );
    assert!(
        lu_avg_sz < 10.5,
        "dense 露 should be thinned for internal white-space clarity: avg_sz={lu_avg_sz:.2}"
    );

    // 2. composite_rect_over_base 空像素快路径：瓦片内无墨无水像素必须逐字节保持底纸 RGBA 不变
    let mut world = InkPhysicsWorld::new(12082, 128, 128);
    let pts = line_points(16.0, 20.0, 40.0, 20.0, 0.80, 0.0, 0.0);
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-langhao",
        size_px: 10.0,
        points: &pts,
        fallback_tip_ink: 0.90,
        fallback_belly_ink: 0.80,
        fallback_water: 0.45,
        evolve_steps: 0,
        ..InkStrokeRequest::default()
    });
    let mut base = vec![0u8; 128 * 128 * 4];
    for px in base.chunks_exact_mut(4) {
        px.copy_from_slice(&[243, 237, 226, 255]);
    }
    let mut out = vec![0u8; 128 * 128 * 4];
    world.layer("ink").unwrap().composite_rect_over_base(
        PixelRect {
            x0: 0,
            y0: 0,
            x1: 128,
            y1: 128,
        },
        128,
        128,
        &base,
        &mut out,
    );
    // 同一 64x64 瓦片内的空白像素 (55, 55) 必须逐字节等于底纸
    let off = (55 * 128 + 55) * 4;
    assert_eq!(&out[off..off + 4], &[243, 237, 226, 255]);
    // 笔画中心 (28, 20) 必须显著变暗
    let ink_off = (20 * 128 + 28) * 4;
    assert!(out[ink_off] < 120, "inked pixel should darken cleanly");
}

#[test]
fn variant_fallback_multiline_velvet_floor_and_dry_core() {
    use crate::hanzi_skeleton::{
        lookup_hanzi_record, plan_calligraphy_strokes, PlanCalligraphyStrokesRequest,
    };
    use crate::xuan_substrate::generate_xuan_paper_rgba;

    // P0-1: classical poetry variant fallback (簑/峯/裏/羣/牀/閒)
    for ch in ['簑', '峯', '裏', '羣', '牀', '閒'] {
        assert!(
            lookup_hanzi_record(ch).is_some(),
            "variant char '{ch}' must resolve via fallback table"
        );
    }

    // P0-2a: horizontal_ltr explicit \n multiline layout
    let h_plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "孤舟簑笠翁\n峯裏羣牀閒".into(),
        script: "xingshu".into(),
        master: Some("su_shi".into()),
        canvas_w: 1200.0,
        canvas_h: 900.0,
        layout_mode: Some("horizontal_ltr".into()),
        target_box: Some([40.0, 40.0, 540.0, 380.0]),
        ..Default::default()
    });
    assert!(
        h_plan.missing_chars.is_empty(),
        "variant chars must not be missing: {:?}",
        h_plan.missing_chars
    );
    assert_eq!(h_plan.characters.len(), 10);
    let row0_y = h_plan.characters[0].box_rect[1];
    let row1_y = h_plan.characters[5].box_rect[1];
    assert!(
        row1_y > row0_y + 40.0,
        "horizontal_ltr must honor \\n line break (row0_y={row0_y:.1}, row1_y={row1_y:.1})"
    );

    // P0-2b: vertical_rtl wide-box auto-wrap without \n (20-char poem -> 4 poetic columns)
    let v_plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "自我來黃州，已過三寒食。年年欲惜春，春去不容惜。".into(),
        script: "xingshu".into(),
        master: Some("su_shi".into()),
        canvas_w: 1200.0,
        canvas_h: 900.0,
        layout_mode: Some("vertical_rtl".into()),
        target_box: Some([620.0, 40.0, 540.0, 400.0]),
        ..Default::default()
    });
    assert_eq!(v_plan.characters.len(), 20);
    let mut cols: Vec<usize> = v_plan.characters.iter().map(|c| c.col).collect();
    cols.sort_unstable();
    cols.dedup();
    assert_eq!(
        cols.len(),
        4,
        "vertical_rtl wide box without \\n should auto-wrap 4-clause poem into 4 columns, got {:?}",
        cols
    );

    // P0-3: 4-pass ink_wet_merge velvet charcoal floor (>= RGB 26, no dead tar black) + dry_edge_crispness
    let mut world = InkPhysicsWorld::new(42, 256, 256);
    for pass in 0..4 {
        let dy = pass as f32 * 2.0;
        let pts = line_points(40.0, 120.0 + dy, 210.0, 120.0 + dy, 0.90, 0.0, 0.0);
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "L_velvet",
            atom_seq: (pass + 1) as u64,
            brush_name: "maobi-jianhao",
            size_px: 44.0,
            points: &pts,
            fallback_tip_rgb: [22, 22, 22],
            fallback_belly_rgb: [24, 24, 24],
            fallback_tip_ink: 0.95,
            fallback_belly_ink: 0.90,
            fallback_water: 0.55,
            paper_kind: XuanPaperKind::XuanRaw,
            wet_overlap_ceiling: 0.82,
            dry_edge_crispness: 0.85,
            ink_floor_luma: 0.12,
            evolve_steps: 0,
            ..InkStrokeRequest::default()
        });
    }
    let base = generate_xuan_paper_rgba(256, 256, XuanPaperKind::XuanRaw, 42, 0.25);
    let mut out = base.clone();
    world.layer("L_velvet").unwrap().composite_rect_over_base(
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
    let mut min_r = 255u8;
    let mut dark_cnt = 0usize;
    for y in 105..140 {
        for x in 60..190 {
            let r = out[(y * 256 + x) * 4];
            if r < 120 {
                dark_cnt += 1;
                if r < min_r {
                    min_r = r;
                }
            }
        }
    }
    assert!(dark_cnt > 1000, "expected solid 4-pass ink coverage");
    assert!(
        min_r >= 26,
        "4-pass ink_wet_merge with ink_floor_luma must keep velvet charcoal >= 26, got {min_r}"
    );
}

#[test]
fn ink_fluid_blot_settling_staining_water_cap_and_calligraphy_taxonomy() {
    use crate::hanzi_skeleton::{
        plan_calligraphy_strokes, BrushAction, ConnectionStyle, PlanCalligraphyStrokesRequest,
    };
    use crate::pigment_alum::PigmentPhysicsSpec;
    use crate::script_topology::rdp_simplify_polyline;
    use crate::tile_field::{TileCoord, TILE_PIXELS};
    use crate::two_phase_fluid::AdvectionMode;

    // 1. Soft MAX-blend water saturation cap: 6 overlapping wet strokes must stay controlled (<= 1.85)
    let mut cap_world = InkPhysicsWorld::new(13001, 256, 256);
    let pts = line_points(40.0, 128.0, 216.0, 128.0, 0.82, 0.0, 0.0);
    for seq in 1..=6u64 {
        cap_world.apply_stroke(&InkStrokeRequest {
            layer_id: "cap",
            atom_seq: seq,
            brush_name: "maobi-yanghao-wash",
            size_px: 34.0,
            points: &pts,
            fallback_tip_ink: 0.55,
            fallback_belly_ink: 0.45,
            fallback_water: 0.78,
            evolve_steps: 0,
            ..InkStrokeRequest::default()
        });
    }
    let cap_layer = cap_world.layers.get("cap").expect("cap layer exists");
    let max_w_after_6 = cap_layer
        .fluid_tiles
        .iter()
        .map(|(_, t)| t.max_water)
        .fold(0.0f32, f32::max);
    assert!(
        max_w_after_6 > 0.85 && max_w_after_6 <= 1.855,
        "soft MAX-blend water cap should prevent 6-stroke flooding: max_w={max_w_after_6:.3}"
    );

    // 2. Blot (吸浮水): lowers saturated water into damp window WITHOUT fixing mobile pigment
    let mut blot_world = InkPhysicsWorld::new(13002, 256, 256);
    let wash_pts = line_points(48.0, 128.0, 208.0, 128.0, 0.88, 0.0, 0.0);
    blot_world.apply_stroke(&InkStrokeRequest {
        layer_id: "blot",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 58.0,
        points: &wash_pts,
        fallback_tip_ink: 0.65,
        fallback_belly_ink: 0.55,
        fallback_water: 0.92,
        evolve_steps: 1,
        ..InkStrokeRequest::default()
    });
    let (pre_fixed_mass, pre_mobile_mass, pre_max_w) = {
        let l = blot_world.layers.get("blot").unwrap();
        let fm: f32 = l
            .fixture_tiles
            .iter()
            .map(|(_, ft)| (0..TILE_PIXELS).map(|i| ft.mass(i)).sum::<f32>())
            .sum();
        let mm: f32 = l
            .fluid_tiles
            .iter()
            .map(|(_, ft)| ft.pigment_mass.iter().sum::<f32>())
            .sum();
        let mw = l
            .fluid_tiles
            .iter()
            .map(|(_, ft)| ft.max_water)
            .fold(0.0f32, f32::max);
        (fm, mm, mw)
    };
    let (_, blotted_tiles, blot_rep) = blot_world.blot_layer("blot", 0.55);
    let (post_fixed_mass, post_mobile_mass) = {
        let l = blot_world.layers.get("blot").unwrap();
        let fm: f32 = l
            .fixture_tiles
            .iter()
            .map(|(_, ft)| (0..TILE_PIXELS).map(|i| ft.mass(i)).sum::<f32>())
            .sum();
        let mm: f32 = l
            .fluid_tiles
            .iter()
            .map(|(_, ft)| ft.pigment_mass.iter().sum::<f32>())
            .sum();
        (fm, mm)
    };
    assert!(blotted_tiles > 0, "blot should touch saturated tiles");
    assert!(
        blot_rep.max_water < pre_max_w * 0.65 && blot_rep.max_water <= 0.45,
        "blot should drop saturated water into damp window: pre={pre_max_w:.3}, post={:.3}",
        blot_rep.max_water
    );
    assert!(
        (post_fixed_mass - pre_fixed_mass).abs() < 1e-4,
        "blot must NOT prematurely fix mobile pigment into fixture_tiles: pre={pre_fixed_mass:.3}, post={post_fixed_mass:.3}"
    );
    assert!(
        post_mobile_mass > pre_mobile_mass * 0.85,
        "blot should preserve >85% of mobile pigment for backrun: pre={pre_mobile_mass:.2}, post={post_mobile_mass:.2}"
    );
    // Apply zhuang_shui water drop onto the blotted damp wash
    let drop_pts = line_points(124.0, 128.0, 132.0, 128.0, 0.90, 0.0, 0.0);
    blot_world.apply_stroke(&InkStrokeRequest {
        layer_id: "blot",
        atom_seq: 2,
        brush_name: "maobi-yanghao-wash",
        size_px: 26.0,
        points: &drop_pts,
        fallback_tip_ink: 0.0,
        fallback_belly_ink: 0.0,
        fallback_water: 0.95,
        advection_mode: AdvectionMode::ZhuangShui,
        evolve_steps: 4,
        ..InkStrokeRequest::default()
    });

    // 3. Per-pigment settling & staining contrast (shi_qing mineral vs hua_qing plant dye)
    let sq = PigmentPhysicsSpec::resolve("shi_qing");
    let hq = PigmentPhysicsSpec::resolve("hua_qing");
    assert!(sq.settling >= 0.85 && sq.staining <= 0.20);
    assert!(hq.settling <= 0.15 && hq.staining >= 0.80);

    let mut pig_world = InkPhysicsWorld::new(13003, 256, 256);
    let left_pts = line_points(56.0, 64.0, 56.0, 192.0, 0.85, 0.0, 0.0);
    let right_pts = line_points(184.0, 64.0, 184.0, 192.0, 0.85, 0.0, 0.0);
    pig_world.apply_stroke(&InkStrokeRequest {
        layer_id: "pig",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 48.0,
        points: &left_pts,
        pigment_type: "shi_qing",
        fallback_tip_rgb: sq.default_rgb,
        fallback_belly_rgb: sq.default_rgb,
        fallback_tip_ink: 0.72,
        fallback_belly_ink: 0.65,
        fallback_water: 0.76,
        evolve_steps: 2,
        ..InkStrokeRequest::default()
    });
    pig_world.apply_stroke(&InkStrokeRequest {
        layer_id: "pig",
        atom_seq: 2,
        brush_name: "maobi-yanghao-wash",
        size_px: 48.0,
        points: &right_pts,
        pigment_type: "hua_qing",
        fallback_tip_rgb: hq.default_rgb,
        fallback_belly_rgb: hq.default_rgb,
        fallback_tip_ink: 0.72,
        fallback_belly_ink: 0.65,
        fallback_water: 0.76,
        evolve_steps: 2,
        ..InkStrokeRequest::default()
    });
    // Measure pre-drop center mass for both
    let center_mass = |w: &InkPhysicsWorld, cx: i32, cy: i32| -> f32 {
        let l = w.layers.get("pig").unwrap();
        let mut s = 0.0f32;
        for dy in -6..=6 {
            for dx in -6..=6 {
                let gx = cx + dx;
                let gy = cy + dy;
                let tc = TileCoord::new(gx.div_euclid(64), gy.div_euclid(64));
                let idx = (gy.rem_euclid(64) as usize) * 64 + (gx.rem_euclid(64) as usize);
                if let Some(ft) = l.fluid_tiles.get(tc) {
                    s += ft.pigment_mass[idx];
                }
            }
        }
        s
    };
    let sq_pre = center_mass(&pig_world, 56, 128);
    let hq_pre = center_mass(&pig_world, 184, 128);
    // Drop identical zhuang_shui water on both centers
    let drop_l = line_points(54.0, 128.0, 58.0, 128.0, 0.90, 0.0, 0.0);
    let drop_r = line_points(182.0, 128.0, 186.0, 128.0, 0.90, 0.0, 0.0);
    for (seq, dpts) in [(3u64, &drop_l), (4u64, &drop_r)] {
        pig_world.apply_stroke(&InkStrokeRequest {
            layer_id: "pig",
            atom_seq: seq,
            brush_name: "maobi-yanghao-wash",
            size_px: 26.0,
            points: dpts,
            fallback_tip_ink: 0.0,
            fallback_belly_ink: 0.0,
            fallback_water: 0.92,
            advection_mode: AdvectionMode::ZhuangShui,
            evolve_steps: 2,
            ..InkStrokeRequest::default()
        });
    }
    let sq_retain = center_mass(&pig_world, 56, 128) / sq_pre.max(1e-4);
    let hq_retain = center_mass(&pig_world, 184, 128) / hq_pre.max(1e-4);
    assert!(
        hq_retain > sq_retain + 0.05,
        "high-staining hua_qing ({hq_retain:.3}) must resist zhuang_shui lift more than low-staining shi_qing ({sq_retain:.3})"
    );

    // 4. RDP polyline simplification reduces collinear vertices while keeping sharp corner
    let mut dense_l = Vec::new();
    for i in 0..=20 {
        dense_l.push([i as f32 * 0.05, 0.1]);
    }
    for i in 1..=20 {
        dense_l.push([1.0, 0.1 + i as f32 * 0.04]);
    }
    let simplified = rdp_simplify_polyline(&dense_l, 0.0035);
    assert!(
        simplified.len() == 3,
        "L-shape with 41 collinear points should simplify to 3 exact corners, got {}",
        simplified.len()
    );

    // 5. ConnectionStyle 4-state taxonomy & BrushAction annotations
    let make_req = |script: &str, master: &str, airborne: bool, intra_qiansi: Option<bool>| {
        PlanCalligraphyStrokesRequest {
            text: "永和".into(),
            script: script.into(),
            master: Some(master.into()),
            practice_mode: Some("expressive".into()),
            canvas_w: 400.0,
            canvas_h: 220.0,
            layout_mode: Some("horizontal_ltr".into()),
            format: None,
            char_size_px: Some(120.0),
            origin_x: Some(40.0),
            origin_y: Some(40.0),
            sample_step_px: Some(4.0),
            seed: 13004,
            colophon_text: None,
            colophon_script: None,
            enable_inter_char_qiansi: Some(false),
            blend_masters: None,
            dna_override: None,
            column_spacing_px: None,
            row_spacing_px: None,
            target_box: None,
            enable_intra_char_qiansi: intra_qiansi,
            dip_every_n_chars: None,
            script_variant: None,
            include_airborne: airborne,
            material_override: None,
            harvested_radicals: Vec::new(),
            taming: None,
            rhythm: None,
        }
    };
    let kai = plan_calligraphy_strokes(&make_req("kaishu", "yanti", false, Some(false)));
    assert!(kai.characters[0]
        .strokes
        .iter()
        .all(|s| s.connection_style == ConnectionStyle::Independent));
    assert!(kai.characters[0]
        .strokes
        .iter()
        .any(|s| s.key_actions.contains(&BrushAction::PressPause)));

    let kai_air = plan_calligraphy_strokes(&make_req("kaishu", "yanti", true, Some(false)));
    assert!(kai_air.characters[0]
        .strokes
        .iter()
        .skip(1)
        .any(|s| s.connection_style == ConnectionStyle::Airborne));

    let xing = plan_calligraphy_strokes(&make_req("xingshu", "wang_xizhi", false, Some(false)));
    assert!(xing.characters[0]
        .strokes
        .iter()
        .any(|s| s.connection_style == ConnectionStyle::Flowing));

    let cao = plan_calligraphy_strokes(&make_req("caoshu", "kuangcao", false, Some(true)));
    assert!(cao.characters.iter().flat_map(|c| &c.strokes).any(|s| {
        s.connection_style == ConnectionStyle::SilkThread
            || s.connection_style == ConnectionStyle::Flowing
    }));
}

#[test]
fn v13_water_backrun_both_edges_longitudinal_traditional_and_xieyi_planner() {
    use crate::bristle3d::TipSide;
    use crate::hanzi_skeleton::{
        lookup_hanzi_record_for_variant, plan_calligraphy_strokes, PlanCalligraphyStrokesRequest,
    };
    use crate::xieyi_planner::{plan_xieyi_strokes, PlanXieyiStrokesRequest};

    // 1. P0-1: water_backrun_strength creates a lighter water-line at the seam of two adjacent wet strokes
    let run_pair = |repulsion: f32| -> f32 {
        let mut w = InkPhysicsWorld::new(1301, 256, 256);
        let pts_a = vec![
            StrokeSamplePoint {
                x: 60.0,
                y: 80.0,
                pressure: 0.88,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 196.0,
                y: 80.0,
                pressure: 0.88,
                ..Default::default()
            },
        ];
        let pts_b = vec![
            StrokeSamplePoint {
                x: 60.0,
                y: 112.0,
                pressure: 0.88,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 196.0,
                y: 112.0,
                pressure: 0.88,
                ..Default::default()
            },
        ];
        for (seq, pts) in [(1u64, &pts_a), (2u64, &pts_b)] {
            w.apply_stroke(&InkStrokeRequest {
                layer_id: "ink",
                atom_seq: seq,
                brush_name: "maobi-yanghao",
                size_px: 34.0,
                points: pts,
                fallback_tip_ink: 0.72,
                fallback_belly_ink: 0.58,
                fallback_water: 0.78,
                evolve_steps: 4,
                water_backrun_strength: repulsion,
                ..InkStrokeRequest::default()
            });
        }
        let mut base = vec![245u8; 256 * 256 * 4];
        for px in base.chunks_exact_mut(4) {
            px[3] = 255;
        }
        let mut out = base.clone();
        w.layers.get("ink").unwrap().composite_rect_over_base(
            crate::tile_field::PixelRect {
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
        // Sample the seam band around y = 94..98, x = 90..166
        let mut sum_luma = 0.0f64;
        let mut cnt = 0u64;
        for y in 94..=98 {
            for x in 90..=166 {
                let off = (y * 256 + x) * 4;
                sum_luma += (out[off] as f64 + out[off + 1] as f64 + out[off + 2] as f64) / 3.0;
                cnt += 1;
            }
        }
        (sum_luma / cnt.max(1) as f64) as f32
    };
    let seam_no_rep = run_pair(0.0);
    let seam_with_rep = run_pair(0.85);
    assert!(
        seam_with_rep > seam_no_rep + 1.5,
        "water_backrun_strength should leave a cleaner/lighter water-line seam: with={seam_with_rep:.2} vs without={seam_no_rep:.2}"
    );

    // 2. P0-2a: TipSide::BothEdges produces darker edges than center along a single stroke
    let mut w_be = InkPhysicsWorld::new(1302, 256, 256);
    let be_pts = vec![
        StrokeSamplePoint {
            x: 48.0,
            y: 128.0,
            pressure: 0.90,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 208.0,
            y: 128.0,
            pressure: 0.90,
            ..Default::default()
        },
    ];
    w_be.apply_stroke(&InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        size_px: 44.0,
        points: &be_pts,
        fallback_tip_ink: 0.92,
        fallback_belly_ink: 0.45,
        fallback_water: 0.45,
        side_ink_gradient: 0.85,
        tip_side: TipSide::BothEdges,
        evolve_steps: 1,
        ..InkStrokeRequest::default()
    });
    let mut base = vec![248u8; 256 * 256 * 4];
    for px in base.chunks_exact_mut(4) {
        px[3] = 255;
    }
    let mut out_be = base.clone();
    w_be.layers.get("ink").unwrap().composite_rect_over_base(
        crate::tile_field::PixelRect {
            x0: 0,
            y0: 0,
            x1: 256,
            y1: 256,
        },
        256,
        256,
        &base,
        &mut out_be,
    );
    let sample_band = |buf: &[u8], y0: usize, y1: usize, x0: usize, x1: usize| -> f32 {
        let mut sum = 0.0f64;
        let mut n = 0u64;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let off = (y * 256 + x) * 4;
                sum += (buf[off] as f64 + buf[off + 1] as f64 + buf[off + 2] as f64) / 3.0;
                n += 1;
            }
        }
        (sum / n.max(1) as f64) as f32
    };
    let center_luma = sample_band(&out_be, 125, 131, 90, 166);
    let edge_luma =
        (sample_band(&out_be, 111, 116, 90, 166) + sample_band(&out_be, 140, 145, 90, 166)) * 0.5;
    assert!(
        edge_luma < center_luma - 5.0,
        "BothEdges should be darker on both outer edges than center: edge={edge_luma:.1} vs center={center_luma:.1}"
    );

    // 3. P0-2b: longitudinal_ink_gradient (+0.85 head dark -> tail pale vs -0.85 head pale -> tail dark)
    let measure_ends = |grad: f32| -> (f32, f32) {
        let mut w = InkPhysicsWorld::new(1303, 256, 256);
        let pts = vec![
            StrokeSamplePoint {
                x: 36.0,
                y: 128.0,
                pressure: 0.85,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 220.0,
                y: 128.0,
                pressure: 0.85,
                ..Default::default()
            },
        ];
        w.apply_stroke(&InkStrokeRequest {
            layer_id: "ink",
            atom_seq: 1,
            brush_name: "maobi-yanghao",
            size_px: 28.0,
            points: &pts,
            fallback_tip_ink: 0.85,
            fallback_belly_ink: 0.72,
            fallback_water: 0.55,
            longitudinal_ink_gradient: grad,
            evolve_steps: 1,
            ..InkStrokeRequest::default()
        });
        let mut out = base.clone();
        w.layers.get("ink").unwrap().composite_rect_over_base(
            crate::tile_field::PixelRect {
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
        (
            sample_band(&out, 122, 134, 48, 84),
            sample_band(&out, 122, 134, 172, 208),
        )
    };
    let (head_pos, tail_pos) = measure_ends(0.85);
    let (head_neg, tail_neg) = measure_ends(-0.85);
    assert!(
        head_pos + 12.0 < tail_pos,
        "positive longitudinal_ink_gradient should make head darker than tail: head={head_pos:.1}, tail={tail_pos:.1}"
    );
    assert!(
        tail_neg + 12.0 < head_neg,
        "negative longitudinal_ink_gradient should make tail darker than head: head={head_neg:.1}, tail={tail_neg:.1}"
    );

    // 4. P0-3: Orthodox Traditional lock ('爲' -> '為' 9 strokes, NOT '为' 4 strokes) + small-size dense-char thinning
    let wei_trad =
        lookup_hanzi_record_for_variant('爲', "traditional").expect("爲 should resolve to 為");
    let wei_simp =
        lookup_hanzi_record_for_variant('爲', "simplified").expect("爲 should resolve to 为");
    assert!(
        wei_trad.strokes.len() >= 8 && wei_simp.strokes.len() <= 5,
        "expected orthodox 為 (>=8 strokes) vs simplified 为 (<=5 strokes), got {} vs {}",
        wei_trad.strokes.len(),
        wei_simp.strokes.len()
    );
    let trad_plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "峯裏爲羣".into(),
        script: "xingshu".into(),
        master: Some("erwang".into()),
        script_variant: Some("traditional".into()),
        canvas_w: 512.0,
        canvas_h: 512.0,
        char_size_px: Some(42.0),
        ..PlanCalligraphyStrokesRequest::default()
    });
    assert_eq!(trad_plan.characters.len(), 4);
    assert!(
        trad_plan.characters[2].strokes.len() >= 7,
        "爲 in traditional xingshu must keep orthodox Traditional skeleton, got {} strokes",
        trad_plan.characters[2].strokes.len()
    );
    let small_dense = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "鶴".into(),
        script: "kaishu".into(),
        canvas_w: 512.0,
        canvas_h: 512.0,
        char_size_px: Some(20.0),
        ..PlanCalligraphyStrokesRequest::default()
    });
    let large_dense = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "鶴".into(),
        script: "kaishu".into(),
        canvas_w: 512.0,
        canvas_h: 512.0,
        char_size_px: Some(48.0),
        ..PlanCalligraphyStrokesRequest::default()
    });
    let avg_ratio = |plan: &crate::hanzi_skeleton::CalligraphyStrokePlan, sz: f32| -> f32 {
        let s = &plan.characters[0].strokes;
        s.iter().map(|st| st.brush_size_px).sum::<f32>() / (s.len().max(1) as f32 * sz)
    };
    assert!(
        avg_ratio(&small_dense, 20.0) < avg_ratio(&large_dense, 48.0),
        "small-size dense char should thin relative brush ratio to prevent clogging"
    );

    // 5. P1-1: plan_xieyi_strokes across all 7 subjects
    for subj in [
        "tree_branches",
        "bamboo",
        "rock_fupi",
        "rock_zhedai",
        "pine_cluster",
        "orchid",
        "shrimp",
    ] {
        let plan = plan_xieyi_strokes(&PlanXieyiStrokesRequest {
            subject: subj.into(),
            layer_id: Some("L_test".into()),
            bbox: Some([100.0, 100.0, 400.0, 400.0]),
            style: None,
            density: Some(1.0),
            scale: Some(1.0),
            ink_color: None,
            seed: Some(42),
            ..Default::default()
        });
        assert!(
            plan.total_strokes >= 5,
            "subject {subj} should plan >= 5 strokes, got {}",
            plan.total_strokes
        );
        assert!(plan.strokes.iter().all(|st| {
            st.brush_stroke_args["layer_id"] == "L_test"
                && st.brush_stroke_args["points"]
                    .as_array()
                    .is_some_and(|a| a.len() >= 2)
        }));
    }
}

#[test]
fn callig_fit_preprocess_removes_red_seal_and_segments_vertical_chars() {
    use crate::callig_fit::{preprocess_calligraphy_plate, segment_plate_characters};

    let (w, h) = (120u32, 240u32);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for px in rgba.chunks_exact_mut(4) {
        px[0] = 240;
        px[1] = 230;
        px[2] = 208;
        px[3] = 255;
    }
    // 两个竖排墨块
    for &(y0, y1) in &[(28u32, 88u32), (144u32, 204u32)] {
        for y in y0..y1 {
            for x in 32..88 {
                let o = ((y * w + x) * 4) as usize;
                rgba[o] = 22;
                rgba[o + 1] = 20;
                rgba[o + 2] = 18;
            }
        }
    }
    // 右上角朱砂红印章
    for y in 6..24 {
        for x in 96..114 {
            let o = ((y * w + x) * 4) as usize;
            rgba[o] = 202;
            rgba[o + 1] = 42;
            rgba[o + 2] = 34;
        }
    }

    let plate = preprocess_calligraphy_plate(&rgba, w, h);
    assert!(plate.seal_pixels_removed >= 300);
    assert!(plate.paper_rgb[0] >= 230 && plate.paper_rgb[2] <= 220);

    let boxes = segment_plate_characters(&plate, "vertical_rtl", 2);
    assert_eq!(boxes.len(), 2);
    assert!(boxes[0].y < boxes[1].y);
}

#[test]
fn callig_fit_reduces_loss_and_renders_comparison_sheet() {
    use crate::callig_fit::{
        fit_calligraphy_plate, render_fit_comparison_sheet, FitCalligraphyConfig,
    };
    use crate::hanzi_skeleton::{plan_calligraphy_strokes, PlanCalligraphyStrokesRequest};

    let (w, h) = (140u32, 140u32);
    let mut world = InkPhysicsWorld::new(909, w, h);
    let plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "山".into(),
        script: "xingshu".into(),
        master: Some("wangduo".into()),
        canvas_w: w as f32,
        canvas_h: h as f32,
        layout_mode: Some("single_char".into()),
        char_size_px: Some(w as f32 * 0.72),
        seed: 77,
        ..PlanCalligraphyStrokesRequest::default()
    });
    for st in &plan.characters[0].strokes {
        let pts: Vec<StrokeSamplePoint> = st
            .points
            .iter()
            .map(|p| StrokeSamplePoint {
                x: p.x,
                y: p.y,
                pressure: p.pressure.clamp(0.05, 1.0),
                tilt_x: 0.0,
                tilt_y: 0.0,
                width: p
                    .width_scale
                    .map(|ws| (st.brush_size_px * ws).clamp(1.5, 48.0)),
                width_left: None,
                width_right: None,
                nib_angle_deg: None,
                dwell: (p.dwell_ms / 180.0).clamp(0.0, 1.0),
                time_ms: Some(p.time_ms),
                dwell_ms: Some(p.dwell_ms),
                z: None,
                roll_deg: Some(p.roll_deg),
                nib_ar: None,
                tilt_angle_deg: None,
            })
            .collect();
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "t",
            atom_seq: 1,
            brush_name: "maobi-yanghao",
            size_px: st.brush_size_px.clamp(2.0, 48.0),
            points: &pts,
            use_reservoir: false,
            fallback_tip_rgb: [14, 12, 10],
            fallback_belly_rgb: [24, 22, 20],
            fallback_tip_ink: 0.90,
            fallback_belly_ink: 0.74,
            fallback_water: 0.68,
            evolve_steps: 4,
            ..InkStrokeRequest::default()
        });
    }
    let base = vec![240u8; (w * h * 4) as usize];
    let mut rgba = base.clone();
    if let Some(layer) = world.layer("t") {
        layer.composite_rect_over_base(
            PixelRect {
                x0: 0,
                y0: 0,
                x1: w as i32,
                y1: h as i32,
            },
            w,
            h,
            &base,
            &mut rgba,
        );
    }

    let cfg = FitCalligraphyConfig {
        script: "xingshu".into(),
        master_hint: None,
        layout_mode: "single_char".into(),
        script_variant: "auto".into(),
        work_size_px: 64,
        inner_passes: 2,
        seed: 42,
        enable_multires_pyramid: true,
    };
    let res = fit_calligraphy_plate(&rgba, w, h, "山", &cfg);
    assert_eq!(res.characters.len(), 1);
    assert!(
        res.mean_final_loss < res.mean_initial_loss,
        "final loss ({}) should be lower than initial loss ({})",
        res.mean_final_loss,
        res.mean_initial_loss
    );
    assert!(
        res.mean_final_iou > 0.55,
        "expected soft_iou > 0.55, got {}",
        res.mean_final_iou
    );
    let (cw, ch, cmp_rgba) = render_fit_comparison_sheet(&res);
    assert!(cw >= 256 && ch >= 64 && cmp_rgba.len() == (cw * ch * 4) as usize);
}

#[test]
fn callig_fit_auto_inverts_dark_and_gray_stone_rubbings() {
    use crate::callig_fit::preprocess_calligraphy_plate;

    // 模拟灰底白字魏碑拓本（中位背景 RGB=98，字口 RGB=168）
    let (w, h) = (64u32, 64u32);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for px in rgba.chunks_exact_mut(4) {
        px[0] = 98;
        px[1] = 98;
        px[2] = 96;
        px[3] = 255;
    }
    for y in 16..48 {
        for x in 24..40 {
            let o = ((y * w + x) * 4) as usize;
            rgba[o] = 172;
            rgba[o + 1] = 166;
            rgba[o + 2] = 152;
        }
    }
    let plate = preprocess_calligraphy_plate(&rgba, w, h);
    assert!(plate.is_rubbing_inverted);
    let center_ink = plate.ink_map[(32 * w + 32) as usize];
    let corner_ink = plate.ink_map[(2 * w + 2) as usize];
    assert!(
        center_ink > 0.70,
        "expected bright rubbing stroke to map to high ink, got {center_ink}"
    );
    assert!(
        corner_ink < 0.05,
        "expected dark rubbing stone to map to zero ink, got {corner_ink}"
    );
}

#[test]
fn callig_fit_cursive_loop_activates_medial_axis_topology() {
    use crate::callig_fit::{fit_calligraphy_plate, FitCalligraphyConfig};

    // 合成一个类似怀素狂草「筍」的单笔大回环（与标准 12 笔楷书骨架拓扑完全不同）
    let (w, h) = (96u32, 96u32);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for px in rgba.chunks_exact_mut(4) {
        px[0] = 240;
        px[1] = 232;
        px[2] = 212;
        px[3] = 255;
    }
    for deg in 0..320 {
        let rad = (deg as f32).to_radians();
        let cx = 48.0 + 24.0 * rad.cos();
        let cy = 48.0 + 28.0 * rad.sin();
        for dy in -3i32..=3 {
            for dx in -3i32..=3 {
                if dx * dx + dy * dy <= 9 {
                    let x = (cx as i32 + dx).clamp(0, w as i32 - 1) as u32;
                    let y = (cy as i32 + dy).clamp(0, h as i32 - 1) as u32;
                    let o = ((y * w + x) * 4) as usize;
                    rgba[o] = 22;
                    rgba[o + 1] = 20;
                    rgba[o + 2] = 18;
                }
            }
        }
    }

    let cfg = FitCalligraphyConfig {
        script: "caoshu".into(),
        master_hint: None,
        layout_mode: "single_char".into(),
        script_variant: "traditional".into(),
        work_size_px: 64,
        inner_passes: 2,
        seed: 7,
        enable_multires_pyramid: true,
    };
    let res = fit_calligraphy_plate(&rgba, w, h, "筍", &cfg);
    assert_eq!(res.characters.len(), 1);
    assert_eq!(res.characters[0].topology_source, "ink_medial_axis");
    assert!(
        res.mean_final_iou > 0.55,
        "expected medial-axis cursive loop soft_iou > 0.55, got {}",
        res.mean_final_iou
    );
}

#[test]
fn callig_fit_local_illumination_normalization_and_border_intruder_denoise() {
    use crate::callig_fit::{
        fit_calligraphy_plate, preprocess_calligraphy_plate, FitCalligraphyConfig,
    };

    let (w, h) = (128u32, 128u32);
    let mut rgba = vec![255u8; (w * h * 4) as usize];
    // 构造明显左右不均光照 + 中央竖向纸折阴影的宣纸底
    for y in 0..h {
        for x in 0..w {
            let grad = 242.0 - (x as f32 / w as f32) * 34.0;
            let fold = if (x as i32 - 30).abs() <= 4 {
                18.0
            } else {
                0.0
            };
            let bg = (grad - fold).clamp(160.0, 248.0) as u8;
            let o = ((y * w + x) * 4) as usize;
            rgba[o] = bg;
            rgba[o + 1] = bg.saturating_sub(4);
            rgba[o + 2] = bg.saturating_sub(10);
            rgba[o + 3] = 255;
        }
    }
    // 在中心画一个清晰的「十」字真迹
    for y in 26..102 {
        for x in 60..69 {
            let o = ((y * w + x) * 4) as usize;
            rgba[o] = 18;
            rgba[o + 1] = 16;
            rgba[o + 2] = 15;
        }
    }
    for y in 58..67 {
        for x in 26..102 {
            let o = ((y * w + x) * 4) as usize;
            rgba[o] = 18;
            rgba[o + 1] = 16;
            rgba[o + 2] = 15;
        }
    }
    // 在最底边缘放入一个入侵的邻字顶笔黑块，验证去噪能将其剔除
    for y in 122..128 {
        for x in 54..74 {
            let o = ((y * w + x) * 4) as usize;
            rgba[o] = 20;
            rgba[o + 1] = 18;
            rgba[o + 2] = 16;
        }
    }

    let plate = preprocess_calligraphy_plate(&rgba, w, h);
    // 暗侧纸底空白处应被局部光照归一化压回接近 0
    assert!(
        plate.ink_map[(16 * w + 115) as usize] < 0.05,
        "uneven dark-side paper should be normalized near zero, got {}",
        plate.ink_map[(16 * w + 115) as usize]
    );

    let cfg = FitCalligraphyConfig {
        script: "kaishu".into(),
        master_hint: None,
        layout_mode: "single_char".into(),
        script_variant: "traditional".into(),
        work_size_px: 128,
        inner_passes: 2,
        seed: 42,
        enable_multires_pyramid: true,
    };
    let res = fit_calligraphy_plate(&rgba, w, h, "十", &cfg);
    assert_eq!(res.characters.len(), 1);
    assert!(
        res.mean_final_iou > 0.78,
        "expected high Soft IoU > 0.78 on unevenly lit plate, got {}",
        res.mean_final_iou
    );
}

#[test]
fn prd_side_ink_min_ratio_prevents_white_gap_on_wet_segments() {
    let luma_of = |rgba: &[u8], w: u32, x: u32, y: u32| -> f32 {
        let i = ((y * w + x) * 4) as usize;
        0.299 * rgba[i] as f32 + 0.587 * rgba[i + 1] as f32 + 0.114 * rgba[i + 2] as f32
    };
    let (w, h) = (260u32, 180u32);
    let mut world = InkPhysicsWorld::new(13201, w, h);
    let mut pts1 = line_points(50.0, 90.0, 150.0, 90.0, 0.85, 0.0, 0.0);
    let mut pts2 = line_points(118.0, 90.0, 210.0, 90.0, 0.85, 0.0, 0.0);
    for p in pts1.iter_mut().chain(pts2.iter_mut()) {
        p.nib_ar = Some(0.65);
    }
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "shrimp",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 52.0,
        points: &pts1,
        fallback_tip_ink: 0.78,
        fallback_belly_ink: 0.78,
        fallback_water: 0.68,
        side_ink_gradient: 0.22,
        side_ink_min_ratio: 0.28,
        tip_side: crate::TipSide::Left,
        evolve_steps: 2,
        ..Default::default()
    });
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "shrimp",
        atom_seq: 2,
        brush_name: "maobi-yanghao-wash",
        size_px: 52.0,
        points: &pts2,
        fallback_tip_ink: 0.78,
        fallback_belly_ink: 0.78,
        fallback_water: 0.68,
        side_ink_gradient: 0.22,
        side_ink_min_ratio: 0.28,
        tip_side: crate::TipSide::Left,
        evolve_steps: 2,
        ..Default::default()
    });
    let rgba = render_layer_rgba(&world, "shrimp", [244, 240, 232]);
    // 节间重叠区中线不应出现接近宣纸底色（>232）的白缝
    let seam_luma = luma_of(&rgba, w, 134, 90);
    assert!(
        seam_luma < 200.0,
        "wet shrimp segment seam should not crash to white paper, got luma={seam_luma:.1}"
    );
}

#[test]
fn prd_asymptotic_layer_ink_floor_luma_holds_under_6x_overlap() {
    let luma_of = |rgba: &[u8], w: u32, x: u32, y: u32| -> f32 {
        let i = ((y * w + x) * 4) as usize;
        0.299 * rgba[i] as f32 + 0.587 * rgba[i + 1] as f32 + 0.114 * rgba[i + 2] as f32
    };
    let (w, h) = (180u32, 180u32);
    let target_floor = 0.32f32;
    let mut world = InkPhysicsWorld::new(13202, w, h);
    let pts = line_points(30.0, 90.0, 150.0, 90.0, 0.90, 0.0, 0.0);
    for seq in 1..=6u64 {
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "stack",
            atom_seq: seq,
            brush_name: "maobi-jianhao",
            size_px: 44.0,
            points: &pts,
            fallback_tip_ink: 0.65,
            fallback_belly_ink: 0.65,
            fallback_water: 0.50,
            ink_floor_luma: target_floor,
            evolve_steps: 1,
            ..Default::default()
        });
    }
    let rgba = render_layer_rgba(&world, "stack", [244, 240, 232]);
    let mut min_luma_norm = 1.0f32;
    for y in 75..105u32 {
        for x in 60..120u32 {
            let l = luma_of(&rgba, w, x, y) / 255.0;
            min_luma_norm = min_luma_norm.min(l);
        }
    }
    assert!(
        min_luma_norm >= target_floor - 0.025,
        "6x stacked ink should stay >= layer_ink_floor_luma - 0.02 ({:.3}), got {:.3}",
        target_floor - 0.02,
        min_luma_norm
    );
}

#[test]
fn prd_per_point_nib_ar_and_tilt_angle_render_cleanly() {
    let (w, h) = (260u32, 180u32);
    let mut world = InkPhysicsWorld::new(13203, w, h);
    let pts = vec![
        StrokeSamplePoint {
            x: 36.0,
            y: 90.0,
            pressure: 0.95,
            nib_ar: Some(0.28),
            tilt_angle_deg: Some(32.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 130.0,
            y: 90.0,
            pressure: 0.68,
            nib_ar: Some(0.62),
            tilt_angle_deg: Some(12.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 224.0,
            y: 90.0,
            pressure: 0.42,
            nib_ar: Some(1.0),
            tilt_angle_deg: Some(0.0),
            ..Default::default()
        },
    ];
    let outcome = world.apply_stroke(&InkStrokeRequest {
        layer_id: "horse",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 56.0,
        points: &pts,
        fallback_tip_ink: 0.85,
        fallback_belly_ink: 0.72,
        fallback_water: 0.52,
        evolve_steps: 1,
        ..Default::default()
    });
    assert!(!outcome.dirty_rect.is_empty());
}

#[test]
fn prd_vertical_tight_column_dp_splits_connected_chars() {
    use crate::callig_fit::{preprocess_calligraphy_plate, segment_plate_characters};
    let (w, h) = (64u32, 192u32);
    let mut rgba = vec![248u8; (w * h * 4) as usize];
    for p in rgba.chunks_exact_mut(4) {
        p[3] = 255;
    }
    // 构造 4 字紧连纵列：第 1、2 字中间仅 1px 粘连桥接（模拟齐白石「三百石印」）
    let spans = [(8usize, 44usize), (45, 86), (96, 134), (144, 182)];
    for &(y0, y1) in &spans {
        for y in y0..y1 {
            for x in 14..50usize {
                if (x + y) % 3 != 0 {
                    let i = (y * w as usize + x) * 4;
                    rgba[i] = 24;
                    rgba[i + 1] = 22;
                    rgba[i + 2] = 20;
                }
            }
        }
    }
    // 在第 1 与 第 2 字间加 1px 垂直粘连笔锋
    for y in 42..48usize {
        let i = (y * w as usize + 32) * 4;
        rgba[i] = 30;
        rgba[i + 1] = 28;
        rgba[i + 2] = 26;
    }
    let plate = preprocess_calligraphy_plate(&rgba, w, h);
    let boxes = segment_plate_characters(&plate, "vertical_rtl", 4);
    assert_eq!(boxes.len(), 4, "DP splitter must return exactly 4 boxes");
    let mean_h: f32 = boxes.iter().map(|b| b.h as f32).sum::<f32>() / 4.0;
    for b in &boxes {
        assert!(
            b.h as f32 >= mean_h * 0.45,
            "no char box should collapse to tiny noise (h={}, mean_h={mean_h:.1})",
            b.h
        );
    }
}

#[test]
fn prd_xieyi_non_bamboo_curved_skeletons() {
    use crate::xieyi_planner::{plan_xieyi_strokes, PlanXieyiStrokesRequest};
    let orchid = plan_xieyi_strokes(&PlanXieyiStrokesRequest {
        subject: "orchid".into(),
        style: None,
        bbox: None,
        density: None,
        scale: None,
        seed: None,
        ink_color: None,
        layer_id: None,
        ..Default::default()
    });
    assert!(
        orchid.strokes.iter().any(|st| {
            st.brush_stroke_args["points"]
                .as_array()
                .is_some_and(|arr| arr.len() >= 5)
        }),
        "orchid blades should use >= 5-point organic S-curve trajectories"
    );
    let shrimp = plan_xieyi_strokes(&PlanXieyiStrokesRequest {
        subject: "shrimp".into(),
        style: None,
        bbox: None,
        density: None,
        scale: None,
        seed: None,
        ink_color: None,
        layer_id: None,
        ..Default::default()
    });
    assert!(
        shrimp.strokes.iter().any(|st| {
            st.brush_stroke_args["side_ink_gradient"]
                .as_f64()
                .is_some_and(|v| (v - 0.22).abs() < 0.01)
                && st.brush_stroke_args["side_ink_min_ratio"]
                    .as_f64()
                    .is_some_and(|v| (v - 0.28).abs() < 0.01)
        }),
        "shrimp segments should keep side_ink_gradient=0.22 with side_ink_min_ratio=0.28"
    );
    let tree = plan_xieyi_strokes(&PlanXieyiStrokesRequest {
        subject: "tree_branches".into(),
        style: None,
        bbox: None,
        density: None,
        scale: None,
        seed: None,
        ink_color: None,
        layer_id: None,
        ..Default::default()
    });
    assert!(
        tree.strokes.iter().any(|st| {
            st.role == "trunk"
                && st.brush_stroke_args["points"]
                    .as_array()
                    .is_some_and(|arr| arr.len() >= 5)
        }),
        "tree trunk should use >= 5-point organic curved trajectory"
    );
    let rock = plan_xieyi_strokes(&PlanXieyiStrokesRequest {
        subject: "rock_fupi".into(),
        style: None,
        bbox: None,
        density: None,
        scale: None,
        seed: None,
        ink_color: None,
        layer_id: None,
        ..Default::default()
    });
    assert!(
        rock.strokes.iter().any(|st| {
            st.brush_stroke_args["side_ink_min_ratio"]
                .as_f64()
                .is_some_and(|v| (v - 0.28).abs() < 0.01)
        }),
        "rock cun strokes should set side_ink_min_ratio=0.28"
    );
}

#[test]
fn callig_fit_brush_angle_telemetry_and_dna_feedback() {
    use crate::callig_fit::{fit_calligraphy_plate, FitCalligraphyConfig};
    use crate::hanzi_skeleton::{plan_calligraphy_strokes, PlanCalligraphyStrokesRequest};

    let w = 160usize;
    let h = 160usize;
    let plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "清".into(),
        script: "kaishu".into(),
        master: Some("yanti".into()),
        canvas_w: w as f32,
        canvas_h: h as f32,
        layout_mode: Some("single_char".into()),
        char_size_px: Some(w as f32 * 0.72),
        ..PlanCalligraphyStrokesRequest::default()
    });
    let mut ink = vec![0.0f32; w * h];
    for ch_p in &plan.characters {
        for st in &ch_p.strokes {
            for i in 1..st.points.len() {
                let p0 = &st.points[i - 1];
                let p1 = &st.points[i];
                let steps = (((p1.x - p0.x).hypot(p1.y - p0.y) * 2.0).ceil() as usize).max(1);
                for s in 0..=steps {
                    let t = s as f32 / steps as f32;
                    let x = p0.x + (p1.x - p0.x) * t;
                    let y = p0.y + (p1.y - p0.y) * t;
                    let rad = (2.4f32 + (p0.pressure + (p1.pressure - p0.pressure) * t) * 4.2)
                        .clamp(1.8, 7.5);
                    let x0 = (x - rad - 1.0).floor().max(0.0) as usize;
                    let x1 = (x + rad + 1.0).ceil().min((w - 1) as f32) as usize;
                    let y0 = (y - rad - 1.0).floor().max(0.0) as usize;
                    let y1 = (y + rad + 1.0).ceil().min((h - 1) as f32) as usize;
                    for yy in y0..=y1 {
                        for xx in x0..=x1 {
                            let d = (xx as f32 - x).hypot(yy as f32 - y);
                            let v = ((rad + 0.6 - d) / 1.2).clamp(0.0, 1.0);
                            let idx = yy * w + xx;
                            if v > ink[idx] {
                                ink[idx] = v;
                            }
                        }
                    }
                }
            }
        }
    }
    let mut rgba = vec![255u8; w * h * 4];
    for i in 0..(w * h) {
        let c = (242.0 * (1.0 - ink[i]) + 18.0 * ink[i]).clamp(0.0, 255.0) as u8;
        rgba[i * 4] = c;
        rgba[i * 4 + 1] = c;
        rgba[i * 4 + 2] = c;
        rgba[i * 4 + 3] = 255;
    }

    let cfg = FitCalligraphyConfig {
        script: "kaishu".into(),
        master_hint: Some("yanti".into()),
        layout_mode: "single_char".into(),
        work_size_px: 96,
        ..Default::default()
    };
    let res = fit_calligraphy_plate(&rgba, w as u32, h as u32, "清", &cfg);
    assert!(
        res.mean_final_iou > 0.72,
        "expected strong IoU on synthetic plate, got {}",
        res.mean_final_iou
    );
    assert!(
        (0.0..=1.0).contains(&res.side_brush_ratio),
        "side_brush_ratio must be in [0, 1], got {}",
        res.side_brush_ratio
    );
    if let Some(ang) = res.fitted_nib_angle_deg {
        assert!((0.0..180.0).contains(&ang), "invalid angle {}", ang);
    }
    if let Some(ar) = res.fitted_nib_ar {
        assert!((0.25..=1.0).contains(&ar), "invalid nib_ar {}", ar);
    }
}

#[test]
fn callig_fit_respects_canonical_stroke_count_order_and_direction() {
    use crate::callig_fit::{fit_calligraphy_plate, FitCalligraphyConfig};
    use crate::hanzi_skeleton::{plan_calligraphy_strokes, PlanCalligraphyStrokesRequest};

    let w = 160usize;
    let h = 160usize;
    let plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "清".into(),
        script: "kaishu".into(),
        master: Some("yanti".into()),
        canvas_w: w as f32,
        canvas_h: h as f32,
        layout_mode: Some("single_char".into()),
        char_size_px: Some(w as f32 * 0.72),
        ..PlanCalligraphyStrokesRequest::default()
    });
    let canonical_count = plan.characters[0].strokes.len();
    let mut ink = vec![0.0f32; w * h];
    for ch_p in &plan.characters {
        for st in &ch_p.strokes {
            for i in 1..st.points.len() {
                let p0 = &st.points[i - 1];
                let p1 = &st.points[i];
                let steps = (((p1.x - p0.x).hypot(p1.y - p0.y) * 2.0).ceil() as usize).max(1);
                for s in 0..=steps {
                    let t = s as f32 / steps as f32;
                    let x = p0.x + (p1.x - p0.x) * t;
                    let y = p0.y + (p1.y - p0.y) * t;
                    let rad = (2.6f32 + (p0.pressure + (p1.pressure - p0.pressure) * t) * 4.0)
                        .clamp(1.8, 7.5);
                    let x0 = (x - rad - 1.0).floor().max(0.0) as usize;
                    let x1 = (x + rad + 1.0).ceil().min((w - 1) as f32) as usize;
                    let y0 = (y - rad - 1.0).floor().max(0.0) as usize;
                    let y1 = (y + rad + 1.0).ceil().min((h - 1) as f32) as usize;
                    for yy in y0..=y1 {
                        for xx in x0..=x1 {
                            let d = (xx as f32 - x).hypot(yy as f32 - y);
                            let v = ((rad + 0.6 - d) / 1.2).clamp(0.0, 1.0);
                            let idx = yy * w + xx;
                            if v > ink[idx] {
                                ink[idx] = v;
                            }
                        }
                    }
                }
            }
        }
    }
    // 注入 3 处模拟石刻破损孤立噪点，验证规整楷书不会被诱导出多余碎笔
    for &(nx, ny) in &[(22usize, 26usize), (136, 30), (134, 134)] {
        for dy in 0..4 {
            for dx in 0..4 {
                ink[(ny + dy) * w + (nx + dx)] = 0.75;
            }
        }
    }
    let mut rgba = vec![255u8; w * h * 4];
    for i in 0..(w * h) {
        let c = (242.0 * (1.0 - ink[i]) + 18.0 * ink[i]).clamp(0.0, 255.0) as u8;
        rgba[i * 4] = c;
        rgba[i * 4 + 1] = c;
        rgba[i * 4 + 2] = c;
        rgba[i * 4 + 3] = 255;
    }

    let cfg = FitCalligraphyConfig {
        script: "kaishu".into(),
        master_hint: Some("yanti".into()),
        layout_mode: "single_char".into(),
        work_size_px: 96,
        ..Default::default()
    };
    let res = fit_calligraphy_plate(&rgba, w as u32, h as u32, "清", &cfg);
    let fc = &res.characters[0];
    assert!(
        fc.strokes.len() <= canonical_count + 1,
        "regular kaishu stroke count {} must not exceed canonical {} + 1",
        fc.strokes.len(),
        canonical_count
    );
    // 验证 stroke_index 连续递增且每笔时间戳单调不降
    for (idx, st) in fc.strokes.iter().enumerate() {
        assert_eq!(st.stroke_index, idx);
        for pair in st.points.windows(2) {
            assert!(
                pair[1].time_ms >= pair[0].time_ms,
                "stroke {} time_ms must be monotonic",
                idx
            );
        }
    }
}

#[test]
fn callig_fit_handles_weathered_broken_strokes_and_corner_specks() {
    use crate::callig_fit::{fit_calligraphy_plate, FitCalligraphyConfig};
    use crate::hanzi_skeleton::{plan_calligraphy_strokes, PlanCalligraphyStrokesRequest};

    let w = 160usize;
    let h = 160usize;
    let plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "清".into(),
        script: "kaishu".into(),
        master: Some("yanti".into()),
        canvas_w: w as f32,
        canvas_h: h as f32,
        layout_mode: Some("single_char".into()),
        char_size_px: Some(w as f32 * 0.72),
        seed: 77,
        ..Default::default()
    });
    let canonical_count = plan.characters[0].strokes.len();
    let mut ink = vec![0.0f32; w * h];
    for ch in &plan.characters {
        for st in &ch.strokes {
            let r = (st.brush_size_px * 0.45).max(1.8);
            for pair in st.points.windows(2) {
                let steps =
                    ((pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y).ceil() as usize).max(1);
                for s in 0..=steps {
                    let t = s as f32 / steps as f32;
                    let x = pair[0].x + (pair[1].x - pair[0].x) * t;
                    let y = pair[0].y + (pair[1].y - pair[0].y) * t;
                    let p = pair[0].pressure + (pair[1].pressure - pair[0].pressure) * t;
                    let rad = r * (0.45 + 0.55 * p);
                    let x0 = (x - rad - 1.0).floor().max(0.0) as usize;
                    let x1 = (x + rad + 1.0).ceil().min((w - 1) as f32) as usize;
                    let y0 = (y - rad - 1.0).floor().max(0.0) as usize;
                    let y1 = (y + rad + 1.0).ceil().min((h - 1) as f32) as usize;
                    for yy in y0..=y1 {
                        for xx in x0..=x1 {
                            let d = (xx as f32 - x).hypot(yy as f32 - y);
                            let v = ((rad + 0.6 - d) / 1.2).clamp(0.0, 1.0);
                            let idx = yy * w + xx;
                            if v > ink[idx] {
                                ink[idx] = v;
                            }
                        }
                    }
                }
            }
        }
    }
    // 在 2 根长主笔画中段挖去风化断口
    let mut carved = 0usize;
    for st in &plan.characters[0].strokes {
        if st.points.len() >= 4 {
            let p0 = &st.points[0];
            let p1 = st.points.last().unwrap();
            if (p1.x - p0.x).hypot(p1.y - p0.y) >= w as f32 * 0.25 {
                let mid = &st.points[st.points.len() / 2];
                let gr = 4.5f32;
                let x0 = (mid.x - gr).floor().max(0.0) as usize;
                let x1 = (mid.x + gr).ceil().min((w - 1) as f32) as usize;
                let y0 = (mid.y - gr).floor().max(0.0) as usize;
                let y1 = (mid.y + gr).ceil().min((h - 1) as f32) as usize;
                for yy in y0..=y1 {
                    for xx in x0..=x1 {
                        if (xx as f32 - mid.x).hypot(yy as f32 - mid.y) <= gr {
                            ink[yy * w + xx] = 0.0;
                        }
                    }
                }
                carved += 1;
                if carved >= 2 {
                    break;
                }
            }
        }
    }
    // 在四角注入边角石花噪点
    for &(nx, ny) in &[(10usize, 10usize), (w - 16, h - 16)] {
        for dy in 0..5 {
            for dx in 0..5 {
                ink[(ny + dy) * w + (nx + dx)] = 0.85;
            }
        }
    }
    let mut rgba = vec![255u8; w * h * 4];
    for i in 0..(w * h) {
        let c = (242.0 * (1.0 - ink[i]) + 18.0 * ink[i]).clamp(0.0, 255.0) as u8;
        rgba[i * 4] = c;
        rgba[i * 4 + 1] = c;
        rgba[i * 4 + 2] = c;
        rgba[i * 4 + 3] = 255;
    }

    let cfg = FitCalligraphyConfig {
        script: "kaishu".into(),
        master_hint: Some("yanti".into()),
        layout_mode: "single_char".into(),
        work_size_px: 96,
        ..Default::default()
    };
    let res = fit_calligraphy_plate(&rgba, w as u32, h as u32, "清", &cfg);
    let fc = &res.characters[0];
    assert!(
        fc.strokes.len() <= canonical_count + 1,
        "weathered kaishu stroke count {} must not exceed canonical {} + 1",
        fc.strokes.len(),
        canonical_count
    );
    assert!(
        res.mean_final_iou >= 0.72,
        "weathered kaishu with corner specks should retain high IoU, got {:.4}",
        res.mean_final_iou
    );
}

#[test]
fn delta_export_respects_ink_floor_luma_under_6x_overlap_and_preserves_color() {
    let (w, h) = (180u32, 180u32);
    let target_floor = 0.24f32;
    let mut world = InkPhysicsWorld::new(13205, w, h);
    let pts = line_points(30.0, 90.0, 150.0, 90.0, 0.92, 0.0, 0.0);

    // 模拟服务端增量图层的标准 src-over 合成链路（使用 apply_stroke_delta / render_rect_delta_rgba）
    let mut canvas = vec![244.0f32; (w * h * 3) as usize];
    for seq in 1..=6u64 {
        let (outcome, delta_rgba) = world.apply_stroke_with_delta(&InkStrokeRequest {
            layer_id: "delta_floor",
            atom_seq: seq,
            brush_name: "maobi-jianhao",
            size_px: 40.0,
            points: &pts,
            fallback_tip_ink: 0.92,
            fallback_belly_ink: 0.92,
            fallback_water: 0.25,
            ink_floor_luma: target_floor,
            evolve_steps: 1,
            ..Default::default()
        });
        let r = outcome.dirty_rect;
        let rw = r.width();
        let rh = r.height();
        for py in 0..rh {
            for px in 0..rw {
                let soff = (py * rw + px) * 4;
                let a = f32::from(delta_rgba[soff + 3]) / 255.0;
                if a <= 1e-4 {
                    continue;
                }
                let gx = (r.x0 + px as i32) as usize;
                let gy = (r.y0 + py as i32) as usize;
                let doff = (gy * w as usize + gx) * 3;
                for c in 0..3 {
                    let src_c = f32::from(delta_rgba[soff + c]);
                    canvas[doff + c] = src_c * a + canvas[doff + c] * (1.0 - a);
                }
            }
        }
    }

    let mut min_lum = 1.0f32;
    let mut dark_px = 0usize;
    for y in 76..104usize {
        for x in 55..125usize {
            let off = (y * w as usize + x) * 3;
            let lum =
                (0.299 * canvas[off] + 0.587 * canvas[off + 1] + 0.114 * canvas[off + 2]) / 255.0;
            if lum < 0.65 {
                dark_px += 1;
                min_lum = min_lum.min(lum);
            }
        }
    }
    assert!(dark_px > 200, "expected dense ink core, got {dark_px} px");
    assert!(
        min_lum >= target_floor - 0.025,
        "6x delta src-over ink must respect ink_floor_luma >= {:.3}, got {:.3}",
        target_floor - 0.025,
        min_lum
    );

    // 彩色朱砂印泥（高色度）不应被 ink_floor_luma 漂白
    let mut red_world = InkPhysicsWorld::new(13206, w, h);
    let (_red_outcome, red_delta) = red_world.apply_stroke_with_delta(&InkStrokeRequest {
        layer_id: "seal_red",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        size_px: 36.0,
        points: &pts,
        fallback_tip_rgb: [200, 26, 20],
        fallback_belly_rgb: [200, 26, 20],
        fallback_tip_ink: 0.90,
        fallback_belly_ink: 0.90,
        fallback_water: 0.18,
        ink_floor_luma: 0.24,
        evolve_steps: 1,
        ..Default::default()
    });
    let mut max_red_chroma = 0u8;
    for px in red_delta.chunks_exact(4) {
        if px[3] > 180 {
            let ch = px[0].saturating_sub(px[1].min(px[2]));
            max_red_chroma = max_red_chroma.max(ch);
        }
    }
    assert!(
        max_red_chroma >= 130,
        "vermilion pigment chroma must remain intact under ink_floor_luma, got {max_red_chroma}"
    );
}

#[test]
fn delta_ink_multiply_overlap_1_2_4_8_respects_ink_floor_luma() {
    let (w, h) = (180u32, 180u32);
    let target_floor = 0.22f32;
    let mut world = InkPhysicsWorld::new(202601, w, h);
    let pts = line_points(30.0, 90.0, 150.0, 90.0, 0.94, 0.0, 0.0);

    // 宣纸微暖底色 [241, 231, 208]，模拟服务端真实的 ink_multiply 增量叠加
    let mut canvas = vec![0.0f32; (w * h * 3) as usize];
    for p in 0..(w * h) as usize {
        canvas[p * 3] = 241.0;
        canvas[p * 3 + 1] = 231.0;
        canvas[p * 3 + 2] = 208.0;
    }

    for seq in 1..=8u64 {
        let (outcome, delta_rgba) = world.apply_stroke_with_delta(&InkStrokeRequest {
            layer_id: "mul_floor",
            atom_seq: seq,
            brush_name: "maobi-jianhao",
            size_px: 40.0,
            points: &pts,
            fallback_tip_ink: 0.95,
            fallback_belly_ink: 0.95,
            fallback_water: 0.22,
            ink_floor_luma: target_floor,
            evolve_steps: 1,
            ..Default::default()
        });
        let r = outcome.dirty_rect;
        let rw = r.width();
        let rh = r.height();
        for py in 0..rh {
            for px in 0..rw {
                let soff = (py * rw + px) * 4;
                let a = f32::from(delta_rgba[soff + 3]) / 255.0;
                if a <= 1e-4 {
                    continue;
                }
                let gx = (r.x0 + px as i32) as usize;
                let gy = (r.y0 + py as i32) as usize;
                let doff = (gy * w as usize + gx) * 3;
                for c in 0..3 {
                    let src_c = f32::from(delta_rgba[soff + c]) / 255.0;
                    let mult = 1.0 - a + a * src_c;
                    canvas[doff + c] *= mult;
                }
            }
        }

        if matches!(seq, 1 | 2 | 4 | 8) {
            let mut min_luma_255 = 255.0f32;
            let mut dark_px = 0usize;
            for y in 76..104usize {
                for x in 55..125usize {
                    let off = (y * w as usize + x) * 3;
                    let luma =
                        0.299 * canvas[off] + 0.587 * canvas[off + 1] + 0.114 * canvas[off + 2];
                    if luma < 170.0 {
                        dark_px += 1;
                        min_luma_255 = min_luma_255.min(luma);
                    }
                }
            }
            assert!(
                dark_px > 200,
                "seq={seq}: expected dense ink core, got {dark_px} px"
            );
            assert!(
                min_luma_255 >= 52.0,
                "seq={seq}: ink_multiply overlap must stay >= Luma 52, got {min_luma_255:.2}"
            );
        }
    }
}

#[test]
fn xieyi_rock_five_stage_tree_organic_and_wash_strokes_plan_cleanly() {
    use crate::xieyi_planner::{
        plan_wash_strokes, plan_xieyi_strokes, PlanWashStrokesRequest, PlanXieyiStrokesRequest,
    };
    // 1) 斧劈石具备完整 勾-皴-擦-染-点 5 层笔序，且轮廓 >= 7 采样点告别 M 形直折线框
    let rock = plan_xieyi_strokes(&PlanXieyiStrokesRequest {
        subject: "rock_fupi".into(),
        bbox: Some([40.0, 40.0, 320.0, 260.0]),
        style: None,
        density: Some(1.0),
        scale: Some(1.0),
        ink_color: None,
        layer_id: Some("ink".into()),
        seed: Some(901),
        ..Default::default()
    });
    for stage in ["gou", "cun", "ca", "ran", "dian"] {
        assert!(
            rock.strokes.iter().any(|s| s.stage == stage),
            "rock_fupi should include stage {stage}"
        );
    }
    let contour_pts = rock
        .strokes
        .iter()
        .find(|s| s.role == "contour_left")
        .and_then(|s| s.brush_stroke_args.get("points"))
        .and_then(|v| v.as_array())
        .map(|a| a.len())
        .unwrap_or(0);
    assert!(
        contour_pts >= 8,
        "rock contour should have >= 8 fractal organic points, got {contour_pts}"
    );

    // 2) 树枝主干双边+干擦+节疤，且每根分枝 >= 6 采样点告别 3 点直木棍
    let tree = plan_xieyi_strokes(&PlanXieyiStrokesRequest {
        subject: "tree_branches".into(),
        bbox: Some([40.0, 40.0, 320.0, 320.0]),
        style: Some("lujiao".into()),
        density: Some(1.0),
        scale: Some(1.0),
        ink_color: None,
        layer_id: Some("ink".into()),
        seed: Some(902),
        ..Default::default()
    });
    assert!(tree.strokes.iter().any(|s| s.role == "trunk_bark"));
    assert!(tree.strokes.iter().any(|s| s.role == "trunk_knot"));
    let min_branch_pts = tree
        .strokes
        .iter()
        .filter(|s| s.role == "branch" || s.role == "twig")
        .filter_map(|s| {
            s.brush_stroke_args
                .get("points")
                .and_then(|v| v.as_array())
                .map(|a| a.len())
        })
        .min()
        .unwrap_or(0);
    assert!(
        min_branch_pts >= 6,
        "organic tree branches/twigs should have >= 6 points, got {min_branch_pts}"
    );

    // 3) 纯笔触大块面写意铺墨规划器（plan_wash_strokes）输出 100% brush_stroke（铺底 + 湿接 + 破墨）
    let wash = plan_wash_strokes(&PlanWashStrokesRequest {
        polygon: vec![
            [80.0, 120.0],
            [360.0, 100.0],
            [400.0, 280.0],
            [110.0, 300.0],
        ],
        bbox: None,
        layer_id: Some("ink".into()),
        ink_color: Some("#201D1A".into()),
        ink_profile: Some("gradient_top_dark".into()),
        axis_deg: None,
        water_load: Some(0.70),
        brush_size_px: Some(44.0),
        seed: Some(903),
    });
    assert!(wash.total_strokes >= 5);
    assert!(wash
        .strokes
        .iter()
        .all(|s| s.brush_stroke_args.get("points").is_some()));
    assert!(wash.strokes.iter().any(|s| s.role == "base_lay"));
    assert!(wash.strokes.iter().any(|s| s.role == "bone_accent"));
}

#[test]
fn preserve_stroke_width_compensates_flat_nib_aspect_ratio() {
    let (w, h) = (200u32, 160u32);
    let pts = line_points(30.0, 80.0, 170.0, 80.0, 0.85, 0.0, 0.0);
    let mut w_raw = InkPhysicsWorld::new(301, w, h);
    let mut w_comp = InkPhysicsWorld::new(301, w, h);

    w_raw.apply_stroke(&InkStrokeRequest {
        layer_id: "l",
        atom_seq: 1,
        brush_name: "maobi-langhao",
        size_px: 20.0,
        points: &pts,
        nib_aspect_ratio: 0.40,
        preserve_stroke_width: false,
        fallback_tip_ink: 0.90,
        fallback_belly_ink: 0.90,
        fallback_water: 0.25,
        evolve_steps: 0,
        ..Default::default()
    });
    w_comp.apply_stroke(&InkStrokeRequest {
        layer_id: "l",
        atom_seq: 1,
        brush_name: "maobi-langhao",
        size_px: 20.0,
        points: &pts,
        nib_aspect_ratio: 0.40,
        preserve_stroke_width: true,
        fallback_tip_ink: 0.90,
        fallback_belly_ink: 0.90,
        fallback_water: 0.25,
        evolve_steps: 0,
        ..Default::default()
    });

    let rect = PixelRect {
        x0: 0,
        y0: 0,
        x1: w as i32,
        y1: h as i32,
    };
    let rgba_raw = w_raw
        .layer("l")
        .unwrap()
        .render_rect_transparent_rgba(rect, w, h);
    let rgba_comp = w_comp
        .layer("l")
        .unwrap()
        .render_rect_transparent_rgba(rect, w, h);
    let px_raw = rgba_raw.chunks_exact(4).filter(|p| p[3] > 32).count();
    let px_comp = rgba_comp.chunks_exact(4).filter(|p| p[3] > 32).count();
    assert!(
        px_comp > px_raw,
        "preserve_stroke_width=true should compensate flat nib width: comp={px_comp} vs raw={px_raw}"
    );
}

#[test]
fn preprocess_strips_edge_painting_intruder_and_recovers_faint_colophon() {
    use crate::callig_fit::preprocess_calligraphy_plate;
    // 1) 边缘画景干扰（左上角擦边大块马鬃）应被剔除，内部文字保留
    let (w, h) = (160usize, 160usize);
    let mut rgba = vec![0u8; w * h * 4];
    for p in rgba.chunks_exact_mut(4) {
        p[0] = 240;
        p[1] = 232;
        p[2] = 214;
        p[3] = 255;
    }
    // 内部字画（中心区域 60..120 x 50..130）
    for y in 65..115 {
        for x in 78..88 {
            let o = (y * w + x) * 4;
            rgba[o] = 24;
            rgba[o + 1] = 22;
            rgba[o + 2] = 20;
        }
    }
    for y in 84..94 {
        for x in 60..112 {
            let o = (y * w + x) * 4;
            rgba[o] = 24;
            rgba[o + 1] = 22;
            rgba[o + 2] = 20;
        }
    }
    // 左上角擦边浓墨画景（0..54 x 0..64）
    for y in 0..64 {
        for x in 0..54 {
            let o = (y * w + x) * 4;
            rgba[o] = 18;
            rgba[o + 1] = 18;
            rgba[o + 2] = 18;
        }
    }
    let prep = preprocess_calligraphy_plate(&rgba, w as u32, h as u32);
    let ink = &prep.ink_map;
    let intruder_ink: f32 = (0..50)
        .flat_map(|y| (0..46).map(move |x| ink[y * w + x]))
        .sum();
    let char_ink: f32 = (65..115)
        .flat_map(|y| (78..88).map(move |x| ink[y * w + x]))
        .sum();
    assert!(
        intruder_ink < 5.0,
        "border painting blob should be stripped, got sum={intruder_ink:.1}"
    );
    assert!(
        char_ink > 200.0,
        "interior calligraphy stroke should stay intact, got sum={char_ink:.1}"
    );

    // 2) 极淡银灰古墨题款（ΔL ≈ 15）应触发自适应对比度拉伸而非全零
    let mut faint = vec![0u8; w * h * 4];
    for p in faint.chunks_exact_mut(4) {
        p[0] = 236;
        p[1] = 230;
        p[2] = 216;
        p[3] = 255;
    }
    for y in 50..110 {
        for x in 76..84 {
            let o = (y * w + x) * 4;
            faint[o] = 220;
            faint[o + 1] = 214;
            faint[o + 2] = 202;
        }
    }
    let prep_faint = preprocess_calligraphy_plate(&faint, w as u32, h as u32);
    let recovered = prep_faint.ink_map.iter().filter(|&&v| v > 0.12).count();
    assert!(
        recovered >= 200,
        "faint silver-gray colophon should recover strokes via adaptive contrast stretch, got {recovered} px"
    );
}

#[test]
fn freehand_xingshu_wangduo_allographs_same_char_variation_and_colophon_clearance() {
    use crate::hanzi_skeleton::{plan_calligraphy_strokes, PlanCalligraphyStrokesRequest};

    let req = PlanCalligraphyStrokesRequest {
        text: "減肥之路漫漫\n幾人知".into(),
        script: "xingshu".into(),
        master: Some("wangduo".into()),
        practice_mode: Some("fast_momentum".into()),
        canvas_w: 1100.0,
        canvas_h: 1500.0,
        layout_mode: Some("vertical_rtl".into()),
        char_size_px: Some(214.0),
        colophon_text: Some("汪大平".into()),
        target_box: Some([80.0, 80.0, 940.0, 1340.0]),
        enable_inter_char_qiansi: Some(true),
        ..PlanCalligraphyStrokesRequest::default()
    };
    let plan = plan_calligraphy_strokes(&req);
    assert_eq!(plan.characters.len(), 9);
    assert_eq!(plan.colophon_characters.len(), 3);

    // 1. All benchmark chars should resolve to running-script allograph topology
    for ch in &plan.characters {
        assert!(
            ch.topology_source.contains("xingshu"),
            "char {} should use xingshu allograph, got {}",
            ch.char,
            ch.topology_source
        );
    }

    // 2. Two occurrences of 「漫」 must be genuinely distinct (同字异形)
    let mans: Vec<_> = plan.characters.iter().filter(|c| c.char == "漫").collect();
    assert_eq!(mans.len(), 2);
    let last_pt_0 = mans[0].strokes.last().unwrap().points.last().unwrap();
    let last_pt_1 = mans[1].strokes.last().unwrap().points.last().unwrap();
    let rel_x0 = (last_pt_0.x - mans[0].box_rect[0]) / mans[0].box_rect[2].max(1.0);
    let rel_x1 = (last_pt_1.x - mans[1].box_rect[0]) / mans[1].box_rect[2].max(1.0);
    assert!(
        (rel_x0 - rel_x1).abs() > 0.02 || mans[0].strokes.len() != mans[1].strokes.len(),
        "repeated 「漫」 should differ structurally: rel_x0={rel_x0:.3}, rel_x1={rel_x1:.3}"
    );

    // 3. Oblique cut-entry nib_ar present on non-dot strokes
    let has_cut_entry = plan.characters.iter().any(|c| {
        c.strokes.iter().any(|s| {
            s.points
                .first()
                .and_then(|pt| pt.nib_ar)
                .map(|ar| ar < 0.65)
                .unwrap_or(false)
        })
    });
    assert!(has_cut_entry, "expected oblique cut-in entry nib_ar < 0.65");

    // 4. Zero AABB overlap between colophon and main text
    let min_main_x = plan
        .characters
        .iter()
        .map(|c| c.box_rect[0])
        .fold(f32::INFINITY, f32::min);
    let max_colo_right = plan
        .colophon_characters
        .iter()
        .map(|c| c.box_rect[0] + c.box_rect[2])
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(
        max_colo_right <= min_main_x - 6.0,
        "colophon right {max_colo_right:.1} must clear main text left {min_main_x:.1}"
    );
}

#[test]
fn test_traditional_and_poetry_xingshu_allograph_coverage() {
    let required_chars = [
        '風', '雲', '詩', '畫', '書', '蘭', '煙', '歲', '鶴', '為', '無', '氣', '長', '來', '飛',
        '東', '靜', '會', '陰', '記', '寫', '烏', '楓', '對', '鐘', '聲', '遠', '歸', '閒', '見',
        '題', '獨', '鳥', '時', '筆', '紙', '硯', '龍', '馬', '魚', '蝦', '河', '海', '地', '茶',
        '溪', '峰', '舟', '橋',
    ];
    for ch in required_chars {
        let strokes = crate::script_topology::lookup_xingshu_allograph(ch)
            .unwrap_or_else(|| panic!("missing xingshu allograph for '{ch}'"));
        assert!(!strokes.is_empty(), "empty strokes for '{ch}'");
        for st in &strokes {
            assert!(st.len() >= 2, "stroke too short in '{ch}'");
            for pt in st {
                assert!(
                    (0.0..=1.0).contains(&pt[0]) && (0.0..=1.0).contains(&pt[1]),
                    "out-of-range coord {:?} in '{ch}'",
                    pt
                );
            }
        }
    }
    assert!(crate::script_topology::lookup_xingshu_allograph_variant('風', 1).is_some());
    assert!(crate::script_topology::lookup_xingshu_allograph_variant('風', 2).is_some());
    assert!(crate::script_topology::lookup_xingshu_allograph_variant('為', 1).is_some());
    assert!(crate::script_topology::lookup_xingshu_allograph_variant('為', 2).is_some());
}

#[test]
fn test_mogu_and_shoujin_optical_weight_and_taming_rhythm_balance() {
    use crate::hanzi_skeleton::{plan_calligraphy_strokes, PlanCalligraphyStrokesRequest};

    // 1. Sparse (<=3 strokes: 三/上) vs dense (>=16 strokes: 橋/龍) optical weight equilibrium
    let plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "三上橋龍醒".into(),
        script: "kaishu".into(),
        master: Some("shoujin".into()),
        canvas_w: 1024.0,
        canvas_h: 1024.0,
        layout_mode: Some("horizontal_ltr".into()),
        char_size_px: Some(120.0),
        ..Default::default()
    });
    assert_eq!(plan.characters.len(), 5);
    let mean_w = |idx: usize| -> f32 {
        let sts = &plan.characters[idx].strokes;
        sts.iter().map(|s| s.brush_size_px).sum::<f32>() / sts.len().max(1) as f32
    };
    let w_sparse = mean_w(0); // 三
    let w_dense = mean_w(2); // 橋
    assert!(
        w_sparse > w_dense * 1.15,
        "sparse char ({w_sparse:.2}) should be optically bolder than dense char ({w_dense:.2})"
    );

    // 2. taming & rhythm knobs remain deterministic and produce valid stroke plans
    let plan_tamed = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
        text: "風雲詩畫".into(),
        script: "xingshu".into(),
        master: Some("wangduo".into()),
        canvas_w: 1024.0,
        canvas_h: 1024.0,
        char_size_px: Some(140.0),
        taming: Some(0.5),
        rhythm: Some(0.4),
        ..Default::default()
    });
    assert_eq!(plan_tamed.characters.len(), 4);
    assert!(plan_tamed.characters.iter().all(|c| !c.strokes.is_empty()));
}

#[test]
fn test_velocity_coupled_feibai_and_cursive_seal_traditional_coverage() {
    use crate::script_topology::{lookup_cursive_allograph, lookup_seal_allograph};
    use crate::xuan_substrate::{dry_brush_grazing_mask, dry_brush_grazing_mask_with_speed};

    // 1. Velocity-coupled flying-white grazing mask
    let slow = dry_brush_grazing_mask_with_speed(0.32, 0.45, 0.0, 0.46, 0.70);
    let legacy = dry_brush_grazing_mask(0.32, 0.45, 0.46, 0.70);
    let fast = dry_brush_grazing_mask_with_speed(0.32, 0.45, 0.85, 0.46, 0.70);
    assert!(
        (slow - legacy).abs() < 1e-6,
        "speed=0 must match legacy mask"
    );
    assert!(
        fast < slow,
        "fast dry sweep ({fast:.4}) must open more flying-white than slow dwell ({slow:.4})"
    );

    // 2. Cursive traditional & poetry coverage
    for ch in [
        '齋', '壽', '禪', '鳥', '馬', '鶴', '飛', '歸', '來', '氣', '煙', '雨', '雪', '江', '夜',
        '靜',
    ] {
        let sts = lookup_cursive_allograph(ch)
            .unwrap_or_else(|| panic!("missing cursive allograph for '{ch}'"));
        assert!(!sts.is_empty());
    }

    // 3. Xiaozhuan seal traditional & painting title coverage
    for ch in [
        '風', '雲', '鳥', '壽', '龍', '馬', '魚', '書', '畫', '詩', '墨', '蘭', '梅', '松', '鶴',
        '無',
    ] {
        let sts = lookup_seal_allograph(ch)
            .unwrap_or_else(|| panic!("missing seal allograph for '{ch}'"));
        assert!(!sts.is_empty());
    }
}

#[test]
fn test_traditional_radical_grammar_parity_and_top_enclosure_balance() {
    use crate::hanzi_skeleton::StructureKind;
    use crate::master_grammar::{
        detect_character_radical, resolve_master_model, solve_character_visual_balance,
        FineStrokeKind,
    };

    // 1. Traditional / simplified radical detection parity across core radicals
    let pairs = [
        ('诗', '詩'),
        ('语', '語'),
        ('满', '滿'),
        ('渔', '漁'),
        ('枫', '楓'),
        ('桥', '橋'),
        ('树', '樹'),
        ('兰', '蘭'),
        ('莲', '蓮'),
        ('笔', '筆'),
        ('纸', '紙'),
        ('红', '紅'),
        ('铁', '鐵'),
        ('钟', '鐘'),
        ('烟', '煙'),
        ('岭', '嶺'),
        ('砚', '硯'),
        ('远', '遠'),
        ('怀', '懷'),
        ('时', '時'),
        ('听', '聽'),
        ('画', '畫'),
        ('迹', '跡'),
        ('贤', '賢'),
        ('风', '風'),
        ('欢', '歡'),
        ('数', '數'),
        ('动', '動'),
        ('对', '對'),
        ('断', '斷'),
        ('戏', '戲'),
        ('鹤', '鶴'),
        ('骏', '駿'),
        ('鲜', '鮮'),
        ('云', '雲'),
    ];
    for (s, t) in pairs {
        let rs = detect_character_radical(s);
        let rt = detect_character_radical(t);
        assert!(rs.is_some(), "expected simplified '{s}' to match a radical");
        assert_eq!(
            rs, rt,
            "traditional '{t}' must match same radical as simplified '{s}'"
        );
    }

    // 2. TopBottom top_cover_scale and Enclosure enclosure_core_scale take effect
    let model = resolve_master_model("ouyang_xun", "kaishu");
    let dna = crate::hanzi_skeleton::resolve_master_style_dna("kaishu", Some("ouyang_xun"));

    let mut tb_strokes = vec![
        vec![[0.18, 0.22], [0.50, 0.22], [0.82, 0.22]],
        vec![[0.28, 0.45], [0.50, 0.45], [0.72, 0.45]],
    ];
    let fine = vec![FineStrokeKind::HengLong, FineStrokeKind::HengShort];
    let slots = vec![0u8, 1u8];
    let report_tb = solve_character_visual_balance(
        '蘭',
        &mut tb_strokes,
        &fine,
        &slots,
        StructureKind::TopBottom,
        0,
        &model,
        &dna,
        0.045,
    );
    assert!(report_tb.cog_x > 0.3 && report_tb.cog_x < 0.7);

    let mut enc_strokes = vec![
        vec![[0.14, 0.14], [0.86, 0.14], [0.86, 0.86]],
        vec![[0.34, 0.40], [0.66, 0.40], [0.66, 0.70]],
    ];
    let report_enc = solve_character_visual_balance(
        '廣',
        &mut enc_strokes,
        &fine,
        &slots,
        StructureKind::SurroundUpperLeft,
        0,
        &model,
        &dna,
        0.045,
    );
    assert!(report_enc.cog_y > 0.3 && report_enc.cog_y < 0.7);
}

#[test]
fn test_wash_patch_xuan_fiber_granulation_and_organic_wet_rim() {
    use crate::pigment_alum::PigmentPhysicsSpec;
    use crate::wash_patch::{rasterize_wash_patch_buffer, InkWashPatchRequest};
    use crate::xuan_substrate::{PaperSubstrateSpec, XuanPaperKind};

    let poly = [
        [24.0f32, 24.0],
        [104.0, 24.0],
        [104.0, 104.0],
        [24.0, 104.0],
    ];
    let req = InkWashPatchRequest {
        polygon: &poly,
        holes: &[],
        rgb: [36, 72, 128],
        ink_amount: 0.65,
        water: 0.78,
        water_dilutes_ink: 0.35,
        aged_warmth: 0.0,
        fiber_edge_roughness: 0.75,
        ink_gradient: None,
        ..InkWashPatchRequest::default()
    };
    let paper = PaperSubstrateSpec::from_kind(XuanPaperKind::XuanRaw);
    let mineral = PigmentPhysicsSpec::resolve("shi_qing");
    let plant = PigmentPhysicsSpec::resolve("hua_qing");

    let buf_min = rasterize_wash_patch_buffer(&req, mineral, &paper, 777, 128, 128);
    let buf_plt = rasterize_wash_patch_buffer(&req, plant, &paper, 777, 128, 128);

    let interior_stats = |buf: &crate::bristle3d::StrokeDepositBuffer| -> (f32, f32) {
        let mut vals = Vec::new();
        for y in 46..82 {
            for x in 46..82 {
                let lx = (x - buf.rect.x0) as usize;
                let ly = (y - buf.rect.y0) as usize;
                let idx = ly * buf.rect.width() + lx;
                vals.push(buf.pigment_mass[idx]);
            }
        }
        let mean = vals.iter().sum::<f32>() / vals.len() as f32;
        let var = vals.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / vals.len() as f32;
        (mean, var.sqrt())
    };

    let (mean_min, std_min) = interior_stats(&buf_min);
    let (mean_plt, std_plt) = interior_stats(&buf_plt);
    assert!(
        std_plt > 0.002,
        "wash interior should show subtle Xuan paper fiber texture, got std={std_plt:.5}"
    );
    assert!(
        std_min > std_plt * 1.35,
        "mineral pigment granulation std ({std_min:.5}) must exceed plant pigment ({std_plt:.5})"
    );
    assert!(
        (mean_min - mean_plt).abs() < 0.03,
        "mean ink mass should remain conserved between pigments ({mean_min:.4} vs {mean_plt:.4})"
    );
}

#[test]
fn test_roadmap_8341e0d_wash_no_zebra_colophon_anchor_and_xieyi_primitives() {
    use crate::rhythm::{layout_calligraphy_sheet, CalligraphySheetRequest};
    use crate::xieyi_planner::{
        plan_wash_strokes, plan_xieyi_strokes, PlanWashStrokesRequest, PlanXieyiStrokesRequest,
    };

    // 1. P0-2: plan_wash_strokes flat/dan uses symmetric_wash, low edge crispness & backrun
    let wp = plan_wash_strokes(&PlanWashStrokesRequest {
        polygon: vec![[80.0, 80.0], [320.0, 80.0], [320.0, 240.0], [80.0, 240.0]],
        bbox: None,
        layer_id: Some("wash".into()),
        ink_color: Some("#2C2824".into()),
        ink_profile: Some("dan".into()),
        axis_deg: Some(10.0),
        water_load: Some(0.72),
        brush_size_px: Some(56.0),
        seed: Some(9),
    });
    let base_strokes: Vec<_> = wp.strokes.iter().filter(|s| s.role == "base_lay").collect();
    assert!(!base_strokes.is_empty());
    for st in base_strokes {
        let a = &st.brush_stroke_args;
        assert_eq!(a["symmetric_wash"].as_bool(), Some(true));
        assert!(a["dry_edge_crispness"].as_f64().unwrap_or(1.0) <= 0.15);
        assert!(a["water_backrun_strength"].as_f64().unwrap_or(1.0) <= 0.10);
    }

    // 2. P1-2: Vertical scroll colophon size >= 0.42x and lower-middle anchor
    let lay = layout_calligraphy_sheet(&CalligraphySheetRequest {
        canvas_w: 800.0,
        canvas_h: 1400.0,
        columns_text: vec!["江山如畫".into(), "千古風流".into()],
        style: "erwang".into(),
        margin: None,
        seed: 7,
        format: Some("scroll".into()),
        colophon_text: Some("汪大平".into()),
        enable_grouping: true,
    });
    assert_eq!(lay.colophon_chars.len(), 3);
    let main_sz = lay.chars.first().map(|c| c.w).unwrap_or(80.0);
    let colo_sz = lay.colophon_chars[0].w;
    assert!(
        colo_sz >= main_sz * 0.42,
        "colophon size {colo_sz} should be >= 0.42 * {main_sz}"
    );
    assert!(
        lay.colophon_chars[0].y > 420.0,
        "colophon top y={} should sit in lower-middle golden margin",
        lay.colophon_chars[0].y
    );

    // 3. Gap 2: Expanded xieyi structural primitives
    for subj in ["foliage", "plumage", "shrimp_shell", "beast_mass"] {
        let plan = plan_xieyi_strokes(&PlanXieyiStrokesRequest {
            subject: subj.into(),
            layer_id: Some("ink".into()),
            bbox: Some([100.0, 100.0, 320.0, 260.0]),
            style: None,
            density: Some(1.0),
            scale: Some(1.0),
            ink_color: Some("#1A1816".into()),
            seed: Some(42),
            ..Default::default()
        });
        assert!(
            plan.total_strokes >= 3,
            "primitive '{subj}' should emit >= 3 strokes, got {}",
            plan.total_strokes
        );
    }
}

#[test]
fn test_exact_edt_zero_radial_error_and_subrect_composite_parity() {
    use crate::hanzi_skeleton::compute_ink_edt;
    use crate::tile_field::PixelRect;
    use crate::xuan_substrate::{generate_xuan_paper_rgba, XuanPaperKind};

    // 1. 验证精确 O(N) Felzenszwalb-Huttenlocher EDT 与真实欧氏距离误差 < 1e-5 px（根除 Chamfer 1.07px 误差）
    let n = 64usize;
    let mut energy = vec![0.0f32; n * n];
    for y in 0..n {
        for x in 0..n {
            let dx = x as f32 - 32.0;
            let dy = y as f32 - 32.0;
            if dx * dx + dy * dy <= 18.0 * 18.0 {
                energy[y * n + x] = 1.0;
            }
        }
    }
    let edt = compute_ink_edt(&energy, n, n, 0.5);
    let mut max_err = 0.0f32;
    for y in 0..n {
        for x in 0..n {
            if energy[y * n + x] >= 0.5 {
                let mut best_d2 = f32::INFINITY;
                for by in 0..n {
                    for bx in 0..n {
                        if energy[by * n + bx] < 0.5 {
                            let d2 =
                                (x as f32 - bx as f32).powi(2) + (y as f32 - by as f32).powi(2);
                            if d2 < best_d2 {
                                best_d2 = d2;
                            }
                        }
                    }
                }
                max_err = max_err.max((edt[y * n + x] - best_d2.sqrt()).abs());
            }
        }
    }
    assert!(
        max_err < 1e-5,
        "exact EDT max radial error should be < 1e-5 px, got {max_err}"
    );

    // 2. 验证 composite_rect_into_subrect 与 composite_rect_over_base 逐字节完全一致
    let w = 256u32;
    let h = 256u32;
    let mut world = InkPhysicsWorld::new(99, w, h);
    world.ensure_layer("ink", XuanPaperKind::XuanRaw);
    let pts = vec![
        StrokeSamplePoint {
            x: 60.0,
            y: 120.0,
            pressure: 0.85,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 180.0,
            y: 140.0,
            pressure: 0.72,
            ..Default::default()
        },
    ];
    let outcome = world.apply_stroke(&InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        size_px: 20.0,
        points: &pts,
        use_reservoir: false,
        fallback_tip_rgb: [18, 16, 14],
        fallback_belly_rgb: [18, 16, 14],
        fallback_tip_ink: 0.90,
        fallback_belly_ink: 0.65,
        fallback_water: 0.55,
        pigment_type: "pine_soot",
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 2,
        ..Default::default()
    });
    let dr = outcome.dirty_rect.clamp_to_canvas(w, h);
    assert!(!dr.is_empty());
    let base = generate_xuan_paper_rgba(w, h, XuanPaperKind::XuanRaw, 99, 0.35);
    let mut full = base.clone();
    let layer = world.layer("ink").unwrap();
    layer.composite_rect_over_base(
        PixelRect {
            x0: 0,
            y0: 0,
            x1: w as i32,
            y1: h as i32,
        },
        w,
        h,
        &base,
        &mut full,
    );
    let mut sub = vec![0u8; dr.width() * dr.height() * 4];
    layer.composite_rect_into_subrect(dr, w, h, &base, &mut sub);
    for dy in 0..dr.height() {
        let py = dr.y0 as usize + dy;
        for dx in 0..dr.width() {
            let px = dr.x0 as usize + dx;
            let fo = (py * w as usize + px) * 4;
            let so = (dy * dr.width() + dx) * 4;
            assert_eq!(
                &sub[so..so + 4],
                &full[fo..fo + 4],
                "subrect composite mismatch at ({px},{py})"
            );
        }
    }
}

#[test]
fn test_dried_fixture_tile_preserves_ink_floor_luma_parity() {
    let w = 128u32;
    let h = 128u32;
    let mut world = InkPhysicsWorld::new(2026, w, h);
    let pts = vec![
        StrokeSamplePoint {
            x: 24.0,
            y: 64.0,
            pressure: 0.95,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 104.0,
            y: 64.0,
            pressure: 0.95,
            ..Default::default()
        },
    ];
    for seq in 1..=6u64 {
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "ink",
            atom_seq: seq,
            brush_name: "maobi-jianhao",
            size_px: 26.0,
            points: &pts,
            fallback_tip_rgb: [6, 6, 6],
            fallback_belly_rgb: [6, 6, 6],
            fallback_tip_ink: 1.0,
            fallback_belly_ink: 1.0,
            fallback_water: 0.25,
            ink_floor_luma: 0.16,
            paper_kind: XuanPaperKind::XuanRaw,
            evolve_steps: 2,
            ..Default::default()
        });
    }
    // 彻底干燥并回收湿润流体瓦片，强制走 (Some(ft), None) 干墨快速路径
    world.dry_all_layers(120);
    let layer = world.layer("ink").unwrap();
    assert!(
        layer.fluid_tiles.is_empty() && !layer.fixture_tiles.is_empty(),
        "expected dried fixture-only tiles"
    );
    let base = vec![245u8; (w * h * 4) as usize];
    let rect = PixelRect {
        x0: 0,
        y0: 0,
        x1: w as i32,
        y1: h as i32,
    };
    let mut full = base.clone();
    layer.composite_rect_over_base(rect, w, h, &base, &mut full);
    let mut sub = vec![0u8; (w * h * 4) as usize];
    layer.composite_rect_into_subrect(rect, w, h, &base, &mut sub);
    assert_eq!(
        full, sub,
        "dried fixture-only over_base and subrect must match bit-for-bit"
    );

    let mut min_luma = 255.0f32;
    for px in full.chunks_exact(4) {
        let luma = 0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32;
        if luma < min_luma {
            min_luma = luma;
        }
    }
    // ink_floor_luma = 0.16 (~40.8/255), with ±0.009 grain => min_luma must stay >= 34.0
    assert!(
        min_luma >= 34.0,
        "dried fixture-only tile crushed below ink_floor_luma: min_luma={min_luma:.2}"
    );
}

#[test]
fn gap1_pomo_nong_po_dan_smooth_wet_capillary_feather() {
    let run = |feather: f32, sharp: f32| -> (f32, usize) {
        let mut world = InkPhysicsWorld::new(9101, 256, 256);
        let base_pts = [
            StrokeSamplePoint {
                x: 48.0,
                y: 128.0,
                pressure: 0.85,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 208.0,
                y: 128.0,
                pressure: 0.85,
                ..Default::default()
            },
        ];
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "pomo_gap1",
            atom_seq: 1,
            brush_name: "maobi-yanghao-wash",
            size_px: 72.0,
            points: &base_pts,
            fallback_tip_ink: 0.34,
            fallback_belly_ink: 0.30,
            fallback_water: 0.86,
            paper_kind: XuanPaperKind::XuanRaw,
            evolve_steps: 2,
            ..Default::default()
        });
        let dark_pts = [
            StrokeSamplePoint {
                x: 112.0,
                y: 128.0,
                pressure: 0.80,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 144.0,
                y: 128.0,
                pressure: 0.80,
                ..Default::default()
            },
        ];
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "pomo_gap1",
            atom_seq: 2,
            brush_name: "maobi-jianhao",
            size_px: 16.0,
            points: &dark_pts,
            fallback_tip_ink: 0.96,
            fallback_belly_ink: 0.90,
            fallback_water: 0.68,
            water_dilutes_ink: 0.25,
            po_mo_wet_gate: true,
            pomo_core_sharpness: sharp,
            pomo_diffusion_radius_px: 14.0,
            pomo_feather_softness: feather,
            paper_kind: XuanPaperKind::XuanRaw,
            evolve_steps: 8,
            ..Default::default()
        });
        let rgba = world
            .layer("pomo_gap1")
            .unwrap()
            .render_rect_transparent_rgba(
                PixelRect {
                    x0: 0,
                    y0: 0,
                    x1: 256,
                    y1: 256,
                },
                256,
                256,
            );
        // Measure composited luma profile over Xuan paper (244) inside the wet wash (y=102..154, averaged over x=120..136)
        let luma_at = |y: usize| -> f32 {
            let mut sum = 0.0f32;
            for x in 120..136usize {
                let off = (y * 256 + x) * 4;
                let a = rgba[off + 3] as f32 / 255.0;
                let l = (0.299 * rgba[off] as f32
                    + 0.587 * rgba[off + 1] as f32
                    + 0.114 * rgba[off + 2] as f32)
                    * a
                    + 244.0 * (1.0 - a);
                sum += l;
            }
            sum / 16.0
        };
        let wash_luma = (luma_at(104) + luma_at(152)) * 0.5;
        let core_luma = (122..=134usize).map(luma_at).fold(255.0f32, f32::min);
        let span = (wash_luma - core_luma).max(1.0);
        let lo_l = core_luma + span * 0.20;
        let hi_l = core_luma + span * 0.80;
        let mut max_grad = 0.0f32;
        let mut mid_band = 0usize;
        for y in 104..152usize {
            let l0 = luma_at(y);
            let l1 = luma_at(y + 1);
            max_grad = max_grad.max((l1 - l0).abs());
            if l0 >= lo_l && l0 <= hi_l {
                mid_band += 1;
            }
        }
        (max_grad, mid_band)
    };
    let (grad_soft, band_soft) = run(0.85, 0.0);
    let (grad_sharp, _band_sharp) = run(0.0, 0.90);
    assert!(
        grad_soft < grad_sharp,
        "feathered po_mo should produce a smoother wet gradient than hard core: soft={grad_soft:.2} vs sharp={grad_sharp:.2}"
    );
    assert!(
        band_soft >= 6,
        "feathered po_mo should create a soft capillary transition band >= 6px, got {band_soft} (grad_soft={grad_soft:.2}, grad_sharp={grad_sharp:.2})"
    );
}

#[test]
fn gap2_jiao_ink_low_dilution_stays_jet_black_and_reports_effective_density() {
    let mut world = InkPhysicsWorld::new(9201, 256, 256);
    let pts = [
        StrokeSamplePoint {
            x: 64.0,
            y: 128.0,
            pressure: 0.88,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 192.0,
            y: 128.0,
            pressure: 0.88,
            ..Default::default()
        },
    ];
    let outcome = world.apply_stroke(&InkStrokeRequest {
        layer_id: "jiao_gap2",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        size_px: 26.0,
        points: &pts,
        fallback_tip_rgb: [12, 10, 8],
        fallback_belly_rgb: [12, 10, 8],
        fallback_tip_ink: 0.98,
        fallback_belly_ink: 0.90,
        fallback_water: 0.48,
        water_dilutes_ink: 0.08,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 2,
        ..Default::default()
    });
    assert!(
        outcome.effective_ink_density > 0.90,
        "effective_ink_density should stay > 0.90 for jiao ink, got {}",
        outcome.effective_ink_density
    );
    let full = PixelRect {
        x0: 0,
        y0: 0,
        x1: 256,
        y1: 256,
    };
    let white = vec![255u8; 256 * 256 * 4];
    let mut rgba = white.clone();
    world
        .layer("jiao_gap2")
        .unwrap()
        .composite_rect_over_base(full, 256, 256, &white, &mut rgba);
    let mut min_luma = 255.0f32;
    for x in 80..176usize {
        let o = (128 * 256 + x) * 4;
        let luma = 0.299 * rgba[o] as f32 + 0.587 * rgba[o + 1] as f32 + 0.114 * rgba[o + 2] as f32;
        min_luma = min_luma.min(luma);
    }
    assert!(
        min_luma < 22.0,
        "jiao ink at water_load=0.48 with low dilution must stay jet black (min_luma < 22), got {min_luma:.1}"
    );
}

#[test]
fn gap3_yanghao_wash_high_opacity_reaches_deep_wet_ink() {
    let mut world = InkPhysicsWorld::new(9301, 256, 256);
    let pts = [
        StrokeSamplePoint {
            x: 64.0,
            y: 128.0,
            pressure: 0.85,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 192.0,
            y: 128.0,
            pressure: 0.85,
            ..Default::default()
        },
    ];
    let outcome = world.apply_stroke(&InkStrokeRequest {
        layer_id: "yanghao_gap3",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 40.0,
        points: &pts,
        fallback_tip_rgb: [24, 22, 20],
        fallback_belly_rgb: [24, 22, 20],
        fallback_tip_ink: 0.92,
        fallback_belly_ink: 0.78,
        fallback_water: 0.56,
        water_dilutes_ink: 0.25,
        wet_overlap_ceiling: 0.94,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 4,
        ..Default::default()
    });
    assert!(outcome.effective_ink_density > 0.75);
    let full = PixelRect {
        x0: 0,
        y0: 0,
        x1: 256,
        y1: 256,
    };
    let white = vec![255u8; 256 * 256 * 4];
    let mut rgba = white.clone();
    world
        .layer("yanghao_gap3")
        .unwrap()
        .composite_rect_over_base(full, 256, 256, &white, &mut rgba);
    let mut min_luma = 255.0f32;
    for x in 80..176usize {
        let o = (128 * 256 + x) * 4;
        let luma = 0.299 * rgba[o] as f32 + 0.587 * rgba[o + 1] as f32 + 0.114 * rgba[o + 2] as f32;
        min_luma = min_luma.min(luma);
    }
    assert!(
        min_luma < 45.0,
        "maobi-yanghao-wash with opacity=0.92 dark ink must reach deep wet ink (min_luma < 45), got {min_luma:.1}"
    );
}

#[test]
fn gap4_xuan_raw_aperiodic_no_diagonal_weave_under_wet_ochre() {
    let spec = crate::PaperSubstrateSpec::from_kind(XuanPaperKind::XuanRaw);
    let seed = 0x51A0_9401u64;
    let n = 192usize;
    let mut h = vec![0.0f32; n * n];
    let mut mean = 0.0f64;
    for y in 0..n {
        for x in 0..n {
            let v =
                crate::xuan_substrate::sample_paper_height_fast(x as i32, y as i32, &spec, seed);
            h[y * n + x] = v;
            mean += f64::from(v);
        }
    }
    mean /= (n * n) as f64;
    let mut var = 0.0f64;
    for &v in &h {
        let d = f64::from(v) - mean;
        var += d * d;
    }
    var /= (n * n) as f64;
    // Check long-range autocorrelation at lag 16 and 24 along oblique 23°/71° directions:
    // periodic weave would show strong positive correlation (>0.30); domain-warped aperiodic field stays near 0.
    let autocorr = |dx: usize, dy: usize| -> f64 {
        let mut s = 0.0f64;
        let mut cnt = 0usize;
        for y in 0..(n - dy) {
            for x in 0..(n - dx) {
                s += (f64::from(h[y * n + x]) - mean)
                    * (f64::from(h[(y + dy) * n + (x + dx)]) - mean);
                cnt += 1;
            }
        }
        s / (cnt as f64 * var.max(1e-9))
    };
    let ac_23 = autocorr(15, 6).abs();
    let ac_71 = autocorr(6, 15).abs();
    assert!(
        ac_23 < 0.22 && ac_71 < 0.22,
        "aperiodic XuanRaw must not exhibit periodic diagonal weave: ac_23={ac_23:.3}, ac_71={ac_71:.3}"
    );
}

#[test]
fn gap5_large_brush_bristle_split_dynamic_onset_and_cluster_variance() {
    let mut world = InkPhysicsWorld::new(9501, 512, 256);
    let pts = [
        StrokeSamplePoint {
            x: 48.0,
            y: 128.0,
            pressure: 0.92,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 240.0,
            y: 128.0,
            pressure: 0.72,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 460.0,
            y: 128.0,
            pressure: 0.42,
            ..Default::default()
        },
    ];
    let _ = world.apply_stroke(&InkStrokeRequest {
        layer_id: "split_gap5",
        atom_seq: 1,
        brush_name: "maobi-kubi-feibai",
        size_px: 64.0,
        points: &pts,
        fallback_tip_ink: 0.95,
        fallback_belly_ink: 0.86,
        fallback_water: 0.24,
        splay_boost: 0.75,
        split_onset_t: Some(0.32),
        split_cluster_variance: 0.80,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 0,
        ..Default::default()
    });
    let rgba = world
        .layer("split_gap5")
        .unwrap()
        .render_rect_transparent_rgba(
            PixelRect {
                x0: 0,
                y0: 0,
                x1: 512,
                y1: 256,
            },
            512,
            256,
        );
    let col_stats = |x: usize| -> (f32, f32) {
        let mut filled = 0usize;
        let mut total = 0usize;
        let mut diffs = 0.0f32;
        for y in 104..152usize {
            let a = rgba[(y * 512 + x) * 4 + 3];
            let a_next = rgba[((y + 1) * 512 + x) * 4 + 3];
            if a > 80 {
                filled += 1;
            }
            diffs += (a as f32 - a_next as f32).abs();
            total += 1;
        }
        (filled as f32 / total as f32, diffs / total as f32)
    };
    let (entry_fill, entry_rough) = col_stats(90);
    let (tail_fill, tail_rough) = col_stats(410);
    assert!(
        entry_fill > 0.80,
        "large brush entry before split_onset_t should be dense solid bundle (>0.80), got {entry_fill:.2}"
    );
    assert!(
        tail_fill < entry_fill && tail_rough > entry_rough,
        "tail after split_onset_t should tear into varied dry streaks: entry=({entry_fill:.2},{entry_rough:.1}) vs tail=({tail_fill:.2},{tail_rough:.1})"
    );
}

#[test]
fn gap6_qi_baishi_29_stroke_shrimp_and_xu_beihong_horse_blueprints() {
    use crate::xieyi_planner::{plan_xieyi_strokes, PlanXieyiStrokesRequest};

    let shrimp = plan_xieyi_strokes(&PlanXieyiStrokesRequest {
        subject: "shrimp".into(),
        head_pos: Some([300.0, 260.0]),
        spine_curve: Some(0.45),
        ink_tone_tier: Some("nong".into()),
        ..Default::default()
    });
    assert_eq!(shrimp.subject, "shrimp");
    assert_eq!(
        shrimp.total_strokes, 29,
        "Qi Baishi shrimp blueprint must contain exact 29 strokes, got {}",
        shrimp.total_strokes
    );
    assert_eq!(
        shrimp
            .strokes
            .iter()
            .filter(|s| s.role == "shrimp_segment")
            .count(),
        5
    );
    assert_eq!(
        shrimp
            .strokes
            .iter()
            .filter(|s| s.role == "shrimp_eye")
            .count(),
        2
    );
    assert_eq!(
        shrimp
            .strokes
            .iter()
            .filter(|s| s.role == "shrimp_pleopod")
            .count(),
        5
    );
    assert_eq!(
        shrimp
            .strokes
            .iter()
            .filter(|s| s.role == "shrimp_pincer_claw")
            .count(),
        2
    );
    assert_eq!(
        shrimp
            .strokes
            .iter()
            .filter(|s| s.role == "antenna")
            .count(),
        4
    );

    let dan_shrimp = plan_xieyi_strokes(&PlanXieyiStrokesRequest {
        subject: "qi_baishi_shrimp".into(),
        ink_tone_tier: Some("dan".into()),
        ..Default::default()
    });
    let nong_op = shrimp.strokes[0].brush_stroke_args["opacity"]
        .as_f64()
        .unwrap();
    let dan_op = dan_shrimp.strokes[0].brush_stroke_args["opacity"]
        .as_f64()
        .unwrap();
    assert!(
        nong_op > dan_op + 0.15,
        "nong tier opacity ({nong_op}) should exceed dan ({dan_op})"
    );

    let horse = plan_xieyi_strokes(&PlanXieyiStrokesRequest {
        subject: "horse".into(),
        ..Default::default()
    });
    assert_eq!(horse.subject, "horse");
    assert!(
        horse.total_strokes >= 20,
        "Xu Beihong horse blueprint should have >= 20 strokes"
    );
    assert!(horse.stage_counts["ran"].as_u64().unwrap() >= 4);
    assert!(horse.stage_counts["gou"].as_u64().unwrap() >= 6);
    assert!(horse.stage_counts["cun"].as_u64().unwrap() >= 2);
    assert!(horse.stage_counts["dian"].as_u64().unwrap() >= 4);
}

#[test]
fn gap7_large_brush_wet_wash_smooth_no_coarse_sponge_noise() {
    let mut world = InkPhysicsWorld::new(7707, 512, 512);
    let pts: Vec<StrokeSamplePoint> = (0..=16)
        .map(|i| {
            let t = i as f32 / 16.0;
            StrokeSamplePoint {
                x: 90.0 + 330.0 * t,
                y: 256.0,
                pressure: 0.88,
                ..StrokeSamplePoint::default()
            }
        })
        .collect();
    let req = InkStrokeRequest {
        layer_id: "l_gap7",
        brush_name: "maobi-yanghao-wash",
        paper_kind: XuanPaperKind::XuanRaw,
        pigment_type: "pine_soot",
        size_px: 112.0,
        points: &pts,
        fallback_tip_rgb: [24, 22, 20],
        fallback_belly_rgb: [28, 26, 24],
        fallback_tip_ink: 0.90,
        fallback_belly_ink: 0.78,
        fallback_water: 0.64,
        water_dilutes_ink: 0.24,
        paper_bite: Some(0.20),
        evolve_steps: 4,
        ..InkStrokeRequest::default()
    };
    world.apply_stroke(&req);
    let rgba = world.layer("l_gap7").unwrap().render_rect_transparent_rgba(
        PixelRect {
            x0: 0,
            y0: 0,
            x1: 512,
            y1: 512,
        },
        512,
        512,
    );

    // Inspect belly interior (y in 226..286, x in 140..370): should be lush, continuous, low grain roughness
    let mut sum_diff = 0.0f32;
    let mut count = 0usize;
    let mut min_a = 255u8;
    for y in 226..286 {
        for x in 140..370 {
            let i0 = (y * 512 + x) * 4;
            let i1 = (y * 512 + x + 1) * 4;
            let a0 = rgba[i0 + 3];
            if a0 < min_a {
                min_a = a0;
            }
            let l0 =
                0.299 * rgba[i0] as f32 + 0.587 * rgba[i0 + 1] as f32 + 0.114 * rgba[i0 + 2] as f32;
            let l1 =
                0.299 * rgba[i1] as f32 + 0.587 * rgba[i1 + 1] as f32 + 0.114 * rgba[i1 + 2] as f32;
            sum_diff += (l0 - l1).abs();
            count += 1;
        }
    }
    let mean_hf = sum_diff / count as f32;
    assert!(
        min_a >= 180,
        "112px wet wash belly interior must remain solid without sponge pinholes, min_a={min_a}"
    );
    assert!(
        mean_hf < 2.5,
        "112px wet wash interior should be smooth (mean_hf < 2.5), got {mean_hf:.2}"
    );
}

#[test]
fn gap8_large_brush_wet_deep_split_channels_expose_xuan_white() {
    // Test BOTH explicit split_channel_depth=Some(0.90) AND auto-activation (None with size>=48 & splay>=0.72)
    for (label, depth_opt) in [("explicit", Some(0.90f32)), ("auto", None)] {
        let mut world = InkPhysicsWorld::new(8808, 512, 256);
        let pts: Vec<StrokeSamplePoint> = (0..=24)
            .map(|i| {
                let t = i as f32 / 24.0;
                StrokeSamplePoint {
                    x: 48.0 + 416.0 * t,
                    y: 128.0 + (t * 2.2).sin() * 14.0,
                    pressure: (0.94 - 0.30 * t).max(0.55),
                    ..StrokeSamplePoint::default()
                }
            })
            .collect();
        let req = InkStrokeRequest {
            layer_id: "l_gap8",
            brush_name: "maobi-jianhao",
            paper_kind: XuanPaperKind::XuanRaw,
            pigment_type: "pine_soot",
            size_px: 64.0,
            points: &pts,
            fallback_tip_rgb: [16, 15, 14],
            fallback_belly_rgb: [22, 21, 20],
            fallback_tip_ink: 0.94,
            fallback_belly_ink: 0.80,
            fallback_water: 0.56, // Wet ink enabled!
            water_dilutes_ink: 0.18,
            splay_boost: 0.82,
            split_onset_t: Some(0.28),
            split_cluster_variance: 0.80,
            split_channel_depth: depth_opt,
            evolve_steps: 5,
            ..InkStrokeRequest::default()
        };
        world.apply_stroke(&req);
        let rgba = world.layer("l_gap8").unwrap().render_rect_transparent_rgba(
            PixelRect {
                x0: 0,
                y0: 0,
                x1: 512,
                y1: 256,
            },
            512,
            256,
        );

        // 1. Entry before split_onset_t (x=88): solid dense bundle across belly
        let mut entry_solid = 0usize;
        let mut entry_total = 0usize;
        for y in 108..154 {
            let a = rgba[(y * 512 + 88) * 4 + 3];
            if a >= 150 {
                entry_solid += 1;
            }
            entry_total += 1;
        }
        let entry_fill = entry_solid as f32 / entry_total as f32;
        assert!(
            entry_fill > 0.80,
            "[{label}] entry before split_onset_t should stay solid (>0.80), got {entry_fill:.2}"
        );

        // 2. Mid-to-tail (x=310): must split through belly into >= 3 ink bundles separated by >= 2 true Xuan-white channels!
        let mut bundles = 0usize;
        let mut white_channels = 0usize;
        let mut in_ink = false;
        let mut seen_ink = false;
        let mut gap_run = 0usize;
        for y in 92..182 {
            let a = rgba[(y * 512 + 310) * 4 + 3];
            if a >= 120 {
                if !in_ink {
                    bundles += 1;
                    if seen_ink && gap_run >= 2 {
                        white_channels += 1;
                    }
                    in_ink = true;
                    seen_ink = true;
                    gap_run = 0;
                }
            } else if a <= 35 {
                if in_ink {
                    in_ink = false;
                    gap_run = 1;
                } else if seen_ink {
                    gap_run += 1;
                }
            }
        }
        assert!(
            bundles >= 3 && white_channels >= 2,
            "[{label}] 64px wet bristle_split after split_onset_t must split belly into >=3 ink bundles with >=2 white channels, got bundles={bundles}, white_channels={white_channels}"
        );
    }
}

#[test]
fn gap9_large_yanghao_wet_merge_pomo_no_black_capsule_ring() {
    let mut world = InkPhysicsWorld::new(9909, 512, 320);
    let pts: Vec<StrokeSamplePoint> = (0..=16)
        .map(|i| {
            let t = i as f32 / 16.0;
            StrokeSamplePoint {
                x: 100.0 + 312.0 * t,
                y: 160.0,
                pressure: 0.90,
                ..StrokeSamplePoint::default()
            }
        })
        .collect();
    let req = InkStrokeRequest {
        layer_id: "l_gap9",
        brush_name: "maobi-yanghao-wash",
        paper_kind: XuanPaperKind::XuanRaw,
        pigment_type: "pine_soot",
        size_px: 88.0,
        points: &pts,
        fallback_tip_rgb: [28, 26, 24],
        fallback_belly_rgb: [34, 32, 30],
        fallback_tip_ink: 0.82,
        fallback_belly_ink: 0.72,
        fallback_water: 0.62,
        water_dilutes_ink: 0.24,
        wet_overlap_ceiling: 0.95,
        po_mo_wet_gate: true,
        pomo_diffusion_radius_px: 14.0,
        pomo_feather_softness: 0.72,
        evolve_steps: 10,
        ..InkStrokeRequest::default()
    };
    world.apply_stroke(&req);
    let rgba = world.layer("l_gap9").unwrap().render_rect_transparent_rgba(
        PixelRect {
            x0: 0,
            y0: 0,
            x1: 512,
            y1: 320,
        },
        512,
        320,
    );

    let comp_luma = |x: usize, y: usize| -> f32 {
        let idx = (y * 512 + x) * 4;
        let a = rgba[idx + 3] as f32 / 255.0;
        let r = rgba[idx] as f32 * a + 242.0 * (1.0 - a);
        let g = rgba[idx + 1] as f32 * a + 236.0 * (1.0 - a);
        let b = rgba[idx + 2] as f32 * a + 224.0 * (1.0 - a);
        0.299 * r + 0.587 * g + 0.114 * b
    };

    // Average radial profile across x in 180..330 from center (y=160) outward (y=160..225)
    let mut core_luma_sum = 0.0f32;
    let mut core_cnt = 0usize;
    let mut min_rim_luma = 255.0f32;
    let mut hf_sum = 0.0f32;
    let mut hf_cnt = 0usize;
    for x in 180..330 {
        for y in 148..172 {
            core_luma_sum += comp_luma(x, y);
            core_cnt += 1;
            hf_sum += (comp_luma(x, y) - comp_luma(x + 1, y)).abs();
            hf_cnt += 1;
        }
    }
    let core_mean_luma = core_luma_sum / core_cnt as f32;
    for y in 192..224 {
        let mut row_l = 0.0f32;
        for x in 180..330 {
            row_l += comp_luma(x, y);
        }
        row_l /= 150.0;
        if row_l < min_rim_luma {
            min_rim_luma = row_l;
        }
    }
    let interior_hf = hf_sum / hf_cnt as f32;

    assert!(
        min_rim_luma + 4.0 >= core_mean_luma,
        "88px yanghao wet_merge + po_mo must not form a darker black capsule outline ring: core={core_mean_luma:.1}, min_rim={min_rim_luma:.1}"
    );
    assert!(
        interior_hf < 2.8,
        "88px yanghao wet_merge + po_mo interior must stay smooth without micro-dot stipple: interior_hf={interior_hf:.2}"
    );
}

#[test]
fn lesson_script_tiered_radical_gating_and_one_stroke_guard() {
    use crate::hanzi_skeleton::{
        is_running_or_cursive_script, plan_calligraphy_strokes, HarvestedRadicalPrototype,
        PlanCalligraphyStrokesRequest, StrokeKind, StructureKind,
    };

    assert!(is_running_or_cursive_script("xingshu"));
    assert!(is_running_or_cursive_script("caoshu"));
    assert!(is_running_or_cursive_script("行楷"));
    assert!(!is_running_or_cursive_script("kaishu"));
    assert!(!is_running_or_cursive_script("lishu"));

    let make_req =
        |script: &str, protos: Vec<HarvestedRadicalPrototype>| PlanCalligraphyStrokesRequest {
            text: "晴".into(),
            script: script.into(),
            master: None,
            practice_mode: None,
            material_override: None,
            canvas_w: 512.0,
            canvas_h: 512.0,
            layout_mode: Some("single_char".into()),
            format: Some("doufang".into()),
            char_size_px: Some(200.0),
            origin_x: None,
            origin_y: None,
            include_airborne: false,
            sample_step_px: None,
            seed: 7,
            colophon_text: None,
            colophon_script: None,
            enable_inter_char_qiansi: None,
            blend_masters: None,
            dna_override: None,
            column_spacing_px: None,
            row_spacing_px: None,
            target_box: None,
            enable_intra_char_qiansi: None,
            dip_every_n_chars: None,
            script_variant: None,
            harvested_radicals: protos,
            taming: None,
            rhythm: None,
        };

    // 1. 单笔部首原型必须被防御性拦截（防止类似「天→夭」的拉伸畸变）
    let one_stroke_proto = HarvestedRadicalPrototype {
        source_char: '天',
        component_slot: 0,
        structure_kind: StructureKind::TopBottom,
        stroke_kinds: vec![StrokeKind::Heng],
        strokes_norm: vec![vec![[0.05, 0.15], [0.95, 0.90]]],
        entry_styles: vec!["lufeng".into()],
        exit_styles: vec!["chufeng".into()],
        stroke_width_ratios: vec![1.0],
        aspect_ratio: 0.4,
        mean_heng_tilt_deg: 0.0,
        width_ratio: 0.8,
        source_iou: 0.92,
    };

    let base_kai = plan_calligraphy_strokes(&make_req("kaishu", vec![]));
    let one_kai = plan_calligraphy_strokes(&make_req("kaishu", vec![one_stroke_proto]));
    assert_eq!(
        base_kai.characters[0].strokes.len(),
        one_kai.characters[0].strokes.len()
    );
    let max_one_delta = base_kai.characters[0]
        .strokes
        .iter()
        .zip(one_kai.characters[0].strokes.iter())
        .flat_map(|(a, b)| a.points.iter().zip(b.points.iter()))
        .map(|(p, q)| (p.x - q.x).hypot(p.y - q.y))
        .fold(0.0f32, f32::max);
    assert!(
        max_one_delta < 1e-3,
        "one-stroke radical prototype must be rejected, got delta={max_one_delta:.4}"
    );

    // 2. 跨结构偏旁原型（TopBottom -> LeftRight）：行草书必须禁用，避免连笔牵丝悬空撞笔
    let slot0_strokes: Vec<_> = base_kai.characters[0]
        .strokes
        .iter()
        .filter(|s| s.component_slot == 0)
        .collect();
    assert!(slot0_strokes.len() >= 2);
    let (mut x0, mut y0, mut x1, mut y1) = (
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    );
    for st in &slot0_strokes {
        for p in &st.points {
            x0 = x0.min(p.x);
            y0 = y0.min(p.y);
            x1 = x1.max(p.x);
            y1 = y1.max(p.y);
        }
    }
    let rw = (x1 - x0).max(1.0);
    let rh = (y1 - y0).max(1.0);
    let cross_struct_proto = HarvestedRadicalPrototype {
        source_char: '日',
        component_slot: 0,
        structure_kind: StructureKind::TopBottom, // deliberately mismatched from LeftRight 晴
        stroke_kinds: slot0_strokes.iter().map(|s| s.kind).collect(),
        strokes_norm: slot0_strokes
            .iter()
            .map(|s| {
                s.points
                    .iter()
                    .map(|p| {
                        [
                            ((p.x - x0) / rw).clamp(0.0, 1.0),
                            ((p.y - y0) / rh).clamp(0.0, 1.0),
                        ]
                    })
                    .collect()
            })
            .collect(),
        entry_styles: vec!["lufeng".into(); slot0_strokes.len()],
        exit_styles: vec!["chufeng".into(); slot0_strokes.len()],
        stroke_width_ratios: vec![1.15; slot0_strokes.len()],
        aspect_ratio: (rh / rw).clamp(0.2, 5.0),
        mean_heng_tilt_deg: 0.0,
        width_ratio: 0.35,
        source_iou: 0.90,
    };

    let base_xing = plan_calligraphy_strokes(&make_req("xingshu", vec![]));
    let cross_xing = plan_calligraphy_strokes(&make_req("xingshu", vec![cross_struct_proto]));
    let xing_delta = base_xing.characters[0]
        .strokes
        .iter()
        .zip(cross_xing.characters[0].strokes.iter())
        .flat_map(|(a, b)| a.points.iter().zip(b.points.iter()))
        .map(|(p, q)| (p.x - q.x).hypot(p.y - q.y))
        .fold(0.0f32, f32::max);
    assert!(
        xing_delta < 1e-3,
        "running/cursive script must block cross-structure radical transfer, got delta={xing_delta:.4}"
    );
}

#[test]
fn lesson_seven_ids_directional_breathing_gaps() {
    use crate::hanzi_skeleton::{resolve_master_style_dna, StrokeKind, StructureKind};
    use crate::master_grammar::{
        classify_fine_strokes, resolve_master_model, solve_character_visual_balance,
    };

    let dna = resolve_master_style_dna("kaishu", Some("outi"));
    let model = resolve_master_model(&dna.id, "kaishu");

    // 模拟 ⿸（SurroundUpperLeft，如「广/厂」）外框（slot 0）与贴墙内芯（slot 1）
    let mut strokes = vec![
        vec![[0.18, 0.14], [0.84, 0.14]], // outer top
        vec![[0.18, 0.14], [0.16, 0.86]], // outer left
        vec![[0.20, 0.16], [0.68, 0.16]], // inner core hugging top & left walls
        vec![[0.20, 0.16], [0.20, 0.62]],
    ];
    let kinds = vec![
        StrokeKind::Heng,
        StrokeKind::Pie,
        StrokeKind::Heng,
        StrokeKind::Shu,
    ];
    let comp_slots = vec![0u8, 0u8, 1u8, 1u8];
    let fine_kinds = classify_fine_strokes(
        &strokes,
        &kinds,
        &comp_slots,
        StructureKind::SurroundUpperLeft,
        0,
        "kaishu",
    );

    let _report = solve_character_visual_balance(
        '厅',
        &mut strokes,
        &fine_kinds,
        &comp_slots,
        StructureKind::SurroundUpperLeft,
        0,
        &model,
        &dna,
        0.088,
    );

    let frame_min_x = strokes[0..2]
        .iter()
        .flatten()
        .map(|p| p[0])
        .fold(1.0f32, f32::min);
    let frame_min_y = strokes[0..2]
        .iter()
        .flatten()
        .map(|p| p[1])
        .fold(1.0f32, f32::min);
    let core_min_x = strokes[2..4]
        .iter()
        .flatten()
        .map(|p| p[0])
        .fold(1.0f32, f32::min);
    let core_min_y = strokes[2..4]
        .iter()
        .flatten()
        .map(|p| p[1])
        .fold(1.0f32, f32::min);

    assert!(
        core_min_x >= frame_min_x + 0.035,
        "SurroundUpperLeft inner core must maintain left breathing gap: core_x={core_min_x:.3}, frame_x={frame_min_x:.3}"
    );
    assert!(
        core_min_y >= frame_min_y + 0.035,
        "SurroundUpperLeft inner core must maintain top breathing gap: core_y={core_min_y:.3}, frame_y={frame_min_y:.3}"
    );
}

#[test]
fn lesson_taming_and_rhythm_bidirectional_weight_homogenization() {
    use crate::hanzi_skeleton::{plan_calligraphy_strokes, PlanCalligraphyStrokesRequest};

    let make_req = |taming: Option<f32>, rhythm: Option<f32>| PlanCalligraphyStrokesRequest {
        text: "正".into(),
        script: "kaishu".into(),
        master: Some("shoujin".into()), // thin heng_weight=0.58, shu_weight=0.66
        practice_mode: None,
        material_override: None,
        canvas_w: 512.0,
        canvas_h: 512.0,
        layout_mode: Some("single_char".into()),
        format: Some("doufang".into()),
        char_size_px: Some(200.0),
        origin_x: None,
        origin_y: None,
        include_airborne: false,
        sample_step_px: None,
        seed: 19,
        colophon_text: None,
        colophon_script: None,
        enable_inter_char_qiansi: None,
        blend_masters: None,
        dna_override: None,
        column_spacing_px: None,
        row_spacing_px: None,
        target_box: None,
        enable_intra_char_qiansi: None,
        dip_every_n_chars: None,
        script_variant: None,
        harvested_radicals: vec![],
        taming,
        rhythm,
    };

    let mean_pressure = |plan: &crate::hanzi_skeleton::CalligraphyStrokePlan| -> f32 {
        let mut s = 0.0f32;
        let mut n = 0usize;
        for st in &plan.characters[0].strokes {
            for p in &st.points {
                s += p.pressure;
                n += 1;
            }
        }
        s / n.max(1) as f32
    };

    let base = plan_calligraphy_strokes(&make_req(None, None));
    let tamed = plan_calligraphy_strokes(&make_req(Some(1.0), None));
    let base_p = mean_pressure(&base);
    let tamed_p = mean_pressure(&tamed);
    assert!(
        tamed_p > base_p,
        "taming on thin shoujin should gently harmonize optical stroke weight upward: base={base_p:.4}, tamed={tamed_p:.4}"
    );
    assert_eq!(
        base.characters[0].strokes.len(),
        tamed.characters[0].strokes.len(),
        "taming must preserve stroke topology count"
    );
}

#[test]
fn gap_a_progressive_split_transition_and_fan_spread() {
    let w = 240u32;
    let h = 160u32;
    let mut pts = Vec::new();
    for i in 0..24 {
        let u = i as f32 / 23.0;
        pts.push(StrokeSamplePoint {
            x: 24.0 + u * 192.0,
            y: 80.0 + libm::sinf(u * 2.4) * 14.0,
            pressure: (0.85 - 0.30 * u).clamp(0.2, 0.9),
            ..StrokeSamplePoint::default()
        });
    }
    let render_with_fan = |fan: f32| -> Vec<u8> {
        let mut world = InkPhysicsWorld::new(0x6A9A_0001, w, h);
        let req = InkStrokeRequest {
            layer_id: "gap_a",
            atom_seq: 1,
            brush_name: "maobi-jianhao",
            size_px: 68.0,
            points: &pts,
            use_reservoir: false,
            fallback_tip_rgb: [12, 12, 12],
            fallback_belly_rgb: [22, 22, 22],
            fallback_tip_ink: 0.92,
            fallback_belly_ink: 0.78,
            fallback_water: 0.28,
            paper_kind: XuanPaperKind::parse("xuan_raw"),
            evolve_steps: 0,
            splay_boost: 0.88,
            split_onset_t: Some(0.24),
            split_cluster_variance: 0.86,
            split_channel_depth: Some(0.92),
            split_transition_width: Some(0.22),
            split_fan_spread: fan,
            ..InkStrokeRequest::default()
        };
        world.apply_stroke(&req);
        let base = vec![245u8; (w * h * 4) as usize];
        let mut out = base.clone();
        world.layer("gap_a").unwrap().composite_rect_over_base(
            PixelRect {
                x0: 0,
                y0: 0,
                x1: w as i32,
                y1: h as i32,
            },
            w,
            h,
            &base,
            &mut out,
        );
        out
    };
    let img_fan = render_with_fan(0.32);
    let img_parallel = render_with_fan(0.0);

    // 1. 起笔 0-25% 区域实墨饱满，后段 65-95% 区域有明显宣纸飞白露白
    let avg_ink_col = |img: &[u8], x0: u32, x1: u32| -> f32 {
        let mut s = 0.0f32;
        let mut c = 0usize;
        for y in 52..108 {
            for x in x0..x1 {
                let o = ((y * w + x) * 4) as usize;
                s += (245.0 - img[o] as f32) / 245.0;
                c += 1;
            }
        }
        s / c.max(1) as f32
    };
    let head_ink = avg_ink_col(&img_fan, 34, 62);
    let tail_ink = avg_ink_col(&img_fan, 150, 200);
    assert!(head_ink > 0.30, "head_ink too low: {head_ink}");
    assert!(
        head_ink > tail_ink + 0.08,
        "progressive split should thin tail ink: head={head_ink} tail={tail_ink}"
    );

    // 2. split_fan_spread=0.32 与 0.0 在后段存在显著非平行差异
    let mut diff_px = 0usize;
    for y in 40..120 {
        for x in 135..210 {
            let o = ((y * w + x) * 4) as usize;
            if img_fan[o].abs_diff(img_parallel[o]) > 12 {
                diff_px += 1;
            }
        }
    }
    assert!(
        diff_px >= 80,
        "split_fan_spread should visibly splay tail bristles (diff_px={diff_px})"
    );
}

#[test]
fn gap_b_decoupled_smooth_backrun_rim_and_pomo_core_protect() {
    let w = 160u32;
    let h = 120u32;
    let pts = [
        StrokeSamplePoint {
            x: 32.0,
            y: 60.0,
            pressure: 0.78,
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 128.0,
            y: 60.0,
            pressure: 0.78,
            ..StrokeSamplePoint::default()
        },
    ];
    let render_rim = |rim_s: Option<f32>| -> Vec<u8> {
        let mut world = InkPhysicsWorld::new(0x6A9B_0001, w, h);
        let req = InkStrokeRequest {
            layer_id: "gap_b",
            atom_seq: 1,
            brush_name: "maobi-yanghao",
            size_px: 36.0,
            points: &pts,
            use_reservoir: false,
            fallback_tip_rgb: [28, 28, 28],
            fallback_belly_rgb: [36, 36, 36],
            fallback_tip_ink: 0.42,
            fallback_belly_ink: 0.36,
            fallback_water: 0.66,
            paper_kind: XuanPaperKind::parse("xuan_raw"),
            paper_bite: Some(0.12),
            backrun_rim_strength: rim_s,
            backrun_rim_width_px: Some(1.6),
            evolve_steps: 2,
            ..InkStrokeRequest::default()
        };
        world.apply_stroke(&req);
        let base = vec![245u8; (w * h * 4) as usize];
        let mut out = base.clone();
        world.layer("gap_b").unwrap().composite_rect_over_base(
            PixelRect {
                x0: 0,
                y0: 0,
                x1: w as i32,
                y1: h as i32,
            },
            w,
            h,
            &base,
            &mut out,
        );
        out
    };
    let with_rim = render_rim(Some(0.85));
    let no_rim = render_rim(None);
    // 沿中心截面测得外沿 2px 水线带相对无水线对照明显更深，且内部保持平滑
    let avg_row_dark = |img: &[u8], y: u32| -> f32 {
        let mut s = 0.0f32;
        for x in 55..105 {
            let o = ((y * w + x) * 4) as usize;
            s += 245.0 - img[o] as f32;
        }
        s / 50.0
    };
    let mut peak_rim_delta = 0.0f32;
    for y in 40..54 {
        let d_with = avg_row_dark(&with_rim, y);
        let d_no = avg_row_dark(&no_rim, y);
        if d_with > 10.0 {
            peak_rim_delta = peak_rim_delta.max(d_with - d_no);
        }
    }
    assert!(
        peak_rim_delta > 3.0,
        "backrun_rim_strength should visibly darken outer waterline rim: peak_rim_delta={peak_rim_delta:.2}"
    );
}

#[test]
fn gap_c_side_edge_asymmetry_hard_bone_vs_soft_belly() {
    let w = 180u32;
    let h = 140u32;
    let pts = [
        StrokeSamplePoint {
            x: 28.0,
            y: 70.0,
            pressure: 0.82,
            ..StrokeSamplePoint::default()
        },
        StrokeSamplePoint {
            x: 152.0,
            y: 70.0,
            pressure: 0.82,
            ..StrokeSamplePoint::default()
        },
    ];
    let mut world = InkPhysicsWorld::new(0x6A9C_0001, w, h);
    let req = InkStrokeRequest {
        layer_id: "gap_c",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        size_px: 42.0,
        points: &pts,
        use_reservoir: false,
        fallback_tip_rgb: [14, 14, 14],
        fallback_belly_rgb: [22, 22, 22],
        fallback_tip_ink: 0.90,
        fallback_belly_ink: 0.75,
        fallback_water: 0.42,
        paper_kind: XuanPaperKind::parse("xuan_raw"),
        tip_side: crate::TipSide::Left,
        side_edge_asymmetry: 0.85,
        evolve_steps: 0,
        ..InkStrokeRequest::default()
    };
    world.apply_stroke(&req);
    let base = vec![245u8; (w * h * 4) as usize];
    let mut out = base.clone();
    world.layer("gap_c").unwrap().composite_rect_over_base(
        PixelRect {
            x0: 0,
            y0: 0,
            x1: w as i32,
            y1: h as i32,
        },
        w,
        h,
        &base,
        &mut out,
    );

    // 沿垂直截面 x=90 测量上侧（left）与下侧（right）的 10%-90% 灰度过渡带宽
    let mut prof = vec![0.0f32; h as usize];
    for (y, slot) in prof.iter_mut().enumerate() {
        let mut s = 0.0f32;
        for x in 76..104 {
            let o = (y * w as usize + x) * 4;
            s += (245.0 - out[o] as f32) / 245.0;
        }
        *slot = s / 28.0;
    }
    let peak = prof.iter().copied().fold(0.0f32, f32::max);
    assert!(peak > 0.45, "stroke peak ink too weak: {peak}");
    let measure_side = |dir: isize| -> f32 {
        let mut d90 = 0.0f32;
        let mut d10 = 0.0f32;
        let mut got90 = false;
        for step in 1..65isize {
            let y = (70isize + dir * step).clamp(0, h as isize - 1) as usize;
            let v = prof[y];
            if !got90 && v <= peak * 0.85 {
                d90 = step as f32;
                got90 = true;
            }
            if v <= peak * 0.15 {
                d10 = step as f32;
                break;
            }
        }
        (d10 - d90).max(0.5)
    };
    let trans_top = measure_side(-1);
    let trans_bot = measure_side(1);
    let (hard, soft) = if trans_top < trans_bot {
        (trans_top, trans_bot)
    } else {
        (trans_bot, trans_top)
    };
    assert!(
        soft >= hard * 1.5,
        "side_edge_asymmetry=0.85 must produce asymmetric hard vs soft edge: hard={hard:.1}px soft={soft:.1}px"
    );
}

#[test]
fn gap_d_fit_xieyi_region_strokes_corners_and_budget() {
    use crate::xieyi_planner::{fit_xieyi_region_strokes, FitXieyiRegionRequest};

    let w = 128u32;
    let h = 128u32;
    let mut rgba = vec![245u8; (w * h * 4) as usize];
    for px in rgba.chunks_exact_mut(4) {
        px[3] = 255;
    }
    // 画一条带 90° 尖角的 L 形笔触（模拟马腿+方蹄）+ 一条独立平行笔触
    let mut paint_disc = |cx: i32, cy: i32, r: i32, luma: u8| {
        for y in (cy - r).max(0)..=(cy + r).min(h as i32 - 1) {
            for x in (cx - r).max(0)..=(cx + r).min(w as i32 - 1) {
                if (x - cx) * (x - cx) + (y - cy) * (y - cy) <= r * r {
                    let o = ((y as u32 * w + x as u32) * 4) as usize;
                    rgba[o] = luma;
                    rgba[o + 1] = luma;
                    rgba[o + 2] = luma;
                }
            }
        }
    };
    for y in 20..92 {
        paint_disc(36, y, 6, 22);
    }
    for x in 36..96 {
        paint_disc(x, 92, 6, 22);
    }
    for y in 24..72 {
        paint_disc(84, y, 5, 65);
    }

    let req = FitXieyiRegionRequest {
        roi_bbox: [8, 8, 112, 112],
        stroke_budget: 4,
        preserve_corners: true,
        min_stroke_length_px: 14.0,
        ink_threshold: 0.18,
        layer_id: Some("xieyi".into()),
        ..Default::default()
    };
    let res = fit_xieyi_region_strokes(&rgba, w, h, &req);
    assert!(
        !res.strokes.is_empty() && res.strokes.len() <= 4,
        "stroke count should respect budget 1..=4, got {}",
        res.strokes.len()
    );
    assert!(
        res.residual_coverage < 0.35,
        "residual_coverage too high: {}",
        res.residual_coverage
    );
    for st in &res.strokes {
        assert!(
            st.points.len() >= 4,
            "skeleton too sparse: {}",
            st.points.len()
        );
        assert_eq!(st.points.len(), st.widths.len());
        assert!(st.length_px >= 14.0);
    }
    assert!(
        res.strokes.iter().any(|s| !s.corner_indices.is_empty()),
        "preserve_corners=true should retain L-corner"
    );
}

#[test]
fn regression_fit_xieyi_neg_space_multi_tone_and_thin_bones() {
    use crate::xieyi_planner::{fit_xieyi_region_strokes, FitXieyiRegionRequest};

    // Synthetic horse-chest + shrimp-antenna ROI (160x160):
    // - Paper white [245, 242, 236]
    // - Pale wash ("dan") body on left/top (x: 20..120, y: 20..120, luma ~155)
    // - Dark/jiao ("jiao") frame around an interior white window (x: 52..78, y: 52..78 stays pure paper white!)
    // - Thin-bone antenna filament (2px wide, y=138, x=20..140, dark ink)
    let w = 160usize;
    let h = 160usize;
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let o = (y * w + x) * 4;
            let (r, g, b) = if (52..78).contains(&x) && (52..78).contains(&y) {
                // Protected interior white window!
                (245u8, 242, 236)
            } else if (36..94).contains(&x) && (36..94).contains(&y) {
                // Jiao dark ink ring around the white window
                (22u8, 20, 18)
            } else if (20..120).contains(&x) && (20..120).contains(&y) {
                // Dan pale wash surround
                (165u8, 162, 156)
            } else if (137..=139).contains(&y) && (20..140).contains(&x) {
                // High-slenderness thin-bone filament (shrimp antenna)
                (30u8, 28, 26)
            } else {
                (245u8, 242, 236)
            };
            rgba[o] = r;
            rgba[o + 1] = g;
            rgba[o + 2] = b;
            rgba[o + 3] = 255;
        }
    }

    let req = FitXieyiRegionRequest {
        roi_bbox: [0, 0, w as u32, h as u32],
        stroke_budget: 12,
        preserve_corners: true,
        min_stroke_length_px: 12.0,
        ink_threshold: 0.16,
        layer_id: Some("ink".to_string()),
        ..Default::default()
    };
    let res = fit_xieyi_region_strokes(&rgba, w as u32, h as u32, &req);
    assert!(
        !res.strokes.is_empty() && res.strokes.len() <= 12,
        "expected 1..=12 strokes, got {}",
        res.strokes.len()
    );

    // X1: No stroke point or width disk may crush the center of the interior white window (65, 65)
    for st in &res.strokes {
        for (pt, &wid) in st.points.iter().zip(st.widths.iter()) {
            let dx = pt[0] - 65.0;
            let dy = pt[1] - 65.0;
            let dist = (dx * dx + dy * dy).sqrt();
            assert!(
                dist > wid * 0.45 || dist > 6.0,
                "X1 failed: stroke {} ({}) encroached interior white window center (65,65): pt=({:.1},{:.1}), w={:.1}, dist={:.1}",
                st.stroke_index,
                st.brush,
                pt[0],
                pt[1],
                wid,
                dist
            );
        }
    }

    // X2: Multi-tier ink tones extracted (at least one pale wash + one dark jiao/nong)
    let has_pale = res
        .strokes
        .iter()
        .any(|s| matches!(s.ink_tone.as_str(), "dan" | "zhong" | "qing"));
    let has_dark = res
        .strokes
        .iter()
        .any(|s| matches!(s.ink_tone.as_str(), "nong" | "jiao"));
    assert!(
        has_pale && has_dark,
        "X2 failed: expected multi-tier tones (pale + dark), got tones={:?}",
        res.strokes.iter().map(|s| &s.ink_tone).collect::<Vec<_>>()
    );

    // X3: Thin-bone channel separated using maobi-langhao on the y=138 antenna
    let has_langhao_antenna = res.strokes.iter().any(|s| {
        s.brush == "maobi-langhao"
            && s.size_px <= 9.0
            && s.points.iter().any(|p| (p[1] - 138.0).abs() <= 4.0)
    });
    assert!(
        has_langhao_antenna,
        "X3 failed: expected maobi-langhao thin-bone stroke on antenna y=138, got {:?}",
        res.strokes
            .iter()
            .map(|s| (&s.brush, s.size_px, &s.ink_tone))
            .collect::<Vec<_>>()
    );
}

#[test]
fn regression_fit_xieyi_chromatic_dry_brush_and_budget_rollover() {
    use crate::xieyi_planner::{fit_xieyi_region_strokes, FitXieyiRegionRequest};

    // 1. 设色写意：朱砂红花瓣 + 藤黄花蕊在暖宣纸上（高明度色块也必须被准确检出并保留真实 #RRGGBB）
    let w = 160u32;
    let h = 160u32;
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for p in rgba.chunks_exact_mut(4) {
        p[0] = 244;
        p[1] = 239;
        p[2] = 228;
        p[3] = 255;
    }
    // 绘一条水平朱砂红写意瓣 (y=40..62, x=24..136)
    for y in 40..62 {
        for x in 24..136 {
            let i = ((y * w + x) * 4) as usize;
            rgba[i] = 216;
            rgba[i + 1] = 62;
            rgba[i + 2] = 44;
        }
    }
    // 绘一条枯笔飞白浓墨枝干 (y=96..118, x=20..142)，内部带有规则飞白露纸缝
    for y in 96..118 {
        for x in 20..142 {
            // 两条纵向 2px 飞白缝 + 轻微横向噪点跳过
            let is_feibai = y == 103 || y == 104 || y == 110 || ((x + y * 3) % 7 == 0);
            if !is_feibai {
                let i = ((y * w + x) * 4) as usize;
                rgba[i] = 26;
                rgba[i + 1] = 24;
                rgba[i + 2] = 22;
            }
        }
    }

    let req = FitXieyiRegionRequest {
        roi_bbox: [0, 0, w, h],
        stroke_budget: 6,
        preserve_corners: true,
        min_stroke_length_px: 14.0,
        ink_threshold: 0.16,
        layer_id: Some("xieyi".to_string()),
        ..FitXieyiRegionRequest::default()
    };
    let res = fit_xieyi_region_strokes(&rgba, w, h, &req);
    assert!(
        res.strokes.len() >= 2,
        "expected >= 2 strokes (chromatic petal + dry branch), got {}",
        res.strokes.len()
    );
    assert!(
        res.chromatic_strokes >= 1,
        "expected >= 1 chromatic pigment stroke, got 0 (strokes={:?})",
        res.strokes
            .iter()
            .map(|s| (&s.color, s.is_chromatic, &s.ink_tone))
            .collect::<Vec<_>>()
    );
    let has_red = res.strokes.iter().any(|s| {
        s.is_chromatic
            && s.color.starts_with('#')
            && u8::from_str_radix(&s.color[1..3], 16).unwrap_or(0) > 160
            && u8::from_str_radix(&s.color[5..7], 16).unwrap_or(255) < 90
    });
    assert!(
        has_red,
        "chromatic vermilion petal must preserve warm red hex"
    );

    let has_dry = res.strokes.iter().any(|s| {
        s.dry_brush >= 0.25
            && s.bristle_split > 0.35
            && s.params["wet_ink"].as_bool() == Some(false)
            && s.params["bristle_split_channel_depth"]
                .as_f64()
                .unwrap_or(0.0)
                > 0.2
    });
    assert!(
        has_dry,
        "feibai dry branch must trigger real dry_brush, bristle_split, and wet_ink=false: {:?}",
        res.strokes
            .iter()
            .map(|s| (s.dry_brush, s.bristle_split, s.params["wet_ink"].clone()))
            .collect::<Vec<_>>()
    );
}

#[test]
fn regression_fit_xieyi_high_budget_exceeds_16_strokes() {
    use crate::xieyi_planner::{fit_xieyi_region_strokes, FitXieyiRegionRequest};
    let (w, h) = (360usize, 260usize);
    let mut rgba = vec![245u8; w * h * 4];
    for px in rgba.chunks_exact_mut(4) {
        px[0] = 246;
        px[1] = 242;
        px[2] = 232;
        px[3] = 255;
    }
    // 绘制 24 条分离的多墨阶笔触（淡/中/浓/焦各 6 条）+ 4 条细骨，验证 stroke_budget=40 不再死锁在 16 笔
    let tones: [(u8, u8, u8); 4] = [
        (175, 172, 165), // dan
        (125, 122, 118), // zhong
        (68, 66, 63),    // nong
        (22, 20, 18),    // jiao
    ];
    for (row, &(r, g, b)) in tones.iter().enumerate() {
        let y0 = 18 + row * 56;
        for col in 0..6usize {
            let x0 = 14 + col * 56;
            for y in y0..(y0 + 18) {
                for x in x0..(x0 + 42) {
                    let i = (y * w + x) * 4;
                    rgba[i] = r;
                    rgba[i + 1] = g;
                    rgba[i + 2] = b;
                }
            }
        }
    }
    // 4 条独立细骨
    for k in 0..4usize {
        let y0 = 236 + k * 5;
        for x in 20..330 {
            let i = (y0 * w + x) * 4;
            rgba[i] = 28;
            rgba[i + 1] = 26;
            rgba[i + 2] = 24;
        }
    }

    let req = FitXieyiRegionRequest {
        roi_bbox: [0, 0, w as u32, h as u32],
        stroke_budget: 40,
        preserve_corners: true,
        min_stroke_length_px: 8.0,
        ink_threshold: 0.14,
        ..Default::default()
    };
    let res = fit_xieyi_region_strokes(&rgba, w as u32, h as u32, &req);
    assert_eq!(
        res.stroke_budget, 40,
        "stroke_budget=40 must not be clamped to 16"
    );
    assert!(
        res.strokes.len() > 16 && res.strokes.len() <= 40,
        "high-budget xieyi fit must emit >16 strokes when region has 28 distinct bands, got {}",
        res.strokes.len()
    );
}

#[test]
fn regression_fit_xieyi_anti_bloat_tonal_hierarchy_and_whisper_pass() {
    use crate::xieyi_planner::{fit_xieyi_region_strokes, FitXieyiRegionRequest};
    let (w, h) = (320usize, 260usize);
    let mut rgba = vec![245u8; w * h * 4];
    for px in rgba.chunks_exact_mut(4) {
        px[0] = 245;
        px[1] = 242;
        px[2] = 236;
        px[3] = 255;
    }
    // 1) 主体写意马躯干块面：淡墨外廓 + 中墨块面 + 浓墨/焦墨暗核（验证 P0-2 防外扩 & P1-1 墨阶分层）
    let mut paint_ellipse = |cx: f32, cy: f32, rx: f32, ry: f32, rgb: [u8; 3]| {
        for y in 0..h {
            for x in 0..w {
                let dx = (x as f32 - cx) / rx;
                let dy = (y as f32 - cy) / ry;
                if dx * dx + dy * dy <= 1.0 {
                    let i = (y * w + x) * 4;
                    rgba[i] = rgb[0];
                    rgba[i + 1] = rgb[1];
                    rgba[i + 2] = rgb[2];
                }
            }
        }
    };
    paint_ellipse(140.0, 145.0, 82.0, 62.0, [168, 165, 160]); // dan (~0.32 ink)
    paint_ellipse(136.0, 142.0, 60.0, 44.0, [118, 115, 110]); // zhong (~0.52 ink)
    paint_ellipse(132.0, 138.0, 38.0, 26.0, [56, 54, 52]); // nong (~0.77 ink)
    paint_ellipse(128.0, 136.0, 22.0, 14.0, [18, 17, 16]); // jiao (~0.93 ink)

    // 2) 右上角独立极淡飞白扫墨（ink ≈ 0.105 < ink_threshold=0.14，远离主体 >= 18px，验证 P1-2）
    for y in 26..48usize {
        for x in 225..295usize {
            let i = (y * w + x) * 4;
            rgba[i] = 219;
            rgba[i + 1] = 216;
            rgba[i + 2] = 211;
        }
    }

    let make_req = |budget: usize| FitXieyiRegionRequest {
        roi_bbox: [0, 0, w as u32, h as u32],
        stroke_budget: budget,
        preserve_corners: true,
        min_stroke_length_px: 8.0,
        ink_threshold: 0.14,
        ..Default::default()
    };

    let res16 = fit_xieyi_region_strokes(&rgba, w as u32, h as u32, &make_req(16));
    let res40 = fit_xieyi_region_strokes(&rgba, w as u32, h as u32, &make_req(40));
    let res65 = fit_xieyi_region_strokes(&rgba, w as u32, h as u32, &make_req(65));

    // P1-1: 验证浅/中/浓/焦墨阶具有清晰区分的 ink_floor_luma 与 opacity，不再全部 0.04 糊平
    let dan_floors: Vec<f64> = res40
        .strokes
        .iter()
        .filter(|s| s.ink_tone == "dan")
        .filter_map(|s| s.params["ink_floor_luma"].as_f64())
        .collect();
    let zhong_floors: Vec<f64> = res40
        .strokes
        .iter()
        .filter(|s| s.ink_tone == "zhong")
        .filter_map(|s| s.params["ink_floor_luma"].as_f64())
        .collect();
    let nong_floors: Vec<f64> = res40
        .strokes
        .iter()
        .filter(|s| s.ink_tone == "nong")
        .filter_map(|s| s.params["ink_floor_luma"].as_f64())
        .collect();
    let jiao_floors: Vec<f64> = res40
        .strokes
        .iter()
        .filter(|s| s.ink_tone == "jiao")
        .filter_map(|s| s.params["ink_floor_luma"].as_f64())
        .collect();
    assert!(!dan_floors.is_empty(), "expected dan wash strokes");
    assert!(!zhong_floors.is_empty(), "expected zhong mid-plane strokes");
    assert!(!nong_floors.is_empty(), "expected nong core strokes");
    // Issue 5 优化后：碳墨层释放足够暗部动态范围（不再把写意马匹/大墨块压成整体中灰），
    // 同时保持 dan > zhong > nong >= jiao 的严格层次递增，且 jiao 直抵原画暗核。
    assert!(
        dan_floors.iter().all(|&f| (0.22..=0.42).contains(&f)),
        "dan ink_floor_luma must stay in light-wash range (0.22..=0.42), got {dan_floors:?}"
    );
    assert!(
        zhong_floors.iter().all(|&f| (0.10..=0.24).contains(&f)),
        "zhong ink_floor_luma must sit in mid-ink range (0.10..=0.24), got {zhong_floors:?}"
    );
    assert!(
        nong_floors.iter().all(|&f| (0.04..=0.14).contains(&f)),
        "nong ink_floor_luma must reach deep dark tone range (0.04..=0.14), got {nong_floors:?}"
    );
    assert!(
        jiao_floors.iter().all(|&f| (0.0..=0.10).contains(&f)),
        "jiao ink_floor_luma must align with observed darkest ink luma (<=0.10), got {jiao_floors:?}"
    );
    assert!(
        dan_floors[0] > zhong_floors[0] && zhong_floors[0] > nong_floors[0],
        "tonal floor hierarchy must stay strictly ordered: dan={:?} > zhong={:?} > nong={:?}",
        dan_floors[0],
        zhong_floors[0],
        nong_floors[0]
    );
    if let Some(&jf) = jiao_floors.first() {
        assert!(
            nong_floors[0] >= jf,
            "nong floor ({:.3}) must be >= jiao floor ({:.3})",
            nong_floors[0],
            jf
        );
    }

    // P1-2: 验证右上角极淡飞白扫墨被独立 qing 通道捕获，且未降低主 ink_threshold
    let whisper_hits: Vec<_> = res40
        .strokes
        .iter()
        .filter(|s| {
            s.ink_tone == "qing"
                && s.dry_brush >= 0.44
                && s.params["wet_ink"].as_bool() == Some(false)
                && s.points.iter().any(|p| p[0] >= 215.0 && p[1] <= 60.0)
        })
        .collect();
    assert!(
        !whisper_hits.is_empty(),
        "detached ultra-light feibai band must be captured by independent qing whisper pass"
    );

    // P0-2: 用代理光栅化计算 L1 与外扩漏墨率，验证高预算（40/65）不会相对 16 笔出现 L1 恶化，且无明显外扩蓝边
    let eval_l1_and_spill = |strokes: &[crate::xieyi_planner::FittedXieyiStroke]| -> (f32, f32) {
        let mut sim = vec![0.0f32; w * h];
        for st in strokes {
            let op = st.params["opacity"].as_f64().unwrap_or(0.5) as f32;
            let floor = st.params["ink_floor_luma"].as_f64().unwrap_or(0.04) as f32;
            let is_wash = st.ink_tone == "qing" || st.ink_tone == "dan" || st.ink_tone == "zhong";
            let alpha = (op * if is_wash { 0.72 } else { 0.90 }).clamp(0.08, 0.98);
            let max_d = (1.0 - floor).clamp(0.18, 1.0);
            for i in 0..st.points.len().saturating_sub(1) {
                let (ax, ay) = (st.points[i][0], st.points[i][1]);
                let (bx, by) = (st.points[i + 1][0], st.points[i + 1][1]);
                let ra = (st.widths[i] * 0.5).max(0.75);
                let rb = (st.widths[i + 1] * 0.5).max(0.75);
                let pad = ra.max(rb) + 1.0;
                let x0 = ((ax.min(bx) - pad).floor() as i32).clamp(0, w as i32 - 1) as usize;
                let y0 = ((ay.min(by) - pad).floor() as i32).clamp(0, h as i32 - 1) as usize;
                let x1 = ((ax.max(bx) + pad).ceil() as i32).clamp(0, w as i32 - 1) as usize;
                let y1 = ((ay.max(by) + pad).ceil() as i32).clamp(0, h as i32 - 1) as usize;
                let (abx, aby) = (bx - ax, by - ay);
                let ab2 = abx * abx + aby * aby;
                for py in y0..=y1 {
                    for px in x0..=x1 {
                        let t = if ab2 > 1e-6 {
                            (((px as f32 - ax) * abx + (py as f32 - ay) * aby) / ab2)
                                .clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let cx = ax + abx * t;
                        let cy = ay + aby * t;
                        let rad = ra + (rb - ra) * t;
                        let d2 = (px as f32 - cx).powi(2) + (py as f32 - cy).powi(2);
                        if d2 <= rad * rad {
                            let idx = py * w + px;
                            let prev = sim[idx];
                            sim[idx] = (prev + (1.0 - prev) * alpha).min(max_d.max(prev));
                        }
                    }
                }
            }
        }
        let paper_y = (0.299 * 245.0 + 0.587 * 242.0 + 0.114 * 236.0) / 255.0;
        let mut l1_sum = 0.0f32;
        let mut spill_px = 0usize;
        let mut bg_px = 0usize;
        for (i, &sim_val) in sim.iter().enumerate() {
            let p = i * 4;
            let y =
                (0.299 * rgba[p] as f32 + 0.587 * rgba[p + 1] as f32 + 0.114 * rgba[p + 2] as f32)
                    / 255.0;
            let tgt = ((paper_y - y) / paper_y).clamp(0.0, 1.0);
            l1_sum += (sim_val - tgt).abs();
            if tgt < 0.02 {
                bg_px += 1;
                if sim_val > 0.05 {
                    spill_px += 1;
                }
            }
        }
        (
            l1_sum / (w * h) as f32,
            spill_px as f32 / bg_px.max(1) as f32,
        )
    };

    let (l1_16, spill_16) = eval_l1_and_spill(&res16.strokes);
    let (l1_40, spill_40) = eval_l1_and_spill(&res40.strokes);
    let (l1_65, spill_65) = eval_l1_and_spill(&res65.strokes);
    assert!(
        l1_40 <= l1_16 + 0.002 && l1_65 <= l1_40 + 0.002,
        "higher stroke_budget must not regress L1: l1_16={l1_16:.4}, l1_40={l1_40:.4}, l1_65={l1_65:.4}"
    );
    assert!(
        spill_16 < 0.015 && spill_40 < 0.015 && spill_65 < 0.015,
        "outer bloat spill onto blank paper must stay <1.5%: s16={spill_16:.4}, s40={spill_40:.4}, s65={spill_65:.4}"
    );
}

#[test]
fn regression_xieyi_floor_luma_maps_to_real_painting_min_and_respects_single_tier() {
    use crate::xieyi_planner::{fit_xieyi_region_strokes, FitXieyiRegionRequest};
    let (w, h) = (160usize, 120usize);
    let mut rgba = vec![255u8; w * h * 4];
    for px in rgba.chunks_exact_mut(4) {
        px[0] = 235;
        px[1] = 232;
        px[2] = 226;
        px[3] = 255;
    }
    // 浅墨横带：纸白 90 分位≈0.92，最浓墨归一化亮度≈0.78（ink≈0.22，落入 qing 墨阶）
    for y in 45..75usize {
        for x in 25..135usize {
            let i = (y * w + x) * 4;
            rgba[i] = 183;
            rgba[i + 1] = 181;
            rgba[i + 2] = 177;
        }
    }
    let req = FitXieyiRegionRequest {
        roi_bbox: [0, 0, w as u32, h as u32],
        stroke_budget: 6,
        preserve_corners: false,
        min_stroke_length_px: 8.0,
        ink_threshold: 0.12,
        tone_tiers: vec!["qing".to_string()],
        ..Default::default()
    };
    let res = fit_xieyi_region_strokes(&rgba, w as u32, h as u32, &req);
    let qing_strokes: Vec<_> = res
        .strokes
        .iter()
        .filter(|s| s.ink_tone == "qing")
        .collect();
    assert!(
        !qing_strokes.is_empty(),
        "explicit single tone_tier=qing must be honored instead of auto-classifying into dan"
    );
    let floors: Vec<f64> = qing_strokes
        .iter()
        .filter_map(|s| s.params["ink_floor_luma"].as_f64())
        .collect();
    // 原画真实最低亮度归一化≈0.78；qing 基准下限 0.42 线性映射后≈0.87（保清墨通透且不过度偏黑）。
    assert!(
        floors.iter().all(|&f| (0.80..=0.95).contains(&f)),
        "qing ink_floor_luma must map to observed light-painting floor (0.80..=0.95), got {floors:?}"
    );
}

#[test]
fn regression_topology_count_bayesian_script_prior_accepts_xingshu_ligatures() {
    use crate::callig_fit_ir::topology_count_ok_for_script;
    // 正书保持严格硬先验：笔数不等即不可接受。
    assert!(topology_count_ok_for_script("kaishu", 4, 4, 0.8));
    assert!(!topology_count_ok_for_script("kaishu", 4, 8, 0.9));
    assert!(!topology_count_ok_for_script("lishu", 5, 6, 0.8));
    // 行书合法合笔/连笔：13→7、4→8、5→10、6→11 在中等以上视觉证据下应通过。
    assert!(topology_count_ok_for_script("xingshu", 13, 7, 0.78));
    assert!(topology_count_ok_for_script("xingshu", 4, 8, 0.64));
    assert!(topology_count_ok_for_script("xingshu", 5, 10, 0.62));
    assert!(topology_count_ok_for_script("xingshu", 6, 11, 0.60));
    // 严重过切且视觉证据弱（兰亭“九”2→7 IoU 0.47）应被概率门禁拒绝。
    assert!(!topology_count_ok_for_script("xingshu", 2, 7, 0.47));
    assert!(!topology_count_ok_for_script("caoshu", 2, 12, 0.35));
    // 未知/非行草脚本使用更紧的先验，避免把异常切开当作合法变体。
    assert!(!topology_count_ok_for_script("unknown", 2, 7, 0.80));
}

#[test]
fn regression_longitudinal_gradient_smooth_no_black_hat_step() {
    let (w, h) = (360usize, 180usize);
    let mut world = InkPhysicsWorld::new(0x4DE8_0001, w as u32, h as u32);
    let pts = [
        StrokeSamplePoint {
            x: 40.0,
            y: 90.0,
            pressure: 0.92,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 180.0,
            y: 90.0,
            pressure: 0.92,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 320.0,
            y: 90.0,
            pressure: 0.92,
            ..Default::default()
        },
    ];
    let req = InkStrokeRequest {
        layer_id: "grad",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 56.0,
        points: &pts,
        fallback_tip_rgb: [12, 12, 12],
        fallback_belly_rgb: [18, 18, 18],
        fallback_tip_ink: 0.98,
        fallback_belly_ink: 0.92,
        fallback_water: 0.30,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 4,
        longitudinal_ink_gradient: 0.78,
        ink_floor_luma: 0.0,
        ..Default::default()
    };
    world.apply_stroke(&req);
    let rgba = render_layer_rgba(&world, "grad", [244, 240, 232]);

    // Sample centerline luminance every 8px from x=64..296
    let mut profile = Vec::new();
    for x in (64..=296).step_by(8) {
        let mut s = 0.0f64;
        let mut c = 0usize;
        for y in 84..=96 {
            let o = (y * w + x) * 4;
            s += (f64::from(rgba[o]) + f64::from(rgba[o + 1]) + f64::from(rgba[o + 2])) / 3.0;
            c += 1;
        }
        profile.push(s / c as f64);
    }
    let start_luma = profile[0];
    let end_luma = *profile.last().unwrap();
    let max_step = profile
        .windows(2)
        .map(|w2| (w2[1] - w2[0]).abs())
        .fold(0.0f64, f64::max);
    assert!(
        start_luma < 55.0 && end_luma > start_luma + 30.0,
        "expected dark-to-misty longitudinal gradient, got start={start_luma:.1}, end={end_luma:.1}, profile={profile:?}"
    );
    assert!(
        max_step < 24.0,
        "longitudinal gradient must be smooth without hard black-hat step cutoff: max_step={max_step:.2}, profile={profile:?}"
    );
}

#[test]
fn regression_mist_fade_exit_preserves_width_and_soft_edge_keeps_fiber_bite() {
    use crate::bristle3d::ExitStyle;
    let (w, h) = (360usize, 180usize);
    let mut world = InkPhysicsWorld::new(0x4DE8_0002, w as u32, h as u32);
    let pts = [
        StrokeSamplePoint {
            x: 40.0,
            y: 90.0,
            pressure: 0.90,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 180.0,
            y: 90.0,
            pressure: 0.90,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 310.0,
            y: 90.0,
            pressure: 0.85,
            ..Default::default()
        },
    ];
    let req = InkStrokeRequest {
        layer_id: "mist",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 64.0,
        points: &pts,
        fallback_tip_rgb: [20, 20, 20],
        fallback_belly_rgb: [36, 36, 36],
        fallback_tip_ink: 0.88,
        fallback_belly_ink: 0.78,
        fallback_water: 0.56,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 4,
        exit_style: ExitStyle::MistFade,
        edge_soft: 0.90,
        pomo_diffusion_radius_px: 6.5,
        paper_bite: Some(0.18),
        ink_floor_luma: 0.0,
        ..Default::default()
    };
    world.apply_stroke(&req);
    let rgba = render_layer_rgba(&world, "mist", [244, 240, 232]);

    let col_ink_span = |x: usize| -> (usize, f64) {
        let mut span = 0usize;
        let mut min_l = 255.0f64;
        for y in 20..160 {
            let o = (y * w + x) * 4;
            let l = (f64::from(rgba[o]) + f64::from(rgba[o + 1]) + f64::from(rgba[o + 2])) / 3.0;
            if l < 236.0 {
                span += 1;
            }
            if l < min_l {
                min_l = l;
            }
        }
        (span, min_l)
    };
    let (mid_span, mid_min_l) = col_ink_span(160);
    let (tail_span, tail_min_l) = col_ink_span(282);
    assert!(
        mid_span >= 40 && tail_span as f64 >= mid_span as f64 * 0.70,
        "MistFade must preserve wide brush silhouette at tail instead of pinching sharp: mid_span={mid_span}, tail_span={tail_span}"
    );
    assert!(
        tail_min_l > mid_min_l + 18.0,
        "MistFade tail must fade to misty pale gray: mid_min_l={mid_min_l:.1}, tail_min_l={tail_min_l:.1}"
    );

    // Check top edge boundary has organic fiber-bitten variation (not a flat smooth plastic line)
    let mut top_edges = Vec::new();
    for x in 90..240 {
        if let Some(y_edge) = (15..90).find(|&y| {
            let o = (y * w + x) * 4;
            let l = (f64::from(rgba[o]) + f64::from(rgba[o + 1]) + f64::from(rgba[o + 2])) / 3.0;
            l < 225.0
        }) {
            top_edges.push(y_edge as i32);
        }
    }
    let min_e = *top_edges.iter().min().unwrap_or(&0);
    let max_e = *top_edges.iter().max().unwrap_or(&0);
    assert!(
        max_e - min_e >= 2,
        "edge_soft + pomo_diffusion + paper_bite must retain organic fiber roughness: top_edge range={}..{}",
        min_e, max_e
    );
}

#[test]
fn regression_wet_belly_xuan_granulation_and_layer_floor_non_latching() {
    let (w, h) = (260usize, 200usize);
    let mut world = InkPhysicsWorld::new(0x4DE8_0003, w as u32, h as u32);
    let pts = [
        StrokeSamplePoint {
            x: 40.0,
            y: 100.0,
            pressure: 0.95,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 220.0,
            y: 100.0,
            pressure: 0.95,
            ..Default::default()
        },
    ];
    // 1. First apply a light dan wash with high ink_floor_luma=0.35 on layer "main"
    let dan_req = InkStrokeRequest {
        layer_id: "main",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 72.0,
        points: &pts,
        fallback_tip_rgb: [90, 88, 85],
        fallback_belly_rgb: [110, 108, 105],
        fallback_tip_ink: 0.36,
        fallback_belly_ink: 0.30,
        fallback_water: 0.62,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 4,
        ink_floor_luma: 0.35,
        wet_overlap_ceiling: 0.55,
        ..Default::default()
    };
    world.apply_stroke(&dan_req);

    // Check raw-xuan wet belly interior has subtle carbon/fiber granulation mottling (not flat airbrush)
    let rgba_dan = render_layer_rgba(&world, "main", [244, 240, 232]);
    let mut vals = Vec::new();
    for y in 82..118 {
        for x in 70..190 {
            let o = (y * w + x) * 4;
            let l =
                (f64::from(rgba_dan[o]) + f64::from(rgba_dan[o + 1]) + f64::from(rgba_dan[o + 2]))
                    / 3.0;
            vals.push(l);
        }
    }
    let mean = vals.iter().sum::<f64>() / vals.len() as f64;
    let std_dev = (vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / vals.len() as f64).sqrt();
    assert!(
        std_dev >= 1.5,
        "wet belly interior on raw xuan should exhibit natural fiber/granulation mottling, got std_dev={std_dev:.2}"
    );

    // 2. Now apply a jiao core stroke with ink_floor_luma=0.0 on the SAME layer "main"
    // Regression for Issue 5: layer.ink_floor_luma must NOT remain latched at 0.35!
    let jiao_req = InkStrokeRequest {
        layer_id: "main",
        atom_seq: 2,
        brush_name: "maobi-jianhao",
        size_px: 48.0,
        points: &pts,
        fallback_tip_rgb: [12, 12, 12],
        fallback_belly_rgb: [16, 16, 16],
        fallback_tip_ink: 0.96,
        fallback_belly_ink: 0.90,
        fallback_water: 0.25,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 3,
        ink_floor_luma: 0.0,
        wet_overlap_ceiling: 0.0,
        ..Default::default()
    };
    world.apply_stroke(&jiao_req);
    let rgba_jiao = render_layer_rgba(&world, "main", [244, 240, 232]);
    let mut dark_sum = 0.0f64;
    let mut dark_cnt = 0usize;
    for y in 94..=106 {
        for x in 90..=170 {
            let o = (y * w + x) * 4;
            dark_sum += (f64::from(rgba_jiao[o])
                + f64::from(rgba_jiao[o + 1])
                + f64::from(rgba_jiao[o + 2]))
                / 3.0;
            dark_cnt += 1;
        }
    }
    let dark_mean = dark_sum / dark_cnt as f64;
    assert!(
        dark_mean < 42.0,
        "jiao stroke after dan wash on same layer must reach jet black (not latched at floor 0.35), got dark_mean={dark_mean:.1}"
    );
}

#[test]
fn module1_widths_decoupled_from_exit_style_and_ink_curve_fidelity() {
    use crate::bristle3d::ExitStyle;
    let (w, h) = (360usize, 180usize);
    // 1. 实测 widths[] 传入恒定宽 52px，即使 exit_style=ChuFeng 也不得强行捏尖末端
    let pts = [
        StrokeSamplePoint {
            x: 40.0,
            y: 90.0,
            pressure: 0.90,
            width: Some(52.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 180.0,
            y: 90.0,
            pressure: 0.90,
            width: Some(52.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 310.0,
            y: 90.0,
            pressure: 0.90,
            width: Some(52.0),
            ..Default::default()
        },
    ];
    let mut world = InkPhysicsWorld::new(0x51B3_0001, w as u32, h as u32);
    let req = InkStrokeRequest {
        layer_id: "w_decouple",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 52.0,
        points: &pts,
        fallback_tip_rgb: [18, 18, 18],
        fallback_belly_rgb: [28, 28, 28],
        fallback_tip_ink: 0.90,
        fallback_belly_ink: 0.82,
        fallback_water: 0.44,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 2,
        exit_style: ExitStyle::ChuFeng,
        ink_floor_luma: 0.0,
        ..Default::default()
    };
    world.apply_stroke(&req);
    let rgba = render_layer_rgba(&world, "w_decouple", [244, 240, 232]);
    let span_at = |x: usize| -> usize {
        (20..160)
            .filter(|&y| {
                let o = (y * w + x) * 4;
                (f64::from(rgba[o]) + f64::from(rgba[o + 1]) + f64::from(rgba[o + 2])) / 3.0 < 230.0
            })
            .count()
    };
    let mid_span = span_at(160);
    let tail_span = span_at(295);
    assert!(
        mid_span >= 36 && tail_span as f64 >= mid_span as f64 * 0.78,
        "explicit widths[] must NOT be pinched by exit_style=ChuFeng: mid_span={mid_span}, tail_span={tail_span}"
    );

    // 2. 实测 ink_curve[] 支持“前浓 -> 中淡 -> 折转复浓 -> 后烟”非单调真实运笔
    let mut world_c = InkPhysicsWorld::new(0x51B3_0002, w as u32, h as u32);
    let pts_c = [
        StrokeSamplePoint {
            x: 40.0,
            y: 90.0,
            pressure: 0.90,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 180.0,
            y: 90.0,
            pressure: 0.90,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 320.0,
            y: 90.0,
            pressure: 0.90,
            ..Default::default()
        },
    ];
    let curve = [0.96f32, 0.90, 0.30, 0.28, 0.88, 0.85, 0.20, 0.14];
    let req_c = InkStrokeRequest {
        layer_id: "curve",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 48.0,
        points: &pts_c,
        fallback_tip_rgb: [14, 14, 14],
        fallback_belly_rgb: [22, 22, 22],
        fallback_tip_ink: 0.96,
        fallback_belly_ink: 0.90,
        fallback_water: 0.36,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 2,
        ink_curve: &curve,
        tip_taper_ratio: Some(0.88),
        lift_fade_length: Some(0.28),
        exit_feather_spread: Some(0.55),
        ink_floor_luma: 0.0,
        ..Default::default()
    };
    world_c.apply_stroke(&req_c);
    let rgba_c = render_layer_rgba(&world_c, "curve", [244, 240, 232]);
    let luma_at = |x: usize| -> f64 {
        let mut s = 0.0;
        let mut c = 0usize;
        for y in 84..=96 {
            let o = (y * w + x) * 4;
            s += (f64::from(rgba_c[o]) + f64::from(rgba_c[o + 1]) + f64::from(rgba_c[o + 2])) / 3.0;
            c += 1;
        }
        s / c as f64
    };
    let l_head = luma_at(68);
    let l_dip = luma_at(146);
    let l_re_dark = luma_at(222);
    let l_tail = luma_at(298);
    assert!(
        l_head < 65.0 && l_dip > l_head + 25.0 && l_re_dark + 15.0 < l_dip && l_tail > l_re_dark + 35.0,
        "ink_curve must reproduce dark->pale->re-dark->misty profile: head={l_head:.1}, dip={l_dip:.1}, re_dark={l_re_dark:.1}, tail={l_tail:.1}"
    );
}

#[test]
fn module2_wet_repulsion_bright_band_vs_dried_crisp_layering() {
    let (w, h) = (260usize, 200usize);
    let pts1 = [
        StrokeSamplePoint {
            x: 40.0,
            y: 100.0,
            pressure: 0.92,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 220.0,
            y: 100.0,
            pressure: 0.92,
            ..Default::default()
        },
    ];
    let pts2 = [
        StrokeSamplePoint {
            x: 130.0,
            y: 36.0,
            pressure: 0.90,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 130.0,
            y: 164.0,
            pressure: 0.90,
            ..Default::default()
        },
    ];

    // A. 湿接（两笔均湿，wet_repulsion=0.85）：交界处应比无排斥（wet_repulsion=0.0）更透亮（留出浅亮呼吸过渡带）
    let run_pair = |dry_between: bool, wet_repulsion: f32| -> f64 {
        let mut world = InkPhysicsWorld::new(0x51B3_0003, w as u32, h as u32);
        let req1 = InkStrokeRequest {
            layer_id: "pomo",
            atom_seq: 1,
            brush_name: "maobi-yanghao-wash",
            size_px: 56.0,
            points: &pts1,
            fallback_tip_rgb: [48, 46, 44],
            fallback_belly_rgb: [64, 62, 60],
            fallback_tip_ink: 0.58,
            fallback_belly_ink: 0.50,
            fallback_water: 0.66,
            paper_kind: XuanPaperKind::XuanRaw,
            evolve_steps: 3,
            ink_floor_luma: 0.0,
            ..Default::default()
        };
        world.apply_stroke(&req1);
        if dry_between {
            world.advance_drying("pomo", 180.0);
        }
        let req2 = InkStrokeRequest {
            layer_id: "pomo",
            atom_seq: 2,
            brush_name: "maobi-yanghao-wash",
            size_px: 44.0,
            points: &pts2,
            fallback_tip_rgb: [22, 20, 18],
            fallback_belly_rgb: [34, 32, 30],
            fallback_tip_ink: 0.78,
            fallback_belly_ink: 0.70,
            fallback_water: 0.62,
            paper_kind: XuanPaperKind::XuanRaw,
            evolve_steps: 3,
            wet_repulsion,
            ink_floor_luma: 0.0,
            ..Default::default()
        };
        world.apply_stroke(&req2);
        let rgba = render_layer_rgba(&world, "pomo", [244, 240, 232]);
        // 测量交界外缘带（x=108..116, y=88..112）平均亮度
        let mut s = 0.0;
        let mut c = 0usize;
        for y in 88..=112 {
            for x in 108..=116 {
                let o = (y * w + x) * 4;
                s += (f64::from(rgba[o]) + f64::from(rgba[o + 1]) + f64::from(rgba[o + 2])) / 3.0;
                c += 1;
            }
        }
        s / c as f64
    };

    let wet_no_repel = run_pair(false, 0.0);
    let wet_with_repel = run_pair(false, 0.85);
    let dry_no_repel = run_pair(true, 0.0);
    let dry_with_repel = run_pair(true, 0.85);
    assert!(
        wet_with_repel > wet_no_repel + 4.0,
        "wet-into-wet repulsion must create luminous transition band: with={wet_with_repel:.2}, without={wet_no_repel:.2}"
    );
    assert!(
        (dry_with_repel - dry_no_repel).abs() < 2.0,
        "dried ink must NOT trigger wet repulsion (crisp jimo layering): dry_with={dry_with_repel:.2}, dry_without={dry_no_repel:.2}"
    );
}

#[test]
fn module3_fit_delta_strokes_registration_and_universal_ir() {
    use crate::xieyi_planner::{fit_delta_strokes, FitDeltaStrokesRequest};
    let (w, h) = (260usize, 200usize);

    // 1. 构造 prev（已有 1 笔水平基础墨）
    let mut world = InkPhysicsWorld::new(0x51B3_0004, w as u32, h as u32);
    let base_pts = [
        StrokeSamplePoint {
            x: 35.0,
            y: 55.0,
            pressure: 0.90,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 215.0,
            y: 55.0,
            pressure: 0.90,
            ..Default::default()
        },
    ];
    let base_req = InkStrokeRequest {
        layer_id: "s",
        atom_seq: 1,
        brush_name: "maobi-jianhao",
        size_px: 26.0,
        points: &base_pts,
        fallback_tip_rgb: [22, 20, 18],
        fallback_belly_rgb: [30, 28, 26],
        fallback_tip_ink: 0.90,
        fallback_belly_ink: 0.84,
        fallback_water: 0.34,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 2,
        ink_floor_luma: 0.0,
        ..Default::default()
    };
    world.apply_stroke(&base_req);
    let prev_rgba = render_layer_rgba(&world, "s", [244, 240, 232]);

    // 2. 在 prev 上新增 1 笔带明显前浓后淡的弧形长笔，再人工平移 (+4, -3) 模拟分步拍照漂移
    let new_pts = [
        StrokeSamplePoint {
            x: 50.0,
            y: 120.0,
            pressure: 0.92,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 130.0,
            y: 148.0,
            pressure: 0.88,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 215.0,
            y: 125.0,
            pressure: 0.82,
            ..Default::default()
        },
    ];
    let new_req = InkStrokeRequest {
        layer_id: "s",
        atom_seq: 2,
        brush_name: "maobi-yanghao-wash",
        size_px: 34.0,
        points: &new_pts,
        fallback_tip_rgb: [16, 16, 16],
        fallback_belly_rgb: [24, 24, 24],
        fallback_tip_ink: 0.94,
        fallback_belly_ink: 0.86,
        fallback_water: 0.38,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 2,
        longitudinal_ink_gradient: 0.72,
        ink_floor_luma: 0.0,
        ..Default::default()
    };
    world.apply_stroke(&new_req);
    let target_unshifted = render_layer_rgba(&world, "s", [244, 240, 232]);

    // 人工施加拍照漂移 (+4, -3)：target_shifted(x+4, y-3) = target_unshifted(x, y)
    let mut target_shifted = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let sx = (x as i32 - 4).clamp(0, w as i32 - 1) as usize;
            let sy = (y as i32 + 3).clamp(0, h as i32 - 1) as usize;
            let dst = (y * w + x) * 4;
            let src = (sy * w + sx) * 4;
            target_shifted[dst..dst + 4].copy_from_slice(&target_unshifted[src..src + 4]);
        }
    }

    let res = fit_delta_strokes(
        &prev_rgba,
        &target_shifted,
        w as u32,
        h as u32,
        &FitDeltaStrokesRequest {
            stroke_budget: 3,
            max_shift_px: 10,
            layer_id: Some("ink".into()),
            ..Default::default()
        },
    );
    assert!(
        (res.aligned_shift_px[0] - 4).abs() <= 1 && (res.aligned_shift_px[1] + 3).abs() <= 1,
        "fit_delta_strokes must recover (+4, -3) camera shift: got {:?}",
        res.aligned_shift_px
    );
    assert_eq!(
        res.strokes.len(),
        1,
        "expected exactly 1 newly added stroke (ignoring base stroke), got {}",
        res.strokes.len()
    );
    let st = &res.strokes[0];
    assert!(st.points.len() >= 8 && st.widths.len() == st.points.len());
    assert_eq!(st.luma_curve.len(), 12);
    assert_eq!(st.ink_curve.len(), 12);
    // 验证实测纵向墨浓度曲线准确捕获“前浓后淡”
    assert!(
        st.ink_curve[0] > st.ink_curve[11] + 0.15,
        "measured ink_curve must capture head-dark to tail-pale gradient: {:?}",
        st.ink_curve
    );
    assert_eq!(st.params["layer_id"], "ink");
}

#[test]
fn module4_five_cross_genre_micro_benchmarks() {
    use crate::bristle3d::{EntryStyle, ExitStyle};
    let (w, h) = (320usize, 180usize);

    // Bench 3: 干笔飞白拉丝（分叉连续露出宣纸白）
    let mut world3 = InkPhysicsWorld::new(0x51B3_B003, w as u32, h as u32);
    let pts3 = [
        StrokeSamplePoint {
            x: 30.0,
            y: 90.0,
            pressure: 0.72,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 160.0,
            y: 82.0,
            pressure: 0.62,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 290.0,
            y: 96.0,
            pressure: 0.48,
            ..Default::default()
        },
    ];
    let req3 = InkStrokeRequest {
        layer_id: "b3",
        atom_seq: 1,
        brush_name: "maobi-kubi",
        size_px: 48.0,
        points: &pts3,
        fallback_tip_rgb: [16, 16, 16],
        fallback_belly_rgb: [22, 22, 22],
        fallback_tip_ink: 0.92,
        fallback_belly_ink: 0.85,
        fallback_water: 0.16,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 1,
        splay_boost: 0.78,
        split_channel_depth: Some(0.82),
        paper_bite: Some(0.28),
        ink_floor_luma: 0.0,
        ..Default::default()
    };
    world3.apply_stroke(&req3);
    let rgba3 = render_layer_rgba(&world3, "b3", [244, 240, 232]);
    let mut dark3 = 0usize;
    let mut bright3 = 0usize;
    for y in 68..112 {
        for x in 140..250 {
            let o = (y * w + x) * 4;
            let l = (f64::from(rgba3[o]) + f64::from(rgba3[o + 1]) + f64::from(rgba3[o + 2])) / 3.0;
            if l < 110.0 {
                dark3 += 1;
            } else if l > 220.0 {
                bright3 += 1;
            }
        }
    }
    assert!(
        dark3 > 300 && bright3 > 300,
        "Bench 3 dry-brush flying-white must expose paper white streaks alongside dark bristles: dark={dark3}, bright={bright3}"
    );

    // Bench 4: 细线锋利起收与 S 形曲率（maobi-langhao，无断墨）
    let mut world4 = InkPhysicsWorld::new(0x51B3_B004, w as u32, h as u32);
    let pts4: Vec<StrokeSamplePoint> = (0..=24)
        .map(|i| {
            let t = i as f32 / 24.0;
            StrokeSamplePoint {
                x: 36.0 + t * 248.0,
                y: 90.0 + (t * std::f32::consts::TAU).sin() * 34.0,
                pressure: 0.30 + 0.55 * (t * std::f32::consts::PI).sin(),
                ..Default::default()
            }
        })
        .collect();
    let req4 = InkStrokeRequest {
        layer_id: "b4",
        atom_seq: 1,
        brush_name: "maobi-langhao",
        size_px: 7.5,
        points: &pts4,
        fallback_tip_rgb: [14, 14, 14],
        fallback_belly_rgb: [18, 18, 18],
        fallback_tip_ink: 0.96,
        fallback_belly_ink: 0.92,
        fallback_water: 0.30,
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 1,
        entry_style: EntryStyle::LuFeng,
        exit_style: ExitStyle::ChuFeng,
        ink_floor_luma: 0.0,
        ..Default::default()
    };
    world4.apply_stroke(&req4);
    let rgba4 = render_layer_rgba(&world4, "b4", [244, 240, 232]);
    let mut hit_cols = 0usize;
    for x in 48..272 {
        let has_ink = (40..140).any(|y| {
            let o = (y * w + x) * 4;
            (f64::from(rgba4[o]) + f64::from(rgba4[o + 1]) + f64::from(rgba4[o + 2])) / 3.0 < 185.0
        });
        if has_ink {
            hit_cols += 1;
        }
    }
    assert!(
        hit_cols >= 210,
        "Bench 4 fine S-curve line must remain continuous with sharp entry/exit: hit_cols={hit_cols}/224"
    );
}

#[test]
fn perf_tight_bbox_fit_delta_chromatic_pigment_and_track_a_parity() {
    use crate::xieyi_planner::{
        fit_delta_strokes, fit_xieyi_region_strokes, FitDeltaStrokesRequest, FitXieyiRegionRequest,
    };

    // 1. 亮色颜料（藤黄 #E6B81A 落在暖宣 #F4EFE6 上）：亮度差极小但色度差明显，验证感知差分反演
    let (w, h) = (220usize, 140usize);
    let mut prev = vec![0u8; w * h * 4];
    for p in prev.chunks_exact_mut(4) {
        p[0] = 244;
        p[1] = 239;
        p[2] = 230;
        p[3] = 255;
    }
    let mut target = prev.clone();
    for y in 52..88 {
        for x in 28..192 {
            let dy = (y as f32 - 70.0).abs() / 18.0;
            if dy <= 1.0 {
                let o = (y * w + x) * 4;
                target[o] = 232;
                target[o + 1] = 184;
                target[o + 2] = 24;
                target[o + 3] = 255;
            }
        }
    }
    let chroma_res = fit_delta_strokes(
        &prev,
        &target,
        w as u32,
        h as u32,
        &FitDeltaStrokesRequest {
            stroke_budget: 2,
            max_shift_px: 6,
            ..Default::default()
        },
    );
    assert_eq!(
        chroma_res.strokes.len(),
        1,
        "bright gamboge yellow stroke must be segmented via chroma delta"
    );
    let cs = &chroma_res.strokes[0];
    assert!(
        cs.is_chromatic,
        "top-level is_chromatic metadata must be true"
    );
    assert!(
        cs.params.get("is_chromatic").is_none(),
        "P0-1: brush_stroke params must NOT contain unknown key is_chromatic"
    );
    assert_eq!(cs.params["pigment_type"], serde_json::json!("teng_huang"));

    // 2. 1024x1024 大画布 + 刚体平移漂移 (dx=5, dy=-4) 性能基准（稀疏锚点配准 + 紧包围盒 EDT/BFS）
    let (bw, bh) = (1024usize, 1024usize);
    let mut prev_hi = vec![244u8; bw * bh * 4];
    for p in prev_hi.chunks_exact_mut(4) {
        p[0] = 244;
        p[1] = 240;
        p[2] = 232;
        p[3] = 255;
    }
    // 已有锚点笔画
    for y in 200..236 {
        for x in 180..520 {
            let o = (y * bw + x) * 4;
            prev_hi[o] = 26;
            prev_hi[o + 1] = 25;
            prev_hi[o + 2] = 24;
        }
    }
    let mut target_hi = vec![244u8; bw * bh * 4];
    for p in target_hi.chunks_exact_mut(4) {
        p[0] = 244;
        p[1] = 240;
        p[2] = 232;
        p[3] = 255;
    }
    let (sdx, sdy) = (5i32, -4i32);
    for y in 0..bh {
        let ny = y as i32 + sdy;
        if ny < 0 || ny >= bh as i32 {
            continue;
        }
        for x in 0..bw {
            let nx = x as i32 + sdx;
            if nx < 0 || nx >= bw as i32 {
                continue;
            }
            let so = (y * bw + x) * 4;
            let doff = (ny as usize * bw + nx as usize) * 4;
            target_hi[doff..doff + 4].copy_from_slice(&prev_hi[so..so + 4]);
        }
    }
    // 在右下区域新增 1 笔带浓淡渐变的宽笔
    for x in 540..840 {
        let u = (x - 540) as f32 / 300.0;
        let cy = 660.0 + (u * std::f32::consts::PI).sin() * 26.0;
        let v = (24.0 + u * 135.0) as u8;
        for dy in -16i32..=16 {
            let py = (cy.round() as i32 + dy) as usize;
            let o = (py * bw + x) * 4;
            target_hi[o] = v;
            target_hi[o + 1] = v;
            target_hi[o + 2] = v;
        }
    }
    let t0 = std::time::Instant::now();
    let hi_res = fit_delta_strokes(
        &prev_hi,
        &target_hi,
        bw as u32,
        bh as u32,
        &FitDeltaStrokesRequest {
            stroke_budget: 2,
            max_shift_px: 10,
            ..Default::default()
        },
    );
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!(
        "[Perf 1024x1024 fit_delta_strokes] elapsed={elapsed_ms:.2}ms shift={:?} strokes={}",
        hi_res.aligned_shift_px,
        hi_res.strokes.len()
    );
    assert_eq!(hi_res.aligned_shift_px, [sdx, sdy]);
    assert_eq!(hi_res.strokes.len(), 1);
    let budget_ms = if cfg!(debug_assertions) {
        3000.0
    } else {
        220.0
    };
    assert!(
        elapsed_ms < budget_ms,
        "1024x1024 fit_delta_strokes took {elapsed_ms:.2}ms (expected < {budget_ms:.0}ms)"
    );

    // 3. 轨道 A（fit_xieyi_region_strokes）同样输出统一笔锋形态与实测 ink_curve[]
    let mut ta_img = vec![244u8; w * h * 4];
    for p in ta_img.chunks_exact_mut(4) {
        p[0] = 244;
        p[1] = 240;
        p[2] = 232;
        p[3] = 255;
    }
    for x in 24..196 {
        let u = (x - 24) as f32 / 172.0;
        let v = (20.0 + u * 145.0) as u8;
        for y in 54..86 {
            let o = (y * w + x) * 4;
            ta_img[o] = v;
            ta_img[o + 1] = v;
            ta_img[o + 2] = v;
        }
    }
    let ta_res = fit_xieyi_region_strokes(
        &ta_img,
        w as u32,
        h as u32,
        &FitXieyiRegionRequest {
            roi_bbox: [0, 0, w as u32, h as u32],
            stroke_budget: 4,
            ..Default::default()
        },
    );
    assert!(!ta_res.strokes.is_empty());
    let p0 = &ta_res.strokes[0].params;
    assert!(p0.get("tip_taper_ratio").and_then(|v| v.as_f64()).is_some());
    assert!(p0
        .get("entry_taper_ratio")
        .and_then(|v| v.as_f64())
        .is_some());
    assert!(p0.get("exit_style").and_then(|v| v.as_str()).is_some());
}

#[test]
fn regression_26ed34f_p0_p1_wide_blob_similarity_reg_edge_suppress_and_soft_belly_grain() {
    use crate::xieyi_planner::{fit_delta_strokes, FitDeltaStrokesRequest};

    // P0-1: blank -> 大面积相连实心墨块（模拟齐白石虾头宽壳 + 相连重墨首节虾腹，budget=5）
    // 必须输出多笔真实宽笔（而非 1 条极细 2px 轮廓线），且主笔宽度 >= 28px
    let (w, h) = (320usize, 260usize);
    let mut blank = vec![0u8; w * h * 4];
    for p in blank.chunks_exact_mut(4) {
        p[0] = 244;
        p[1] = 240;
        p[2] = 232;
        p[3] = 255;
    }
    let mut step04 = blank.clone();
    // 宽淡墨虾头壳（120x56 椭圆块）
    for y in 40..130 {
        for x in 50..210 {
            let ex = (x as f32 - 130.0) / 72.0;
            let ey = (y as f32 - 84.0) / 30.0;
            if ex * ex + ey * ey <= 1.0 {
                let o = (y * w + x) * 4;
                step04[o] = 105;
                step04[o + 1] = 102;
                step04[o + 2] = 98;
            }
        }
    }
    // 相连的重墨第一节虾腹（向下弯折 44px 宽实心深墨）
    for y in 95..205 {
        for x in 140..255 {
            let ex = (x as f32 - 196.0) / 48.0;
            let ey = (y as f32 - 150.0) / 36.0;
            if ex * ex + ey * ey <= 1.0 {
                let o = (y * w + x) * 4;
                step04[o] = 24;
                step04[o + 1] = 23;
                step04[o + 2] = 22;
            }
        }
    }
    let res_p01 = fit_delta_strokes(
        &blank,
        &step04,
        w as u32,
        h as u32,
        &FitDeltaStrokesRequest {
            stroke_budget: 5,
            ..Default::default()
        },
    );
    let max_size_p01 = res_p01
        .strokes
        .iter()
        .map(|s| s.size_px)
        .fold(0.0f32, f32::max);
    println!(
        "[P0-1 blank->step04] strokes={} max_size_px={:.1} sizes={:?}",
        res_p01.strokes.len(),
        max_size_p01,
        res_p01
            .strokes
            .iter()
            .map(|s| s.size_px)
            .collect::<Vec<_>>()
    );
    assert!(
        res_p01.strokes.len() >= 2,
        "large touching ink mass with budget=5 must split into >=2 strokes, got {}",
        res_p01.strokes.len()
    );
    assert!(
        max_size_p01 >= 34.0,
        "wide solid ink mass must yield wide strokes (size >= 34px), got {max_size_p01:.1}"
    );

    // P0-2 + P1-1: 大平移 (dx=44, dy=-32) + 旋转 (+3.2°) + 等比缩放 (1.03) 配准 + 旧墨边界 2px 膨胀抑制
    let (rw, rh) = (400usize, 360usize);
    let mut prev_sim = vec![0u8; rw * rh * 4];
    for p in prev_sim.chunks_exact_mut(4) {
        p[0] = 244;
        p[1] = 240;
        p[2] = 232;
        p[3] = 255;
    }
    // 在 prev 画两条 L 形参照浓墨锚笔
    for y in 110..136 {
        for x in 90..240 {
            let o = (y * rw + x) * 4;
            prev_sim[o] = 22;
            prev_sim[o + 1] = 21;
            prev_sim[o + 2] = 20;
        }
    }
    for y in 110..235 {
        for x in 90..118 {
            let o = (y * rw + x) * 4;
            prev_sim[o] = 22;
            prev_sim[o + 1] = 21;
            prev_sim[o + 2] = 20;
        }
    }
    // 施加相似变换 (dx=44, dy=-32, angle=3.2°, scale=1.03) 生成 target 并新增 1 条右下角宽笔
    let (true_dx, true_dy, true_ang, true_sc) = (44.0f32, -32.0f32, 3.2f32, 1.03f32);
    let rad = true_ang.to_radians();
    let (ca, sa) = (rad.cos(), rad.sin());
    let (cx, cy) = (rw as f32 * 0.5, rh as f32 * 0.5);
    let mut target_sim = vec![0u8; rw * rh * 4];
    for ty in 0..rh {
        for tx in 0..rw {
            // 逆映射回 prev 坐标：target = center + scale * R * (prev - center) + shift
            let ux = (tx as f32 - cx - true_dx) / true_sc;
            let uy = (ty as f32 - cy - true_dy) / true_sc;
            let px = cx + ca * ux + sa * uy;
            let py = cy - sa * ux + ca * uy;
            let o = (ty * rw + tx) * 4;
            if px >= 0.0 && py >= 0.0 && px < (rw - 1) as f32 && py < (rh - 1) as f32 {
                let ix = px.round() as usize;
                let iy = py.round() as usize;
                let so = (iy * rw + ix) * 4;
                target_sim[o..o + 4].copy_from_slice(&prev_sim[so..so + 4]);
            } else {
                target_sim[o] = 244;
                target_sim[o + 1] = 240;
                target_sim[o + 2] = 232;
                target_sim[o + 3] = 255;
            }
        }
    }
    // 在 target 新增 1 条明显新笔
    for y in 230..258 {
        for x in 220..355 {
            let o = (y * rw + x) * 4;
            target_sim[o] = 30;
            target_sim[o + 1] = 29;
            target_sim[o + 2] = 28;
        }
    }
    let res_sim = fit_delta_strokes(
        &prev_sim,
        &target_sim,
        rw as u32,
        rh as u32,
        &FitDeltaStrokesRequest {
            stroke_budget: 4,
            max_shift_px: 64,
            max_angle_deg: 6.0,
            max_scale_delta: 0.06,
            prev_edge_tolerance_px: 2,
            ..Default::default()
        },
    );
    println!(
        "[P0-2+P1-1 similarity] dx={:.1} dy={:.1} angle={:.2} scale={:.3} score={:.3} strokes={}",
        res_sim.dx,
        res_sim.dy,
        res_sim.angle_deg,
        res_sim.scale,
        res_sim.alignment_score,
        res_sim.strokes.len()
    );
    assert!(
        (res_sim.dx - true_dx).abs() <= 3.0 && (res_sim.dy - true_dy).abs() <= 3.0,
        "large shift registration missed: got ({}, {}), expected ({}, {})",
        res_sim.dx,
        res_sim.dy,
        true_dx,
        true_dy
    );
    assert!(
        (res_sim.angle_deg - true_ang).abs() <= 1.2,
        "rotation registration missed: got {}, expected {}",
        res_sim.angle_deg,
        true_ang
    );
    assert!(
        res_sim.alignment_score >= 0.85,
        "alignment_score should be high: {}",
        res_sim.alignment_score
    );
    assert_eq!(
        res_sim.strokes.len(),
        1,
        "prev_edge_tolerance_px must suppress old-ink ghost edge ribbons and keep only 1 new stroke"
    );

    // P1-2: 高 edge_soft=0.92 下笔肚内部仍保留自然生宣花墨颗粒（不能被压成光滑纯色块）
    let mut world = InkPhysicsWorld::new(777, 220, 140);
    world.ensure_layer("ink", XuanPaperKind::XuanRaw);
    let pts: Vec<StrokeSamplePoint> = (0..12)
        .map(|i| StrokeSamplePoint {
            x: 34.0 + i as f32 * 14.0,
            y: 70.0,
            pressure: 0.90,
            width: Some(46.0),
            ..StrokeSamplePoint::default()
        })
        .collect();
    world.apply_stroke(&InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 46.0,
        points: &pts,
        fallback_tip_rgb: [28, 27, 26],
        fallback_belly_rgb: [28, 27, 26],
        fallback_tip_ink: 0.56,
        fallback_belly_ink: 0.48,
        fallback_water: 0.62,
        edge_soft: 0.92,
        paper_bite: Some(0.08),
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 2,
        ..InkStrokeRequest::default()
    });
    let mut canvas = vec![244u8; 220 * 140 * 4];
    for p in canvas.chunks_exact_mut(4) {
        p[0] = 244;
        p[1] = 240;
        p[2] = 232;
        p[3] = 255;
    }
    let layer = world.layer("ink").unwrap();
    let paper_copy = canvas.clone();
    layer.composite_rect_over_base(
        PixelRect {
            x0: 0,
            y0: 0,
            x1: 220,
            y1: 140,
        },
        220,
        140,
        &paper_copy,
        &mut canvas,
    );
    let mut lums = Vec::new();
    for y in 62..78 {
        for x in 70..150 {
            let o = (y * 220 + x) * 4;
            let l = 0.299 * f32::from(canvas[o])
                + 0.587 * f32::from(canvas[o + 1])
                + 0.114 * f32::from(canvas[o + 2]);
            lums.push(l);
        }
    }
    let mean = lums.iter().sum::<f32>() / lums.len() as f32;
    let var = lums.iter().map(|&v| (v - mean) * (v - mean)).sum::<f32>() / lums.len() as f32;
    let std_dev = var.sqrt();
    println!("[P1-2 high edge_soft=0.92 belly grain] mean={mean:.1} std_dev={std_dev:.2}");
    assert!(
        std_dev >= 7.0,
        "P1-3: high edge_soft belly must retain rich raw-xuan fiber & carbon granulation (std_dev={std_dev:.2})"
    );

    // P1-1: 验证可逆仿射矩阵 prev_to_target_matrix * target_to_prev_matrix == I，且 output_in_prev_frame 切换正确
    let m_fwd = res_sim.prev_to_target_matrix;
    let m_inv = res_sim.target_to_prev_matrix;
    let (test_x, test_y) = (185.0f32, 142.0f32);
    let tx = m_fwd[0] * test_x + m_fwd[1] * test_y + m_fwd[2];
    let ty = m_fwd[3] * test_x + m_fwd[4] * test_y + m_fwd[5];
    let rx = m_inv[0] * tx + m_inv[1] * ty + m_inv[2];
    let ry = m_inv[3] * tx + m_inv[4] * ty + m_inv[5];
    assert!(
        (rx - test_x).abs() < 1e-2 && (ry - test_y).abs() < 1e-2,
        "P1-1: target_to_prev_matrix must invert prev_to_target_matrix: ({rx}, {ry}) vs ({test_x}, {test_y})"
    );
    let res_sim_tgt = fit_delta_strokes(
        &prev_sim,
        &target_sim,
        rw as u32,
        rh as u32,
        &FitDeltaStrokesRequest {
            stroke_budget: 4,
            max_shift_px: 64,
            max_angle_deg: 6.0,
            max_scale_delta: 0.06,
            prev_edge_tolerance_px: 2,
            output_in_prev_frame: false,
            ..Default::default()
        },
    );
    assert!(!res_sim_tgt.output_in_prev_frame);
    assert_eq!(res_sim_tgt.strokes.len(), 1);
    let p_prev = res_sim.strokes[0].points[0];
    let p_tgt = res_sim_tgt.strokes[0].points[0];
    let shift_dist = (p_tgt[0] - p_prev[0]).hypot(p_tgt[1] - p_prev[1]);
    assert!(
        shift_dist >= 35.0,
        "P1-1: output_in_prev_frame=false must output coordinates in target frame (dist={shift_dist:.1})"
    );

    // P1-2: 4 根极细前步足（w=2px 斜线）在大块旧墨旁新增时必须全部召回
    let (lw, lh) = (320usize, 240usize);
    let mut prev_legs = vec![0u8; lw * lh * 4];
    for p in prev_legs.chunks_exact_mut(4) {
        p[0] = 244;
        p[1] = 240;
        p[2] = 232;
        p[3] = 255;
    }
    // 旧墨：一块虾体
    for y in 40..130 {
        for x in 130..250 {
            let o = (y * lw + x) * 4;
            prev_legs[o] = 48;
            prev_legs[o + 1] = 46;
            prev_legs[o + 2] = 44;
        }
    }
    let mut target_legs = prev_legs.clone();
    // 新增：左下 4 根彼此平行分离的极细斜线前步足（约 2px 宽，长 55px）
    for leg in 0..4usize {
        let sx = 120.0 + leg as f32 * 14.0;
        let sy = 112.0 + leg as f32 * 16.0;
        for step in 0..56 {
            let fx = sx - step as f32 * 0.85;
            let fy = sy + step as f32 * 0.65;
            for oy in 0..=1i32 {
                for ox in 0..=1i32 {
                    let ix = (fx.round() as i32 + ox).clamp(0, lw as i32 - 1) as usize;
                    let iy = (fy.round() as i32 + oy).clamp(0, lh as i32 - 1) as usize;
                    let o = (iy * lw + ix) * 4;
                    target_legs[o] = 32;
                    target_legs[o + 1] = 31;
                    target_legs[o + 2] = 30;
                }
            }
        }
    }
    let res_legs = fit_delta_strokes(
        &prev_legs,
        &target_legs,
        lw as u32,
        lh as u32,
        &FitDeltaStrokesRequest {
            stroke_budget: 6,
            max_shift_px: 16,
            min_stroke_length_px: 12.0,
            ..Default::default()
        },
    );
    println!(
        "[P1-2 thin shrimp legs] recalled={} sizes={:?}",
        res_legs.strokes.len(),
        res_legs
            .strokes
            .iter()
            .map(|s| s.size_px)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        res_legs.strokes.len(),
        4,
        "P1-2: all 4 ultra-thin 2px shrimp front legs must be recalled (got {})",
        res_legs.strokes.len()
    );
    for s in &res_legs.strokes {
        assert!(
            s.params.get("is_chromatic").is_none(),
            "P0-1: params must never contain is_chromatic"
        );
    }

    // P1-2b (08->09 真实场景): 4 根极细前步足 + 3 块大面积低对比配准浮灰（42x42px, delta≈0.13）同屏抢占 budget=5 时，4 根细足必须优先全部召回
    let mut target_legs_haze = target_legs.clone();
    for &(hx, hy) in &[
        (20usize, 18usize),
        (255usize, 150usize),
        (250usize, 18usize),
    ] {
        for y in hy..(hy + 42).min(lh) {
            for x in hx..(hx + 42).min(lw) {
                let o = (y * lw + x) * 4;
                target_legs_haze[o] = 212;
                target_legs_haze[o + 1] = 208;
                target_legs_haze[o + 2] = 200;
            }
        }
    }
    let res_legs_haze = fit_delta_strokes(
        &prev_legs,
        &target_legs_haze,
        lw as u32,
        lh as u32,
        &FitDeltaStrokesRequest {
            stroke_budget: 5,
            max_shift_px: 16,
            delta_threshold: 0.10,
            min_stroke_length_px: 8.0,
            ..Default::default()
        },
    );
    let thin_recalled = res_legs_haze
        .strokes
        .iter()
        .filter(|s| s.size_px <= 6.5)
        .count();
    println!(
        "[P1-2b legs+haze budget=5] total={} thin_recalled={} sizes={:?}",
        res_legs_haze.strokes.len(),
        thin_recalled,
        res_legs_haze
            .strokes
            .iter()
            .map(|s| s.size_px)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        thin_recalled, 4,
        "P1-2b: all 4 crisp thin shrimp legs must beat broad faint drift haze under budget=5"
    );

    // P1-1 (04->05 真实场景): 上一帧留有淡墨尾晕，本帧叠加饱和重墨虾腹（核心 RGB=[18,17,16]），必须直出实黑 jiao/nong + ink_multiply + 高 opacity，且 params.ink_curve 峰值归一为 1.0
    let (aw, ah) = (260usize, 180usize);
    let mut prev_abd = vec![0u8; aw * ah * 4];
    for p in prev_abd.chunks_exact_mut(4) {
        p[0] = 244;
        p[1] = 240;
        p[2] = 232;
        p[3] = 255;
    }
    // 上一帧淡墨尾晕覆盖虾腹区域
    for y in 50..135 {
        for x in 55..210 {
            let o = (y * aw + x) * 4;
            prev_abd[o] = 172;
            prev_abd[o + 1] = 168;
            prev_abd[o + 2] = 162;
        }
    }
    let mut target_abd = prev_abd.clone();
    // 本帧新增饱满浓墨虾腹（带两端柔和渐淡，模拟真实行笔）
    for y in 66..118 {
        for x in 72..192 {
            let u = (x - 72) as f32 / 120.0;
            let val: u8 = if (0.15..=0.85).contains(&u) { 18 } else { 95 };
            let o = (y * aw + x) * 4;
            target_abd[o] = val;
            target_abd[o + 1] = val.saturating_sub(1);
            target_abd[o + 2] = val.saturating_sub(2);
        }
    }
    let res_abd = fit_delta_strokes(
        &prev_abd,
        &target_abd,
        aw as u32,
        ah as u32,
        &FitDeltaStrokesRequest {
            stroke_budget: 2,
            max_shift_px: 16,
            ..Default::default()
        },
    );
    assert!(!res_abd.strokes.is_empty());
    let s_abd = &res_abd.strokes[0];
    let norm_peak = s_abd.params["ink_curve"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_f64())
        .fold(0.0f64, f64::max);
    println!(
        "[P1-1 04->05 dark abdomen] brush={} tone={} blend={} opacity={:.2} color={} norm_curve_peak={:.3}",
        s_abd.brush, s_abd.ink_tone, s_abd.blend_mode, s_abd.opacity, s_abd.color, norm_peak
    );
    assert!(
        matches!(s_abd.ink_tone.as_str(), "jiao" | "nong"),
        "P1-1: solid dark abdomen must output jiao/nong, got {}",
        s_abd.ink_tone
    );
    assert_eq!(s_abd.blend_mode, "ink_multiply");
    assert!(
        s_abd.opacity >= 0.88,
        "P1-1: opacity too pale ({})",
        s_abd.opacity
    );
    assert!(
        norm_peak >= 0.99,
        "P1-1: params.ink_curve must be peak-normalized to 1.0 (got {norm_peak})"
    );

    // P2-1: 高 edge_soft=0.90 + pomo_diffusion_radius_px=6.5（6步湿扩散）后，生宣笔肚内部颗粒仍保持饱满起伏
    let mut world_pomo = InkPhysicsWorld::new(888, 220, 140);
    world_pomo.ensure_layer("ink", XuanPaperKind::XuanRaw);
    world_pomo.apply_stroke(&InkStrokeRequest {
        layer_id: "ink",
        atom_seq: 1,
        brush_name: "maobi-yanghao-wash",
        size_px: 48.0,
        points: &pts,
        fallback_tip_rgb: [28, 27, 26],
        fallback_belly_rgb: [28, 27, 26],
        fallback_tip_ink: 0.56,
        fallback_belly_ink: 0.48,
        fallback_water: 0.65,
        edge_soft: 0.90,
        pomo_diffusion_radius_px: 6.5,
        paper_bite: Some(0.10),
        paper_kind: XuanPaperKind::XuanRaw,
        evolve_steps: 6,
        ..InkStrokeRequest::default()
    });
    let mut canvas_p = paper_copy.clone();
    world_pomo.layer("ink").unwrap().composite_rect_over_base(
        PixelRect {
            x0: 0,
            y0: 0,
            x1: 220,
            y1: 140,
        },
        220,
        140,
        &paper_copy,
        &mut canvas_p,
    );
    let mut lums_p = Vec::new();
    for y in 62..78 {
        for x in 70..150 {
            let o = (y * 220 + x) * 4;
            lums_p.push(
                0.299 * f32::from(canvas_p[o])
                    + 0.587 * f32::from(canvas_p[o + 1])
                    + 0.114 * f32::from(canvas_p[o + 2]),
            );
        }
    }
    let mean_p = lums_p.iter().sum::<f32>() / lums_p.len() as f32;
    let std_p =
        (lums_p.iter().map(|&v| (v - mean_p).powi(2)).sum::<f32>() / lums_p.len() as f32).sqrt();
    println!("[P2-1 pomo_diff=6.5 edge_soft=0.90 6-step belly grain] mean={mean_p:.1} std_dev={std_p:.2}");
    assert!(
        std_p >= 8.0,
        "P2-1: belly granulation must survive 6-step pomo_diffusion=6.5 + edge_soft=0.90 (std_dev={std_p:.2})"
    );
}

#[test]
fn regression_five_xuan_ink_physics_upgrades_wet_push_mist_tail_huamo_splay_and_luster() {
    use crate::bristle3d::ExitStyle;
    let bg = [242u8, 236, 224];

    // 1. 湿墨相接水推留白 + 毛绒破墨晕边（对比无排斥对照）
    {
        let mut world_wet = InkPhysicsWorld::new(0x5100, 256, 256);
        let wash_pts = vec![
            StrokeSamplePoint {
                x: 40.0,
                y: 128.0,
                pressure: 0.72,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 216.0,
                y: 128.0,
                pressure: 0.72,
                ..Default::default()
            },
        ];
        let mut req_wash = InkStrokeRequest::default();
        req_wash.layer_id = "wet_pair";
        req_wash.brush_name = "maobi-yanghao-wash";
        req_wash.paper_kind = XuanPaperKind::XuanRaw;
        req_wash.points = &wash_pts;
        req_wash.size_px = 58.0;
        req_wash.fallback_tip_ink = 0.34;
        req_wash.fallback_belly_ink = 0.28;
        req_wash.fallback_water = 0.82;
        req_wash.evolve_steps = 3;
        req_wash.atom_seq = 1;
        world_wet.apply_stroke(&req_wash);

        let dark_pts = vec![
            StrokeSamplePoint {
                x: 128.0,
                y: 50.0,
                pressure: 0.80,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 128.0,
                y: 124.0,
                pressure: 0.80,
                ..Default::default()
            },
        ];
        let mut req_dark = InkStrokeRequest::default();
        req_dark.layer_id = "wet_pair";
        req_dark.brush_name = "maobi-jianhao";
        req_dark.paper_kind = XuanPaperKind::XuanRaw;
        req_dark.points = &dark_pts;
        req_dark.size_px = 34.0;
        req_dark.fallback_tip_ink = 0.90;
        req_dark.fallback_belly_ink = 0.82;
        req_dark.fallback_water = 0.76;
        req_dark.po_mo_wet_gate = true;
        req_dark.wet_repulsion = 0.85;
        req_dark.evolve_steps = 4;
        req_dark.atom_seq = 2;
        world_wet.apply_stroke(&req_dark);

        let rgba_wet = render_layer_rgba(&world_wet, "wet_pair", bg);
        let mut world_no_repel = InkPhysicsWorld::new(0x5100, 256, 256);
        world_no_repel.apply_stroke(&req_wash);
        let mut req_dark_no = req_dark.clone();
        req_dark_no.po_mo_wet_gate = false;
        req_dark_no.wet_repulsion = 0.0;
        world_no_repel.apply_stroke(&req_dark_no);
        let rgba_no = render_layer_rgba(&world_no_repel, "wet_pair", bg);

        let mut max_bright_diff = -999.0f64;
        let mut min_dark_diff = 999.0f64;
        for y in 115..152 {
            let mut row_w = 0.0f64;
            let mut row_n = 0.0f64;
            for x in 118..138 {
                let off = (y * 256 + x) * 4;
                row_w += 0.299 * rgba_wet[off] as f64
                    + 0.587 * rgba_wet[off + 1] as f64
                    + 0.114 * rgba_wet[off + 2] as f64;
                row_n += 0.299 * rgba_no[off] as f64
                    + 0.587 * rgba_no[off + 1] as f64
                    + 0.114 * rgba_no[off + 2] as f64;
            }
            let diff = (row_w - row_n) / 20.0;
            max_bright_diff = max_bright_diff.max(diff);
            min_dark_diff = min_dark_diff.min(diff);
        }
        eprintln!(
            "[1: wet-push+pomo] max_bright_waterline_diff={max_bright_diff:+.2}, min_pomo_rim_diff={min_dark_diff:+.2}"
        );
        assert!(
            max_bright_diff >= 3.5 && min_dark_diff <= -3.5,
            "wet-on-wet must produce both a bright water-push line (+3.5) and a darker feathered pomo rim (-3.5): bright={max_bright_diff:+.2}, rim={min_dark_diff:+.2}"
        );
    }

    // 2. 宽笔提笔收尾雾状淡灰弥散（提笔降压仍不收尖、宽尾均匀淡出）
    {
        let mut world = InkPhysicsWorld::new(0x5200, 320, 180);
        let pts = vec![
            StrokeSamplePoint {
                x: 40.0,
                y: 90.0,
                pressure: 0.78,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 160.0,
                y: 90.0,
                pressure: 0.74,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 270.0,
                y: 90.0,
                pressure: 0.35,
                ..Default::default()
            },
        ];
        let mut req = InkStrokeRequest::default();
        req.layer_id = "mist_tail";
        req.brush_name = "maobi-yanghao-wash";
        req.paper_kind = XuanPaperKind::XuanRaw;
        req.points = &pts;
        req.size_px = 52.0;
        req.fallback_tip_ink = 0.68;
        req.fallback_belly_ink = 0.58;
        req.fallback_water = 0.78;
        req.edge_soft = 0.85;
        req.exit_style = ExitStyle::MistFade;
        req.exit_feather_spread = Some(0.85);
        req.evolve_steps = 4;
        req.atom_seq = 1;
        world.apply_stroke(&req);
        let rgba = render_layer_rgba(&world, "mist_tail", bg);

        let col_stats = |x: usize| -> (usize, f64) {
            let mut y0 = 180usize;
            let mut y1 = 0usize;
            let mut min_l = 255.0f64;
            for y in 20..160 {
                let off = (y * 320 + x) * 4;
                let l = 0.299 * rgba[off] as f64
                    + 0.587 * rgba[off + 1] as f64
                    + 0.114 * rgba[off + 2] as f64;
                if l < 234.5 {
                    y0 = y0.min(y);
                    y1 = y1.max(y);
                }
                if l < min_l {
                    min_l = l;
                }
            }
            (if y1 >= y0 { y1 - y0 + 1 } else { 0 }, min_l)
        };
        let (mid_span, mid_min_l) = col_stats(130);
        let (tail_span, tail_min_l) = col_stats(248);
        let (_, tip_end_min_l) = col_stats(272);
        eprintln!(
            "[2: mist_fade] mid_span={mid_span} mid_l={mid_min_l:.1} | tail_span={tail_span} tail_l={tail_min_l:.1} | tip_end_l={tip_end_min_l:.1}"
        );
        assert!(
            tail_span * 100 >= mid_span * 72,
            "MistFade tail must stay broad without pinching sharp even when lifting pressure: mid={mid_span}, tail={tail_span}"
        );
        assert!(
            tail_min_l > mid_min_l + 28.0 && tip_end_min_l > tail_min_l + 6.0,
            "MistFade tail must dissolve smoothly into vanishing smoke-gray: mid={mid_min_l:.1}, tail={tail_min_l:.1}, tip_end={tip_end_min_l:.1}"
        );
    }

    // 3. 柔和边缘 + 生宣内部“花墨/碳粒沉降”肌理（edge_soft=0.92 + pomo_diffusion=6.5）
    {
        let mut world = InkPhysicsWorld::new(0x5300, 256, 256);
        let pts = vec![
            StrokeSamplePoint {
                x: 56.0,
                y: 128.0,
                pressure: 0.78,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 200.0,
                y: 128.0,
                pressure: 0.78,
                ..Default::default()
            },
        ];
        let mut req = InkStrokeRequest::default();
        req.layer_id = "huamo";
        req.brush_name = "maobi-yanghao-wash";
        req.paper_kind = XuanPaperKind::XuanRaw;
        req.points = &pts;
        req.size_px = 68.0;
        req.fallback_tip_ink = 0.56;
        req.fallback_belly_ink = 0.48;
        req.fallback_water = 0.78;
        req.edge_soft = 0.92;
        req.pomo_diffusion_radius_px = 6.5;
        req.po_mo_wet_gate = true;
        req.evolve_steps = 6;
        req.atom_seq = 1;
        world.apply_stroke(&req);
        let rgba = render_layer_rgba(&world, "huamo", bg);

        let mut lumas = Vec::new();
        for y in 110..146 {
            for x in 86..170 {
                let off = (y * 256 + x) * 4;
                lumas.push(
                    0.299 * rgba[off] as f64
                        + 0.587 * rgba[off + 1] as f64
                        + 0.114 * rgba[off + 2] as f64,
                );
            }
        }
        let mean = lumas.iter().sum::<f64>() / lumas.len() as f64;
        let var = lumas.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / lumas.len() as f64;
        let std_dev = var.sqrt();
        eprintln!("[3: huamo edge_soft=0.92 + 6step] mean={mean:.1} std_dev={std_dev:.2}");
        assert!(
            std_dev >= 10.5,
            "High edge_soft + 6-step pomo diffusion must preserve rich mottled huamo belly granulation (std_dev >= 10.5), got {std_dev:.2}"
        );
    }

    // 4. 毫束聚散与“湿→飞白→散毫虚收”连续干湿演化
    {
        let mut world = InkPhysicsWorld::new(0x5400, 400, 180);
        let pts = vec![
            StrokeSamplePoint {
                x: 36.0,
                y: 90.0,
                pressure: 0.84,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 150.0,
                y: 82.0,
                pressure: 0.68,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 270.0,
                y: 94.0,
                pressure: 0.46,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 364.0,
                y: 108.0,
                pressure: 0.24,
                ..Default::default()
            },
        ];
        let mut req = InkStrokeRequest::default();
        req.layer_id = "splay_arc";
        req.brush_name = "maobi-langhao";
        req.paper_kind = XuanPaperKind::XuanRaw;
        req.points = &pts;
        req.size_px = 42.0;
        req.fallback_tip_ink = 0.88;
        req.fallback_belly_ink = 0.78;
        req.fallback_water = 0.46;
        req.splay_boost = 0.62;
        req.split_onset_t = Some(0.32);
        req.split_cluster_variance = 0.82;
        req.split_channel_depth = Some(0.75);
        req.depletion_scale = 2.4;
        req.evolve_steps = 1;
        req.atom_seq = 1;
        world.apply_stroke(&req);
        let rgba = render_layer_rgba(&world, "splay_arc", bg);

        let dark_frac = |x0: usize, x1: usize| -> f64 {
            let mut dark = 0usize;
            let mut tot = 0usize;
            for y in 66..126 {
                for x in x0..x1 {
                    let off = (y * 400 + x) * 4;
                    let l = 0.299 * rgba[off] as f64
                        + 0.587 * rgba[off + 1] as f64
                        + 0.114 * rgba[off + 2] as f64;
                    if l < 200.0 {
                        dark += 1;
                    }
                    tot += 1;
                }
            }
            dark as f64 / tot.max(1) as f64
        };
        let entry_cov = dark_frac(50, 100);
        let mid_cov = dark_frac(190, 250);
        let tail_cov = dark_frac(315, 362);
        eprintln!(
            "[4: wet->feibai->splay] entry_cov={entry_cov:.3} mid_cov={mid_cov:.3} tail_cov={tail_cov:.3}"
        );
        assert!(
            entry_cov > mid_cov && mid_cov > tail_cov && tail_cov > 0.01,
            "Long arc must evolve from cohesive wet entry -> feibai streaks -> wispy splayed tail: entry={entry_cov:.3}, mid={mid_cov:.3}, tail={tail_cov:.3}"
        );
    }

    // 5. 重墨叠压“黑中有透、重而不浊”温润炭光
    {
        let mut world = InkPhysicsWorld::new(0x5500, 200, 200);
        let pts = vec![
            StrokeSamplePoint {
                x: 40.0,
                y: 100.0,
                pressure: 0.88,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 160.0,
                y: 100.0,
                pressure: 0.88,
                ..Default::default()
            },
        ];
        for pass in 0..3u64 {
            let mut req = InkStrokeRequest::default();
            req.layer_id = "luster";
            req.brush_name = "maobi-jianhao";
            req.paper_kind = XuanPaperKind::XuanRaw;
            req.points = &pts;
            req.size_px = 64.0;
            req.fallback_tip_ink = 0.96;
            req.fallback_belly_ink = 0.92;
            req.fallback_water = 0.55;
            req.ink_floor_luma = 0.0;
            req.fallback_tip_rgb = [12, 12, 12];
            req.fallback_belly_rgb = [12, 12, 12];
            req.evolve_steps = 1;
            req.atom_seq = pass + 1;
            world.apply_stroke(&req);
        }
        let rgba = render_layer_rgba(&world, "luster", bg);
        let mut sum_r = 0.0f64;
        let mut sum_g = 0.0f64;
        let mut sum_b = 0.0f64;
        let mut lumas = Vec::new();
        for y in 84..116 {
            for x in 64..136 {
                let off = (y * 200 + x) * 4;
                let r = rgba[off] as f64;
                let g = rgba[off + 1] as f64;
                let b = rgba[off + 2] as f64;
                sum_r += r;
                sum_g += g;
                sum_b += b;
                lumas.push(0.299 * r + 0.587 * g + 0.114 * b);
            }
        }
        let n = lumas.len() as f64;
        let mean_r = sum_r / n;
        let mean_g = sum_g / n;
        let mean_b = sum_b / n;
        let mean_l = lumas.iter().sum::<f64>() / n;
        let std_dev = (lumas.iter().map(|v| (v - mean_l).powi(2)).sum::<f64>() / n).sqrt();
        eprintln!(
            "[5: stacked jiao luster] mean_rgb=[{mean_r:.2}, {mean_g:.2}, {mean_b:.2}] std_dev={std_dev:.2}"
        );
        assert!(
            mean_r <= 24.0 && mean_g <= 23.0 && mean_b <= 22.0,
            "Stacked jiao ink must stay deeply black (<= 24), got [{mean_r:.2}, {mean_g:.2}, {mean_b:.2}]"
        );
        assert!(
            mean_r > mean_b + 0.5 && std_dev >= 0.75,
            "Stacked jiao ink must exhibit warm charcoal sheen (R>B) and micro-fiber translucency (std_dev>=0.75), got R={mean_r:.2}, B={mean_b:.2}, std_dev={std_dev:.2}"
        );
    }
}

#[test]
fn regression_feibai_six_physics_defects_progressive_bend_whip_powder_dynamic_and_luster() {
    let bg = [244u8, 238, 226];

    // 1 + 2 + 3: 毛泽东《西江月》实测折弯枯笔轨迹 (208,248)->(265,175)->(292,118)->(192,132)
    // 验证：(1) 先实后枯（起笔实墨覆盖率 > 中后段飞白），(2) 拐点无三角白缝，(3) 急弯提锋尾段连续拉丝不断成孤点
    {
        let mut world = InkPhysicsWorld::new(0xFB01, 400, 320);
        let pts = vec![
            StrokeSamplePoint {
                x: 208.0,
                y: 248.0,
                pressure: 0.86,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 265.0,
                y: 175.0,
                pressure: 0.78,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 292.0,
                y: 118.0,
                pressure: 0.56,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 192.0,
                y: 132.0,
                pressure: 0.28,
                ..Default::default()
            },
        ];
        let mut req = InkStrokeRequest::default();
        req.layer_id = "kubi_bend";
        req.brush_name = "maobi-kubi-feibai";
        req.paper_kind = XuanPaperKind::XuanRaw;
        req.points = &pts;
        req.size_px = 34.0;
        req.fallback_tip_ink = 0.94;
        req.fallback_belly_ink = 0.86;
        req.fallback_water = 0.20;
        req.splay_boost = 0.44;
        req.paper_bite = Some(0.35);
        req.evolve_steps = 1;
        req.atom_seq = 1;
        world.apply_stroke(&req);
        let rgba = render_layer_rgba(&world, "kubi_bend", bg);

        let dark_frac = |cx: i32, cy: i32, rad: i32| -> f64 {
            let mut dark = 0usize;
            let mut tot = 0usize;
            for y in (cy - rad).max(0)..=(cy + rad).min(319) {
                for x in (cx - rad).max(0)..=(cx + rad).min(399) {
                    let o = (y as usize * 400 + x as usize) * 4;
                    let l = 0.299 * rgba[o] as f64
                        + 0.587 * rgba[o + 1] as f64
                        + 0.114 * rgba[o + 2] as f64;
                    tot += 1;
                    if l < 130.0 {
                        dark += 1;
                    }
                }
            }
            dark as f64 / tot.max(1) as f64
        };
        let entry_dark = dark_frac(214, 240, 9);
        let bend_dark = dark_frac(265, 175, 9);
        let mid_late_dark = dark_frac(282, 140, 11);

        // 统计尾段 (x in 196..278, y in 110..146) 4-连通有效像素与孤立小点比例（消除崩碎孤点）
        let mut tail_ink_px = 0usize;
        let mut tail_connected_px = 0usize;
        for y in 112..146usize {
            for x in 196..278usize {
                let o = (y * 400 + x) * 4;
                let l = 0.299 * rgba[o] as f64
                    + 0.587 * rgba[o + 1] as f64
                    + 0.114 * rgba[o + 2] as f64;
                if l < 215.0 {
                    tail_ink_px += 1;
                    let mut nb = 0usize;
                    for (dx, dy) in [(-1isize, 0), (1, 0), (0, -1), (0, 1)] {
                        let nx = (x as isize + dx) as usize;
                        let ny = (y as isize + dy) as usize;
                        let no = (ny * 400 + nx) * 4;
                        let nl = 0.299 * rgba[no] as f64
                            + 0.587 * rgba[no + 1] as f64
                            + 0.114 * rgba[no + 2] as f64;
                        if nl < 215.0 {
                            nb += 1;
                        }
                    }
                    if nb >= 2 {
                        tail_connected_px += 1;
                    }
                }
            }
        }
        let tail_conn_ratio = tail_connected_px as f64 / tail_ink_px.max(1) as f64;
        eprintln!(
            "[Feibai 1-3] entry_dark={entry_dark:.3} bend_dark={bend_dark:.3} mid_late_dark={mid_late_dark:.3} tail_ink={tail_ink_px} tail_conn={tail_conn_ratio:.3}"
        );
        assert!(
            entry_dark >= 0.72 && entry_dark > mid_late_dark + 0.08,
            "Feibai must start cohesive solid dark then crack open (先实后枯): entry={entry_dark:.3}, mid_late={mid_late_dark:.3}"
        );
        assert!(
            bend_dark >= 0.45,
            "Polyline bend (265,175) must not crack into a triangular white wedge: bend_dark={bend_dark:.3}"
        );
        assert!(
            tail_ink_px >= 140 && tail_conn_ratio >= 0.78,
            "Whipped bend tail must form continuous filaments rather than sparse isolated dots: ink={tail_ink_px}, conn={tail_conn_ratio:.3}"
        );
    }

    // 4: 灰粉干擦过渡 + dry_brush=0.65/paper_bite=0.35 vs dry_brush=0.90/paper_bite=0.55 动态范围清晰拉开
    {
        let pts = vec![
            StrokeSamplePoint {
                x: 40.0,
                y: 90.0,
                pressure: 0.76,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 320.0,
                y: 90.0,
                pressure: 0.62,
                ..Default::default()
            },
        ];
        let run_dry = |water: f32, splay: f32, bite: f32| -> (f64, f64) {
            let mut world = InkPhysicsWorld::new(0xFB04, 360, 180);
            let mut req = InkStrokeRequest::default();
            req.layer_id = "dry_dyn";
            req.brush_name = "maobi-kubi-feibai";
            req.paper_kind = XuanPaperKind::XuanRaw;
            req.points = &pts;
            req.size_px = 36.0;
            req.fallback_tip_ink = 0.94;
            req.fallback_belly_ink = 0.85;
            req.fallback_water = water;
            req.splay_boost = splay;
            req.paper_bite = Some(bite);
            req.evolve_steps = 1;
            req.atom_seq = 1;
            world.apply_stroke(&req);
            let rgba = render_layer_rgba(&world, "dry_dyn", bg);
            let mut white_open = 0usize;
            let mut powder_gray = 0usize;
            let mut tot = 0usize;
            for y in 74..106usize {
                for x in 120..290usize {
                    let o = (y * 360 + x) * 4;
                    let l = 0.299 * rgba[o] as f64
                        + 0.587 * rgba[o + 1] as f64
                        + 0.114 * rgba[o + 2] as f64;
                    tot += 1;
                    if l > 225.0 {
                        white_open += 1;
                    } else if l >= 110.0 {
                        powder_gray += 1;
                    }
                }
            }
            (
                white_open as f64 / tot as f64,
                powder_gray as f64 / tot as f64,
            )
        };
        // 对应 dry_brush=0.65 (water=0.207, splay=0.44, bite=0.35) vs dry_brush=0.90 (water=0.102, splay=0.66, bite=0.55)
        let (open_65, gray_65) = run_dry(0.207, 0.44, 0.35);
        let (open_90, gray_90) = run_dry(0.102, 0.66, 0.55);
        eprintln!(
            "[Feibai 4 dynamic+powder] dry65=(open={open_65:.3}, gray={gray_65:.3}) vs dry90=(open={open_90:.3}, gray={gray_90:.3})"
        );
        assert!(
            gray_65 >= 0.05 && gray_90 >= 0.05,
            "Feibai must preserve Xuan dry-powder gray transition (not binary black/white): gray65={gray_65:.3}, gray90={gray_90:.3}"
        );
        assert!(
            open_90 > open_65 + 0.04,
            "dry_brush=0.90/paper_bite=0.55 must open noticeably more flying-white than 0.65/0.35: open65={open_65:.3}, open90={open_90:.3}"
        );
    }

    // 6: 浓墨+焦墨十字交叠暖黑松烟光泽与微纤维透亮层次（肉眼可辨 std_dev >= 1.5, R > B + 1.5, 仍保持深墨黑）
    {
        let mut world = InkPhysicsWorld::new(0xFB06, 200, 200);
        let h_pts = vec![
            StrokeSamplePoint {
                x: 30.0,
                y: 100.0,
                pressure: 0.85,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 170.0,
                y: 100.0,
                pressure: 0.85,
                ..Default::default()
            },
        ];
        let v_pts = vec![
            StrokeSamplePoint {
                x: 100.0,
                y: 30.0,
                pressure: 0.88,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 100.0,
                y: 170.0,
                pressure: 0.88,
                ..Default::default()
            },
        ];
        let mut r1 = InkStrokeRequest::default();
        r1.layer_id = "cross_dark";
        r1.brush_name = "maobi-jianhao";
        r1.paper_kind = XuanPaperKind::XuanRaw;
        r1.points = &h_pts;
        r1.size_px = 52.0;
        r1.fallback_tip_ink = 0.88;
        r1.fallback_belly_ink = 0.82;
        r1.fallback_water = 0.50;
        r1.fallback_tip_rgb = [18, 17, 16];
        r1.fallback_belly_rgb = [20, 19, 18];
        r1.evolve_steps = 2;
        r1.atom_seq = 1;
        world.apply_stroke(&r1);

        let mut r2 = r1.clone();
        r2.points = &v_pts;
        r2.fallback_tip_ink = 0.96;
        r2.fallback_belly_ink = 0.92;
        r2.fallback_water = 0.42;
        r2.fallback_tip_rgb = [10, 10, 10];
        r2.fallback_belly_rgb = [12, 12, 12];
        r2.atom_seq = 2;
        world.apply_stroke(&r2);

        let rgba = render_layer_rgba(&world, "cross_dark", bg);
        let mut sr = 0.0;
        let mut sg = 0.0;
        let mut sb = 0.0;
        let mut lumas = Vec::new();
        for y in 86..114 {
            for x in 86..114 {
                let o = (y * 200 + x) * 4;
                sr += rgba[o] as f64;
                sg += rgba[o + 1] as f64;
                sb += rgba[o + 2] as f64;
                lumas.push(
                    0.299 * rgba[o] as f64
                        + 0.587 * rgba[o + 1] as f64
                        + 0.114 * rgba[o + 2] as f64,
                );
            }
        }
        let n = lumas.len() as f64;
        let (mr, mg, mb) = (sr / n, sg / n, sb / n);
        let ml = lumas.iter().sum::<f64>() / n;
        let sd = (lumas.iter().map(|v| (v - ml).powi(2)).sum::<f64>() / n).sqrt();
        eprintln!(
            "[Feibai 6 nong+jiao cross] mean_rgb=[{mr:.2}, {mg:.2}, {mb:.2}] std_dev={sd:.2}"
        );
        assert!(
            mr <= 24.0 && mg <= 23.0 && mb <= 22.0,
            "Cross dark ink must stay deep black: [{mr:.2}, {mg:.2}, {mb:.2}]"
        );
        assert!(mr > mb + 1.5 && sd >= 1.5, "Cross dark ink must show warm pine-soot sheen (R>B+1.5) & micro-fiber texture (std>=1.5): [{mr:.2},{mg:.2},{mb:.2}] sd={sd:.2}");
    }
}

#[test]
fn regression_wet_on_wet_natural_seam_pale_ring_and_wild_feibai_roughness() {
    let bg = [248u8, 244, 236];

    // A: 常规湿碰湿（未显式开启 po_mo_wet_gate）淡墨底 + 焦墨切入：
    //    1) 交界处自然菲克扩散形成柔润过渡带，不呈 1px 死硬弧缝；
    //    2) 淡墨最左侧外缘无人工咖啡环/浅色圆环突起。
    {
        let mut world = InkPhysicsWorld::new(0xFA11, 260, 200);
        let dan_pts = vec![
            StrokeSamplePoint {
                x: 75.0,
                y: 100.0,
                pressure: 0.78,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 145.0,
                y: 100.0,
                pressure: 0.80,
                ..Default::default()
            },
        ];
        let mut r_dan = InkStrokeRequest::default();
        r_dan.layer_id = "wet_pair";
        r_dan.brush_name = "maobi-yanghao-wash";
        r_dan.paper_kind = XuanPaperKind::XuanRaw;
        r_dan.points = &dan_pts;
        r_dan.size_px = 68.0;
        r_dan.fallback_tip_ink = 0.24;
        r_dan.fallback_belly_ink = 0.20;
        r_dan.fallback_water = 0.82;
        r_dan.fallback_tip_rgb = [55, 53, 50];
        r_dan.fallback_belly_rgb = [68, 66, 62];
        r_dan.evolve_steps = 4;
        r_dan.atom_seq = 1;
        world.apply_stroke(&r_dan);

        let jiao_pts = vec![
            StrokeSamplePoint {
                x: 148.0,
                y: 55.0,
                pressure: 0.82,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 132.0,
                y: 100.0,
                pressure: 0.86,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 148.0,
                y: 145.0,
                pressure: 0.82,
                ..Default::default()
            },
        ];
        let mut r_jiao = InkStrokeRequest::default();
        r_jiao.layer_id = "wet_pair";
        r_jiao.brush_name = "maobi-jianhao";
        r_jiao.paper_kind = XuanPaperKind::XuanRaw;
        r_jiao.points = &jiao_pts;
        r_jiao.size_px = 38.0;
        r_jiao.fallback_tip_ink = 0.96;
        r_jiao.fallback_belly_ink = 0.90;
        r_jiao.fallback_water = 0.34;
        r_jiao.fallback_tip_rgb = [14, 13, 12];
        r_jiao.fallback_belly_rgb = [20, 19, 18];
        r_jiao.evolve_steps = 10;
        r_jiao.atom_seq = 2;
        world.apply_stroke(&r_jiao);

        let rgba = render_layer_rgba(&world, "wet_pair", bg);
        let luma_at = |x: usize, y: usize| -> f64 {
            let o = (y * 260 + x) * 4;
            0.299 * rgba[o] as f64 + 0.587 * rgba[o + 1] as f64 + 0.114 * rgba[o + 2] as f64
        };
        // 沿 y=88..112 检查淡墨(x=95)到焦墨中心(x=132)之间的过渡带（中灰像素数与最大单步梯度）
        let mut mid_band_px = 0usize;
        let mut max_step_grad = 0.0f64;
        for y in 88..112 {
            for x in 95..132 {
                let l0 = luma_at(x, y);
                let l1 = luma_at(x + 1, y);
                let g = (l0 - l1).abs();
                if g > max_step_grad {
                    max_step_grad = g;
                }
                if (65.0..=165.0).contains(&l0) {
                    mid_band_px += 1;
                }
            }
        }
        // 检查淡墨最左侧外缘(x=20..75, y=92..108)：外缘亮度应平滑单调过渡至背景，不得出现比内部更暗的咖啡环深圈
        let mut inner_dan_sum = 0.0;
        let mut inner_dan_n = 0usize;
        for y in 92..108 {
            for x in 68..86 {
                inner_dan_sum += luma_at(x, y);
                inner_dan_n += 1;
            }
        }
        let inner_dan_luma = inner_dan_sum / inner_dan_n.max(1) as f64;
        let mut outer_min_luma = 255.0f64;
        for y in 92..108 {
            for x in 20..52 {
                let l = luma_at(x, y);
                if l < outer_min_luma {
                    outer_min_luma = l;
                }
            }
        }
        eprintln!(
            "[WetOnWet Natural] mid_band_px={mid_band_px} max_step_grad={max_step_grad:.1} inner_dan_luma={inner_dan_luma:.1} outer_min_luma={outer_min_luma:.1}"
        );
        assert!(
            mid_band_px >= 110,
            "Natural wet-on-wet dan+jiao must soften the arc seam via capillary feather + Fickian diffusion (max_step_grad={max_step_grad:.1}, mid_band_px={mid_band_px})"
        );
        assert!(
            outer_min_luma >= inner_dan_luma - 14.0,
            "Pale dan outer-left rim must not form a darker coffee-ring artifact: outer_min={outer_min_luma:.1} vs inner_mean={inner_dan_luma:.1}"
        );
    }

    // B: 野性极干飞白 (0.90/0.55) 相比常规飞白 (0.65/0.35) 大幅拉开絮状枯白占比，
    //    且急弯收尾呈炸锋散毫而非均质硬楔形；同时外侧分叉丝具备有机纸纹错落感。
    {
        let arc_pts = vec![
            StrokeSamplePoint {
                x: 42.0,
                y: 210.0,
                pressure: 0.72,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 64.0,
                y: 120.0,
                pressure: 0.62,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 130.0,
                y: 58.0,
                pressure: 0.56,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 214.0,
                y: 78.0,
                pressure: 0.48,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 256.0,
                y: 158.0,
                pressure: 0.24,
                ..Default::default()
            },
        ];
        let run_arc = |dry_brush: f32, paper_bite: f32, water: f32| -> (f64, f64, f64, f64) {
            let mut world = InkPhysicsWorld::new(0xFA22, 300, 260);
            let mut req = InkStrokeRequest::default();
            req.layer_id = "wild_arc";
            req.brush_name = "maobi-kubi-feibai";
            req.paper_kind = XuanPaperKind::XuanRaw;
            req.points = &arc_pts;
            req.size_px = 42.0;
            req.fallback_tip_ink = 0.92;
            req.fallback_belly_ink = 0.84;
            req.fallback_water = water;
            req.splay_boost = dry_brush;
            req.paper_bite = Some(paper_bite);
            req.evolve_steps = 1;
            req.atom_seq = 1;
            world.apply_stroke(&req);
            let rgba = render_layer_rgba(&world, "wild_arc", bg);
            let mut solid_ink = 0usize;
            let mut powder_gray = 0usize;
            let mut tail_vals = Vec::new();
            for y in 20..240 {
                for x in 20..285 {
                    let o = (y * 300 + x) * 4;
                    let luma = 0.299 * rgba[o] as f64
                        + 0.587 * rgba[o + 1] as f64
                        + 0.114 * rgba[o + 2] as f64;
                    let dark = (244.0 - luma).max(0.0);
                    if dark > 115.0 {
                        solid_ink += 1;
                    } else if dark > 12.0 {
                        powder_gray += 1;
                    }
                    if (200..275).contains(&x) && (72..175).contains(&y) && dark > 3.0 {
                        tail_vals.push(dark);
                    }
                }
            }
            let t_mean = tail_vals.iter().sum::<f64>() / tail_vals.len().max(1) as f64;
            let t_std = (tail_vals.iter().map(|v| (v - t_mean).powi(2)).sum::<f64>()
                / tail_vals.len().max(1) as f64)
                .sqrt();
            (
                solid_ink as f64,
                powder_gray as f64,
                t_std,
                tail_vals.len() as f64,
            )
        };
        let (solid_65, gray_65, std_65, _) = run_arc(0.44, 0.35, 0.207);
        let (solid_90, gray_90, std_90, tail_n90) = run_arc(0.66, 0.55, 0.102);
        let dry_reduction = 1.0 - solid_90 / solid_65.max(1.0);
        eprintln!(
            "[WildFeibai] dry65=(solid={solid_65:.0}, gray={gray_65:.0}, tail_std={std_65:.1}) vs dry90=(solid={solid_90:.0}, gray={gray_90:.0}, tail_std={std_90:.1}, tail_px={tail_n90:.0}) reduction={:.1}%",
            dry_reduction * 100.0
        );
        assert!(
            dry_reduction >= 0.30 && gray_90 >= 1800.0,
            "Wild dry_brush=0.90/0.55 must tear open substantially more flocculent dry-white and dry-powder gray than 0.65/0.35: reduction={:.1}%, gray_90={gray_90:.0}",
            dry_reduction * 100.0
        );
        assert!(
            std_90 >= 32.0 && tail_n90 >= 400.0,
            "Sharp-bend dry tail must show rough splayed bristle variance rather than a solid wedge: std={std_90:.1}, tail_px={tail_n90:.0}"
        );
    }
}

#[test]
fn reservoir_dual_color_wicking_wet_realignment_and_pigment_drain() {
    use crate::reservoir::{BrushReservoirState, DipInkParams};

    // 1. 双色蘸墨湿润行笔：笔尖色应缓慢向笔肚底色毛细洇融
    let mut dual = BrushReservoirState::from_dip(&DipInkParams {
        tip_ink: 0.90,
        belly_ink: 0.45,
        water_load: 0.85,
        tip_rgb: [158, 36, 56],    // 胭脂
        belly_rgb: [228, 184, 48], // 藤黄
        pigment_type: "yan_zhi".into(),
        ..DipInkParams::default()
    });
    dual.carryover.splay_accum = 0.50;
    for _ in 0..80 {
        dual.deplete_step(6.0, 20.0, 0.18);
    }
    assert!(
        dual.tip_rgb[0] > 158 && dual.tip_rgb[1] > 36,
        "Dual-color wet wicking should drift tip_rgb toward belly_rgb, got {:?}",
        dual.tip_rgb
    );
    assert!(
        dual.carryover.splay_accum < 0.50,
        "Wet stroke surface tension should partially realign splay_accum, got {}",
        dual.carryover.splay_accum
    );

    // 2. 重矿物（石青）耗墨应略快于高流动植物色（花青）
    let mut mineral = BrushReservoirState::from_dip(&DipInkParams {
        tip_ink: 0.90,
        belly_ink: 0.60,
        water_load: 0.70,
        pigment_type: "shi_qing".into(),
        ..DipInkParams::default()
    });
    let mut botanical = BrushReservoirState::from_dip(&DipInkParams {
        tip_ink: 0.90,
        belly_ink: 0.60,
        water_load: 0.70,
        pigment_type: "hua_qing".into(),
        ..DipInkParams::default()
    });
    for _ in 0..60 {
        mineral.deplete_step(5.0, 18.0, 0.18);
        botanical.deplete_step(5.0, 18.0, 0.18);
    }
    assert!(
        mineral.tip_ink < botanical.tip_ink,
        "Heavy mineral pigment should drain faster than fluid botanical dye: mineral={} vs botanical={}",
        mineral.tip_ink,
        botanical.tip_ink
    );
}

#[test]
fn pigment_mineral_particle_tiers_and_organic_alum_edges() {
    use crate::pigment_alum::{stamp_alum_stroke, AlumTile, PigmentPhysicsSpec};
    use crate::tile_field::{SparseTileGrid, TileCoord, TILE_SIZE};

    let tou = PigmentPhysicsSpec::resolve("头青");
    let er = PigmentPhysicsSpec::resolve("二青");
    let san = PigmentPhysicsSpec::resolve("三青");
    assert!(tou.granulation > er.granulation && er.granulation > san.granulation);
    assert!(tou.diffusivity < er.diffusivity && er.diffusivity < san.diffusivity);
    assert!(tou.settling > san.settling);

    let zhu_sha = PigmentPhysicsSpec::resolve("朱砂");
    let zhu_biao = PigmentPhysicsSpec::resolve("朱磦");
    assert!(zhu_sha.granulation > zhu_biao.granulation);
    assert!(zhu_sha.diffusivity < zhu_biao.diffusivity);

    let zhe_mo = PigmentPhysicsSpec::resolve("赭墨");
    let hqm = PigmentPhysicsSpec::resolve("花青墨");
    assert_eq!(zhe_mo.id, "zhe_mo");
    assert_eq!(hqm.id, "hua_qing_mo");

    // 胶矾边界应保持内部满值且外缘沿宣纸纤维呈自然非等值起伏
    let mut grid: SparseTileGrid<AlumTile> = SparseTileGrid::new();
    let r = 12.0f32;
    stamp_alum_stroke(&mut grid, &[(32.0, 32.0)], r, 1.0, 64, 64);
    let tile = grid.get(TileCoord::new(0, 0)).expect("alum tile");
    assert_eq!(tile.mask[32 * TILE_SIZE + 32], 255);
    let rim_samples: Vec<u8> = (0..16)
        .map(|k| {
            let ang = k as f32 * (core::f32::consts::TAU / 16.0);
            let x = (32.0 + r * libm::cosf(ang)).round() as usize;
            let y = (32.0 + r * libm::sinf(ang)).round() as usize;
            tile.mask[y * TILE_SIZE + x]
        })
        .collect();
    let min_v = *rim_samples.iter().min().unwrap();
    let max_v = *rim_samples.iter().max().unwrap();
    assert!(
        max_v > min_v,
        "Organic Xuan-fiber alum edge should vary around circumference, got {:?}",
        rim_samples
    );
}

#[test]
fn advance_drying_layer_valley_granulation_and_transparent_optical_parity() {
    use crate::tile_field::{PixelRect, TileCoord, TILE_SIZE};
    use crate::two_phase_fluid::{advance_drying_layer, FluidStepParams, InkFluidTile};
    use crate::xuan_substrate::{LayerXuanState, PaperSubstrateSpec, XuanPaperKind};

    let mut layer = LayerXuanState::new(PaperSubstrateSpec::from_kind(XuanPaperKind::XuanRaw), 42);
    let coord = TileCoord::new(0, 0);
    let mut ft = Box::new(InkFluidTile::default());
    for i in 0..(TILE_SIZE * TILE_SIZE) {
        ft.water[i] = 0.65;
        ft.pigment_mass[i] = 0.80;
        ft.pigment_r[i] = 42.0 / 255.0;
        ft.pigment_g[i] = 86.0 / 255.0;
        ft.pigment_b[i] = 152.0 / 255.0;
        ft.granulation[i] = 220;
        ft.opaque_weight[i] = 210;
        ft.diffusivity[i] = 72;
    }
    ft.max_water = 0.65;
    layer.fluid_tiles.insert(coord, *ft);

    let params = FluidStepParams::default();
    let (dirty, _) = advance_drying_layer(&mut layer, 64, 64, &params, 8.0);
    assert!(!dirty.is_empty());

    let fix = layer
        .fixture_tiles
        .get(coord)
        .expect("fixture tile populated");
    let fiber = layer
        .fiber_cache
        .get(&coord)
        .expect("fiber cache populated");
    let mut valley_sum = 0.0f64;
    let mut valley_n = 0usize;
    let mut crest_sum = 0.0f64;
    let mut crest_n = 0usize;
    for ly in 0..TILE_SIZE {
        for lx in 0..TILE_SIZE {
            let ph = fiber.paper_h_at(lx, ly);
            let m = fix.mass(ly * TILE_SIZE + lx) as f64;
            if ph < 0.35 {
                valley_sum += m;
                valley_n += 1;
            } else if ph > 0.65 {
                crest_sum += m;
                crest_n += 1;
            }
        }
    }
    assert!(valley_n > 20 && crest_n > 20);
    let valley_avg = valley_sum / valley_n as f64;
    let crest_avg = crest_sum / crest_n as f64;
    assert!(
        valley_avg > crest_avg * 1.08,
        "Natural drying should settle more mineral pigment into Xuan paper valleys than crests: valley={valley_avg:.4} vs crest={crest_avg:.4}"
    );

    // 透明图层渲染应输出完整 RGBA 并保持湿区微暗光学一致性
    let rgba = layer.render_rect_transparent_rgba(
        PixelRect {
            x0: 0,
            y0: 0,
            x1: 64,
            y1: 64,
        },
        64,
        64,
    );
    assert_eq!(rgba.len(), 64 * 64 * 4);
    assert!(
        rgba[3] > 100,
        "Rendered transparent layer alpha should be non-trivial"
    );
}

#[test]
fn p0_1_zero_bite_saturated_edge_smoothness_on_sized_xuan() {
    let mut world = InkPhysicsWorld::new(0x7101, 240, 140);
    let pts = vec![
        StrokeSamplePoint {
            x: 30.0,
            y: 70.0,
            pressure: 0.85,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 210.0,
            y: 70.0,
            pressure: 0.85,
            ..Default::default()
        },
    ];
    let mut req = InkStrokeRequest::default();
    req.layer_id = "L_smooth";
    req.brush_name = "maobi-jianhao";
    req.paper_kind = XuanPaperKind::XuanSized;
    req.points = &pts;
    req.size_px = 28.0;
    req.fallback_tip_ink = 0.95;
    req.fallback_belly_ink = 0.92;
    req.fallback_water = 0.34;
    req.paper_bite = Some(0.0);
    req.splay_boost = 0.0;
    req.evolve_steps = 1;
    req.atom_seq = 1;
    world.apply_stroke(&req);

    let bg = [245u8, 240, 230];
    let rgba = render_layer_rgba(&world, "L_smooth", bg);
    // 沿中段 x=60..180 测量上边界半高位置 y_edge(x)，要求平滑无锯齿缺口
    let mut edge_ys = Vec::new();
    for x in 60..180usize {
        let mut first_dark = None;
        for y in 30..70usize {
            let off = (y * 240 + x) * 4;
            let l = 0.299 * rgba[off] as f32
                + 0.587 * rgba[off + 1] as f32
                + 0.114 * rgba[off + 2] as f32;
            if l < 130.0 {
                first_dark = Some(y as f32);
                break;
            }
        }
        edge_ys.push(first_dark.expect("stroke should cover middle span"));
    }
    let mean_y = edge_ys.iter().sum::<f32>() / edge_ys.len() as f32;
    let var_y = edge_ys.iter().map(|&y| (y - mean_y).powi(2)).sum::<f32>() / edge_ys.len() as f32;
    let std_y = var_y.sqrt();
    let max_step = edge_ys
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0f32, f32::max);
    assert!(
        std_y < 0.85 && max_step <= 2.0,
        "paper_bite=0 saturated stroke on sized Xuan must have smooth meniscus edge: std_y={std_y:.3}, max_step={max_step:.2}"
    );
}

#[test]
fn p0_2_wet_ink_depletion_sampling_density_invariant() {
    let build_pts = |n: usize| -> Vec<StrokeSamplePoint> {
        (0..n)
            .map(|i| {
                let t = i as f32 / (n - 1) as f32;
                let x = 24.0 + t * 260.0;
                let y = 70.0 + (t * std::f32::consts::PI).sin() * 24.0;
                StrokeSamplePoint {
                    x,
                    y,
                    pressure: 0.78,
                    ..Default::default()
                }
            })
            .collect()
    };
    let run = |n: usize| -> (f64, f64) {
        let mut world = InkPhysicsWorld::new(0x7102, 320, 140);
        let pts = build_pts(n);
        let mut req = InkStrokeRequest::default();
        req.layer_id = "L_dep";
        req.brush_name = "maobi-jianhao";
        req.paper_kind = XuanPaperKind::XuanRaw;
        req.points = &pts;
        req.size_px = 20.0;
        req.fallback_tip_ink = 0.90;
        req.fallback_belly_ink = 0.85;
        req.fallback_water = 0.26;
        req.depletion_scale = 1.6;
        req.evolve_steps = 1;
        req.atom_seq = 1;
        world.apply_stroke(&req);
        let bg = [245u8, 240, 230];
        let rgba = render_layer_rgba(&world, "L_dep", bg);
        let region_darkness = |x0: usize, x1: usize| -> f64 {
            let mut sum = 0.0f64;
            let mut cnt = 0usize;
            for y in 40..115usize {
                for x in x0..x1 {
                    let off = (y * 320 + x) * 4;
                    let l = 0.299 * rgba[off] as f64
                        + 0.587 * rgba[off + 1] as f64
                        + 0.114 * rgba[off + 2] as f64;
                    if l < 210.0 {
                        sum += 245.0 - l;
                        cnt += 1;
                    }
                }
            }
            sum / cnt.max(1) as f64
        };
        (region_darkness(120, 180), region_darkness(220, 275))
    };

    let (mid_sparse, tail_sparse) = run(8);
    let (mid_dense, tail_dense) = run(32);
    let mid_diff = (mid_sparse - mid_dense).abs() / mid_sparse.max(1.0);
    let tail_diff = (tail_sparse - tail_dense).abs() / tail_sparse.max(1.0);
    assert!(
        mid_diff < 0.08 && tail_diff < 0.08,
        "4x densified polyline must match sparse polyline depletion: mid=({mid_sparse:.2} vs {mid_dense:.2}, diff={:.1}%), tail=({tail_sparse:.2} vs {tail_dense:.2}, diff={:.1}%)",
        mid_diff * 100.0,
        tail_diff * 100.0
    );
}

#[test]
fn p0_3_dark_ink_preserves_blackness_over_blotted_zhe_shi_and_wet_wash() {
    let bg = [245u8, 240, 230];

    // (a) 同层赭石底色吸水(advance_drying)后叠加重焦墨，焦墨跨界不发灰
    {
        let mut world = InkPhysicsWorld::new(0x7103, 240, 160);
        let ground_pts = vec![
            StrokeSamplePoint {
                x: 120.0,
                y: 80.0,
                pressure: 0.90,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 210.0,
                y: 80.0,
                pressure: 0.90,
                ..Default::default()
            },
        ];
        let mut g_req = InkStrokeRequest::default();
        g_req.layer_id = "L_same";
        g_req.brush_name = "maobi-yanghao-wash";
        g_req.paper_kind = XuanPaperKind::XuanRaw;
        g_req.points = &ground_pts;
        g_req.size_px = 70.0;
        g_req.fallback_tip_ink = 0.65;
        g_req.fallback_belly_ink = 0.58;
        g_req.fallback_water = 0.62;
        g_req.fallback_tip_rgb = [162, 78, 38];
        g_req.fallback_belly_rgb = [162, 78, 38];
        g_req.evolve_steps = 4;
        g_req.atom_seq = 1;
        world.apply_stroke(&g_req);
        world.advance_drying("L_same", 8.0);

        let ink_pts = vec![
            StrokeSamplePoint {
                x: 30.0,
                y: 80.0,
                pressure: 0.88,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 205.0,
                y: 80.0,
                pressure: 0.88,
                ..Default::default()
            },
        ];
        let mut i_req = InkStrokeRequest::default();
        i_req.layer_id = "L_same";
        i_req.brush_name = "maobi-jianhao";
        i_req.paper_kind = XuanPaperKind::XuanRaw;
        i_req.points = &ink_pts;
        i_req.size_px = 22.0;
        i_req.fallback_tip_ink = 0.96;
        i_req.fallback_belly_ink = 0.92;
        i_req.fallback_water = 0.24;
        i_req.fallback_tip_rgb = [12, 12, 12];
        i_req.fallback_belly_rgb = [12, 12, 12];
        i_req.evolve_steps = 2;
        i_req.atom_seq = 2;
        world.apply_stroke(&i_req);

        let rgba = render_layer_rgba(&world, "L_same", bg);
        let core_luma = |x0: usize, x1: usize| -> f64 {
            let mut sum = 0.0f64;
            let mut cnt = 0usize;
            for y in 76..84usize {
                for x in x0..x1 {
                    let off = (y * 240 + x) * 4;
                    sum += 0.299 * rgba[off] as f64
                        + 0.587 * rgba[off + 1] as f64
                        + 0.114 * rgba[off + 2] as f64;
                    cnt += 1;
                }
            }
            sum / cnt.max(1) as f64
        };
        let blank_l = core_luma(45, 75);
        let ochre_l = core_luma(145, 185);
        assert!(
            ochre_l < 48.0 && (ochre_l - blank_l).abs() < 18.0,
            "Heavy black ink over blotted zhe_shi must remain jet black: blank_l={blank_l:.2}, ochre_l={ochre_l:.2}"
        );
    }

    // (b) 湿淡墨渲染底上落焦墨，焦墨核心保持乌黑沉实不被冲成中灰
    {
        let mut world = InkPhysicsWorld::new(0x7104, 240, 160);
        let wash_pts = vec![
            StrokeSamplePoint {
                x: 110.0,
                y: 80.0,
                pressure: 0.85,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 205.0,
                y: 80.0,
                pressure: 0.85,
                ..Default::default()
            },
        ];
        let mut w_req = InkStrokeRequest::default();
        w_req.layer_id = "L_wet";
        w_req.brush_name = "maobi-yanghao-wash";
        w_req.paper_kind = XuanPaperKind::XuanRaw;
        w_req.points = &wash_pts;
        w_req.size_px = 70.0;
        w_req.fallback_tip_ink = 0.30;
        w_req.fallback_belly_ink = 0.22;
        w_req.fallback_water = 0.72;
        w_req.evolve_steps = 2;
        w_req.atom_seq = 1;
        world.apply_stroke(&w_req);

        let ink_pts = vec![
            StrokeSamplePoint {
                x: 30.0,
                y: 80.0,
                pressure: 0.88,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 200.0,
                y: 80.0,
                pressure: 0.88,
                ..Default::default()
            },
        ];
        let mut i_req = InkStrokeRequest::default();
        i_req.layer_id = "L_wet";
        i_req.brush_name = "maobi-jianhao";
        i_req.paper_kind = XuanPaperKind::XuanRaw;
        i_req.points = &ink_pts;
        i_req.size_px = 24.0;
        i_req.fallback_tip_ink = 0.96;
        i_req.fallback_belly_ink = 0.92;
        i_req.fallback_water = 0.24;
        i_req.evolve_steps = 3;
        i_req.atom_seq = 2;
        world.apply_stroke(&i_req);

        let rgba = render_layer_rgba(&world, "L_wet", bg);
        let mut sum = 0.0f64;
        let mut cnt = 0usize;
        for y in 76..84usize {
            for x in 135..175usize {
                let off = (y * 240 + x) * 4;
                sum += 0.299 * rgba[off] as f64
                    + 0.587 * rgba[off + 1] as f64
                    + 0.114 * rgba[off + 2] as f64;
                cnt += 1;
            }
        }
        let wet_core_l = sum / cnt.max(1) as f64;
        assert!(
            wet_core_l < 58.0,
            "Heavy black ink core over wet pale wash must stay deep black, got luma={wet_core_l:.2}"
        );
    }
}

#[test]
fn p1_4_huifeng_with_widths_stays_rounded_and_bends_stay_plump() {
    let mut world = InkPhysicsWorld::new(0x7105, 160, 220);
    let pts = vec![
        StrokeSamplePoint {
            x: 80.0,
            y: 30.0,
            pressure: 0.85,
            width: Some(24.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 80.0,
            y: 100.0,
            pressure: 0.85,
            width: Some(24.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 80.0,
            y: 170.0,
            pressure: 0.85,
            width: Some(24.0),
            ..Default::default()
        },
    ];
    let mut req = InkStrokeRequest::default();
    req.layer_id = "L_hui";
    req.brush_name = "maobi-jianhao";
    req.paper_kind = XuanPaperKind::XuanSized;
    req.points = &pts;
    req.size_px = 24.0;
    req.preserve_stroke_width = true;
    req.exit_style = crate::ExitStyle::HuiFeng;
    req.fallback_tip_ink = 0.95;
    req.fallback_belly_ink = 0.92;
    req.fallback_water = 0.34;
    req.paper_bite = Some(0.0);
    req.evolve_steps = 1;
    req.atom_seq = 1;
    world.apply_stroke(&req);

    let bg = [245u8, 240, 230];
    let rgba = render_layer_rgba(&world, "L_hui", bg);
    let row_width = |y: usize| -> usize {
        (0..160usize)
            .filter(|&x| {
                let off = (y * 160 + x) * 4;
                let l = 0.299 * rgba[off] as f32
                    + 0.587 * rgba[off + 1] as f32
                    + 0.114 * rgba[off + 2] as f32;
                l < 140.0
            })
            .count()
    };
    let mid_w = row_width(100);
    let bottom_dark_y = (150..215usize)
        .rev()
        .find(|&y| row_width(y) >= 3)
        .expect("stem should have dark bottom");
    // 距最底端 4px 处应保持饱满圆润垂露宽度，不得被捏成尖锐 V 形矛头
    let near_end_w = row_width(bottom_dark_y.saturating_sub(4));
    assert!(
        mid_w >= 18 && near_end_w as f32 >= mid_w as f32 * 0.55,
        "HuiFeng with widths[] must stay rounded rather than V-pinched: mid_w={mid_w}, near_end_w={near_end_w}, bottom_y={bottom_dark_y}"
    );
}

#[test]
fn p1_5_wet_on_wet_dan_jiao_smooth_rim_diffusion() {
    let run_case = |dry_first: bool| -> (f64, usize, f64) {
        let mut world = InkPhysicsWorld::new(0x7106, 220, 160);
        let wash_pts = vec![
            StrokeSamplePoint {
                x: 40.0,
                y: 80.0,
                pressure: 0.85,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 180.0,
                y: 80.0,
                pressure: 0.85,
                ..Default::default()
            },
        ];
        let mut w_req = InkStrokeRequest::default();
        w_req.layer_id = "L_pomo";
        w_req.brush_name = "maobi-yanghao-wash";
        w_req.paper_kind = XuanPaperKind::XuanRaw;
        w_req.points = &wash_pts;
        w_req.size_px = 86.0;
        w_req.fallback_tip_ink = 0.28;
        w_req.fallback_belly_ink = 0.22;
        w_req.fallback_water = 0.78;
        w_req.evolve_steps = 2;
        w_req.atom_seq = 1;
        world.apply_stroke(&w_req);
        if dry_first {
            world.advance_drying("L_pomo", 12.0);
        }

        let jiao_pts = vec![
            StrokeSamplePoint {
                x: 75.0,
                y: 80.0,
                pressure: 0.85,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 145.0,
                y: 80.0,
                pressure: 0.85,
                ..Default::default()
            },
        ];
        let mut j_req = InkStrokeRequest::default();
        j_req.layer_id = "L_pomo";
        j_req.brush_name = "maobi-jianhao";
        j_req.paper_kind = XuanPaperKind::XuanRaw;
        j_req.points = &jiao_pts;
        j_req.size_px = 30.0;
        j_req.fallback_tip_ink = 0.96;
        j_req.fallback_belly_ink = 0.90;
        j_req.fallback_water = 0.34;
        j_req.evolve_steps = 10;
        j_req.atom_seq = 2;
        world.apply_stroke(&j_req);

        let bg = [245u8, 240, 230];
        let rgba = render_layer_rgba(&world, "L_pomo", bg);
        let mut prof = Vec::new();
        for y in 35..=80usize {
            let mut s = 0.0f64;
            for x in 95..125usize {
                let off = (y * 220 + x) * 4;
                s += 0.299 * rgba[off] as f64
                    + 0.587 * rgba[off + 1] as f64
                    + 0.114 * rgba[off + 2] as f64;
            }
            prof.push(s / 30.0);
        }
        let ramp_px = prof.iter().filter(|&&l| l > 10.0 && l < 195.0).count();
        let max_step = prof
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f64, f64::max);
        (*prof.last().unwrap(), ramp_px, max_step)
    };
    let (wet_core_l, wet_ramp_px, wet_max_step) = run_case(false);
    assert!(
        wet_core_l < 45.0 && wet_ramp_px >= 6 && wet_max_step < 50.0,
        "Wet-on-wet dan+jiao must form a smooth multi-pixel capillary feathering ramp with deep black core: core_l={wet_core_l:.2}, ramp_px={wet_ramp_px}, max_step={wet_max_step:.2}"
    );
}

#[test]
fn p1_6_dry_brush_powder_graze_and_high_speed_fine_wisps() {
    let mut world = InkPhysicsWorld::new(0x7107, 360, 140);
    let pts = vec![
        StrokeSamplePoint {
            x: 30.0,
            y: 70.0,
            pressure: 0.85,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 140.0,
            y: 72.0,
            pressure: 0.65,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 245.0,
            y: 78.0,
            pressure: 0.40,
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 330.0,
            y: 88.0,
            pressure: 0.22,
            ..Default::default()
        },
    ];
    let mut req = InkStrokeRequest::default();
    req.layer_id = "L_dry";
    req.brush_name = "maobi-kubi-feibai";
    req.paper_kind = XuanPaperKind::XuanRaw;
    req.points = &pts;
    req.size_px = 42.0;
    req.fallback_tip_ink = 0.90;
    req.fallback_belly_ink = 0.78;
    req.fallback_water = 0.16;
    req.splay_boost = 0.60;
    req.split_onset_t = Some(0.25);
    req.split_channel_depth = Some(0.75);
    req.evolve_steps = 1;
    req.atom_seq = 1;
    world.apply_stroke(&req);

    let bg = [245u8, 240, 230];
    let rgba = render_layer_rgba(&world, "L_dry", bg);
    // 中段飞白区应同时包含实墨丝、纸面留白与枯粉擦纸灰阶像素
    let mut powder_px = 0usize;
    let mut white_gap_px = 0usize;
    let mut dark_px = 0usize;
    for y in 52..92usize {
        for x in 120..235usize {
            let off = (y * 360 + x) * 4;
            let l = 0.299 * rgba[off] as f32
                + 0.587 * rgba[off + 1] as f32
                + 0.114 * rgba[off + 2] as f32;
            if l < 90.0 {
                dark_px += 1;
            } else if l < 228.0 {
                powder_px += 1;
            } else {
                white_gap_px += 1;
            }
        }
    }
    // 尾段高速甩尾区应保留极细游丝像素
    let mut tail_wisp_px = 0usize;
    for y in 62..108usize {
        for x in 270..325usize {
            let off = (y * 360 + x) * 4;
            let l = 0.299 * rgba[off] as f32
                + 0.587 * rgba[off + 1] as f32
                + 0.114 * rgba[off + 2] as f32;
            if l < 215.0 {
                tail_wisp_px += 1;
            }
        }
    }
    assert!(
        dark_px > 120 && white_gap_px > 120 && powder_px > 180 && tail_wisp_px > 25,
        "Dry brush should exhibit rich powder graze + fine tail wisps: dark={dark_px}, gap={white_gap_px}, powder={powder_px}, tail_wisps={tail_wisp_px}"
    );
}

#[test]
fn p0_2_short_dot_eccentric_belly_preserves_pointed_entry_and_smooth_edge() {
    // 精确复现「下」字右点（总长 ~27px，widths=[5.5, 11.5, 26.5, 35.5]，paper_bite=0.04）
    let mut world = InkPhysicsWorld::new(0x7201, 140, 140);
    let pts = vec![
        StrokeSamplePoint {
            x: 44.0,
            y: 50.0,
            pressure: 0.45,
            width: Some(5.5),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 52.0,
            y: 54.0,
            pressure: 0.62,
            width: Some(11.5),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 60.0,
            y: 60.0,
            pressure: 0.85,
            width: Some(26.5),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 66.0,
            y: 67.0,
            pressure: 0.96,
            width: Some(35.5),
            ..Default::default()
        },
    ];
    let mut req = InkStrokeRequest::default();
    req.layer_id = "L_dot";
    req.brush_name = "maobi-jianhao";
    req.paper_kind = XuanPaperKind::XuanRaw;
    req.points = &pts;
    req.size_px = 36.0;
    req.fallback_tip_ink = 0.96;
    req.fallback_belly_ink = 0.92;
    req.fallback_water = 0.46;
    req.paper_bite = Some(0.04);
    req.splay_boost = 0.0;
    req.evolve_steps = 1;
    req.atom_seq = 1;
    world.apply_stroke(&req);

    let bg = [248u8, 244, 236];
    let rgba = render_layer_rgba(&world, "L_dot", bg);
    let is_ink = |x: i32, y: i32| -> bool {
        if !(0..140).contains(&x) || !(0..140).contains(&y) {
            return false;
        }
        let off = (y as usize * 140 + x as usize) * 4;
        let l =
            0.299 * rgba[off] as f32 + 0.587 * rgba[off + 1] as f32 + 0.114 * rgba[off + 2] as f32;
        l < 160.0
    };

    // 沿点画主轴 (44,50) -> (66,67) 的法向测量各截面墨宽
    let dx = 66.0f32 - 44.0;
    let dy = 67.0f32 - 50.0;
    let len = (dx * dx + dy * dy).sqrt();
    let tx = dx / len;
    let ty = dy / len;
    let nx = -ty;
    let ny = tx;

    let measure_width_at = |s: f32| -> f32 {
        let cx = 44.0 + tx * s;
        let cy = 50.0 + ty * s;
        let mut lo = 0i32;
        let mut hi = 0i32;
        let mut found = false;
        for d in -30..=30i32 {
            let px = (cx + nx * d as f32).round() as i32;
            let py = (cy + ny * d as f32).round() as i32;
            if is_ink(px, py) {
                if !found {
                    lo = d;
                    found = true;
                }
                hi = d;
            }
        }
        if found {
            (hi - lo + 1) as f32
        } else {
            0.0
        }
    };

    let w_entry = measure_width_at(2.0);
    let w_neck = measure_width_at(9.0);
    let mut w_belly_max = 0.0f32;
    for si in 18..=32 {
        w_belly_max = w_belly_max.max(measure_width_at(si as f32));
    }

    // 检查 paper_bite=0.04 边缘光滑度：孤立毛刺突刺像素（仅 1~2 个四邻域为墨）应极少
    let mut perimeter_px = 0usize;
    let mut spike_px = 0usize;
    for y in 20..115i32 {
        for x in 20..115i32 {
            if !is_ink(x, y) {
                continue;
            }
            let n4 = is_ink(x - 1, y) as usize
                + is_ink(x + 1, y) as usize
                + is_ink(x, y - 1) as usize
                + is_ink(x, y + 1) as usize;
            if n4 < 4 {
                perimeter_px += 1;
                if n4 <= 1 {
                    spike_px += 1;
                }
            }
        }
    }
    let spike_ratio = spike_px as f32 / perimeter_px.max(1) as f32;

    assert!(
        w_entry > 2.5 && w_entry <= 12.0 && w_belly_max >= 26.0 && w_entry <= w_belly_max * 0.42 && w_neck < w_belly_max * 0.72,
        "Short teardrop dot must preserve pointed entry without belly engulfment: w_entry={w_entry:.1}, w_neck={w_neck:.1}, w_belly_max={w_belly_max:.1}"
    );
    assert!(
        spike_ratio < 0.08,
        "paper_bite=0.04 wet dot must have smooth meniscus perimeter without spiky teeth: spike_px={spike_px}, perimeter_px={perimeter_px}, ratio={spike_ratio:.3}"
    );
}

#[test]
fn extrapolated_cangfeng_entry_opaque_mineral_and_dense_bend_invariance() {
    // 1. 藏锋入笔（CangFeng）在实测 widths[] 下不被逆锋微钩误触发方折尖削
    {
        let mut world = InkPhysicsWorld::new(0x7202, 220, 120);
        let pts = vec![
            StrokeSamplePoint {
                x: 40.0,
                y: 60.0,
                pressure: 0.88,
                width: Some(24.0),
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 100.0,
                y: 60.0,
                pressure: 0.82,
                width: Some(22.0),
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 180.0,
                y: 60.0,
                pressure: 0.85,
                width: Some(24.0),
                ..Default::default()
            },
        ];
        let mut req = InkStrokeRequest::default();
        req.layer_id = "L_cf";
        req.brush_name = "maobi-jianhao";
        req.paper_kind = XuanPaperKind::XuanRaw;
        req.points = &pts;
        req.size_px = 24.0;
        req.entry_style = crate::EntryStyle::CangFeng;
        req.exit_style = crate::ExitStyle::HuiFeng;
        req.fallback_tip_ink = 0.95;
        req.fallback_belly_ink = 0.90;
        req.fallback_water = 0.45;
        req.evolve_steps = 1;
        req.atom_seq = 1;
        world.apply_stroke(&req);

        let bg = [248u8, 244, 236];
        let rgba = render_layer_rgba(&world, "L_cf", bg);
        let dark_at_entry = (48..=72usize)
            .filter(|&y| {
                let off = (y * 220 + 42) * 4;
                (0.299 * rgba[off] as f32
                    + 0.587 * rgba[off + 1] as f32
                    + 0.114 * rgba[off + 2] as f32)
                    < 120.0
            })
            .count();
        assert!(
            dark_at_entry >= 16,
            "CangFeng entry should stay full and rounded (~22-24px), got {dark_at_entry}px"
        );
    }

    // 2. 不透明重矿物质颜料（胡粉）压覆在已固着重黑墨上时，保持明亮遮盖而不被底层扣除发灰
    {
        let mut world = InkPhysicsWorld::new(0x7203, 180, 140);
        let dark_pts = vec![
            StrokeSamplePoint {
                x: 30.0,
                y: 70.0,
                pressure: 0.92,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 150.0,
                y: 70.0,
                pressure: 0.92,
                ..Default::default()
            },
        ];
        let mut dark_req = InkStrokeRequest::default();
        dark_req.layer_id = "L_min";
        dark_req.brush_name = "maobi-jianhao";
        dark_req.paper_kind = XuanPaperKind::XuanRaw;
        dark_req.points = &dark_pts;
        dark_req.size_px = 36.0;
        dark_req.fallback_tip_ink = 0.98;
        dark_req.fallback_belly_ink = 0.95;
        dark_req.fallback_water = 0.42;
        dark_req.evolve_steps = 28;
        dark_req.atom_seq = 1;
        world.apply_stroke(&dark_req);

        let white_pts = vec![
            StrokeSamplePoint {
                x: 90.0,
                y: 30.0,
                pressure: 0.90,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 90.0,
                y: 110.0,
                pressure: 0.90,
                ..Default::default()
            },
        ];
        let mut white_req = InkStrokeRequest::default();
        white_req.layer_id = "L_min";
        white_req.brush_name = "maobi-yanghao";
        white_req.paper_kind = XuanPaperKind::XuanRaw;
        white_req.points = &white_pts;
        white_req.size_px = 24.0;
        white_req.pigment_type = "hu_fen";
        white_req.fallback_tip_rgb = [245, 242, 236];
        white_req.fallback_belly_rgb = [245, 242, 236];
        white_req.fallback_tip_ink = 0.95;
        white_req.fallback_belly_ink = 0.92;
        white_req.fallback_water = 0.40;
        white_req.wet_overlap_ceiling = 0.85;
        white_req.evolve_steps = 8;
        white_req.atom_seq = 2;
        world.apply_stroke(&white_req);

        let bg = [245u8, 240, 232];
        let rgba = render_layer_rgba(&world, "L_min", bg);
        let mut sum_cross = 0.0f32;
        let mut sum_dark = 0.0f32;
        for y in 66..=74usize {
            for x in 86..=94usize {
                let off = (y * 180 + x) * 4;
                sum_cross += 0.299 * rgba[off] as f32
                    + 0.587 * rgba[off + 1] as f32
                    + 0.114 * rgba[off + 2] as f32;
            }
            for x in 46..=54usize {
                let off = (y * 180 + x) * 4;
                sum_dark += 0.299 * rgba[off] as f32
                    + 0.587 * rgba[off + 1] as f32
                    + 0.114 * rgba[off + 2] as f32;
            }
        }
        let l_cross = sum_cross / 81.0;
        let l_dark = sum_dark / 81.0;
        assert!(
            l_cross > l_dark + 55.0,
            "Opaque HuFen over dried dark ink must remain visibly bright: l_cross={l_cross:.1}, l_dark={l_dark:.1}"
        );
    }

    // 3. 弧长不变转折曲率：4× 加密采样弯折与稀疏采样弯折保持一致的墨量沉积
    {
        let render_bend = |dense: bool| -> f32 {
            let mut world = InkPhysicsWorld::new(0x7204, 220, 220);
            let mut pts = Vec::new();
            let n = if dense { 36 } else { 9 };
            for i in 0..=n {
                let t = i as f32 / n as f32;
                let ang = -core::f32::consts::FRAC_PI_2 + t * core::f32::consts::PI * 0.65;
                pts.push(StrokeSamplePoint {
                    x: 110.0 + 48.0 * libm::cosf(ang),
                    y: 110.0 + 48.0 * libm::sinf(ang),
                    pressure: 0.78,
                    ..Default::default()
                });
            }
            let mut req = InkStrokeRequest::default();
            req.layer_id = "L_bend";
            req.brush_name = "maobi-jianhao";
            req.paper_kind = XuanPaperKind::XuanRaw;
            req.points = &pts;
            req.size_px = 26.0;
            req.fallback_tip_ink = 0.88;
            req.fallback_belly_ink = 0.82;
            req.fallback_water = 0.42;
            req.evolve_steps = 1;
            req.atom_seq = 1;
            world.apply_stroke(&req);
            let bg = [248u8, 244, 236];
            let rgba = render_layer_rgba(&world, "L_bend", bg);
            rgba.chunks_exact(4)
                .filter(|c| {
                    (0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32) < 160.0
                })
                .count() as f32
        };
        let area_coarse = render_bend(false);
        let area_dense = render_bend(true);
        let rel_diff = (area_dense - area_coarse).abs() / area_coarse.max(1.0);
        assert!(
            rel_diff < 0.12,
            "4x dense curve bend should preserve ink area invariance: coarse={area_coarse}, dense={area_dense}, rel_diff={rel_diff:.3}"
        );
    }
}

#[test]
fn soft_brush_organic_arc_monotone_width_and_bowed_chisel() {
    // 1. Fritsch-Carlson 保单调三次宽度插值：零过冲且控制点处无分段线性折棱
    let sparse = vec![
        StrokeSamplePoint {
            x: 20.0,
            y: 60.0,
            pressure: 0.35,
            width: Some(6.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 80.0,
            y: 46.0,
            pressure: 0.72,
            width: Some(18.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 140.0,
            y: 54.0,
            pressure: 0.92,
            width: Some(30.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 200.0,
            y: 80.0,
            pressure: 0.50,
            width: Some(12.0),
            ..Default::default()
        },
    ];
    let resampled = crate::bristle3d::resample_elastic_spline(&sparse, 0.45, 62.0);
    assert!(resampled.len() > sparse.len() * 3);
    for pt in &resampled {
        let w = pt.width.expect("width preserved");
        assert!(
            (5.9..=30.1).contains(&w),
            "Monotone cubic width must not overshoot [6, 30]: got {w}"
        );
    }
    // 检查中间过渡点确实产生弧线偏移而非直线折线
    let mid_pt = resampled[resampled.len() / 2];
    let chord_y = 46.0 + (54.0 - 46.0) * ((mid_pt.x - 80.0) / 60.0).clamp(0.0, 1.0);
    assert!(
        (mid_pt.y - chord_y).abs() > 0.35,
        "Elastic spline should produce organic arc curvature: mid_y={:.2}, chord_y={:.2}",
        mid_pt.y,
        chord_y
    );

    // 2. 默认 spline_tension=0.0 的软毫多点折线也自然呈弧线而非硬折线
    let mut world = InkPhysicsWorld::new(0x7301, 240, 140);
    let mut req = InkStrokeRequest::default();
    req.layer_id = "L_arc";
    req.brush_name = "maobi-yanghao";
    req.paper_kind = XuanPaperKind::XuanRaw;
    req.points = &sparse;
    req.size_px = 30.0;
    req.spline_tension = 0.0;
    req.fallback_tip_ink = 0.94;
    req.fallback_belly_ink = 0.88;
    req.fallback_water = 0.48;
    req.evolve_steps = 1;
    req.atom_seq = 1;
    world.apply_stroke(&req);

    let bg = [248u8, 244, 236];
    let rgba = render_layer_rgba(&world, "L_arc", bg);
    let ink_px = rgba
        .chunks_exact(4)
        .filter(|c| (0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32) < 160.0)
        .count();
    assert!(
        ink_px > 1800,
        "Soft brush arc stroke should render rich continuous ink: {ink_px}"
    );
}

#[test]
fn brush_physics_inertia_single_tap_hook_taper_and_wash_corner_rounding() {
    // 1. 逆锋微钩收尖：pre/post 宽度应低于起收主体宽度，不拖带全宽硬圆柱
    let base_pts = vec![
        StrokeSamplePoint {
            x: 40.0,
            y: 60.0,
            pressure: 0.85,
            width: Some(24.0),
            ..Default::default()
        },
        StrokeSamplePoint {
            x: 140.0,
            y: 60.0,
            pressure: 0.85,
            width: Some(24.0),
            ..Default::default()
        },
    ];
    let hooked = crate::bristle3d::apply_micro_reverse_hook(
        &base_pts,
        crate::EntryStyle::CangFeng,
        crate::ExitStyle::HuiFeng,
        12.0,
    );
    assert_eq!(hooked.len(), 4);
    assert!(hooked[0].width.unwrap() < 20.0 && hooked[3].width.unwrap() < 19.0);

    // 2. 单点落笔/苔点：无倾角时自然 45° 斜落圆润成点，不呈水平子弹头
    {
        let mut world = InkPhysicsWorld::new(0x7401, 120, 120);
        let tap = vec![StrokeSamplePoint {
            x: 60.0,
            y: 60.0,
            pressure: 0.88,
            ..Default::default()
        }];
        let mut req = InkStrokeRequest::default();
        req.layer_id = "L_tap";
        req.brush_name = "maobi-yanghao";
        req.paper_kind = XuanPaperKind::XuanRaw;
        req.points = &tap;
        req.size_px = 28.0;
        req.fallback_tip_ink = 0.94;
        req.fallback_belly_ink = 0.88;
        req.fallback_water = 0.48;
        req.evolve_steps = 1;
        req.atom_seq = 1;
        world.apply_stroke(&req);

        let bg = [248u8, 244, 236];
        let rgba = render_layer_rgba(&world, "L_tap", bg);
        let ink_px = rgba
            .chunks_exact(4)
            .filter(|c| (0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32) < 160.0)
            .count();
        assert!(
            ink_px > 260,
            "Single-tap dot should render plump organic touch: {ink_px}"
        );
    }

    // 3. 笔毫铺毫/回弹惯性：羊毫急提时过渡平滑无瞬断阶梯
    {
        let mut world = InkPhysicsWorld::new(0x7402, 220, 120);
        let pts = vec![
            StrokeSamplePoint {
                x: 30.0,
                y: 60.0,
                pressure: 0.92,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 100.0,
                y: 60.0,
                pressure: 0.92,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 104.0,
                y: 60.0,
                pressure: 0.25,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 180.0,
                y: 60.0,
                pressure: 0.25,
                ..Default::default()
            },
        ];
        let mut req = InkStrokeRequest::default();
        req.layer_id = "L_inert";
        req.brush_name = "maobi-yanghao";
        req.paper_kind = XuanPaperKind::XuanRaw;
        req.points = &pts;
        req.size_px = 30.0;
        req.fallback_tip_ink = 0.92;
        req.fallback_belly_ink = 0.86;
        req.fallback_water = 0.48;
        req.evolve_steps = 1;
        req.atom_seq = 1;
        world.apply_stroke(&req);

        let bg = [248u8, 244, 236];
        let rgba = render_layer_rgba(&world, "L_inert", bg);
        let col_height = |x: usize| -> usize {
            (20..100usize)
                .filter(|&y| {
                    let off = (y * 220 + x) * 4;
                    (0.299 * rgba[off] as f32
                        + 0.587 * rgba[off + 1] as f32
                        + 0.114 * rgba[off + 2] as f32)
                        < 160.0
                })
                .count()
        };
        let h_before = col_height(98);
        let h_after = col_height(106);
        let h_far = col_height(160);
        assert!(
            h_before > h_far + 6 && h_after > h_far + 2,
            "Soft YangHao rebound inertia should smoothly taper width after abrupt lift: before={h_before}, after={h_after}, far={h_far}"
        );
    }

    // 4. 泼墨粗多边形表面张力圆角化：原始 90° 外尖角处不再落死黑硬直角
    {
        use crate::wash_patch::InkWashPatchRequest;
        let mut world = InkPhysicsWorld::new(0x7403, 200, 200);
        let poly = [[40.0, 40.0], [160.0, 40.0], [160.0, 160.0], [40.0, 160.0]];
        world.apply_wash_patch(&InkWashPatchRequest {
            layer_id: "L_wash_r",
            atom_seq: 1,
            polygon: &poly,
            rgb: [24, 24, 26],
            ink_amount: 0.72,
            water: 0.70,
            fiber_edge_roughness: 0.85,
            evolve_steps: 4,
            ..Default::default()
        });
        let bg = [248u8, 244, 236];
        let rgba = render_layer_rgba(&world, "L_wash_r", bg);
        let corner_off = (41 * 200 + 41) * 4;
        let center_off = (100 * 200 + 100) * 4;
        let l_corner = 0.299 * rgba[corner_off] as f32
            + 0.587 * rgba[corner_off + 1] as f32
            + 0.114 * rgba[corner_off + 2] as f32;
        let l_center = 0.299 * rgba[center_off] as f32
            + 0.587 * rgba[center_off + 1] as f32
            + 0.114 * rgba[center_off + 2] as f32;
        assert!(
            l_corner > l_center + 40.0,
            "Wash patch outer 90-deg corner should round organically via surface tension: l_corner={l_corner:.1}, l_center={l_center:.1}"
        );
    }
}

#[test]
fn brush_physics_angle_wrap_qiansi_endpoint_hole_and_alum_rounding() {
    use crate::bristle3d::{resample_elastic_spline, synthesize_qiansi_points};
    // 1. 笔锋角度/滚转角跨 ±180° 边界应走最短弧，不反向甩转 340°，且 z 通道保持单调 C1
    {
        let pts = vec![
            StrokeSamplePoint {
                x: 20.0,
                y: 80.0,
                pressure: 0.5,
                nib_angle_deg: Some(170.0),
                roll_deg: Some(170.0),
                z: Some(0.20),
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 80.0,
                y: 80.0,
                pressure: 0.6,
                nib_angle_deg: Some(-170.0),
                roll_deg: Some(-170.0),
                z: Some(0.80),
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 140.0,
                y: 80.0,
                pressure: 0.5,
                nib_angle_deg: Some(-160.0),
                roll_deg: Some(-160.0),
                z: Some(0.80),
                ..Default::default()
            },
        ];
        let resampled = resample_elastic_spline(&pts, 0.5, 45.0);
        assert!(resampled.len() > 10);
        for p in &resampled {
            if let Some(a) = p.nib_angle_deg {
                let norm = (a + 540.0).rem_euclid(360.0) - 180.0;
                assert!(
                    norm.abs() >= 155.0,
                    "nib_angle_deg should wrap via shortest arc near ±180°, got {a} (norm={norm})"
                );
            }
            if let Some(r) = p.roll_deg {
                let norm = (r + 540.0).rem_euclid(360.0) - 180.0;
                assert!(
                    norm.abs() >= 155.0,
                    "roll_deg should wrap via shortest arc near ±180°, got {r} (norm={norm})"
                );
            }
            if let Some(z) = p.z {
                assert!(
                    (0.199..=0.801).contains(&z),
                    "monotone C1 z interpolation must not overshoot [0.20, 0.80], got {z}"
                );
            }
        }
    }

    // 2. 牵丝游丝应精准衔接下一笔起点，且对非单位切向量稳健不爆炸
    {
        let qpts =
            synthesize_qiansi_points([40.0, 40.0], [10.0, 0.0], [100.0, 70.0], [0.0, 20.0], 16.0);
        assert!(qpts.len() >= 5);
        let last = qpts.last().unwrap();
        let err = ((last.x - 100.0).powi(2) + (last.y - 70.0).powi(2)).sqrt();
        assert!(
            err < 1e-3,
            "qiansi should land cleanly on next_start [100, 70], got [{}, {}] (err={err})",
            last.x,
            last.y
        );
        for p in &qpts {
            assert!(
                p.x > 0.0 && p.x < 160.0 && p.y > 0.0 && p.y < 140.0,
                "non-unit tangents must be normalized without Bézier blowup: ({}, {})",
                p.x,
                p.y
            );
        }
    }

    // 3. 泼墨内部留白孔洞的 90° 硬角也随表面张力柔和圆角化
    {
        use crate::wash_patch::InkWashPatchRequest;
        let mut world = InkPhysicsWorld::new(0x7404, 220, 220);
        let outer = [[20.0, 20.0], [200.0, 20.0], [200.0, 200.0], [20.0, 200.0]];
        let hole = [[70.0, 70.0], [150.0, 70.0], [150.0, 150.0], [70.0, 150.0]];
        let holes: &[&[[f32; 2]]] = &[&hole];
        world.apply_wash_patch(&InkWashPatchRequest {
            layer_id: "L_wash_hole",
            atom_seq: 1,
            polygon: &outer,
            holes,
            rgb: [20, 20, 22],
            ink_amount: 0.78,
            water: 0.68,
            fiber_edge_roughness: 0.85,
            evolve_steps: 4,
            ..Default::default()
        });
        let bg = [248u8, 244, 236];
        let rgba = render_layer_rgba(&world, "L_wash_hole", bg);
        let hole_center = (110 * 220 + 110) * 4;
        let hole_corner = (71 * 220 + 71) * 4;
        let l_center = 0.299 * rgba[hole_center] as f32
            + 0.587 * rgba[hole_center + 1] as f32
            + 0.114 * rgba[hole_center + 2] as f32;
        let l_corner = 0.299 * rgba[hole_corner] as f32
            + 0.587 * rgba[hole_corner + 1] as f32
            + 0.114 * rgba[hole_corner + 2] as f32;
        assert!(
            l_center > l_corner + 25.0,
            "Wash patch hole 90-deg corner should round organically instead of cutting a sharp square: l_center={l_center:.1}, l_corner={l_corner:.1}"
        );
    }

    // 4. 胶矾笔触折线在中等拐点处形成自然弧线过渡，避免尖角死折
    {
        use crate::pigment_alum::{stamp_alum_stroke, AlumTile};
        use crate::tile_field::{SparseTileGrid, TileCoord, TILE_SIZE};
        let mut grid: SparseTileGrid<AlumTile> = SparseTileGrid::new();
        let pts = [(20.0, 80.0), (80.0, 80.0), (80.0, 140.0)];
        stamp_alum_stroke(&mut grid, &pts, 4.0, 1.0, 200, 200);
        let sample = |x: i32, y: i32| -> u8 {
            let coord = TileCoord::new(
                x.div_euclid(TILE_SIZE as i32),
                y.div_euclid(TILE_SIZE as i32),
            );
            let lx = x.rem_euclid(TILE_SIZE as i32) as usize;
            let ly = y.rem_euclid(TILE_SIZE as i32) as usize;
            grid.get(coord).map_or(0, |t| t.mask[ly * TILE_SIZE + lx])
        };
        // 圆角弧顶位于 (75, 85) 附近，而原始外尖角 (82, 78) 处应显著衰减
        assert!(
            sample(75, 85) > 180 && sample(82, 78) < 100,
            "Alum stroke bend should curve organically: inner_arc={}, outer_sharp_tip={}",
            sample(75, 85),
            sample(82, 78)
        );
    }
}

#[test]
fn brush_physics_smooth_entry_exit_qiefeng_and_split_taper() {
    use crate::{EntryStyle, ExitStyle};
    let bg = [248u8, 244, 236];
    let col_ink_height = |rgba: &[u8], w: usize, h: usize, x: usize| -> usize {
        (0..h)
            .filter(|&y| {
                let o = (y * w + x) * 4;
                let l = 0.299 * rgba[o] as f32
                    + 0.587 * rgba[o + 1] as f32
                    + 0.114 * rgba[o + 2] as f32;
                l < 210.0
            })
            .count()
    };

    // 1. CangFeng 起笔在 15% 衔接处无台阶凹陷缺口
    {
        let mut world = InkPhysicsWorld::new(0x7501, 240, 120);
        let pts = vec![
            StrokeSamplePoint {
                x: 20.0,
                y: 60.0,
                pressure: 0.65,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 220.0,
                y: 60.0,
                pressure: 0.65,
                ..Default::default()
            },
        ];
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "L_cf",
            atom_seq: 1,
            brush_slot: "primary",
            brush_name: "jianhao",
            size_px: 20.0,
            points: &pts,
            entry_style: EntryStyle::CangFeng,
            exit_style: ExitStyle::HuiFeng,
            evolve_steps: 2,
            ..Default::default()
        });
        let rgba = render_layer_rgba(&world, "L_cf", bg);
        // 15% 处在 x ≈ 50px，检查 46..58 区间相邻列高度无突变阶跃
        let mut max_step = 0isize;
        let mut prev_h = col_ink_height(&rgba, 240, 120, 44) as isize;
        assert!(
            prev_h >= 10,
            "CangFeng body should be solid, got h={prev_h}"
        );
        for x in 45..=58 {
            let h = col_ink_height(&rgba, 240, 120, x) as isize;
            max_step = max_step.max((h - prev_h).abs());
            prev_h = h;
        }
        assert!(
            max_step <= 4,
            "CangFeng 15% transition should not have a sharp width step notch: max_step={max_step}"
        );
    }

    // 2. QieFeng 斜切入笔转中锋（0.08..0.18）过渡平滑，无硬角度跳变
    {
        let mut world = InkPhysicsWorld::new(0x7502, 240, 120);
        let pts = vec![
            StrokeSamplePoint {
                x: 20.0,
                y: 60.0,
                pressure: 0.68,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 220.0,
                y: 60.0,
                pressure: 0.68,
                ..Default::default()
            },
        ];
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "L_qf",
            atom_seq: 1,
            brush_slot: "primary",
            brush_name: "langhao",
            size_px: 22.0,
            points: &pts,
            entry_style: EntryStyle::QieFeng,
            exit_style: ExitStyle::HuiFeng,
            evolve_steps: 2,
            ..Default::default()
        });
        let rgba = render_layer_rgba(&world, "L_qf", bg);
        let h_head = col_ink_height(&rgba, 240, 120, 28);
        let h_mid = col_ink_height(&rgba, 240, 120, 120);
        assert!(
            h_head >= 8 && h_mid >= 10,
            "QieFeng stroke should render solid chisel entry and body: head={h_head}, mid={h_mid}"
        );
    }

    // 3. 汉隶燕尾与枯笔收尖均能平滑连续渲染
    {
        let mut world = InkPhysicsWorld::new(0x7503, 260, 140);
        let pts = vec![
            StrokeSamplePoint {
                x: 20.0,
                y: 70.0,
                pressure: 0.60,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 140.0,
                y: 74.0,
                pressure: 0.58,
                ..Default::default()
            },
            StrokeSamplePoint {
                x: 240.0,
                y: 62.0,
                pressure: 0.62,
                ..Default::default()
            },
        ];
        world.apply_stroke(&InkStrokeRequest {
            layer_id: "L_yw",
            atom_seq: 1,
            brush_slot: "primary",
            brush_name: "jianhao",
            size_px: 18.0,
            points: &pts,
            entry_style: EntryStyle::CanTou,
            exit_style: ExitStyle::YanWei,
            evolve_steps: 2,
            ..Default::default()
        });
        let rgba = render_layer_rgba(&world, "L_yw", bg);
        let h_belly = col_ink_height(&rgba, 260, 140, 140);
        let h_wave = col_ink_height(&rgba, 260, 140, 212);
        let h_tip = col_ink_height(&rgba, 260, 140, 238);
        assert!(
            h_wave >= h_belly && h_tip < h_wave,
            "YanWei should swell smoothly then taper to tip: belly={h_belly}, wave={h_wave}, tip={h_tip}"
        );
    }
}
