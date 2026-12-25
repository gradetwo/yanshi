//! `yanshi-fit`：真迹书法逆向运笔拟合、Agent 闭环精修、未见字风格迁移与多版聚合 CLI。
//!
//! 子命令：
//! - `fit-plate`  : 整版/多字真迹拟合，支持 `--request` / `--crop-manifest` / `--out-dir` / `--evidence-level` / `--profile`
//! - `fit-single` : 单字真迹拟合（默认 `layout = single_char`）
//! - `refine`     : 读取 `fit_state.bin` + `agent_constraints.json`，执行拓扑编辑与局部 ROI 物理精修并输出 `delta.json` 与新状态
//! - `style-fit`  : 未见新字 5 项能量多起点风格迁移求解，输出 `kind = "style_fit"` / `accepted = null` IR 与预览图
//! - `harvest`    : 多份 `PlateIr` 稳健聚合为 `StylePackIr`（加权中位数/MAD/离群剔除/`N_eff`/`RadicalPrototypeV2`）
//! - `batch`      : 读取 JSONL 任务清单批量拟合，支持 `--resume` 断点续跑与单任务失败隔离
//! - `validate`   : 校验 `callig-ir/2.0` JSON 完整性与重放一致性

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use yanshi_ink_physics::bristle3d::{
    CornerStyle, EdgeMode, EntryStyle, ExitStyle, StrokeSamplePoint, TipSide,
};
use yanshi_ink_physics::callig_fit::{
    fit_calligraphy_plate_with_manifest, render_fit_comparison_sheet, FitCalligraphyConfig,
    FitPlateResult, FittedCharResult, FittedMaterialParams,
};
use yanshi_ink_physics::callig_fit_ir::{
    export_glyph_ir_and_residual, export_plate_ir, sha256_hex, validate_plate_ir, AgentConstraints,
    CropManifest, FitTimingStats, IrExportMeta, MaterialIr, PlateIr, PlateStatsIr, ResidualReport,
    CALLIG_IR_VERSION,
};
use yanshi_ink_physics::callig_fit_refine::{
    crop_zoom_rgba, decode_fit_state_bytes, encode_fit_state_bytes, refine_glyph_roi,
    render_diff_heatmap_rgba, render_gray_ink_rgba, render_stroke_overlay_rgba, DeltaReport,
    FitGlyphState, FitState, GlyphDeltaEntry, FIT_STATE_VERSION,
};
use yanshi_ink_physics::callig_fit_style::{
    aggregate_plates_to_style_pack, style_fit, StyleFitRequest, StylePackIr,
};
use yanshi_ink_physics::hanzi_skeleton::{
    normalize_script_name, plan_calligraphy_strokes, PlanCalligraphyStrokesRequest,
};
use yanshi_ink_physics::tile_field::PixelRect;
use yanshi_ink_physics::xuan_substrate::XuanPaperKind;
use yanshi_ink_physics::{InkPhysicsWorld, InkStrokeRequest};
use yanshi_render::png::{decode_png, encode_png};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct FitPlateRequestFile {
    #[serde(default)]
    plate_id: Option<String>,
    #[serde(default)]
    image: Option<String>,
    #[serde(default)]
    image_path: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    script: Option<String>,
    #[serde(default)]
    layout: Option<String>,
    #[serde(default)]
    layout_mode: Option<String>,
    #[serde(default)]
    master: Option<String>,
    #[serde(default)]
    master_id: Option<String>,
    #[serde(default)]
    work_id: Option<String>,
    #[serde(default)]
    provenance_grade: Option<String>,
    #[serde(default)]
    variant: Option<String>,
    #[serde(default)]
    script_variant: Option<String>,
    #[serde(default)]
    work_size_px: Option<u32>,
    #[serde(default)]
    passes: Option<usize>,
    #[serde(default)]
    seed: Option<u64>,
    #[serde(default)]
    crop_manifest: Option<String>,
    #[serde(default)]
    evidence_level: Option<String>,
    #[serde(default)]
    constraints: Option<String>,
    #[serde(default)]
    weight_map: Option<String>,
    #[serde(default)]
    weight_map_path: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct BatchJobLine {
    #[serde(default)]
    job_id: Option<String>,
    #[serde(flatten)]
    req: FitPlateRequestFile,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Subcommand {
    FitPlate,
    FitSingle,
    Refine,
    StyleFit,
    Harvest,
    Batch,
    Validate,
    Benchmark,
}

struct CliArgs {
    subcommand: Subcommand,
    request_path: Option<String>,
    image_path: Option<String>,
    synth_specimen_path: Option<String>,
    text: String,
    script: String,
    layout: String,
    master: Option<String>,
    work_id: Option<String>,
    plate_id: Option<String>,
    provenance_grade: String,
    variant: String,
    work_size: u32,
    passes: usize,
    seed: u64,
    jobs: Option<usize>,
    crop_manifest_path: Option<String>,
    evidence_level: String,
    out_dir: Option<String>,
    out_json: Option<String>,
    out_ir: Option<String>,
    validate_ir: bool,
    validate_only_ir: Option<String>,
    state_path: Option<String>,
    constraints_path: Option<String>,
    weight_map_path: Option<String>,
    max_local_steps: usize,
    out_residual_dir: Option<String>,
    out_compare: Option<String>,
    profile_path: Option<String>,
    // style-fit
    style_pack_path: Option<String>,
    num_candidates: usize,
    style_strength: Option<f32>,
    // harvest
    harvest_inputs: Vec<String>,
    harvest_in_dir: Option<String>,
    harvest_out: Option<String>,
    style_id: String,
    // batch
    manifest_path: Option<String>,
    out_root: Option<String>,
    resume: bool,
    // legacy synthesize
    synthesize_text: Option<String>,
    out_synth: Option<String>,
    // synth-specimen
    synth_master: Option<String>,
    synth_brush: String,
    synth_water: f32,
    synth_size_scale: f32,
    synth_crispness: f32,
    synth_tip_ink: f32,
    synth_seal: bool,
    bench_scripts: Vec<String>,
    bench_work_sizes: Vec<u32>,
}

fn print_usage() {
    eprintln!(
        "yanshi-fit - 真迹逆向拟合、Agent 精修、未见字风格迁移与多版聚合 CLI\n\
         子命令:\n\
           yanshi-fit fit-plate  --image <img|png> --text <释文> --out-dir <dir> [选项]\n\
           yanshi-fit fit-plate  --request <req.json> --out-dir <dir> [选项]\n\
           yanshi-fit fit-single --image <img|png> --text <单字> --out-dir <dir> [选项]\n\
           yanshi-fit refine     --state <fit_state.bin> --constraints <agent_constraints.json> --out-dir <dir>\n\
           yanshi-fit refine     --state <fit_state.bin> --request <agent_constraints.json> --out-dir <dir>\n\
           yanshi-fit style-fit  --request <style_req.json> --out-dir <dir>\n\
           yanshi-fit harvest    --input <ir1.json> [--input <ir2.json> ...] --out <style_pack.json> [--style-id <id>]\n\
           yanshi-fit batch      --manifest <jobs.jsonl> --out-root <dir> [--jobs N] [--resume]\n\
           yanshi-fit validate   --ir <ir.json>\n\
         常用选项:\n\
           --script <kaishu|xingshu|caoshu|lishu|zhuanshu>\n\
           --layout <vertical_rtl|horizontal_ltr|horizontal_rtl|single_char>\n\
           --master <name>  --work-id <id>  --plate-id <id>  --provenance-grade <grade>\n\
           --work-size <64..512>  --passes <n>  --seed <u64>  --jobs <N>\n\
           --crop-manifest <crop_manifest.json>  --constraints <constraints.json>  --weight-map <wm.png>\n\
           --out-dir <dir>  --out-ir <ir.json>  --work-id <id>  --plate-id <id>\n\
           --evidence-level <standard|full|none>\n\
           --profile <timing.json>  --validate-ir"
    );
}

fn utc_now_iso8601() -> (String, u128) {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = dur.as_secs() as i64;
    let millis = dur.as_millis();
    // Howard Hinnant civil_from_days (UTC, zero external dependency)
    let z = secs.div_euclid(86400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    let rem = secs.rem_euclid(86400);
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let ss = rem % 60;
    (
        format!("{year:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z"),
        millis,
    )
}

fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("创建目录失败 {}: {e}", parent.display()))?;
        }
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!(
        "{}.tmp.{}.{}",
        path.extension().and_then(|s| s.to_str()).unwrap_or("bin"),
        process::id(),
        seq
    ));
    fs::write(&tmp, bytes).map_err(|e| format!("写入临时文件失败 {}: {e}", tmp.display()))?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("原子落盘失败 {}: {e}", path.display()));
    }
    Ok(())
}

fn print_capabilities_json() {
    let caps = serde_json::json!({
        "name": "yanshi-fit",
        "version": env!("CARGO_PKG_VERSION"),
        "ir_version": CALLIG_IR_VERSION,
        "fit_state_version": FIT_STATE_VERSION,
        "fit_state_compression": "flate2",
        "fit_plate": true,
        "fit_single": true,
        "refine": true,
        "style_fit": true,
        "out_dir": true,
        "weight_map": true,
        "work_id": true,
        "plate_id": true,
        "options": {
            "--out-dir": true,
            "--out-ir": true,
            "--work-id": true,
            "--plate-id": true,
            "--constraints": true,
            "--weight-map": true,
            "--out-residual-dir": true,
            "--style-strength": true,
            "--jobs": true,
            "--resume": true,
            "--manifest": true,
            "--out-root": true,
            "--request": true,
            "--state": true,
            "--work-size": true,
            "--passes": true,
            "--seed": true,
            "--evidence-level": true,
            "--candidates": true,
            "--max-steps": true,
            "--synthesize-text": true
        },
        "subcommands": [
            "fit-plate", "fit-single", "refine", "style-fit",
            "harvest", "batch", "validate", "benchmark"
        ],
        "protocols": {
            "style_fit_request": ["yanshi-native", "style-fit-request/1.0"],
            "style_fit_output_layout": ["cand_NNN/{ir.json,render.png,energy.json}", "ir.json", "glyphs/NNN/render.png"],
            "refine_cli": ["--state+--constraints (agent-constraints/1.0 JSON)", "--state+--request (agent-constraints/1.0 JSON)"]
        },
        "stroke_hint_actions": [
            "fix_stroke", "extend_entry", "shorten_entry", "extend_exit", "shorten_exit",
            "extend", "shorten", "shift_stroke", "shift_anchor", "shift",
            "widen_stroke", "widen", "narrow_stroke", "narrow", "thin",
            "set_entry_style", "set_exit_style", "set_corner_style", "set_edge_mode",
            "sharpen_corner", "adjust_corner", "adjust_arch", "curve",
            "rotate_nib", "adjust_nib", "set_nib"
        ],
        "topology_actions": [
            "split_stroke", "merge_strokes", "add_stroke", "delete_stroke",
            "reorder_strokes", "reverse_stroke", "move_stroke_to_slot"
        ]
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&caps).unwrap_or_default()
    );
}

fn parse_args() -> CliArgs {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        print_usage();
        process::exit(0);
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("yanshi-fit {}", env!("CARGO_PKG_VERSION"));
        process::exit(0);
    }
    if args.iter().any(|a| a == "--capabilities") {
        print_capabilities_json();
        process::exit(0);
    }

    let mut cli = CliArgs {
        subcommand: Subcommand::FitPlate,
        request_path: None,
        image_path: None,
        synth_specimen_path: None,
        text: String::new(),
        script: "xingshu".into(),
        layout: "vertical_rtl".into(),
        master: None,
        work_id: None,
        plate_id: None,
        provenance_grade: "authentic".into(),
        variant: "auto".into(),
        work_size: 128,
        passes: 3,
        seed: 2026,
        jobs: None,
        crop_manifest_path: None,
        evidence_level: "standard".into(),
        out_dir: None,
        out_json: None,
        out_ir: None,
        validate_ir: false,
        validate_only_ir: None,
        state_path: None,
        constraints_path: None,
        weight_map_path: None,
        max_local_steps: 12,
        out_residual_dir: None,
        out_compare: None,
        profile_path: None,
        style_pack_path: None,
        num_candidates: 3,
        style_strength: None,
        harvest_inputs: Vec::new(),
        harvest_in_dir: None,
        harvest_out: None,
        style_id: "harvested_style".into(),
        manifest_path: None,
        out_root: None,
        resume: false,
        synthesize_text: None,
        out_synth: None,
        synth_master: None,
        synth_brush: "maobi-jianhao".into(),
        synth_water: 0.42,
        synth_size_scale: 1.0,
        synth_crispness: 0.35,
        synth_tip_ink: 0.92,
        synth_seal: false,
        bench_scripts: vec!["kaishu".into(), "xingshu".into()],
        bench_work_sizes: vec![128, 256],
    };

    let mut i = 0;
    if let Some(first) = args.first().map(String::as_str) {
        match first {
            "fit-plate" => {
                cli.subcommand = Subcommand::FitPlate;
                cli.work_size = 256;
                i = 1;
            }
            "fit-single" => {
                cli.subcommand = Subcommand::FitSingle;
                cli.work_size = 256;
                cli.layout = "single_char".into();
                i = 1;
            }
            "refine" => {
                cli.subcommand = Subcommand::Refine;
                i = 1;
            }
            "style-fit" => {
                cli.subcommand = Subcommand::StyleFit;
                cli.work_size = 128;
                i = 1;
            }
            "harvest" => {
                cli.subcommand = Subcommand::Harvest;
                i = 1;
            }
            "batch" => {
                cli.subcommand = Subcommand::Batch;
                cli.work_size = 128;
                i = 1;
            }
            "validate" => {
                cli.subcommand = Subcommand::Validate;
                i = 1;
            }
            "benchmark" => {
                cli.subcommand = Subcommand::Benchmark;
                cli.text = "永和九年".into();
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
            "--request" => cli.request_path = Some(next(&mut i)),
            "--image" => cli.image_path = Some(next(&mut i)),
            "--synth-specimen" => cli.synth_specimen_path = Some(next(&mut i)),
            "--text" => cli.text = next(&mut i),
            "--script" => cli.script = next(&mut i),
            "--scripts" => {
                let raw = next(&mut i);
                let parsed: Vec<String> = raw
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                if !parsed.is_empty() {
                    cli.bench_scripts = parsed;
                }
            }
            "--work-sizes" => {
                let raw = next(&mut i);
                let mut parsed = Vec::new();
                for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    let v: u32 = part.parse().unwrap_or_else(|_| {
                        eprintln!("无效的 --work-sizes 数值: {part}");
                        process::exit(2);
                    });
                    if !(64..=512).contains(&v) {
                        eprintln!("--work-sizes 数值超出范围 [64, 512]: {v}");
                        process::exit(2);
                    }
                    parsed.push(v);
                }
                if parsed.is_empty() {
                    eprintln!("--work-sizes 不能为空");
                    process::exit(2);
                }
                cli.bench_work_sizes = parsed;
            }
            "--layout" => cli.layout = next(&mut i),
            "--master" => cli.master = Some(next(&mut i)),
            "--work-id" => cli.work_id = Some(next(&mut i)),
            "--plate-id" => cli.plate_id = Some(next(&mut i)),
            "--provenance-grade" => cli.provenance_grade = next(&mut i),
            "--variant" => cli.variant = next(&mut i),
            "--work-size" => {
                let raw = next(&mut i);
                cli.work_size = raw.parse().unwrap_or_else(|_| {
                    eprintln!("无效的 --work-size 数值: {raw}");
                    process::exit(2);
                });
            }
            "--passes" => {
                let raw = next(&mut i);
                cli.passes = raw.parse().unwrap_or_else(|_| {
                    eprintln!("无效的 --passes 数值: {raw}");
                    process::exit(2);
                });
            }
            "--seed" => {
                let raw = next(&mut i);
                cli.seed = raw.parse().unwrap_or_else(|_| {
                    eprintln!("无效的 --seed 数值: {raw}");
                    process::exit(2);
                });
            }
            "--jobs" => {
                let raw = next(&mut i);
                let v: usize = raw.parse().unwrap_or_else(|_| {
                    eprintln!("无效的 --jobs 数值: {raw}");
                    process::exit(2);
                });
                cli.jobs = Some(v);
            }
            "--crop-manifest" => cli.crop_manifest_path = Some(next(&mut i)),
            "--evidence-level" => cli.evidence_level = next(&mut i),
            "--out-dir" => cli.out_dir = Some(next(&mut i)),
            "--out-json" => cli.out_json = Some(next(&mut i)),
            "--out-ir" => cli.out_ir = Some(next(&mut i)),
            "--ir" => cli.validate_only_ir = Some(next(&mut i)),
            "--validate-ir" => cli.validate_ir = true,
            "--state" => cli.state_path = Some(next(&mut i)),
            "--constraints" => cli.constraints_path = Some(next(&mut i)),
            "--weight-map" => cli.weight_map_path = Some(next(&mut i)),
            "--max-steps" => {
                let raw = next(&mut i);
                cli.max_local_steps = raw.parse().unwrap_or_else(|_| {
                    eprintln!("无效的 --max-steps 数值: {raw}");
                    process::exit(2);
                });
            }
            "--out-residual-dir" => cli.out_residual_dir = Some(next(&mut i)),
            "--out-compare" => cli.out_compare = Some(next(&mut i)),
            "--profile" => cli.profile_path = Some(next(&mut i)),
            "--style-pack" => cli.style_pack_path = Some(next(&mut i)),
            "--candidates" => {
                let raw = next(&mut i);
                cli.num_candidates = raw.parse().unwrap_or_else(|_| {
                    eprintln!("无效的 --candidates 数值: {raw}");
                    process::exit(2);
                });
            }
            "--style-strength" => {
                let raw = next(&mut i);
                let v: f32 = raw.parse().unwrap_or_else(|_| {
                    eprintln!("无效的 --style-strength 数值: {raw}");
                    process::exit(2);
                });
                if !v.is_finite() {
                    eprintln!("--style-strength 必须为有限数值: {raw}");
                    process::exit(2);
                }
                cli.style_strength = Some(v.clamp(0.0, 1.5));
            }
            "--input" => cli.harvest_inputs.push(next(&mut i)),
            "--inputs" => {
                for part in next(&mut i).split(',') {
                    let t = part.trim();
                    if !t.is_empty() {
                        cli.harvest_inputs.push(t.to_string());
                    }
                }
            }
            "--in-dir" => cli.harvest_in_dir = Some(next(&mut i)),
            "--out" => cli.harvest_out = Some(next(&mut i)),
            "--style-id" => cli.style_id = next(&mut i),
            "--manifest" => cli.manifest_path = Some(next(&mut i)),
            "--out-root" => cli.out_root = Some(next(&mut i)),
            "--resume" => cli.resume = true,
            "--synthesize-text" => cli.synthesize_text = Some(next(&mut i)),
            "--out-synth" => cli.out_synth = Some(next(&mut i)),
            "--synth-master" => cli.synth_master = Some(next(&mut i)),
            "--synth-brush" => cli.synth_brush = next(&mut i),
            "--synth-water" => {
                let raw = next(&mut i);
                cli.synth_water = raw.parse().unwrap_or_else(|_| {
                    eprintln!("无效的 --synth-water 数值: {raw}");
                    process::exit(2);
                });
            }
            "--synth-size-scale" => {
                let raw = next(&mut i);
                cli.synth_size_scale = raw.parse().unwrap_or_else(|_| {
                    eprintln!("无效的 --synth-size-scale 数值: {raw}");
                    process::exit(2);
                });
            }
            "--synth-crispness" => {
                let raw = next(&mut i);
                cli.synth_crispness = raw.parse().unwrap_or_else(|_| {
                    eprintln!("无效的 --synth-crispness 数值: {raw}");
                    process::exit(2);
                });
            }
            "--synth-tip-ink" => {
                let raw = next(&mut i);
                cli.synth_tip_ink = raw.parse().unwrap_or_else(|_| {
                    eprintln!("无效的 --synth-tip-ink 数值: {raw}");
                    process::exit(2);
                });
            }
            "--synth-seal" => cli.synth_seal = true,
            other => {
                if cli.subcommand == Subcommand::Validate
                    && cli.validate_only_ir.is_none()
                    && !other.starts_with('-')
                {
                    cli.validate_only_ir = Some(other.to_string());
                } else {
                    eprintln!("未知参数: {other}");
                    print_usage();
                    process::exit(2);
                }
            }
        }
        i += 1;
    }

    cli
}

fn load_image_rgba_and_bytes(path: &Path) -> Result<(u32, u32, Vec<u8>, Vec<u8>), String> {
    let bytes = fs::read(path).map_err(|e| format!("读取图片失败 {}: {e}", path.display()))?;
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        let (w, h, rgba) =
            decode_png(&bytes).ok_or_else(|| format!("PNG 解码失败: {}", path.display()))?;
        return Ok((w, h, rgba, bytes));
    }
    let img = image::load_from_memory(&bytes)
        .map_err(|e| format!("图片解码失败 {}: {e}", path.display()))?
        .to_rgba8();
    let (w, h) = img.dimensions();
    Ok((w, h, img.into_raw(), bytes))
}

fn synthesize_ground_truth_plate(cli: &CliArgs) -> (u32, u32, Vec<u8>, FittedMaterialParams) {
    let chars: Vec<char> = cli.text.chars().filter(|c| !c.is_whitespace()).collect();
    let n = chars.len().max(1) as u32;
    let is_vertical = cli.layout != "horizontal_ltr" && cli.layout != "horizontal_rtl";
    let cell = 240u32;
    let margin = 28u32;
    let (w, h) = if is_vertical {
        (cell + margin * 2, cell * n + margin * 2)
    } else {
        (cell * n + margin * 2, cell + margin * 2)
    };

    let mut world = InkPhysicsWorld::new(cli.seed.wrapping_add(777), w, h);
    let paper_kind = XuanPaperKind::parse("xuan_half");
    let evolve_steps = if cli.synth_water < 0.35 {
        1
    } else if cli.synth_water < 0.65 {
        2
    } else {
        4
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

    if cli.synth_seal {
        let sx0 = w.saturating_sub(42);
        let sy0 = h.saturating_sub(42);
        for y in sy0..h.saturating_sub(10) {
            for x in sx0..w.saturating_sub(10) {
                let o = ((y * w + x) * 4) as usize;
                rgba[o] = 192;
                rgba[o + 1] = 36;
                rgba[o + 2] = 30;
            }
        }
    }

    let gt = FittedMaterialParams {
        paper_kind: "xuan_half".into(),
        brush_name: cli.synth_brush.clone(),
        water_load: cli.synth_water,
        dry_edge_crispness: cli.synth_crispness,
        ink_floor_luma: 0.08,
        tip_ink: cli.synth_tip_ink,
        belly_ink: (cli.synth_tip_ink * 0.80).clamp(0.2, 0.96),
        size_scale: cli.synth_size_scale,
        ..FittedMaterialParams::default()
    };
    (w, h, rgba, gt)
}

fn write_glyph_evidence(
    glyph_dir: &Path,
    fc: &FittedCharResult,
    residual: &yanshi_ink_physics::callig_fit_ir::ResidualReport,
    work_size: u32,
    evidence_level: &str,
) -> Result<(), String> {
    fs::create_dir_all(glyph_dir)
        .map_err(|e| format!("创建证据目录失败 {}: {e}", glyph_dir.display()))?;
    let res_json = serde_json::to_string_pretty(residual)
        .map_err(|e| format!("序列化 residual.json 失败: {e}"))?;
    atomic_write_bytes(&glyph_dir.join("residual.json"), res_json.as_bytes())?;

    if evidence_level == "none" {
        return Ok(());
    }

    let target_rgba = render_gray_ink_rgba(&fc.target_work_ink, work_size);
    let render_rgba = render_gray_ink_rgba(&fc.final_work_ink, work_size);
    let diff_rgba = render_diff_heatmap_rgba(&fc.target_work_ink, &fc.final_work_ink, work_size);
    let overlay_rgba = render_stroke_overlay_rgba(&fc.target_work_ink, &fc.strokes, work_size);

    for (name, buf) in [
        ("target.png", &target_rgba),
        ("render.png", &render_rgba),
        ("diff.png", &diff_rgba),
        ("overlay_strokes.png", &overlay_rgba),
    ] {
        if let Some(png) = encode_png(work_size, work_size, buf) {
            atomic_write_bytes(&glyph_dir.join(name), &png)?;
        }
    }

    if evidence_level == "full" || evidence_level == "standard" {
        let crop_half = (work_size as i32 / 5).max(12);
        let zoom_size = 128u32;
        if let Some(first_st) = fc.strokes.first() {
            if let Some(p0) = first_st.points.first() {
                let z = crop_zoom_rgba(
                    &overlay_rgba,
                    work_size,
                    work_size,
                    p0.x,
                    p0.y,
                    crop_half,
                    zoom_size,
                );
                if let Some(png) = encode_png(zoom_size, zoom_size, &z) {
                    atomic_write_bytes(&glyph_dir.join("zoom_entry.png"), &png)?;
                }
            }
            if let Some(pm) = first_st.points.get(first_st.points.len() / 2) {
                let z = crop_zoom_rgba(
                    &overlay_rgba,
                    work_size,
                    work_size,
                    pm.x,
                    pm.y,
                    crop_half,
                    zoom_size,
                );
                if let Some(png) = encode_png(zoom_size, zoom_size, &z) {
                    atomic_write_bytes(&glyph_dir.join("zoom_corner.png"), &png)?;
                }
            }
            if let Some(pl) = first_st.points.last() {
                let z = crop_zoom_rgba(
                    &overlay_rgba,
                    work_size,
                    work_size,
                    pl.x,
                    pl.y,
                    crop_half,
                    zoom_size,
                );
                if let Some(png) = encode_png(zoom_size, zoom_size, &z) {
                    atomic_write_bytes(&glyph_dir.join("zoom_exit.png"), &png)?;
                }
            }
        }
        if let Some(hs) = residual.hotspots.first() {
            let hx = (hs.bbox_em[0] + hs.bbox_em[2]) * 0.5 / 1000.0 * work_size as f32;
            let hy = (hs.bbox_em[1] + hs.bbox_em[3]) * 0.5 / 1000.0 * work_size as f32;
            let z = crop_zoom_rgba(
                &diff_rgba, work_size, work_size, hx, hy, crop_half, zoom_size,
            );
            if let Some(png) = encode_png(zoom_size, zoom_size, &z) {
                atomic_write_bytes(&glyph_dir.join("zoom_hotspot_0.png"), &png)?;
            }
        }
    }
    Ok(())
}

fn build_fit_state(
    plate_ir: &PlateIr,
    meta: &IrExportMeta,
    config_hash: &str,
    round: u32,
    res: &FitPlateResult,
) -> FitState {
    let glyphs = res
        .characters
        .iter()
        .enumerate()
        .map(|(i, fc)| {
            // 严格复用 IR 的 canonical glyph_id，杜绝 refine 按 glyph_id 匹配时静默跳过
            let gid = plate_ir
                .glyphs
                .get(i)
                .map(|g| g.glyph_id.clone())
                .unwrap_or_else(|| format!("{}_g{i:03}", meta.plate_id));
            FitGlyphState {
                glyph_id: gid,
                ch: fc.ch.clone(),
                topology_source: fc.topology_source.clone(),
                expected_strokes: fc.expected_strokes,
                crop_box: fc.crop_box,
                source_to_work: fc.source_to_work,
                strokes: fc.strokes.clone(),
                target_work_ink: fc.target_work_ink.clone(),
                final_work_ink: fc.final_work_ink.clone(),
                final_metrics: fc.final_metrics,
                iterations: fc.iterations,
            }
        })
        .collect();
    FitState {
        state_version: FIT_STATE_VERSION,
        plate_id: meta.plate_id.clone(),
        config_hash: config_hash.to_string(),
        script: res.script.clone(),
        work_size_px: res.work_size_px,
        round,
        seed: meta.seed,
        paper_rgb: res.paper_rgb,
        is_rubbing_inverted: res.is_rubbing_inverted,
        seal_pixels_removed: res.seal_pixels_removed,
        material: res.fitted_material.clone(),
        image_path: meta.image_path.clone(),
        image_sha256: meta.image_sha256.clone(),
        image_width: meta.image_width,
        image_height: meta.image_height,
        layout_mode: meta.layout_mode.clone(),
        script_variant: meta.script_variant.clone(),
        master_id: meta.master_id.clone(),
        work_id: meta.work_id.clone(),
        provenance_grade: meta.provenance_grade.clone(),
        crop_manifest_id: meta.crop_manifest_id.clone(),
        kind: plate_ir.kind.clone(),
        fitted_nib_angle_deg: res.fitted_nib_angle_deg,
        fitted_nib_ar: res.fitted_nib_ar,
        side_brush_ratio: res.side_brush_ratio,
        material_confidence: res.mean_final_iou.clamp(0.0, 1.0),
        glyphs,
    }
}

fn resolve_weight_map_path(wp: &str, base_file: Option<&str>) -> Option<PathBuf> {
    let p = Path::new(wp);
    if p.is_absolute() {
        return p.exists().then(|| p.to_path_buf());
    }
    if let Some(bf) = base_file {
        if let Some(parent) = Path::new(bf).parent() {
            let rel = parent.join(p);
            if rel.exists() {
                return Some(rel);
            }
        }
    }
    p.exists().then(|| p.to_path_buf())
}

fn apply_request_file_to_cli(cli: &mut CliArgs, req: &FitPlateRequestFile) {
    if cli.image_path.is_none() {
        cli.image_path = req.image.clone().or_else(|| req.image_path.clone());
    }
    if cli.text.is_empty() {
        if let Some(ref t) = req.text {
            cli.text = t.clone();
        }
    }
    if let Some(ref s) = req.script {
        cli.script = normalize_script_name(s);
    }
    if let Some(l) = req.layout.as_ref().or(req.layout_mode.as_ref()) {
        cli.layout = l.clone();
    }
    if cli.master.is_none() {
        cli.master = req.master.clone().or_else(|| req.master_id.clone());
    }
    if cli.work_id.is_none() {
        cli.work_id = req.work_id.clone();
    }
    if cli.plate_id.is_none() {
        cli.plate_id = req.plate_id.clone();
    }
    if let Some(ref g) = req.provenance_grade {
        cli.provenance_grade = g.clone();
    }
    if let Some(v) = req.variant.as_ref().or(req.script_variant.as_ref()) {
        cli.variant = v.clone();
    }
    if let Some(ws) = req.work_size_px {
        cli.work_size = ws;
    }
    if let Some(p) = req.passes {
        cli.passes = p;
    }
    if let Some(s) = req.seed {
        cli.seed = s;
    }
    if cli.crop_manifest_path.is_none() {
        cli.crop_manifest_path = req.crop_manifest.clone();
    }
    if let Some(ref ev) = req.evidence_level {
        cli.evidence_level = ev.clone();
    }
    if cli.constraints_path.is_none() {
        cli.constraints_path = req.constraints.clone();
    }
    if cli.weight_map_path.is_none() {
        cli.weight_map_path = req
            .weight_map
            .clone()
            .or_else(|| req.weight_map_path.clone());
    }
}

fn run_fit_plate(cli: &CliArgs) -> Result<(), String> {
    let t_total = Instant::now();
    if cli.image_path.is_none() && cli.synth_specimen_path.is_none() {
        return Err("必须指定 --image <图片路径> 或 --synth-specimen <合成输出路径>".into());
    }

    let crop_manifest: Option<CropManifest> = if let Some(ref cm_path) = cli.crop_manifest_path {
        let raw = fs::read_to_string(cm_path)
            .map_err(|e| format!("读取 crop-manifest 失败 {cm_path}: {e}"))?;
        let cm: CropManifest = serde_json::from_str(&raw)
            .map_err(|e| format!("解析 crop-manifest 失败 {cm_path}: {e}"))?;
        Some(cm)
    } else {
        None
    };

    if cli.text.trim().is_empty() && crop_manifest.as_ref().is_none_or(|m| m.crops.is_empty()) {
        return Err("必须提供 --text <释文> 或非空 --crop-manifest".into());
    }
    if cli.subcommand == Subcommand::FitSingle {
        let non_ws_chars: usize = cli.text.chars().filter(|c| !c.is_whitespace()).count();
        if non_ws_chars > 1 {
            return Err(format!(
                "fit-single 仅接受单个字符，但收到 {non_ws_chars} 个字符 ('{}')；多字请使用 fit-plate",
                cli.text
            ));
        }
    }

    let t_pre = Instant::now();
    let (w, h, rgba, img_sha256, img_path_str, ground_truth) =
        if let Some(ref synth_path) = cli.synth_specimen_path {
            let (w, h, rgba, gt) = synthesize_ground_truth_plate(cli);
            let png = encode_png(w, h, &rgba).ok_or("编码合成真值图 PNG 失败")?;
            let sha = sha256_hex(&png);
            atomic_write_bytes(Path::new(synth_path), &png)?;
            println!(
            "[Synth] 已生成受控真值图 {} ({}x{}, brush={}, water={:.2}, size_scale={:.2}, seal={})",
            synth_path, w, h, gt.brush_name, gt.water_load, gt.size_scale, cli.synth_seal
        );
            (w, h, rgba, sha, synth_path.clone(), Some(gt))
        } else {
            let p = cli.image_path.as_ref().unwrap();
            let (w, h, rgba, raw_bytes) = load_image_rgba_and_bytes(Path::new(p))?;
            let sha = sha256_hex(&raw_bytes);
            (w, h, rgba, sha, p.clone(), None)
        };
    let preprocess_ms = t_pre.elapsed().as_millis() as u64;

    let cfg = FitCalligraphyConfig {
        script: cli.script.clone(),
        layout_mode: cli.layout.clone(),
        master_hint: cli.master.clone(),
        script_variant: cli.variant.clone(),
        work_size_px: cli.work_size.clamp(64, 512),
        inner_passes: cli.passes.clamp(1, 8),
        seed: cli.seed,
        enable_multires_pyramid: true,
    };

    let t_opt = Instant::now();
    let mut res =
        fit_calligraphy_plate_with_manifest(&rgba, w, h, &cli.text, &cfg, crop_manifest.as_ref());
    let opt_ms = t_opt.elapsed().as_millis() as u64;

    let (created_at, now_ms) = utc_now_iso8601();
    let plate_id = cli.plate_id.clone().unwrap_or_else(|| {
        Path::new(&img_path_str)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("plate_0")
            .to_string()
    });
    let cfg_fingerprint = format!(
        "script={}|layout={}|master={}|variant={}|work_size={}|passes={}|seed={}|img={}",
        cfg.script,
        cfg.layout_mode,
        cfg.master_hint.as_deref().unwrap_or(""),
        cfg.script_variant,
        cfg.work_size_px,
        cfg.inner_passes,
        cfg.seed,
        img_sha256
    );
    let config_hash = sha256_hex(cfg_fingerprint.as_bytes());
    let run_id = format!("run_{now_ms}_{}", cli.seed);
    let ir_kind = if cli.subcommand == Subcommand::FitSingle {
        "single_fit".to_string()
    } else {
        "plate_fit".to_string()
    };

    let t_ref = Instant::now();
    let mut constraint_warnings: Vec<String> = Vec::new();
    let mut fit_round = 0u32;
    let mut hard_veto_indices: Vec<usize> = Vec::new();
    if let Some(ref cpath) = cli.constraints_path {
        let raw =
            fs::read_to_string(cpath).map_err(|e| format!("读取 constraints 失败 {cpath}: {e}"))?;
        let constraints: AgentConstraints = serde_json::from_str(&raw)
            .map_err(|e| format!("解析 agent_constraints.json 失败: {e}"))?;
        let wm_file = cli
            .weight_map_path
            .as_deref()
            .or(constraints.weight_map.as_deref());
        let weight_map = if let Some(wp) = wm_file {
            let resolved = resolve_weight_map_path(wp, Some(cpath))
                .ok_or_else(|| format!("weight_map 文件不存在: {wp}"))?;
            Some(load_weight_map_grayscale(&resolved, res.work_size_px)?)
        } else {
            None
        };
        let master_slug = cli.master.as_deref().unwrap_or("unknown");
        let work_slug = cli.work_id.as_deref().unwrap_or(&plate_id);
        let mut matched_any = false;
        for (idx, fc) in res.characters.iter_mut().enumerate() {
            let canonical_gid = format!("{master_slug}/{work_slug}/{}/{idx}", fc.ch);
            let target_match = constraints.glyph_id.is_empty()
                || constraints.glyph_id == canonical_gid
                || constraints.glyph_id == format!("{plate_id}_g{idx:03}");
            if !target_match {
                continue;
            }
            matched_any = true;
            let unit_mat = yanshi_ink_physics::callig_fit::FittedMaterialParams {
                size_scale: 1.0,
                ..res.fitted_material.clone()
            };
            let out = refine_glyph_roi(
                fc,
                &unit_mat,
                res.work_size_px,
                cli.seed.wrapping_add(idx as u64 * 31),
                &constraints,
                weight_map.as_deref(),
                cli.max_local_steps,
            );
            fit_round = 1;
            if out.constraints_report.hard_veto_triggered {
                hard_veto_indices.push(idx);
                constraint_warnings.push(format!("glyph {canonical_gid}: hard_veto triggered"));
            }
            if out.rolled_back {
                constraint_warnings.push(format!(
                    "glyph {canonical_gid}: constraints rolled back (strict monotonic guard)"
                ));
            }
            for c in &out.constraints_report.constraint_conflicts {
                constraint_warnings.push(format!(
                    "glyph {canonical_gid}: constraint conflict [{}]: {}",
                    c.action, c.reason
                ));
            }
        }
        if !constraints.glyph_id.is_empty() && !matched_any {
            constraint_warnings.push(format!(
                "constraints.glyph_id '{}' matched 0 glyphs in plate",
                constraints.glyph_id
            ));
        }
    }
    let refine_ms = t_ref.elapsed().as_millis() as u64;

    let meta = IrExportMeta {
        plate_id: plate_id.clone(),
        image_path: img_path_str,
        image_sha256: img_sha256,
        image_width: w,
        image_height: h,
        layout_mode: cli.layout.clone(),
        script_variant: cli.variant.clone(),
        master_id: cli.master.clone(),
        work_id: cli.work_id.clone(),
        provenance_grade: cli.provenance_grade.clone(),
        crop_manifest_id: crop_manifest.as_ref().map(|m| m.manifest_id.clone()),
        seed: cli.seed,
        run_id,
        commit: option_env!("YANSHI_GIT_COMMIT")
            .unwrap_or("next")
            .to_string(),
        created_at,
        config_fingerprint: cfg_fingerprint,
        fit_round,
        compute_real_replay_hash: true,
        kind: ir_kind,
    };

    let t_ev = Instant::now();
    let (mut plate_ir, residuals) = export_plate_ir(&res, &meta);
    plate_ir.warnings.extend(constraint_warnings);
    for idx in hard_veto_indices {
        if let Some(g) = plate_ir.glyphs.get_mut(idx) {
            g.quality.accepted = Some(false);
        }
    }

    // 先校验再原子落盘，避免校验失败后残留损坏产物
    if cli.validate_ir {
        validate_plate_ir(&plate_ir)
            .map_err(|errs| format!("callig-ir/2.0 校验失败: {}", errs.join("; ")))?;
    }

    let mut cached_compare_png: Option<Vec<u8>> = None;

    if let Some(ref out_dir_str) = cli.out_dir {
        let out_dir = Path::new(out_dir_str);
        fs::create_dir_all(out_dir).map_err(|e| format!("创建 out-dir 失败 {out_dir_str}: {e}"))?;

        for (i, (fc, rr)) in res.characters.iter().zip(residuals.iter()).enumerate() {
            write_glyph_evidence(
                &out_dir.join("glyphs").join(format!("{i:03}")),
                fc,
                rr,
                res.work_size_px,
                &cli.evidence_level,
            )?;
        }

        // --evidence-level none 用于批处理/生产拟合，跳过整版对比图合成以节省渲染与 PNG 编码开销；
        // 单字 residual.json 与 fit_state.bin 仍保留，跨仓 refine / 视觉抽检不受影响。
        if cli.evidence_level != "none" {
            let (cw, ch, cmp_rgba) = render_fit_comparison_sheet(&res);
            cached_compare_png = encode_png(cw, ch, &cmp_rgba);
            if let Some(ref png) = cached_compare_png {
                atomic_write_bytes(&out_dir.join("plate_compare.png"), png)?;
            }
        }
    }
    let evidence_ms = t_ev.elapsed().as_millis() as u64;

    let timing = FitTimingStats {
        preprocess_ms,
        segment_ms: 0,
        opt_ms,
        refine_ms,
        evidence_ms,
        total_ms: t_total.elapsed().as_millis() as u64,
    };
    plate_ir.timing = Some(timing);

    let state = build_fit_state(&plate_ir, &meta, &config_hash, fit_round, &res);
    let state_bytes = encode_fit_state_bytes(&state)?;
    if let Some(ref out_dir_str) = cli.out_dir {
        let out_dir = Path::new(out_dir_str);
        atomic_write_bytes(&out_dir.join("fit_state.bin"), &state_bytes)?;
    }

    let cached_ir_json = if cli.out_dir.is_some() || cli.out_ir.is_some() {
        Some(
            serde_json::to_string_pretty(&plate_ir)
                .map_err(|e| format!("序列化 PlateIr JSON 失败: {e}"))?,
        )
    } else {
        None
    };
    if let Some(ref out_dir_str) = cli.out_dir {
        if let Some(ref ir_json) = cached_ir_json {
            atomic_write_bytes(&Path::new(out_dir_str).join("ir.json"), ir_json.as_bytes())?;
        }
    }
    if let Some(ref ir_path) = cli.out_ir {
        let ir_json = cached_ir_json.as_deref().unwrap_or("");
        let p = Path::new(ir_path);
        atomic_write_bytes(p, ir_json.as_bytes())?;
        // 即使未传 --out-dir，也在 --out-ir 同目录旁路写出 fit_state.bin，保障跨仓 refine 随时可用
        if cli.out_dir.is_none() {
            let sidecar_state = p
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .map(|d| d.join("fit_state.bin"))
                .unwrap_or_else(|| PathBuf::from("fit_state.bin"));
            atomic_write_bytes(&sidecar_state, &state_bytes)?;
        }
    }
    if let Some(ref rdir) = cli.out_residual_dir {
        let dir = Path::new(rdir);
        fs::create_dir_all(dir).map_err(|e| format!("创建残差目录失败 {rdir}: {e}"))?;
        for (i, rr) in residuals.iter().enumerate() {
            let p = dir.join(format!("glyph_{i:03}_residual.json"));
            let j = serde_json::to_string_pretty(rr).map_err(|e| format!("序列化残差失败: {e}"))?;
            atomic_write_bytes(&p, j.as_bytes())?;
        }
    }
    if let Some(ref json_path) = cli.out_json {
        let j = serde_json::to_string_pretty(&res)
            .map_err(|e| format!("序列化 FitPlateResult 失败: {e}"))?;
        atomic_write_bytes(Path::new(json_path), j.as_bytes())?;
    }
    if let Some(ref cmp_path) = cli.out_compare {
        if cached_compare_png.is_none() {
            let (cw, ch, cmp_rgba) = render_fit_comparison_sheet(&res);
            cached_compare_png = encode_png(cw, ch, &cmp_rgba);
        }
        if let Some(ref png) = cached_compare_png {
            atomic_write_bytes(Path::new(cmp_path), png)?;
        }
    }
    if let Some(ref prof_path) = cli.profile_path {
        let pj = serde_json::to_string_pretty(&timing)
            .map_err(|e| format!("序列化 profile 失败: {e}"))?;
        atomic_write_bytes(Path::new(prof_path), pj.as_bytes())?;
    }

    if let Some(gt) = ground_truth {
        println!(
            "[Fit] 完成 {} 字 ({}ms): IoU={:.3}, L1={:.3}, water={:.2} (gt={:.2}), size={:.2} (gt={:.2})",
            res.characters.len(),
            timing.total_ms,
            res.mean_final_iou,
            res.mean_final_l1,
            res.fitted_material.water_load,
            gt.water_load,
            res.fitted_material.size_scale,
            gt.size_scale
        );
    } else {
        println!(
            "[Fit] 完成 {} 字 ({}ms): mean_IoU={:.3}, mean_L1={:.3}, mean_loss={:.4}",
            res.characters.len(),
            timing.total_ms,
            res.mean_final_iou,
            res.mean_final_l1,
            res.mean_final_loss
        );
    }

    Ok(())
}

fn load_weight_map_grayscale(path: &Path, work_size: u32) -> Result<Vec<f32>, String> {
    let (w, h, rgba, _) = load_image_rgba_and_bytes(path)?;
    let ws = work_size as usize;
    let mut out = vec![1.0f32; ws * ws];
    for y in 0..ws {
        let sy = ((y as f32 + 0.5) * h as f32 / ws as f32) as usize;
        let sy = sy.min(h as usize - 1);
        for x in 0..ws {
            let sx = ((x as f32 + 0.5) * w as f32 / ws as f32) as usize;
            let sx = sx.min(w as usize - 1);
            let o = (sy * w as usize + sx) * 4;
            let luma =
                (0.299 * rgba[o] as f32 + 0.587 * rgba[o + 1] as f32 + 0.114 * rgba[o + 2] as f32)
                    / 255.0;
            // 0.0 -> 0.5x, 1.0 -> 3.5x 空间权重
            out[y * ws + x] = (0.5 + 3.0 * luma).clamp(0.2, 4.0);
        }
    }
    Ok(out)
}

fn run_refine(cli: &CliArgs) -> Result<(), String> {
    let t0 = Instant::now();
    // 兼容 --constraints 与 mogu v2_request 的 --request
    let cpath = cli
        .constraints_path
        .as_deref()
        .or(cli.request_path.as_deref())
        .ok_or(
            "refine 子命令必须提供 --constraints <agent_constraints.json> 或 --request <file>",
        )?;
    let out_dir_str = cli
        .out_dir
        .as_deref()
        .ok_or("refine 子命令必须提供 --out-dir <dir>")?;
    let auto_state = Path::new(cpath)
        .parent()
        .map(|d| d.join("fit_state.bin"))
        .filter(|p| p.is_file());
    let state_path_buf = cli
        .state_path
        .as_ref()
        .map(PathBuf::from)
        .or(auto_state)
        .ok_or(
            "refine 子命令必须提供 --state <fit_state.bin>（或在约束文件同目录存在 fit_state.bin）",
        )?;

    let state_bytes = fs::read(&state_path_buf)
        .map_err(|e| format!("读取 fit_state.bin 失败 {}: {e}", state_path_buf.display()))?;
    let mut state = decode_fit_state_bytes(&state_bytes)?;
    state.script = normalize_script_name(&state.script);

    let raw_c =
        fs::read_to_string(cpath).map_err(|e| format!("读取 constraints 失败 {cpath}: {e}"))?;
    // 兼容两种输入：直接的 AgentConstraints JSON，或 {"constraints": {...}} / v2_request 包装。
    let raw_value: serde_json::Value = serde_json::from_str(&raw_c)
        .map_err(|e| format!("解析 agent_constraints.json 失败: {e}"))?;
    let constraints_value = raw_value
        .get("constraints")
        .filter(|v| v.is_object())
        .or_else(|| raw_value.get("agent_constraints").filter(|v| v.is_object()))
        .unwrap_or(&raw_value);
    let constraints: AgentConstraints = serde_json::from_value(constraints_value.clone())
        .map_err(|e| format!("解析 agent_constraints.json 失败: {e}"))?;

    let wm_file = cli
        .weight_map_path
        .as_deref()
        .or(constraints.weight_map.as_deref());
    let weight_map: Option<Vec<f32>> = if let Some(wp) = wm_file {
        let resolved = resolve_weight_map_path(wp, Some(cpath))
            .ok_or_else(|| format!("refine 指定的 weight_map 文件不存在: {wp}"))?;
        Some(load_weight_map_grayscale(&resolved, state.work_size_px)?)
    } else {
        None
    };

    if !constraints.glyph_id.is_empty()
        && !state.glyphs.iter().enumerate().any(|(i, g)| {
            g.glyph_id == constraints.glyph_id
                || format!("{}_g{:03}", state.plate_id, i) == constraints.glyph_id
        })
    {
        let avail: Vec<&str> = state.glyphs.iter().map(|g| g.glyph_id.as_str()).collect();
        return Err(format!(
            "constraints.glyph_id '{}' 未匹配 fit_state 中的任何字（可用 glyph_id: {:?}）",
            constraints.glyph_id, avail
        ));
    }

    let round_before = state.round;
    let round_after = round_before + 1;
    let out_dir = Path::new(out_dir_str);
    fs::create_dir_all(out_dir).map_err(|e| format!("创建 out-dir 失败 {out_dir_str}: {e}"))?;

    let (created_at, now_ms) = utc_now_iso8601();
    let mat_ir = MaterialIr {
        fitted_material: state.material.clone(),
        fitted_nib_angle_deg: state.fitted_nib_angle_deg,
        fitted_nib_ar: state.fitted_nib_ar,
        side_brush_ratio: state.side_brush_ratio,
        confidence: if state.material_confidence > 0.0 {
            state.material_confidence
        } else {
            0.80
        },
        carrier_obs: None,
        bristle_physics: None,
    };
    let orig_image_path = if state.image_path.is_empty() {
        format!("<refine:{}>", state_path_buf.display())
    } else {
        state.image_path.clone()
    };
    let orig_image_sha = if state.image_sha256.is_empty() {
        sha256_hex(&state_bytes)
    } else {
        state.image_sha256.clone()
    };
    let orig_w = if state.image_width > 0 {
        state.image_width
    } else {
        state.work_size_px
    };
    let orig_h = if state.image_height > 0 {
        state.image_height
    } else {
        state.work_size_px
    };
    let orig_layout = if state.layout_mode.is_empty() {
        "vertical_rtl".to_string()
    } else {
        state.layout_mode.clone()
    };
    let orig_variant = if state.script_variant.is_empty() {
        state.script.clone()
    } else {
        state.script_variant.clone()
    };
    let orig_grade = if state.provenance_grade.is_empty() {
        cli.provenance_grade.clone()
    } else {
        state.provenance_grade.clone()
    };
    let orig_kind = if state.kind.is_empty() {
        "plate_fit".to_string()
    } else {
        state.kind.clone()
    };
    let export_meta = IrExportMeta {
        plate_id: state.plate_id.clone(),
        image_path: orig_image_path,
        image_sha256: orig_image_sha,
        image_width: orig_w,
        image_height: orig_h,
        layout_mode: orig_layout.clone(),
        script_variant: orig_variant.clone(),
        master_id: state.master_id.clone().or_else(|| cli.master.clone()),
        work_id: state.work_id.clone().or_else(|| cli.work_id.clone()),
        provenance_grade: orig_grade.clone(),
        crop_manifest_id: state.crop_manifest_id.clone(),
        seed: state.seed,
        run_id: format!("refine_{now_ms}_r{round_after}"),
        commit: option_env!("YANSHI_GIT_COMMIT")
            .unwrap_or("next")
            .to_string(),
        created_at,
        config_fingerprint: state.config_hash.clone(),
        fit_round: round_after,
        compute_real_replay_hash: true,
        kind: orig_kind.clone(),
    };

    let mut delta_entries = Vec::new();
    let mut glyphs_ir = Vec::new();
    let mut refine_residuals: Vec<(usize, ResidualReport)> = Vec::new();
    let mut sum_iou = 0.0f32;
    let mut sum_l1 = 0.0f32;
    let mut sum_loss = 0.0f32;

    for (idx, g) in state.glyphs.iter_mut().enumerate() {
        let legacy_gid = format!("{}_g{:03}", state.plate_id, idx);
        let target_match = constraints.glyph_id.is_empty()
            || constraints.glyph_id == g.glyph_id
            || constraints.glyph_id == legacy_gid;
        let mut fc = FittedCharResult {
            expected_strokes: g.expected_strokes,
            ch: g.ch.clone(),
            topology_source: g.topology_source.clone(),
            crop_box: g.crop_box,
            source_to_work: g.source_to_work,
            target_stats: yanshi_ink_physics::callig_fit::compute_ink_image_stats(
                &g.target_work_ink,
                state.work_size_px as usize,
            ),
            warm_start_metrics: g.final_metrics,
            post_material_metrics: g.final_metrics,
            final_metrics: g.final_metrics,
            iterations: g.iterations,
            strokes: g.strokes.clone(),
            target_work_ink: g.target_work_ink.clone(),
            warm_work_ink: Vec::new(),
            final_work_ink: g.final_work_ink.clone(),
        };

        let mut hard_veto = false;
        if target_match {
            let unit_mat = yanshi_ink_physics::callig_fit::FittedMaterialParams {
                size_scale: 1.0,
                ..state.material.clone()
            };
            let out = refine_glyph_roi(
                &mut fc,
                &unit_mat,
                state.work_size_px,
                state
                    .seed
                    .wrapping_add(idx as u64 * 97 + round_after as u64),
                &constraints,
                weight_map.as_deref(),
                cli.max_local_steps,
            );
            g.strokes = fc.strokes.clone();
            g.final_work_ink = fc.final_work_ink.clone();
            g.final_metrics = fc.final_metrics;
            g.iterations = fc.iterations;
            hard_veto = out.constraints_report.hard_veto_triggered;

            delta_entries.push(GlyphDeltaEntry {
                glyph_id: g.glyph_id.clone(),
                ch: g.ch.clone(),
                round_before,
                round_after,
                delta_total_loss: out.after_metrics.total_loss - out.before_metrics.total_loss,
                delta_iou: out.after_metrics.soft_iou - out.before_metrics.soft_iou,
                delta_l1_fine: out.after_metrics.l1_fine - out.before_metrics.l1_fine,
                before: out.before_metrics,
                after: out.after_metrics,
                improved: out.improved,
                rolled_back: out.rolled_back,
                stroke_count_before: out.stroke_count_before,
                stroke_count_after: out.stroke_count_after,
                constraints_report: out.constraints_report,
            });
        }

        let (mut gir, rr) = export_glyph_ir_and_residual(
            &fc,
            idx,
            &state.script,
            state.work_size_px,
            &mat_ir,
            &export_meta,
        );
        gir.glyph_id = g.glyph_id.clone();
        if hard_veto {
            gir.quality.accepted = Some(false);
        }
        // 仅对本轮实际精修的目标字写出证据图，避免未修改字产生冗余 PNG I/O
        if target_match {
            write_glyph_evidence(
                &out_dir.join("glyphs").join(format!("{idx:03}")),
                &fc,
                &rr,
                state.work_size_px,
                &cli.evidence_level,
            )?;
            refine_residuals.push((idx, rr.clone()));
        }
        sum_iou += gir.quality.metrics.soft_iou;
        sum_l1 += gir.quality.metrics.l1_fine;
        sum_loss += gir.quality.metrics.total_loss;
        glyphs_ir.push(gir);
    }

    state.round = round_after;
    let n = glyphs_ir.len().max(1) as f32;
    let elapsed_ms = t0.elapsed().as_millis() as u64;

    let plate_ir = PlateIr {
        ir_version: CALLIG_IR_VERSION.to_string(),
        kind: orig_kind,
        producer: yanshi_ink_physics::callig_fit_ir::IrProducer {
            system: "yanshi-fit".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            commit: export_meta.commit.clone(),
            run_id: export_meta.run_id.clone(),
            seed: state.seed,
            config_hash: state.config_hash.clone(),
            created_at: export_meta.created_at.clone(),
        },
        source: yanshi_ink_physics::callig_fit_ir::IrSource {
            plate_id: state.plate_id.clone(),
            image_path: export_meta.image_path,
            image_sha256: export_meta.image_sha256,
            width: orig_w,
            height: orig_h,
            script: state.script.clone(),
            script_variant: orig_variant,
            layout_mode: orig_layout,
            master_id: export_meta.master_id,
            work_id: export_meta.work_id,
            provenance_grade: orig_grade,
            crop_manifest_id: export_meta.crop_manifest_id,
        },
        material: mat_ir,
        plate_stats: PlateStatsIr {
            mean_final_loss: sum_loss / n,
            mean_final_iou: sum_iou / n,
            mean_final_l1: sum_l1 / n,
            outer_evaluations: 0,
            total_inner_iterations: state.glyphs.iter().map(|g| g.iterations).sum(),
            elapsed_ms,
        },
        timing: Some(FitTimingStats {
            preprocess_ms: 0,
            segment_ms: 0,
            opt_ms: 0,
            refine_ms: elapsed_ms,
            evidence_ms: 0,
            total_ms: elapsed_ms,
        }),
        warnings: Vec::new(),
        glyphs: glyphs_ir,
    };

    // refine 兼容 mogu 的残差索引：始终写根级 residuals/（并尊重 --out-residual-dir）
    let residual_out_dir = cli
        .out_residual_dir
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(|| out_dir.join("residuals"));
    fs::create_dir_all(&residual_out_dir)
        .map_err(|e| format!("创建残差目录失败 {}: {e}", residual_out_dir.display()))?;
    for (idx, rr) in &refine_residuals {
        let p = residual_out_dir.join(format!("glyph_{idx:03}_residual.json"));
        let j = serde_json::to_string_pretty(rr).map_err(|e| format!("序列化残差失败: {e}"))?;
        atomic_write_bytes(&p, j.as_bytes())?;
    }

    let evidence_glyph_ids: Vec<String> =
        delta_entries.iter().map(|e| e.glyph_id.clone()).collect();
    let delta = DeltaReport {
        plate_id: state.plate_id.clone(),
        round_before,
        round_after,
        glyphs: delta_entries,
        evidence_glyph_ids,
    };

    validate_plate_ir(&plate_ir)
        .map_err(|errs| format!("refine 产物 IR 校验失败: {}", errs.join("; ")))?;

    atomic_write_bytes(
        &out_dir.join("ir.json"),
        serde_json::to_string_pretty(&plate_ir)
            .map_err(|e| format!("序列化 ir.json 失败: {e}"))?
            .as_bytes(),
    )?;
    atomic_write_bytes(
        &out_dir.join("fit_state.bin"),
        &encode_fit_state_bytes(&state)?,
    )?;
    atomic_write_bytes(
        &out_dir.join("delta.json"),
        serde_json::to_string_pretty(&delta)
            .map_err(|e| format!("序列化 delta.json 失败: {e}"))?
            .as_bytes(),
    )?;

    println!(
        "[Refine] round {} -> {} 完成 ({} glyphs, {}ms): mean_IoU={:.3}, mean_loss={:.4}",
        round_before,
        round_after,
        plate_ir.glyphs.len(),
        elapsed_ms,
        plate_ir.plate_stats.mean_final_iou,
        plate_ir.plate_stats.mean_final_loss
    );
    Ok(())
}

fn run_style_fit(cli: &CliArgs) -> Result<(), String> {
    let t0 = Instant::now();
    if cli.out_dir.is_none() && cli.out_ir.is_none() {
        return Err("style-fit 必须指定 --out-dir <dir> 或 --out-ir <ir.json>".into());
    }
    let mut req = if let Some(ref rpath) = cli.request_path {
        let raw = fs::read_to_string(rpath)
            .map_err(|e| format!("读取 style-fit request 失败 {rpath}: {e}"))?;
        serde_json::from_str::<StyleFitRequest>(&raw)
            .map_err(|e| format!("解析 style-fit request 失败: {e}"))?
    } else {
        StyleFitRequest {
            text: cli.text.clone(),
            script: cli.script.clone(),
            master: cli.master.clone(),
            num_candidates: cli.num_candidates,
            work_size_px: cli.work_size,
            seed: cli.seed,
            ..StyleFitRequest::default()
        }
    };
    if !cli.text.is_empty() {
        req.text = cli.text.clone();
    }
    if let Some(ss) = cli.style_strength {
        req.style_strength = ss;
    }
    if req.style_pack.is_none() {
        if let Some(ref sp_path) = cli.style_pack_path {
            let raw = fs::read_to_string(sp_path)
                .map_err(|e| format!("读取 style-pack 失败 {sp_path}: {e}"))?;
            let sp: StylePackIr =
                serde_json::from_str(&raw).map_err(|e| format!("解析 style-pack 失败: {e}"))?;
            req.style_pack = Some(sp);
        }
    }
    if req.resolved_text().trim().is_empty() {
        return Err("style-fit 必须指定 --text 或在 --request JSON 中提供 text/char".into());
    }

    let mut out = style_fit(&req);
    let (created_at, now_ms) = utc_now_iso8601();
    out.plate_ir.producer.created_at = created_at;
    out.plate_ir.producer.run_id = format!("style_fit_{now_ms}_{}", req.seed);
    out.plate_ir.plate_stats.elapsed_ms = t0.elapsed().as_millis() as u64;

    if out.plate_ir.glyphs.is_empty() {
        return Err(format!(
            "style-fit 未生成任何有效候选字形（warnings: {}）",
            out.plate_ir.warnings.join("; ")
        ));
    }
    validate_plate_ir(&out.plate_ir)
        .map_err(|errs| format!("style-fit 产物 IR 校验失败: {}", errs.join("; ")))?;

    if let Some(ref out_dir_str) = cli.out_dir {
        let out_dir = Path::new(out_dir_str);
        fs::create_dir_all(out_dir).map_err(|e| format!("创建 out-dir 失败 {out_dir_str}: {e}"))?;
        atomic_write_bytes(
            &out_dir.join("ir.json"),
            serde_json::to_string_pretty(&out.plate_ir)
                .map_err(|e| format!("序列化 style-fit ir.json 失败: {e}"))?
                .as_bytes(),
        )?;
        let mut header_ir = out.plate_ir.clone();
        header_ir.glyphs.clear();
        for (idx, (gir, (_gid, ws, ink))) in out
            .plate_ir
            .glyphs
            .iter()
            .zip(out.preview_inks.iter())
            .enumerate()
        {
            let cand_dir = out_dir.join(format!("cand_{idx:03}"));
            let mut single_ir = header_ir.clone();
            single_ir.glyphs.push(gir.clone());
            atomic_write_bytes(
                &cand_dir.join("ir.json"),
                serde_json::to_string_pretty(&single_ir)
                    .map_err(|e| format!("序列化候选 ir.json 失败: {e}"))?
                    .as_bytes(),
            )?;
            if let Some(ref sc) = gir.style_candidate {
                let energy_obj = serde_json::json!({
                    "glyph_id": gir.glyph_id,
                    "candidate_id": sc.candidate_id,
                    "initializer": sc.initializer,
                    "constraints_satisfied": sc.constraints_satisfied,
                    "energy": sc.energy,
                });
                atomic_write_bytes(
                    &cand_dir.join("energy.json"),
                    serde_json::to_string_pretty(&energy_obj)
                        .map_err(|e| format!("序列化 energy.json 失败: {e}"))?
                        .as_bytes(),
                )?;
            }
            let rgba = render_gray_ink_rgba(ink, *ws);
            if let Some(png) = encode_png(*ws, *ws, &rgba) {
                atomic_write_bytes(&cand_dir.join("render.png"), &png)?;
                let legacy_p = out_dir
                    .join("glyphs")
                    .join(format!("{idx:03}"))
                    .join("render.png");
                atomic_write_bytes(&legacy_p, &png)?;
            }
        }
    }
    if let Some(ref ir_path) = cli.out_ir {
        atomic_write_bytes(
            Path::new(ir_path),
            serde_json::to_string_pretty(&out.plate_ir)
                .map_err(|e| format!("序列化 style-fit ir 失败: {e}"))?
                .as_bytes(),
        )?;
    }

    println!(
        "[StyleFit] 生成 {} 个候选字形 ({}ms, kind={}, accepted=null)",
        out.plate_ir.glyphs.len(),
        out.plate_ir.plate_stats.elapsed_ms,
        out.plate_ir.kind
    );
    Ok(())
}

fn collect_harvest_ir_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let rd =
        fs::read_dir(dir).map_err(|e| format!("读取 harvest 目录失败 {}: {e}", dir.display()))?;
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_harvest_ir_files(&p, out)?;
        } else if p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("json") {
            let fname = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if matches!(
                fname,
                "style_pack.json"
                    | "energy.json"
                    | "delta.json"
                    | "residual.json"
                    | "batch_summary.json"
            ) || fname.ends_with("_residual.json")
            {
                continue;
            }
            out.push(p);
        }
    }
    Ok(())
}

fn run_harvest(cli: &CliArgs) -> Result<(), String> {
    let mut paths: Vec<PathBuf> = cli.harvest_inputs.iter().map(PathBuf::from).collect();
    if let Some(ref dir) = cli.harvest_in_dir {
        collect_harvest_ir_files(Path::new(dir), &mut paths)?;
    }
    paths.sort();
    paths.dedup();
    if paths.is_empty() {
        return Err("harvest 需要至少一份 IR JSON（使用 --input / --inputs / --in-dir）".into());
    }

    let mut plates = Vec::with_capacity(paths.len());
    let mut used_files = Vec::new();
    let mut skipped_files = Vec::new();
    for p in &paths {
        let raw = match fs::read_to_string(p) {
            Ok(r) => r,
            Err(e) => {
                skipped_files.push(format!("{}: read error ({e})", p.display()));
                continue;
            }
        };
        match serde_json::from_str::<PlateIr>(&raw) {
            Ok(ir) if ir.ir_version == CALLIG_IR_VERSION || ir.ir_version == "callig-ir/2.0" => {
                used_files.push(p.to_string_lossy().into_owned());
                plates.push(ir);
            }
            Ok(ir) => {
                skipped_files.push(format!(
                    "{}: unsupported ir_version '{}'",
                    p.display(),
                    ir.ir_version
                ));
            }
            Err(e) => {
                skipped_files.push(format!("{}: invalid PlateIr JSON ({e})", p.display()));
            }
        }
    }
    if plates.is_empty() {
        return Err(format!(
            "harvest 未找到任何有效 PlateIr（跳过 {} 个文件: {}）",
            skipped_files.len(),
            skipped_files.join("; ")
        ));
    }

    let mut sp = aggregate_plates_to_style_pack(&plates, &cli.style_id);
    let (created_at, _) = utc_now_iso8601();
    sp.created_at = Some(created_at);
    sp.input_files = used_files;
    for s in skipped_files {
        sp.warnings.push(format!("skipped input: {s}"));
    }
    let out_path = cli
        .harvest_out
        .clone()
        .or_else(|| cli.out_dir.as_ref().map(|d| format!("{d}/style_pack.json")))
        .ok_or("harvest 必须提供 --out <style_pack.json> 或 --out-dir <dir>")?;
    let json =
        serde_json::to_string_pretty(&sp).map_err(|e| format!("序列化 StylePackIr 失败: {e}"))?;
    atomic_write_bytes(Path::new(&out_path), json.as_bytes())?;

    println!(
        "[Harvest] 聚合 {} 版 -> {} ({} glyphs, accepted={}, N_eff={:.2}, radicals={})",
        plates.len(),
        out_path,
        sp.total_glyphs,
        sp.accepted_glyphs,
        sp.n_eff,
        sp.radical_prototypes.len()
    );
    Ok(())
}

fn is_safe_job_id(id: &str) -> bool {
    !id.is_empty()
        && !id.contains("..")
        && !id.contains('/')
        && !id.contains('\\')
        && !id.starts_with('.')
}

fn is_valid_existing_ir(path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(ir) = serde_json::from_str::<PlateIr>(&raw) else {
        return false;
    };
    validate_plate_ir(&ir).is_ok()
}

fn run_batch(cli: &CliArgs) -> Result<(), String> {
    use std::collections::HashSet;
    use std::sync::Mutex;

    let manifest_path = cli
        .manifest_path
        .as_deref()
        .ok_or("batch 子命令必须提供 --manifest <jobs.jsonl>")?;
    let out_root = cli
        .out_root
        .as_deref()
        .or(cli.out_dir.as_deref())
        .ok_or("batch 子命令必须提供 --out-root <dir>")?;

    let raw = fs::read_to_string(manifest_path)
        .map_err(|e| format!("读取 batch manifest 失败 {manifest_path}: {e}"))?;
    fs::create_dir_all(out_root).map_err(|e| format!("创建 out-root 失败 {out_root}: {e}"))?;

    #[derive(serde::Serialize)]
    struct BatchJobSummary {
        job_id: String,
        status: String,
        elapsed_ms: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    }

    let mut total = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut pending: Vec<(String, CliArgs)> = Vec::new();
    let mut summaries: Vec<BatchJobSummary> = Vec::new();

    for (line_idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        total += 1;
        let job: BatchJobLine = match serde_json::from_str(trimmed) {
            Ok(j) => j,
            Err(e) => {
                let err = format!("line {}: JSON 解析失败: {e}", line_idx + 1);
                eprintln!("[Batch ERROR] {err}");
                failed += 1;
                summaries.push(BatchJobSummary {
                    job_id: format!("line_{}", line_idx + 1),
                    status: "failed".into(),
                    elapsed_ms: 0,
                    error: Some(err),
                });
                continue;
            }
        };
        let job_id = job
            .job_id
            .clone()
            .or_else(|| job.req.plate_id.clone())
            .unwrap_or_else(|| format!("job_{line_idx:04}"));
        if !is_safe_job_id(&job_id) {
            let err = format!("不安全的 job_id '{job_id}'（禁止路径穿越或空值）");
            eprintln!("[Batch ERROR] {err}");
            failed += 1;
            summaries.push(BatchJobSummary {
                job_id,
                status: "failed".into(),
                elapsed_ms: 0,
                error: Some(err),
            });
            continue;
        }
        if !seen_ids.insert(job_id.clone()) {
            let err = format!("重复的 job_id '{job_id}'");
            eprintln!("[Batch ERROR] {err}");
            failed += 1;
            summaries.push(BatchJobSummary {
                job_id,
                status: "failed".into(),
                elapsed_ms: 0,
                error: Some(err),
            });
            continue;
        }
        let job_out = Path::new(out_root).join(&job_id);
        if cli.resume && is_valid_existing_ir(&job_out.join("ir.json")) {
            skipped += 1;
            summaries.push(BatchJobSummary {
                job_id,
                status: "skipped".into(),
                elapsed_ms: 0,
                error: None,
            });
            continue;
        }

        let mut sub_cli = CliArgs {
            subcommand: Subcommand::FitPlate,
            request_path: None,
            image_path: None,
            synth_specimen_path: None,
            text: String::new(),
            script: cli.script.clone(),
            layout: cli.layout.clone(),
            master: cli.master.clone(),
            work_id: cli.work_id.clone(),
            plate_id: Some(job_id.clone()),
            provenance_grade: cli.provenance_grade.clone(),
            variant: cli.variant.clone(),
            work_size: cli.work_size,
            passes: cli.passes,
            seed: cli.seed,
            jobs: cli.jobs,
            crop_manifest_path: None,
            evidence_level: cli.evidence_level.clone(),
            out_dir: Some(job_out.to_string_lossy().into_owned()),
            out_json: None,
            out_ir: None,
            validate_ir: cli.validate_ir,
            validate_only_ir: None,
            state_path: None,
            constraints_path: None,
            weight_map_path: None,
            max_local_steps: cli.max_local_steps,
            out_residual_dir: Some(job_out.join("residuals").to_string_lossy().into_owned()),
            out_compare: if cli.evidence_level == "none" {
                None
            } else {
                Some(job_out.join("compare.png").to_string_lossy().into_owned())
            },
            profile_path: None,
            style_pack_path: None,
            num_candidates: cli.num_candidates,
            style_strength: None,
            harvest_inputs: Vec::new(),
            harvest_in_dir: None,
            harvest_out: None,
            style_id: cli.style_id.clone(),
            manifest_path: None,
            out_root: None,
            resume: false,
            synthesize_text: None,
            out_synth: None,
            synth_master: None,
            synth_brush: cli.synth_brush.clone(),
            synth_water: cli.synth_water,
            synth_size_scale: cli.synth_size_scale,
            synth_crispness: cli.synth_crispness,
            synth_tip_ink: cli.synth_tip_ink,
            synth_seal: false,
            bench_scripts: Vec::new(),
            bench_work_sizes: Vec::new(),
        };
        apply_request_file_to_cli(&mut sub_cli, &job.req);
        pending.push((job_id, sub_cli));
    }

    let workers = cli.jobs.unwrap_or(1).clamp(1, pending.len().max(1));
    let queue = Mutex::new(pending.into_iter());
    let results: Mutex<Vec<BatchJobSummary>> = Mutex::new(Vec::new());

    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let next_job = {
                    let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
                    q.next()
                };
                let Some((job_id, sub_cli)) = next_job else {
                    break;
                };
                let jt0 = Instant::now();
                let res = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_fit_plate(&sub_cli)
                })) {
                    Ok(r) => r,
                    Err(_) => Err("worker panicked during fit-plate".to_string()),
                };
                let elapsed_ms = jt0.elapsed().as_millis() as u64;
                let entry = match res {
                    Ok(()) => BatchJobSummary {
                        job_id,
                        status: "ok".into(),
                        elapsed_ms,
                        error: None,
                    },
                    Err(e) => {
                        eprintln!("[Batch ERROR] job {job_id}: {e}");
                        BatchJobSummary {
                            job_id,
                            status: "failed".into(),
                            elapsed_ms,
                            error: Some(e),
                        }
                    }
                };
                results
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(entry);
            });
        }
    });

    let mut ok = 0usize;
    for r in results.into_inner().unwrap_or_else(|e| e.into_inner()) {
        if r.status == "ok" {
            ok += 1;
        } else {
            failed += 1;
        }
        summaries.push(r);
    }
    // Deterministic summary order regardless of worker completion order.
    summaries.sort_by(|a, b| a.job_id.cmp(&b.job_id));

    let summary_json = serde_json::json!({
        "total": total,
        "ok": ok,
        "skipped": skipped,
        "failed": failed,
        "workers": workers,
        "jobs": summaries,
    });
    atomic_write_bytes(
        &Path::new(out_root).join("batch_summary.json"),
        serde_json::to_string_pretty(&summary_json)
            .map_err(|e| format!("序列化 batch_summary.json 失败: {e}"))?
            .as_bytes(),
    )?;

    println!(
        "[Batch] total={total}, ok={ok}, skipped={skipped}, failed={failed}, workers={workers}"
    );
    if failed > 0 {
        return Err(format!(
            "batch 有 {failed}/{total} 个任务失败（详见 batch_summary.json）"
        ));
    }
    Ok(())
}

fn run_validate(cli: &CliArgs) -> Result<(), String> {
    let ir_path = cli
        .validate_only_ir
        .as_deref()
        .ok_or("validate 子命令必须提供 --ir <ir.json>")?;
    let raw =
        fs::read_to_string(ir_path).map_err(|e| format!("读取 IR 文件失败 {ir_path}: {e}"))?;
    let ir: PlateIr =
        serde_json::from_str(&raw).map_err(|e| format!("解析 callig-ir/2.0 JSON 失败: {e}"))?;
    match validate_plate_ir(&ir) {
        Ok(()) => {
            println!(
                "[OK] callig-ir/2.0 校验通过: {} (kind={}, {} glyphs)",
                ir_path,
                ir.kind,
                ir.glyphs.len()
            );
            Ok(())
        }
        Err(errs) => {
            for e in &errs {
                eprintln!("[IR ERROR] {e}");
            }
            Err(format!("校验发现 {} 处错误", errs.len()))
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct BenchmarkCaseReport {
    script: String,
    work_size_px: u32,
    multires_pyramid: bool,
    glyph_count: usize,
    elapsed_ms: u64,
    ms_per_glyph: f64,
    mean_iou: f32,
    mean_l1: f32,
    skeleton_dist_em: f32,
    endpoint_err_em: f32,
    water_err: f32,
    size_scale_err: f32,
    refine_ms_per_glyph: f64,
    validate_ir_ok: bool,
    topology_sources: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct BenchmarkSummaryReport {
    text: String,
    seed: u64,
    cases: Vec<BenchmarkCaseReport>,
    validate_pass_rate: f32,
    pyramid_speedup_ratio: Option<f64>,
    pyramid_iou_delta: Option<f32>,
}

fn run_benchmark(cli: &CliArgs) -> Result<(), String> {
    let mut cases: Vec<BenchmarkCaseReport> = Vec::new();
    let mut pass_cnt = 0usize;
    let mut first_hi_case: Option<(String, u32, u64, f32)> = None;

    println!(
        "{:<10} {:>6} {:>7} {:>9} {:>7} {:>7} {:>8} {:>8} {:>7} {:>7} {:>6}",
        "script",
        "ws",
        "pyramid",
        "ms/glyph",
        "IoU",
        "L1",
        "skel_em",
        "end_em",
        "w_err",
        "ref_ms",
        "IR_OK"
    );

    for script in &cli.bench_scripts {
        let mut synth_cli = CliArgs {
            subcommand: Subcommand::FitPlate,
            request_path: None,
            image_path: None,
            synth_specimen_path: None,
            text: cli.text.clone(),
            script: script.clone(),
            layout: "vertical_rtl".into(),
            master: cli.master.clone(),
            work_id: None,
            plate_id: None,
            provenance_grade: "synthetic_benchmark".into(),
            variant: cli.variant.clone(),
            work_size: 128,
            passes: cli.passes,
            seed: cli.seed,
            jobs: cli.jobs,
            crop_manifest_path: None,
            evidence_level: "minimal".into(),
            out_dir: None,
            out_json: None,
            out_ir: None,
            validate_ir: false,
            validate_only_ir: None,
            state_path: None,
            constraints_path: None,
            weight_map_path: None,
            max_local_steps: 8,
            out_residual_dir: None,
            out_compare: None,
            profile_path: None,
            style_pack_path: None,
            num_candidates: 3,
            style_strength: None,
            harvest_inputs: Vec::new(),
            harvest_in_dir: None,
            harvest_out: None,
            style_id: "bench".into(),
            manifest_path: None,
            out_root: None,
            resume: false,
            synthesize_text: None,
            out_synth: None,
            synth_master: None,
            synth_brush: cli.synth_brush.clone(),
            synth_water: cli.synth_water,
            synth_size_scale: cli.synth_size_scale,
            synth_crispness: cli.synth_crispness,
            synth_tip_ink: cli.synth_tip_ink,
            synth_seal: false,
            bench_scripts: Vec::new(),
            bench_work_sizes: Vec::new(),
        };
        let (w, h, rgba, gt_mat) = synthesize_ground_truth_plate(&synth_cli);
        let img_sha = sha256_hex(&rgba);

        for &ws in &cli.bench_work_sizes {
            synth_cli.work_size = ws;
            let cfg = FitCalligraphyConfig {
                script: script.clone(),
                master_hint: cli.master.clone(),
                layout_mode: "vertical_rtl".into(),
                script_variant: cli.variant.clone(),
                work_size_px: ws,
                inner_passes: cli.passes,
                seed: cli.seed,
                enable_multires_pyramid: true,
            };
            let t0 = Instant::now();
            let mut fit_res =
                fit_calligraphy_plate_with_manifest(&rgba, w, h, &cli.text, &cfg, None);
            let elapsed_ms = t0.elapsed().as_millis() as u64;
            let n_glyphs = fit_res.characters.len().max(1);
            let ms_per_glyph = elapsed_ms as f64 / n_glyphs as f64;

            let meta = IrExportMeta {
                plate_id: format!("bench_{script}_{ws}"),
                image_path: "synthetic://benchmark".into(),
                image_sha256: img_sha.clone(),
                image_width: w,
                image_height: h,
                layout_mode: "vertical_rtl".into(),
                script_variant: cli.variant.clone(),
                master_id: cli.master.clone(),
                work_id: Some("benchmark".into()),
                provenance_grade: "synthetic_benchmark".into(),
                crop_manifest_id: None,
                seed: cli.seed,
                run_id: format!("bench_{script}_{ws}"),
                commit: option_env!("YANSHI_GIT_COMMIT").unwrap_or("next").into(),
                created_at: utc_now_iso8601().0,
                config_fingerprint: sha256_hex(format!("{script}:{ws}:{}", cli.seed).as_bytes()),
                fit_round: 0,
                compute_real_replay_hash: false,
                kind: "plate_fit".into(),
            };
            let (plate_ir, _residuals) = export_plate_ir(&fit_res, &meta);
            let validate_ok = validate_plate_ir(&plate_ir).is_ok();
            if validate_ok {
                pass_cnt += 1;
            }
            let skel_em = if plate_ir.glyphs.is_empty() {
                0.0
            } else {
                plate_ir
                    .glyphs
                    .iter()
                    .map(|g| g.quality.metrics.skeleton_dist_em)
                    .sum::<f32>()
                    / plate_ir.glyphs.len() as f32
            };
            let end_em = if plate_ir.glyphs.is_empty() {
                0.0
            } else {
                plate_ir
                    .glyphs
                    .iter()
                    .map(|g| g.quality.metrics.endpoint_err_em)
                    .sum::<f32>()
                    / plate_ir.glyphs.len() as f32
            };

            // 单字 ROI 精修耗时基准
            let t_ref = Instant::now();
            if let Some(fc0) = fit_res.characters.first_mut() {
                let mut unit_mat = fit_res.fitted_material.clone();
                unit_mat.size_scale = 1.0;
                let _ = refine_glyph_roi(
                    fc0,
                    &unit_mat,
                    ws,
                    cli.seed,
                    &AgentConstraints::default(),
                    None,
                    6,
                );
            }
            let refine_ms = t_ref.elapsed().as_secs_f64() * 1000.0;

            let water_err = (fit_res.fitted_material.water_load - gt_mat.water_load).abs();
            let size_scale_err = (fit_res.fitted_material.size_scale - gt_mat.size_scale).abs();
            let topo_sources: Vec<String> = fit_res
                .characters
                .iter()
                .map(|c| c.topology_source.clone())
                .collect();

            println!(
                "{:<10} {:>6} {:>7} {:>9.1} {:>7.3} {:>7.4} {:>8.2} {:>8.2} {:>7.3} {:>7.1} {:>6}",
                script,
                ws,
                if ws >= 256 { "128->hi" } else { "native" },
                ms_per_glyph,
                fit_res.mean_final_iou,
                fit_res.mean_final_l1,
                skel_em,
                end_em,
                water_err,
                refine_ms,
                if validate_ok { "PASS" } else { "FAIL" }
            );

            if ws >= 256 && first_hi_case.is_none() {
                first_hi_case = Some((script.clone(), ws, elapsed_ms, fit_res.mean_final_iou));
            }

            cases.push(BenchmarkCaseReport {
                script: script.clone(),
                work_size_px: ws,
                multires_pyramid: ws >= 256,
                glyph_count: fit_res.characters.len(),
                elapsed_ms,
                ms_per_glyph,
                mean_iou: fit_res.mean_final_iou,
                mean_l1: fit_res.mean_final_l1,
                skeleton_dist_em: skel_em,
                endpoint_err_em: end_em,
                water_err,
                size_scale_err,
                refine_ms_per_glyph: refine_ms,
                validate_ir_ok: validate_ok,
                topology_sources: topo_sources,
            });
        }
    }

    // 实测 128->hi 金字塔 vs 原生全分辨率加速比
    let mut pyramid_speedup_ratio = None;
    let mut pyramid_iou_delta = None;
    if let Some((script, hi_ws, pyr_ms, pyr_iou)) = first_hi_case {
        let synth_cli = CliArgs {
            subcommand: Subcommand::FitPlate,
            request_path: None,
            image_path: None,
            synth_specimen_path: None,
            text: cli.text.clone(),
            script: script.clone(),
            layout: "vertical_rtl".into(),
            master: cli.master.clone(),
            work_id: None,
            plate_id: None,
            provenance_grade: "synthetic_benchmark".into(),
            variant: cli.variant.clone(),
            work_size: hi_ws,
            passes: cli.passes,
            seed: cli.seed,
            jobs: cli.jobs,
            crop_manifest_path: None,
            evidence_level: "minimal".into(),
            out_dir: None,
            out_json: None,
            out_ir: None,
            validate_ir: false,
            validate_only_ir: None,
            state_path: None,
            constraints_path: None,
            weight_map_path: None,
            max_local_steps: 8,
            out_residual_dir: None,
            out_compare: None,
            profile_path: None,
            style_pack_path: None,
            num_candidates: 3,
            style_strength: None,
            harvest_inputs: Vec::new(),
            harvest_in_dir: None,
            harvest_out: None,
            style_id: "bench".into(),
            manifest_path: None,
            out_root: None,
            resume: false,
            synthesize_text: None,
            out_synth: None,
            synth_master: None,
            synth_brush: cli.synth_brush.clone(),
            synth_water: cli.synth_water,
            synth_size_scale: cli.synth_size_scale,
            synth_crispness: cli.synth_crispness,
            synth_tip_ink: cli.synth_tip_ink,
            synth_seal: false,
            bench_scripts: Vec::new(),
            bench_work_sizes: Vec::new(),
        };
        let (w, h, rgba, _) = synthesize_ground_truth_plate(&synth_cli);
        let native_cfg = FitCalligraphyConfig {
            script: script.clone(),
            master_hint: cli.master.clone(),
            layout_mode: "vertical_rtl".into(),
            script_variant: cli.variant.clone(),
            work_size_px: hi_ws,
            inner_passes: cli.passes,
            seed: cli.seed,
            enable_multires_pyramid: false,
        };
        let t_nat = Instant::now();
        let nat_res =
            fit_calligraphy_plate_with_manifest(&rgba, w, h, &cli.text, &native_cfg, None);
        let nat_ms = t_nat.elapsed().as_millis() as u64;
        let ratio = nat_ms.max(1) as f64 / pyr_ms.max(1) as f64;
        let iou_delta = pyr_iou - nat_res.mean_final_iou;
        pyramid_speedup_ratio = Some(ratio);
        pyramid_iou_delta = Some(iou_delta);
        println!(
            "Pyramid ({script} 128->{hi_ws} vs native {hi_ws}): {pyr_ms}ms vs {nat_ms}ms => {ratio:.2}x speedup (IoU delta: {iou_delta:+.3})"
        );
    }

    let validate_pass_rate = if cases.is_empty() {
        1.0
    } else {
        pass_cnt as f32 / cases.len() as f32
    };
    let summary = BenchmarkSummaryReport {
        text: cli.text.clone(),
        seed: cli.seed,
        cases,
        validate_pass_rate,
        pyramid_speedup_ratio,
        pyramid_iou_delta,
    };

    if let Some(ref out_p) = cli.harvest_out.as_ref().or(cli.out_json.as_ref()) {
        let json = serde_json::to_string_pretty(&summary)
            .map_err(|e| format!("序列化 benchmark 报告失败: {e}"))?;
        atomic_write_bytes(Path::new(out_p), json.as_bytes())?;
        println!("Benchmark JSON 已写入: {out_p}");
    }
    Ok(())
}

fn main() {
    let mut cli = parse_args();
    // 统一书体名（kai/running/cursive/clerical/seal -> kaishu/xingshu/caoshu/lishu/zhuanshu）
    cli.script = normalize_script_name(&cli.script);

    // 全局并行度配置（batch 模式已启动多 OS 工作线程，预算 Rayon 线程避免 N×N 过载）
    if let Some(j) = cli.jobs.filter(|&n| n >= 1) {
        if cli.subcommand == Subcommand::Batch && j > 1 {
            let avail = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(j);
            let rayon_budget = (avail / j).max(1);
            env::set_var("RAYON_NUM_THREADS", rayon_budget.to_string());
        } else {
            env::set_var("RAYON_NUM_THREADS", j.to_string());
        }
    }

    // 兼容 legacy 直接传入 `--ir <path>`
    if cli.validate_only_ir.is_some() && cli.subcommand == Subcommand::FitPlate {
        cli.subcommand = Subcommand::Validate;
    }

    // fit-plate / fit-single 支持 --request <json>
    if matches!(cli.subcommand, Subcommand::FitPlate | Subcommand::FitSingle) {
        if let Some(ref rpath) = cli.request_path.clone() {
            let raw = fs::read_to_string(rpath).unwrap_or_else(|e| {
                eprintln!("读取 request JSON 失败 {rpath}: {e}");
                process::exit(2);
            });
            let req: FitPlateRequestFile = serde_json::from_str(&raw).unwrap_or_else(|e| {
                eprintln!("解析 request JSON 失败 {rpath}: {e}");
                process::exit(2);
            });
            apply_request_file_to_cli(&mut cli, &req);
        }
        if cli.subcommand == Subcommand::FitSingle {
            cli.layout = "single_char".into();
        }
    }

    let res = match cli.subcommand {
        Subcommand::FitPlate | Subcommand::FitSingle => run_fit_plate(&cli),
        Subcommand::Refine => run_refine(&cli),
        Subcommand::StyleFit => run_style_fit(&cli),
        Subcommand::Harvest => run_harvest(&cli),
        Subcommand::Batch => run_batch(&cli),
        Subcommand::Validate => run_validate(&cli),
        Subcommand::Benchmark => run_benchmark(&cli),
    };

    if let Err(e) = res {
        eprintln!("[ERROR] {e}");
        process::exit(1);
    }
}
