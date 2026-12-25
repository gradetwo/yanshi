//! 牵引线条与写意原语样张渲染（亲验口径）：
//! `cargo run --release -p yanshi-ink-physics --example leash_sample -- <out_dir>`
//! 输出 leash-lines.ppm（藏锋/露锋/中锋/侧锋/转折/飞白六行）与 xieyi-idioms.ppm
//! （之字铺山/披麻皴/点苔/竹叶/梅花），并打印每笔墨量回执。

use std::f32::consts::{FRAC_PI_2, PI};
use std::io::Write;
use yanshi_ink_physics::spectral_engine::{
    InkIdiomSpec, LeashBrushConfig, LeashStrokeSample, SpectralInkWorld, TileSlotSpec,
};
use yanshi_ink_physics::xuan_substrate::XuanPaperKind;

fn write_ppm(path: &str, w: u32, h: u32, rgba: &[u8]) {
    let mut f = std::fs::File::create(path).unwrap();
    write!(f, "P6\n{w} {h}\n255\n").unwrap();
    for px in rgba.chunks_exact(4) {
        f.write_all(&px[..3]).unwrap();
    }
    println!("wrote {path} {w}x{h}");
}

#[allow(clippy::too_many_arguments)]
fn line(
    x0: f32,
    y: f32,
    x1: f32,
    n: usize,
    p0: f32,
    p1: f32,
    alt: f32,
    az: [f32; 2],
    dt: f32,
) -> Vec<LeashStrokeSample> {
    (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            LeashStrokeSample {
                x_mm: x0 + (x1 - x0) * t,
                y_mm: y,
                pressure: p0 + (p1 - p0) * t,
                altitude_rad: alt,
                azimuth: az,
                dt_s: dt,
            }
        })
        .collect()
}

fn main() {
    let out_dir = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    // ---- 样张一：六行线条 ----
    let (w, h, wmm) = (1600u32, 1500u32, 320.0f32);
    let mut world = SpectralInkWorld::new(42, w, h, wmm, XuanPaperKind::XuanSemi);
    world.enable_crisp_dual_layer_deposition();
    let sumi = TileSlotSpec::from_pigment_name("sumi");
    let base = LeashBrushConfig::default();

    // 1 藏锋：慢入笔、压力渐增、收笔不提
    let mut s = line(
        30.0,
        35.0,
        290.0,
        160,
        0.15,
        0.85,
        FRAC_PI_2,
        [0.0, -1.0],
        0.016,
    );
    for (i, p) in s.iter_mut().enumerate() {
        if i > 130 {
            p.pressure = 0.85;
        }
    }
    println!(
        "cangfeng stamps={}",
        world
            .apply_leash_teardrop_stroke_reported(&s, base, sumi, 0, 0.01, false)
            .stamp_count
    );

    // 2 露锋：尖入（entry_bluntness=0）、快行、收笔提至零
    let s = line(
        30.0,
        75.0,
        290.0,
        90,
        0.8,
        0.0,
        FRAC_PI_2,
        [0.0, -1.0],
        0.008,
    );
    let cfg = LeashBrushConfig {
        entry_bluntness: 0.0,
        ..base
    };
    println!(
        "lufeng stamps={}",
        world
            .apply_leash_teardrop_stroke_reported(&s, cfg, sumi, 0, 0.01, false)
            .stamp_count
    );

    // 3 中锋：直立匀压
    let s = line(
        30.0,
        115.0,
        290.0,
        140,
        0.7,
        0.7,
        FRAC_PI_2,
        [0.0, -1.0],
        0.012,
    );
    let rep = world.apply_leash_teardrop_stroke_reported(&s, base, sumi, 0, 0.01, false);
    println!(
        "zhongfeng stamps={} final_load={:.3} exhausted={}",
        rep.stamp_count, rep.final_load, rep.ink_exhausted
    );

    // 4 侧锋：卧笔
    let s = line(30.0, 155.0, 290.0, 140, 0.7, 0.7, 0.45, [0.0, -1.0], 0.012);
    println!(
        "cefeng stamps={}",
        world
            .apply_leash_teardrop_stroke_reported(&s, base, sumi, 0, 0.01, false)
            .stamp_count
    );

    // 5 转折：横折竖，折角顿挫
    let mut s = line(
        30.0,
        195.0,
        170.0,
        80,
        0.75,
        0.75,
        FRAC_PI_2,
        [0.0, -1.0],
        0.012,
    );
    for i in 1..=60 {
        let t = i as f32 / 60.0;
        s.push(LeashStrokeSample {
            x_mm: 170.0,
            y_mm: 195.0 + 55.0 * t,
            pressure: 0.75,
            altitude_rad: FRAC_PI_2,
            azimuth: [0.0, -1.0],
            dt_s: 0.012,
        });
    }
    println!(
        "zhe stamps={}",
        world
            .apply_leash_teardrop_stroke_reported(&s, base, sumi, 0, 0.01, false)
            .stamp_count
    );

    // 6 飞白：低墨量、高纸纹、疾扫
    let cfg = LeashBrushConfig {
        initial_load: 0.22,
        paper_grain: 0.9,
        paper_friction: 0.8,
        ..base
    };
    let s = line(30.0, 275.0, 290.0, 70, 0.65, 0.4, 0.7, [0.0, -1.0], 0.006);
    println!(
        "feibai stamps={}",
        world
            .apply_leash_teardrop_stroke_reported(&s, cfg, sumi, 0, 0.01, false)
            .stamp_count
    );

    world.step_fluid(30, 0.01, true);
    let rgba = world.render_rect_srgb_rgba8(0, 0, w, h);
    write_ppm(&format!("{out_dir}/leash-lines.ppm"), w, h, &rgba);

    // ---- 样张二：写意原语组合 ----
    let (w2, h2, wmm2) = (1600u32, 1200u32, 320.0f32);
    let mut world = SpectralInkWorld::new(7, w2, h2, wmm2, XuanPaperKind::XuanRaw);
    world.enable_crisp_dual_layer_deposition();
    let ridge = vec![
        [20.0, 150.0],
        [90.0, 70.0],
        [160.0, 45.0],
        [230.0, 80.0],
        [300.0, 140.0],
    ];
    let r = world.apply_ink_idiom(
        &InkIdiomSpec::MountainZigzagWash {
            ridge_mm: ridge.clone(),
            slope_depth_mm: 90.0,
            brush_width_mm: 16.0,
            initial_load: 0.9,
            pigment: "sumi".into(),
            seed: 11,
        },
        0,
        0.01,
        false,
    );
    println!(
        "mountain strokes={} stamps={}",
        r.stroke_count, r.total_stamps
    );
    let r = world.apply_ink_idiom(
        &InkIdiomSpec::PimaCun {
            ridge_mm: ridge,
            slope_angle_rad: PI / 2.6,
            stroke_length_mm: 42.0,
            count: 46,
            brush_width_mm: 5.0,
            pigment: "sumi".into(),
            seed: 23,
        },
        0,
        0.01,
        false,
    );
    println!("pima strokes={} stamps={}", r.stroke_count, r.total_stamps);
    let centers: Vec<[f32; 2]> = (0..14)
        .map(|i| [50.0 + (i as f32) * 17.0, 120.0 + ((i * 37) % 50) as f32])
        .collect();
    let r = world.apply_ink_idiom(
        &InkIdiomSpec::MossDots {
            centers_mm: centers,
            radius_mm: 4.0,
            pigment: "sumi".into(),
            seed: 5,
        },
        0,
        0.01,
        false,
    );
    println!("moss strokes={} stamps={}", r.stroke_count, r.total_stamps);
    for i in 0..5 {
        let r = world.apply_ink_idiom(
            &InkIdiomSpec::BambooLeaf {
                base_mm: [255.0, 205.0],
                angle_rad: -0.5 - 0.28 * i as f32,
                length_mm: 46.0,
                max_width_mm: 7.0,
                droop: 0.4,
                pigment: "sumi".into(),
                seed: 31 + i,
            },
            0,
            0.01,
            false,
        );
        println!(
            "bamboo{i} strokes={} stamps={}",
            r.stroke_count, r.total_stamps
        );
    }
    for (cx, cy, rad) in [(60.0, 200.0, 15.0), (95.0, 218.0, 11.0)] {
        let r = world.apply_ink_idiom(
            &InkIdiomSpec::PlumBlossom {
                center_mm: [cx, cy],
                radius_mm: rad,
                rotation_rad: 0.4,
                petal_pigment: "sumi".into(),
                stamen_pigment: "sumi".into(),
                seed: 17,
            },
            0,
            0.01,
            false,
        );
        println!("plum strokes={} stamps={}", r.stroke_count, r.total_stamps);
    }
    world.step_fluid(40, 0.01, true);
    let rgba = world.render_rect_srgb_rgba8(0, 0, w2, h2);
    write_ppm(&format!("{out_dir}/xieyi-idioms.ppm"), w2, h2, &rgba);

    render_composition(&out_dir);
}

/// 整幅组合图：经 plan_xieyi_strokes 规划器路径（墨阶 dan 淡墨山 + 披麻 + 点苔 + 竹叶 + 朱红梅花），
/// 与 Agent 实际调用口径一致，逐笔 apply_stroke_leash 后按透明增量合成到宣纸底。
fn render_composition(out_dir: &str) {
    use yanshi_ink_physics::bristle3d::StrokeSamplePoint;
    use yanshi_ink_physics::xieyi_planner::{plan_xieyi_strokes, PlanXieyiStrokesRequest};
    use yanshi_ink_physics::{InkPhysicsWorld, InkStrokeRequest};

    let (w, h) = (900u32, 1200u32);
    let mut canvas: Vec<[f32; 3]> = vec![[0.93, 0.915, 0.875]; (w * h) as usize];
    let mut world = InkPhysicsWorld::new(2026, w, h);
    let scenes: [(&str, [f32; 4], Option<&str>); 6] = [
        (
            "mountain_zigzag_wash",
            [50.0, 40.0, 800.0, 430.0],
            Some("dan"),
        ),
        ("pima_cun", [50.0, 40.0, 800.0, 430.0], Some("zhong")),
        ("moss_dots", [50.0, 330.0, 800.0, 260.0], None),
        ("bamboo_leaf", [80.0, 640.0, 420.0, 220.0], None),
        ("plum_blossom", [520.0, 660.0, 330.0, 330.0], None),
        ("plum_blossom", [180.0, 880.0, 200.0, 200.0], None),
    ];
    for (subject, bbox, tier) in scenes {
        let plan = plan_xieyi_strokes(&PlanXieyiStrokesRequest {
            subject: subject.to_string(),
            layer_id: Some("ink_main".to_string()),
            bbox: Some(bbox),
            style: None,
            density: Some(1.0),
            scale: Some(1.0),
            ink_color: Some("#232120".to_string()),
            seed: Some(2026),
            head_pos: None,
            spine_curve: None,
            ink_tone_tier: tier.map(str::to_string),
        });
        println!("composition {subject} strokes={}", plan.total_strokes);
        for st in &plan.strokes {
            let args = &st.brush_stroke_args;
            let pts: Vec<StrokeSamplePoint> = args["points"]
                .as_array()
                .expect("points")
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
                serde_json::from_value(args["leash_cfg"].clone()).expect("leash_cfg");
            let hex = args["color"].as_str().unwrap_or("#232120");
            let rgb = [
                u8::from_str_radix(&hex[1..3], 16).unwrap_or(35),
                u8::from_str_radix(&hex[3..5], 16).unwrap_or(33),
                u8::from_str_radix(&hex[5..7], 16).unwrap_or(32),
            ];
            let tone_op = match args["ink_tone"].as_str().unwrap_or("nong") {
                "dan" => 0.35,
                "zhong" => 0.62,
                "jiao" => 0.95,
                _ => 0.85,
            };
            let mut req = InkStrokeRequest {
                layer_id: "ink_main",
                brush_name: "maobi-yanghao",
                size_px: args["size"].as_f64().unwrap_or(24.0) as f32,
                points: &pts,
                ..Default::default()
            };
            req.fallback_tip_rgb = rgb;
            req.fallback_tip_ink = tone_op;
            req.fallback_belly_ink = tone_op;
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
                    if !(0..w as i32).contains(&cx) || !(0..h as i32).contains(&cy) {
                        continue;
                    }
                    let i = (dy * dr.width() + dx) * 4;
                    let a = rgba[i + 3] as f32 / 255.0;
                    if a <= 0.0 {
                        continue;
                    }
                    // 透明增量 rgb 为光学编码而非直色，合成用规划器给定的目标色 + 增量 alpha
                    let px = &mut canvas[(cy as u32 * w + cx as u32) as usize];
                    for c in 0..3 {
                        px[c] = px[c] * (1.0 - a) + (rgb[c] as f32 / 255.0) * a;
                    }
                }
            }
        }
    }
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for px in &canvas {
        for v in px {
            rgba.push((v.clamp(0.0, 1.0) * 255.0) as u8);
        }
        rgba.push(255);
    }
    write_ppm(&format!("{out_dir}/composition.ppm"), w, h, &rgba);
}
