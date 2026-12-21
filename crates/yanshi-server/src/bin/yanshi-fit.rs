//! `yanshi-fit`：真迹书法图片逆向运笔拟合 CLI（Analysis-by-Synthesis 实验与生产工具）。
//!
//! 用法示例：
//! 1. 拟合真实真迹图片（PNG/JPEG）：
//!    `yanshi-fit --image plate.png --text 永和九年 --script xingshu --layout vertical_rtl --out-json fit.json --out-compare compare.png`
//! 2. 合成带泛黄古纸与朱砂印章的受控真值测试图并立刻验证逆向拟合恢复精度：
//!    `yanshi-fit --synth-specimen /tmp/spec.png --text 永和九年 --script kaishu --synth-master shoujin --synth-brush maobi-langhao --synth-water 0.22 --synth-seal --out-json /tmp/fit.json --out-compare /tmp/cmp.png`

use std::env;
use std::fs;
use std::path::Path;
use std::process;

use yanshi_ink_physics::bristle3d::{
    CornerStyle, EdgeMode, EntryStyle, ExitStyle, StrokeSamplePoint, TipSide,
};
use yanshi_ink_physics::callig_fit::{
    fit_calligraphy_plate, render_fit_comparison_sheet, FitCalligraphyConfig, FittedMaterialParams,
};
use yanshi_ink_physics::callig_fit_ir::{
    apply_agent_constraints, export_plate_ir, validate_plate_ir, AgentConstraints, IrExportMeta,
    PlateIr,
};
use yanshi_ink_physics::hanzi_skeleton::{plan_calligraphy_strokes, PlanCalligraphyStrokesRequest};
use yanshi_ink_physics::tile_field::PixelRect;
use yanshi_ink_physics::xuan_substrate::XuanPaperKind;
use yanshi_ink_physics::{InkPhysicsWorld, InkStrokeRequest};
use yanshi_render::png::{decode_png, encode_png};

struct CliArgs {
    image_path: Option<String>,
    synth_specimen_path: Option<String>,
    text: String,
    script: String,
    layout: String,
    master: Option<String>,
    variant: String,
    work_size: u32,
    passes: usize,
    seed: u64,
    validate_only_ir: Option<String>,
    out_json: Option<String>,
    out_ir: Option<String>,
    validate_ir: bool,
    constraints_path: Option<String>,
    out_residual_dir: Option<String>,
    out_compare: Option<String>,
    synthesize_text: Option<String>,
    out_synth: Option<String>,
    // 受控合成真值参数
    synth_master: Option<String>,
    synth_brush: String,
    synth_water: f32,
    synth_size_scale: f32,
    synth_crispness: f32,
    synth_tip_ink: f32,
    synth_seal: bool,
}

fn print_usage() {
    eprintln!(
        "yanshi-fit - 真迹图片逆向运笔拟合工具\n\
         用法:\n\
           yanshi-fit --image <png|jpg> --text <释文> [选项]\n\
           yanshi-fit --synth-specimen <out.png> --text <释文> [合成选项] [拟合选项]\n\
         \n\
         拟合选项:\n\
           --script <kaishu|xingshu|caoshu|lishu|zhuanshu>   书体（默认 xingshu）\n\
           --layout <vertical_rtl|horizontal_ltr|single_char> 排版（默认 vertical_rtl）\n\
           --master <name>                                   可选名家先验（留空则纯图像反演）\n\
           --variant <auto|traditional|simplified>           繁简模式（默认 auto）\n\
           --work-size <px>                                  拟合工作分辨率（默认 128）\n\
           --passes <n>                                      内环逐笔迭代轮数（默认 3）\n\
           --seed <u64>                                      随机种子（默认 2026）\n\
           --out-json <path>                                 导出完整 6-DoF 轨迹与 DNA JSON\n\
           --out-compare <path>                              导出 4 列视觉对比 PNG\n\
           --synthesize-text <未见新字>                       用反演 DNA + 收割偏旁即时生成未见新字\n\
           --out-synth <path>                                导出未见新字宣纸物理渲染 PNG\n\
         \n\
         受控合成真值选项（配合 --synth-specimen）:\n\
           --synth-master <name>                             合成真值名家风格（如 shoujin / wangduo）\n\
           --synth-brush <maobi-langhao|maobi-jianhao|maobi-yanghao> 真值笔类\n\
           --synth-water <0.05..0.95>                        真值含水量（默认 0.42）\n\
           --synth-size-scale <0.6..1.5>                     真值笔粗倍率（默认 1.0）\n\
           --synth-crispness <0.0..1.0>                      真值锁边锐度（默认 0.35）\n\
           --synth-tip-ink <0.3..1.0>                        真值笔锋墨浓（默认 0.92）\n\
           --synth-seal                                      在页边叠加朱砂印章测试自动剔除"
    );
}

fn parse_args() -> CliArgs {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        print_usage();
        process::exit(0);
    }

    let mut cli = CliArgs {
        image_path: None,
        synth_specimen_path: None,
        text: String::new(),
        script: "xingshu".into(),
        layout: "vertical_rtl".into(),
        master: None,
        variant: "auto".into(),
        work_size: 128,
        passes: 3,
        seed: 2026,
        validate_only_ir: None,
        out_json: None,
        out_ir: None,
        validate_ir: false,
        constraints_path: None,
        out_residual_dir: None,
        out_compare: None,
        synthesize_text: None,
        out_synth: None,
        synth_master: None,
        synth_brush: "maobi-jianhao".into(),
        synth_water: 0.42,
        synth_size_scale: 1.0,
        synth_crispness: 0.35,
        synth_tip_ink: 0.92,
        synth_seal: false,
    };

    let mut i = 0;
    if let Some(first) = args.first().map(String::as_str) {
        match first {
            "fit-plate" => {
                cli.work_size = 256;
                i = 1;
            }
            "fit-single" => {
                cli.work_size = 256;
                cli.layout = "single_char".into();
                i = 1;
            }
            "validate" => {
                i = 1;
            }
            _ => {}
        }
    }
    while i < args.len() {
        let k = args[i].as_str();
        let next = |idx: &mut usize| -> String {
            *idx += 1;
            args.get(*idx).cloned().unwrap_or_else(|| {
                eprintln!("缺少参数值: {k}");
                process::exit(2);
            })
        };
        match k {
            "--image" => cli.image_path = Some(next(&mut i)),
            "--synth-specimen" => cli.synth_specimen_path = Some(next(&mut i)),
            "--text" => cli.text = next(&mut i),
            "--script" => cli.script = next(&mut i),
            "--layout" => cli.layout = next(&mut i),
            "--master" => cli.master = Some(next(&mut i)),
            "--variant" => cli.variant = next(&mut i),
            "--work-size" => cli.work_size = next(&mut i).parse().unwrap_or(128),
            "--passes" => cli.passes = next(&mut i).parse().unwrap_or(3),
            "--seed" => cli.seed = next(&mut i).parse().unwrap_or(2026),
            "--char" => cli.text = next(&mut i),
            "--ir" => cli.validate_only_ir = Some(next(&mut i)),
            "--out-json" => cli.out_json = Some(next(&mut i)),
            "--out-ir" => cli.out_ir = Some(next(&mut i)),
            "--validate-ir" => cli.validate_ir = true,
            "--constraints" => cli.constraints_path = Some(next(&mut i)),
            "--out-residual-dir" => cli.out_residual_dir = Some(next(&mut i)),
            "--out-compare" => cli.out_compare = Some(next(&mut i)),
            "--synthesize-text" => cli.synthesize_text = Some(next(&mut i)),
            "--out-synth" => cli.out_synth = Some(next(&mut i)),
            "--synth-master" => cli.synth_master = Some(next(&mut i)),
            "--synth-brush" => cli.synth_brush = next(&mut i),
            "--synth-water" => cli.synth_water = next(&mut i).parse().unwrap_or(0.42),
            "--synth-size-scale" => cli.synth_size_scale = next(&mut i).parse().unwrap_or(1.0),
            "--synth-crispness" => cli.synth_crispness = next(&mut i).parse().unwrap_or(0.35),
            "--synth-tip-ink" => cli.synth_tip_ink = next(&mut i).parse().unwrap_or(0.92),
            "--synth-seal" => cli.synth_seal = true,
            other => {
                eprintln!("未知参数: {other}");
                print_usage();
                process::exit(2);
            }
        }
        i += 1;
    }

    if cli.validate_only_ir.is_none() {
        if cli.text.trim().is_empty() {
            eprintln!("错误：必须提供 --text <释文>");
            process::exit(2);
        }
        if cli.image_path.is_none() && cli.synth_specimen_path.is_none() {
            eprintln!("错误：必须提供 --image <路径> 或 --synth-specimen <路径>");
            process::exit(2);
        }
    }
    cli
}

fn load_image_rgba(path: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    let bytes = fs::read(path).map_err(|e| format!("读取图像失败 {}: {e}", path.display()))?;
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        return decode_png(&bytes).ok_or_else(|| format!("PNG 解码失败: {}", path.display()));
    }
    let dyn_img = image::load_from_memory(&bytes)
        .map_err(|e| format!("图像解码失败 {}: {e}", path.display()))?;
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Ok((w, h, rgba.into_raw()))
}

/// 合成带泛黄宣纸底纹、真实物理渗化墨迹与可选朱砂印章的受控真值图，用于盲测逆向拟合器。
fn synthesize_ground_truth_plate(cli: &CliArgs) -> (u32, u32, Vec<u8>, FittedMaterialParams) {
    let chars: Vec<char> = cli.text.chars().filter(|c| !c.is_whitespace()).collect();
    let n = chars.len().max(1);
    let cell = 220u32;
    let margin = 36u32;
    let (w, h, is_vertical) = if cli.layout == "horizontal_ltr" {
        (margin * 2 + cell * n as u32, margin * 2 + cell, false)
    } else if cli.layout == "single_char" || n == 1 {
        (margin * 2 + cell, margin * 2 + cell, true)
    } else {
        (margin * 2 + cell, margin * 2 + cell * n as u32, true)
    };

    let mut world = InkPhysicsWorld::new(0xF17_5EED, w, h);
    let paper_kind = XuanPaperKind::parse("xuan_raw");
    let evolve_steps = if cli.synth_water < 0.25 {
        0
    } else if cli.synth_water < 0.55 {
        2
    } else {
        5
    };

    let mut atom_seq = 1u64;
    for (idx, ch) in chars.iter().enumerate() {
        let ox = if is_vertical {
            margin as f32
        } else {
            margin as f32 + idx as f32 * cell as f32
        };
        let oy = if is_vertical {
            margin as f32 + idx as f32 * cell as f32
        } else {
            margin as f32
        };

        let plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
            text: ch.to_string(),
            script: cli.script.clone(),
            master: cli.synth_master.clone(),
            canvas_w: cell as f32,
            canvas_h: cell as f32,
            layout_mode: Some("single_char".into()),
            char_size_px: Some(cell as f32 * 0.74),
            script_variant: Some(cli.variant.clone()),
            seed: cli.seed.wrapping_add(idx as u64 * 131),
            ..PlanCalligraphyStrokesRequest::default()
        });

        let Some(pchar) = plan.characters.into_iter().next() else {
            continue;
        };

        for st in &pchar.strokes {
            if st.points.len() < 2 {
                continue;
            }
            let pts: Vec<StrokeSamplePoint> = st
                .points
                .iter()
                .map(|p| StrokeSamplePoint {
                    x: ox + p.x,
                    y: oy + p.y,
                    pressure: p.pressure.clamp(0.05, 1.0),
                    tilt_x: p.tilt_x.clamp(-1.0, 1.0),
                    tilt_y: p.tilt_y.clamp(-1.0, 1.0),
                    width: p.width_scale.map(|wscl| {
                        (st.brush_size_px * cli.synth_size_scale * wscl).clamp(1.5, 80.0)
                    }),
                    width_left: p
                        .width_left
                        .map(|w| (w * cli.synth_size_scale).clamp(0.5, 42.0)),
                    width_right: p
                        .width_right
                        .map(|w| (w * cli.synth_size_scale).clamp(0.5, 42.0)),
                    nib_angle_deg: p.nib_angle_deg,
                    dwell: (p.dwell_ms / 180.0).clamp(0.0, 1.0),
                    time_ms: Some(p.time_ms),
                    dwell_ms: Some(p.dwell_ms),
                    z: None,
                    roll_deg: Some(p.roll_deg),
                    nib_ar: p.nib_ar,
                    tilt_angle_deg: p.tilt_angle_deg,
                })
                .collect();
            let sreq = InkStrokeRequest {
                layer_id: "truth",
                atom_seq,
                brush_name: &cli.synth_brush,
                size_px: (st.brush_size_px * cli.synth_size_scale).clamp(2.0, 80.0),
                points: &pts,
                use_reservoir: false,
                fallback_tip_rgb: [14, 12, 10],
                fallback_belly_rgb: [24, 22, 20],
                fallback_tip_ink: cli.synth_tip_ink.clamp(0.3, 1.0),
                fallback_belly_ink: (cli.synth_tip_ink * 0.80).clamp(0.2, 0.96),
                fallback_water: cli.synth_water.clamp(0.05, 0.95),
                paper_kind,
                evolve_steps,
                entry_style: EntryStyle::parse(Some(&st.entry_style)),
                exit_style: ExitStyle::parse(Some(&st.exit_style)),
                edge_mode: EdgeMode::parse(Some(&st.edge_mode)),
                corner_style: CornerStyle::parse(Some(&st.corner_style)),
                tip_side: TipSide::Auto,
                dry_edge_crispness: cli.synth_crispness.clamp(0.0, 1.0),
                ink_floor_luma: 0.08,
                ..InkStrokeRequest::default()
            };
            world.apply_stroke(&sreq);
            atom_seq += 1;
        }
    }

    // 合成古纸底色（泛黄暖宣 + 轻微纤维噪点）
    let mut base_rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let hash = ((x.wrapping_mul(374761393) ^ y.wrapping_mul(668265263))
                .wrapping_mul(1274126177)
                >> 24) as i32;
            let jitter = (hash % 7) - 3;
            let o = ((y * w + x) * 4) as usize;
            base_rgba[o] = (239 + jitter).clamp(0, 255) as u8;
            base_rgba[o + 1] = (229 + jitter).clamp(0, 255) as u8;
            base_rgba[o + 2] = (206 + jitter).clamp(0, 255) as u8;
            base_rgba[o + 3] = 255;
        }
    }

    let mut rgba = base_rgba.clone();
    if let Some(layer) = world.layer("truth") {
        layer.composite_rect_over_base(
            PixelRect {
                x0: 0,
                y0: 0,
                x1: w as i32,
                y1: h as i32,
            },
            w,
            h,
            &base_rgba,
            &mut rgba,
        );
    }

    // 可选：在右上页边加盖一枚朱砂鉴藏印，验证预处理自动去红印能力
    if cli.synth_seal && w >= 64 && h >= 64 {
        let sx0 = (w - 52).max(4);
        let sy0 = 14u32;
        let sw = 36u32;
        let sh = 36u32;
        for y in sy0..(sy0 + sh).min(h) {
            for x in sx0..(sx0 + sw).min(w) {
                let border = x < sx0 + 3 || x >= sx0 + sw - 3 || y < sy0 + 3 || y >= sy0 + sh - 3;
                let inner_pat =
                    ((x - sx0) % 7 < 3 && (y - sy0) % 9 < 6) || ((x - sx0 + y - sy0) % 11 < 3);
                if border || inner_pat {
                    let o = ((y * w + x) * 4) as usize;
                    rgba[o] = 198;
                    rgba[o + 1] = 44;
                    rgba[o + 2] = 36;
                    rgba[o + 3] = 255;
                }
            }
        }
    }

    let gt = FittedMaterialParams {
        brush_name: cli.synth_brush.clone(),
        paper_kind: "xuan_raw".into(),
        water_load: cli.synth_water,
        dry_edge_crispness: cli.synth_crispness,
        ink_floor_luma: 0.08,
        tip_ink: cli.synth_tip_ink,
        belly_ink: (cli.synth_tip_ink * 0.80).clamp(0.2, 0.96),
        size_scale: cli.synth_size_scale,
    };

    (w, h, rgba, gt)
}

fn main() {
    let cli = parse_args();
    if let Some(ref ir_path) = cli.validate_only_ir {
        let raw = fs::read_to_string(ir_path).unwrap_or_else(|e| {
            eprintln!("读取 IR 文件失败 {ir_path}: {e}");
            process::exit(2);
        });
        let ir: PlateIr = serde_json::from_str(&raw).unwrap_or_else(|e| {
            eprintln!("解析 callig-ir/2.0 JSON 失败: {e}");
            process::exit(2);
        });
        match validate_plate_ir(&ir) {
            Ok(()) => {
                println!(
                    "[OK] callig-ir/2.0 校验通过: {} ({} glyphs)",
                    ir_path,
                    ir.glyphs.len()
                );
                process::exit(0);
            }
            Err(errs) => {
                for e in &errs {
                    eprintln!("[IR ERROR] {e}");
                }
                process::exit(3);
            }
        }
    }

    let (w, h, rgba, ground_truth) = if let Some(ref synth_path) = cli.synth_specimen_path {
        let (w, h, rgba, gt) = synthesize_ground_truth_plate(&cli);
        if let Some(png) = encode_png(w, h, &rgba) {
            if let Err(e) = fs::write(synth_path, png) {
                eprintln!("写入合成真值图失败: {e}");
                process::exit(1);
            }
            println!(
                "[Synth] 已生成受控真值图 {} ({}x{}, brush={}, water={:.2}, size_scale={:.2}, seal={})",
                synth_path, w, h, gt.brush_name, gt.water_load, gt.size_scale, cli.synth_seal
            );
        }
        (w, h, rgba, Some(gt))
    } else {
        let p = cli.image_path.as_ref().unwrap();
        match load_image_rgba(Path::new(p)) {
            Ok((w, h, rgba)) => (w, h, rgba, None),
            Err(e) => {
                eprintln!("{e}");
                process::exit(1);
            }
        }
    };

    let cfg = FitCalligraphyConfig {
        script: cli.script.clone(),
        master_hint: cli.master.clone(),
        layout_mode: cli.layout.clone(),
        script_variant: cli.variant.clone(),
        work_size_px: cli.work_size,
        inner_passes: cli.passes,
        seed: cli.seed,
    };

    let mut res = fit_calligraphy_plate(&rgba, w, h, &cli.text, &cfg);
    if let Some(ref cpath) = cli.constraints_path {
        let raw = fs::read_to_string(cpath).unwrap_or_else(|e| {
            eprintln!("读取约束文件失败 {cpath}: {e}");
            process::exit(2);
        });
        let constraints: AgentConstraints = serde_json::from_str(&raw).unwrap_or_else(|e| {
            eprintln!("解析 agent_constraints.json 失败: {e}");
            process::exit(2);
        });
        let work_per_em = res.work_size_px.max(1) as f32 / 1000.0;
        for ch in &mut res.characters {
            if constraints.glyph_id.is_empty() || constraints.glyph_id.contains(&ch.ch) {
                let rep = apply_agent_constraints(&mut ch.strokes, &constraints, work_per_em);
                println!(
                    "[Constraints] 字[{}]: applied={} frozen={} conflicts={}",
                    ch.ch,
                    rep.applied_count,
                    rep.frozen_strokes.len(),
                    rep.constraint_conflicts.len()
                );
            }
        }
    }

    println!("================ Yanshi 逆向运笔拟合报告 ================");
    println!(
        "释文: {} | 书体: {} | 字数: {} | 工作分辨率: {}x{} | 耗时: {} ms",
        res.text,
        res.script,
        res.characters.len(),
        res.work_size_px,
        res.work_size_px,
        res.elapsed_ms
    );
    println!(
        "预处理: 纸底 RGB={:?} | 碑拓反相={} | 自动剔除朱砂印章像素: {}",
        res.paper_rgb, res.is_rubbing_inverted, res.seal_pixels_removed
    );
    println!(
        "拟合材料: brush={} | water_load={:.3} | size_scale={:.3} | dry_edge_crispness={:.3} | tip_ink={:.3}",
        res.fitted_material.brush_name,
        res.fitted_material.water_load,
        res.fitted_material.size_scale,
        res.fitted_material.dry_edge_crispness,
        res.fitted_material.tip_ink
    );
    if let Some(gt) = &ground_truth {
        println!(
            "真值对照: brush={} ({}) | water_err={:+.3} | size_scale_err={:+.3} | tip_ink_err={:+.3}",
            gt.brush_name,
            if gt.brush_name == res.fitted_material.brush_name {
                "MATCH"
            } else {
                "DIFF"
            },
            res.fitted_material.water_load - gt.water_load,
            res.fitted_material.size_scale - gt.size_scale,
            res.fitted_material.tip_ink - gt.tip_ink
        );
    }
    println!(
        "收敛指标: mean_loss {:.4} -> {:.4} (降幅 {:.1}%) | mean_soft_iou={:.4} | mean_l1={:.4} | outer_evals={} | inner_iters={}",
        res.mean_initial_loss,
        res.mean_final_loss,
        if res.mean_initial_loss > 1e-6 {
            (1.0 - res.mean_final_loss / res.mean_initial_loss) * 100.0
        } else {
            0.0
        },
        res.mean_final_iou,
        res.mean_final_l1,
        res.outer_evaluations,
        res.total_inner_iterations
    );
    for ch in &res.characters {
        println!(
            "  字[{}] ({}) crop=({},{},{}x{}) | loss: {:.4} -> {:.4} -> {:.4} | IoU: {:.3} -> {:.3} | L1: {:.4} -> {:.4} | strokes={} | iters={}",
            ch.ch,
            ch.topology_source,
            ch.crop_box.x,
            ch.crop_box.y,
            ch.crop_box.w,
            ch.crop_box.h,
            ch.warm_start_metrics.total_loss,
            ch.post_material_metrics.total_loss,
            ch.final_metrics.total_loss,
            ch.warm_start_metrics.soft_iou,
            ch.final_metrics.soft_iou,
            ch.warm_start_metrics.l1_fine,
            ch.final_metrics.l1_fine,
            ch.strokes.len(),
            ch.iterations
        );
    }

    println!(
        "反演DNA: 扛肩={:.1}° | 高宽比={:.2} | 中宫={:+.2} | 轴倾={:+.1}° | 提按={:.2} | 横竖比={:.2}/{:.2} | 左右收放={:+.2} | 重心Y={:.2}",
        res.extracted_dna.stroke_metrics.heng_tilt_deg,
        res.extracted_dna.structure.aspect_ratio,
        res.extracted_dna.temperament.palace_tension,
        res.extracted_dna.temperament.axis_slant_deg,
        res.extracted_dna.brushwork.press_lift_amp,
        res.extracted_dna.stroke_metrics.heng_weight,
        res.extracted_dna.stroke_metrics.shu_weight,
        res.extracted_dna.structure.lr_balance,
        res.extracted_dna.temperament.center_of_gravity_y
    );
    println!(
        "偏旁原型库: 收割 {} 个高置信度子字部件原型",
        res.harvested_radicals.len()
    );
    for hr in &res.harvested_radicals {
        println!(
            "  - 来源[{}] slot={} struct={:?} strokes={} tilt={:.1}° ar={:.2} iou={:.3}",
            hr.source_char,
            hr.component_slot,
            hr.structure_kind,
            hr.stroke_kinds.len(),
            hr.mean_heng_tilt_deg,
            hr.aspect_ratio,
            hr.source_iou
        );
    }

    if let (Some(ref synth_text), Some(ref out_synth_path)) = (&cli.synthesize_text, &cli.out_synth)
    {
        let synth_chars: Vec<char> = synth_text.chars().filter(|c| !c.is_whitespace()).collect();
        if !synth_chars.is_empty() {
            let cell = 160u32;
            let margin = 24u32;
            let is_horiz = cli.layout.starts_with("horizontal");
            let (sw, sh) = if is_horiz {
                (
                    margin * 2 + cell * synth_chars.len() as u32,
                    margin * 2 + cell,
                )
            } else {
                (
                    margin * 2 + cell,
                    margin * 2 + cell * synth_chars.len() as u32,
                )
            };
            let paper_kind = XuanPaperKind::parse(&res.fitted_material.paper_kind);
            let evolve_steps = if res.fitted_material.water_load >= 0.45 {
                2
            } else {
                1
            };
            let mut world = InkPhysicsWorld::new(cli.seed.wrapping_add(0x51A7), sw, sh);
            let mut atom_seq = 1u64;
            for (idx, ch) in synth_chars.iter().enumerate() {
                let (ox, oy) = if is_horiz {
                    (margin as f32 + idx as f32 * cell as f32, margin as f32)
                } else {
                    (margin as f32, margin as f32 + idx as f32 * cell as f32)
                };
                let plan = plan_calligraphy_strokes(&PlanCalligraphyStrokesRequest {
                    text: ch.to_string(),
                    script: res.script.clone(),
                    dna_override: Some(res.extracted_dna.clone()),
                    harvested_radicals: res.harvested_radicals.clone(),
                    canvas_w: cell as f32,
                    canvas_h: cell as f32,
                    layout_mode: Some("single_char".into()),
                    char_size_px: Some(cell as f32 * 0.76),
                    script_variant: Some(cli.variant.clone()),
                    seed: cli.seed.wrapping_add(idx as u64 * 173),
                    ..PlanCalligraphyStrokesRequest::default()
                });
                let Some(pchar) = plan.characters.into_iter().next() else {
                    continue;
                };
                for st in &pchar.strokes {
                    if st.points.len() < 2 {
                        continue;
                    }
                    let pts: Vec<StrokeSamplePoint> = st
                        .points
                        .iter()
                        .map(|p| StrokeSamplePoint {
                            x: ox + p.x,
                            y: oy + p.y,
                            pressure: p.pressure.clamp(0.05, 1.0),
                            tilt_x: p.tilt_x.clamp(-1.0, 1.0),
                            tilt_y: p.tilt_y.clamp(-1.0, 1.0),
                            width: p.width_scale.map(|wscl| {
                                (st.brush_size_px * res.fitted_material.size_scale * wscl)
                                    .clamp(1.5, 80.0)
                            }),
                            width_left: p
                                .width_left
                                .map(|w| (w * res.fitted_material.size_scale).clamp(0.5, 42.0)),
                            width_right: p
                                .width_right
                                .map(|w| (w * res.fitted_material.size_scale).clamp(0.5, 42.0)),
                            nib_angle_deg: p.nib_angle_deg.or(res.fitted_nib_angle_deg),
                            dwell: (p.dwell_ms / 180.0).clamp(0.0, 1.0),
                            time_ms: Some(p.time_ms),
                            dwell_ms: Some(p.dwell_ms),
                            z: None,
                            roll_deg: Some(p.roll_deg),
                            nib_ar: p.nib_ar.or(res.fitted_nib_ar),
                            tilt_angle_deg: p.tilt_angle_deg,
                        })
                        .collect();
                    let sreq = InkStrokeRequest {
                        layer_id: "synth",
                        atom_seq,
                        brush_name: &res.fitted_material.brush_name,
                        size_px: (st.brush_size_px * res.fitted_material.size_scale)
                            .clamp(2.0, 80.0),
                        points: &pts,
                        use_reservoir: false,
                        fallback_tip_rgb: [14, 12, 10],
                        fallback_belly_rgb: [24, 22, 20],
                        fallback_tip_ink: res.fitted_material.tip_ink.clamp(0.3, 1.0),
                        fallback_belly_ink: res.fitted_material.belly_ink.clamp(0.2, 0.96),
                        fallback_water: res.fitted_material.water_load.clamp(0.05, 0.95),
                        paper_kind,
                        evolve_steps,
                        entry_style: EntryStyle::parse(Some(&st.entry_style)),
                        exit_style: ExitStyle::parse(Some(&st.exit_style)),
                        edge_mode: EdgeMode::parse(Some(&st.edge_mode)),
                        corner_style: CornerStyle::parse(Some(&st.corner_style)),
                        tip_side: TipSide::Auto,
                        dry_edge_crispness: res.fitted_material.dry_edge_crispness.clamp(0.0, 1.0),
                        ink_floor_luma: res.fitted_material.ink_floor_luma.clamp(0.02, 0.25),
                        ..InkStrokeRequest::default()
                    };
                    world.apply_stroke(&sreq);
                    atom_seq += 1;
                }
            }
            let mut base_rgba = vec![0u8; (sw * sh * 4) as usize];
            for px in base_rgba.chunks_exact_mut(4) {
                px[0] = res.paper_rgb[0].max(210);
                px[1] = res.paper_rgb[1].max(200);
                px[2] = res.paper_rgb[2].max(180);
                px[3] = 255;
            }
            let mut synth_rgba = base_rgba.clone();
            if let Some(layer) = world.layer("synth") {
                layer.composite_rect_over_base(
                    PixelRect {
                        x0: 0,
                        y0: 0,
                        x1: sw as i32,
                        y1: sh as i32,
                    },
                    sw,
                    sh,
                    &base_rgba,
                    &mut synth_rgba,
                );
            }
            if let Some(png) = encode_png(sw, sh, &synth_rgba) {
                if let Err(e) = fs::write(out_synth_path, png) {
                    eprintln!("写入未见新字合成图失败: {e}");
                } else {
                    println!(
                        "[Output] 未见新字迁移渲染图 ({synth_text}) 已保存: {out_synth_path} ({sw}x{sh})"
                    );
                }
            }
        }
    }

    if let Some(ref json_path) = cli.out_json {
        match serde_json::to_string_pretty(&res) {
            Ok(s) => {
                if let Err(e) = fs::write(json_path, s) {
                    eprintln!("写入 JSON 失败: {e}");
                } else {
                    println!("[Output] 6-DoF 轨迹 + DNA JSON 已保存: {json_path}");
                }
            }
            Err(e) => eprintln!("序列化 JSON 失败: {e}"),
        }
    }

    if cli.out_ir.is_some() || cli.validate_ir || cli.out_residual_dir.is_some() {
        let meta = IrExportMeta {
            plate_id: cli
                .image_path
                .as_deref()
                .or(cli.synth_specimen_path.as_deref())
                .and_then(|s| Path::new(s).file_stem().and_then(|x| x.to_str()))
                .unwrap_or("plate_0")
                .to_string(),
            image_path: cli
                .image_path
                .clone()
                .or_else(|| cli.synth_specimen_path.clone())
                .unwrap_or_default(),
            image_width: w,
            image_height: h,
            layout_mode: cli.layout.clone(),
            script_variant: cli.variant.clone(),
            master_id: cli.master.clone(),
            seed: cli.seed,
            ..IrExportMeta::default()
        };
        let (ir, residuals) = export_plate_ir(&res, &meta);
        if cli.validate_ir {
            if let Err(errs) = validate_plate_ir(&ir) {
                for e in &errs {
                    eprintln!("[IR VALIDATION ERROR] {e}");
                }
                process::exit(3);
            }
            println!("[OK] callig-ir/2.0 自检通过 ({} glyphs)", ir.glyphs.len());
        }
        if let Some(ref ir_path) = cli.out_ir {
            if let Ok(s) = serde_json::to_string_pretty(&ir) {
                if let Err(e) = fs::write(ir_path, s) {
                    eprintln!("写入 callig-ir/2.0 失败: {e}");
                } else {
                    println!("[Output] callig-ir/2.0 已保存: {ir_path}");
                }
            }
        }
        if let Some(ref rdir) = cli.out_residual_dir {
            let _ = fs::create_dir_all(rdir);
            for (idx, r) in residuals.iter().enumerate() {
                let rpath = Path::new(rdir).join(format!("glyph_{idx}_residual.json"));
                if let Ok(s) = serde_json::to_string_pretty(r) {
                    let _ = fs::write(rpath, s);
                }
            }
            println!(
                "[Output] 残差热点包已保存: {rdir} ({} files)",
                residuals.len()
            );
        }
    }

    if let Some(ref cmp_path) = cli.out_compare {
        let (cw, ch, cmp_rgba) = render_fit_comparison_sheet(&res);
        if let Some(png) = encode_png(cw, ch, &cmp_rgba) {
            if let Err(e) = fs::write(cmp_path, png) {
                eprintln!("写入对比图失败: {e}");
            } else {
                println!(
                    "[Output] 四列对比图 [原图|热启动|最终拟合|误差热力图] 已保存: {cmp_path} ({cw}x{ch})"
                );
            }
        }
    }
}
