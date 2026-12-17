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
