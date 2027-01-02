//! `yanshi-anim` — 偃师动画视频渲染与实验 CLI（严格参数校验，杜绝静默钳位与静默覆盖）。
//!
//! 用法示例：
//! - `yanshi-anim demo tadpoles out.mp4 [--width 1280] [--height 720] [--fps 24] [--frames 96] [--force]`
//! - `yanshi-anim demo product-ad out.mp4`
//! - `yanshi-anim demo cartoon out.mp4`
//! - `yanshi-anim render project.json out.mp4 [--scale 1.0] [--onion-skin] [--force]`

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use yanshi_animation::{
    audit_animation_qc, auto_split_character_parts, build_articulated_rig_project, build_sequenced_skinned_rig_project_ex, generate_facial_swap_frames, build_skinned_rig_project_with_action, parse_action_sequence_spec, RigActionPreset,
    build_multi_actor_studio_project, export_animation_with_audio, extract_cel_grid_preserve_parts,
    extract_scene_layers, load_image_rgba, save_split_parts_to_dir, AudioClip, StudioSceneSpec,
    CharacterProfile, PartSplitConfig,
    auto_fix_manifest_hygiene, export_animation, run_preflight_heuristic_suite, export_shot_sequence, presets, run_manifest_preflight, AnimationEngine,
    AnimationProject, CelLibraryManifest, ExportFormat, ExportOptions, OnionSkinConfig,
    ShotSequence,
};

fn usage() {
    eprintln!(
        "用法:\n\
         \x20 yanshi-anim demo <tadpoles|product-ad|cartoon> <输出路径(.mp4|.webm|.mov|.gif|.apng|目录)> [选项]\n\
         \x20 yanshi-anim render <工程.json> <输出路径> [选项]\n\
         \x20 yanshi-anim render-seq <多镜头序列.json> <输出路径> [选项]\n\
         \x20 yanshi-anim preflight <cel_manifest.json> [--fix] [--optimize] [--json]\n\
         \x20 yanshi-anim split-parts <角色或画作.png> <输出目录> [--profile cartoon|biped|quadruped] [--bleed 6] [--bg <背景.png>] [--render-demo <out.mp4>] [--json]\n\
         \x20 yanshi-anim studio-qc <原画表.png> --rows <r> --cols <c> [--json]\n\
         \x20 yanshi-anim extract-scene <场景画作.png> <输出目录> [--bg-tol 32] [--min-px 250] [--json]\n\
         \x20 yanshi-anim direct-scene <多角色场景.json> <输出.mp4> [--work-dir <目录>] [--audio <音轨.wav>] [--auto-foley]\n\
         \x20 yanshi-anim direct-episode <电视剧集分镜.json> <输出.mp4> [--work-dir <目录>]\n\n\
         选项:\n\
         \x20 --width <px>        画布宽（16..=7680，默认 640）\n\
         \x20 --height <px>       画布高（16..=4320，默认 360）\n\
         \x20 --fps <n>           帧率（1..=120，默认 24）\n\
         \x20 --frames <n>        总帧数（1..=36000，默认 96）\n\
         \x20 --scale <f>         预览缩放倍率（0.1..=4.0，默认 1.0）\n\
         \x20 --draft             草稿预览模式（自动设为 0.5x 分辨率以快速试错）\n\
         \x20 --from-frame <n>    起始渲染帧（含，单镜头区间重渲）\n\
         \x20 --to-frame <n>      结束渲染帧（含，单镜头区间重渲）\n\
         \x20 --crf <n>           编码质量 CRF（0..=51，默认 18）\n\
         \x20 --onion-skin        开启洋葱皮叠加调试\n\
         \x20 --save-json <path>  导出动画工程 JSON 文件\n\
         \x20 -f, --force         允许覆盖已存在的输出文件"
    );
}

fn parse_u32_bounded(flag: &str, raw: &str, min: u32, max: u32) -> Result<u32, String> {
    let v: u32 = raw
        .parse()
        .map_err(|_| format!("参数 {flag} 值非法: `{raw}`（必须为整数）"))?;
    if v < min || v > max {
        return Err(format!("参数 {flag} 超出合法范围: {v}（允许 {min}..={max}）"));
    }
    Ok(v)
}

fn parse_f32_bounded(flag: &str, raw: &str, min: f32, max: f32) -> Result<f32, String> {
    let v: f32 = raw
        .parse()
        .map_err(|_| format!("参数 {flag} 值非法: `{raw}`（必须为浮点数）"))?;
    if !v.is_finite() || v < min || v > max {
        return Err(format!("参数 {flag} 超出合法范围: {v}（允许 {min}..={max}）"));
    }
    Ok(v)
}

/// 严格校验输出路径扩展名：仅接受已知视频/动图扩展名，或无扩展名的 PNG 序列目录（拒绝未知扩展名静默回退）。
fn resolve_strict_format(path: &Path) -> Result<ExportFormat, String> {
    match path.extension().and_then(|e| e.to_str()) {
        None => Ok(ExportFormat::PngSequence),
        Some(ext) => match ext.to_ascii_lowercase().as_str() {
            "mp4" | "m4v" => Ok(ExportFormat::Mp4H264),
            "webm" => Ok(ExportFormat::WebmVp9Alpha),
            "mov" => Ok(ExportFormat::ProRes4444Alpha),
            "gif" => Ok(ExportFormat::Gif),
            "apng" | "png" => Ok(ExportFormat::Apng),
            other => Err(format!(
                "不支持的输出扩展名 `.{other}`（支持 .mp4 / .webm / .mov / .gif / .apng，或无扩展名目录导出 PNG 序列）"
            )),
        },
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|s| s.as_str()) == Some("split-parts") {
        if args.len() < 4 {
            eprintln!("用法: yanshi-anim split-parts <角色或画作.png> <输出目录> [--profile cartoon|biped|quadruped] [--bleed 6] [--bg <背景.png>] [--render-demo <out.mp4>] [--json]");
            return ExitCode::from(2);
        }
        let img_path = &args[2];
        let out_dir = PathBuf::from(&args[3]);
        let json_mode = args.iter().any(|a| a == "--json");
        let skinned_mode = args.iter().any(|a| a == "--skinned");
        let facial_acting = args.iter().any(|a| a == "--facial-acting");
        let mut profile = CharacterProfile::CartoonMascot;
        let mut bleed = 6usize;
        let mut bg_path: Option<String> = None;
        let mut demo_mp4: Option<PathBuf> = None;
        let mut action_preset = RigActionPreset::IdleWave;
        let mut action_seq_spec: Option<String> = None;
        let mut j = 4;
        while j < args.len() {
            match args[j].as_str() {
                "--profile" => {
                    if let Some(v) = args.get(j + 1) {
                        profile = match v.as_str() {
                            "biped" => CharacterProfile::Biped,
                            "quadruped" => CharacterProfile::Quadruped,
                            _ => CharacterProfile::CartoonMascot,
                        };
                    }
                    j += 2;
                }
                "--bleed" => {
                    if let Some(v) = args.get(j + 1).and_then(|s| s.parse::<usize>().ok()) {
                        bleed = v.min(24);
                    }
                    j += 2;
                }
                "--bg" => {
                    bg_path = args.get(j + 1).cloned();
                    j += 2;
                }
                "--actions" => {
                    action_seq_spec = args.get(j + 1).cloned();
                    j += 2;
                }
                "--action" => {
                    if let Some(v) = args.get(j + 1) {
                        action_preset = RigActionPreset::from_name(v);
                    }
                    j += 2;
                }
                "--render-demo" => {
                    demo_mp4 = args.get(j + 1).map(PathBuf::from);
                    j += 2;
                }
                "--json" => j += 1,
                _ => j += 1,
            }
        }
        let loaded = match load_image_rgba(img_path) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("[split-parts] 读取图像失败: {e}");
                return ExitCode::from(2);
            }
        };
        let split = auto_split_character_parts(
            &loaded.pixels,
            loaded.width as usize,
            loaded.height as usize,
            PartSplitConfig { profile, seam_bleed_px: bleed, ..Default::default() },
        );
        let (metas, sheet_path) = match save_split_parts_to_dir(&loaded.pixels, &split, &out_dir) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[split-parts] 保存分件失败: {e}");
                return ExitCode::from(2);
            }
        };
        let mut rendered_demo_path: Option<String> = None;
        if let Some(mp4_out) = demo_mp4 {
            let facial_lib = if facial_acting {
                generate_facial_swap_frames(&metas, &out_dir).ok().flatten()
            } else {
                None
            };
            let proj = if let Some(ref spec) = action_seq_spec {
                let segs = parse_action_sequence_spec(spec);
                build_sequenced_skinned_rig_project_ex(
                    "Yanshi Action Blend + Facial Acting Demo",
                    1280,
                    720,
                    24,
                    bg_path.as_deref(),
                    &metas,
                    240.0,
                    660.0 - (loaded.height as f32),
                    1.0,
                    &segs,
                    facial_lib.as_ref(),
                )
            } else if skinned_mode {
                build_skinned_rig_project_with_action(
                    "Yanshi DQS Soft-Skinned Rig Demo",
                    1280,
                    720,
                    24,
                    72,
                    bg_path.as_deref(),
                    &metas,
                    640.0 - (loaded.width as f32 * 0.5),
                    660.0 - (loaded.height as f32),
                    1.0,
                    action_preset,
                )
            } else {
                build_articulated_rig_project(
                    "Yanshi Auto-Split Rig Demo",
                    1280,
                    720,
                    24,
                    72,
                    bg_path.as_deref(),
                    &metas,
                    640.0 - (loaded.width as f32 * 0.5),
                    660.0 - (loaded.height as f32),
                    1.0,
                )
            };
            let mut engine = AnimationEngine::new(proj);
            let opts = ExportOptions {
                format: ExportFormat::Mp4H264,
                crf: 18,
                scale: 1.0,
                ..Default::default()
            };
            if let Err(e) = export_animation(&mut engine, &mp4_out, opts) {
                eprintln!("[split-parts] 渲染演示视频失败: {e}");
                return ExitCode::from(2);
            }
            rendered_demo_path = Some(mp4_out.to_string_lossy().into_owned());
        }
        if json_mode {
            let out_json = serde_json::json!({
                "neck_y": split.neck_y,
                "hip_y": split.hip_y,
                "spine_x": split.spine_x,
                "inspection_sheet": sheet_path,
                "demo_video": rendered_demo_path,
                "parts": metas,
            });
            println!("{}", serde_json::to_string_pretty(&out_json).unwrap_or_default());
        } else {
            println!(
                "[split-parts] 成功拆解 {} 个独立动画图层 (neck_y={}, hip_y={}, spine_x={:.1})",
                metas.len(), split.neck_y, split.hip_y, split.spine_x
            );
            for m in &metas {
                println!(
                    "  - {:8} z={:2} parent={:<6} pivot=({:5.1},{:5.1}) px={}",
                    m.name,
                    m.z_index,
                    m.parent.as_deref().unwrap_or("root"),
                    m.pivot_x,
                    m.pivot_y,
                    m.pixel_count
                );
            }
            println!("  质检图: {sheet_path}");
            if let Some(ref mp) = rendered_demo_path {
                println!("  演示动画: {mp}");
            }
        }
        return ExitCode::SUCCESS;
    }

    if args.get(1).map(|s| s.as_str()) == Some("direct-episode") {
        if args.len() < 4 {
            eprintln!("用法: yanshi-anim direct-episode <电视剧集分镜.json> <输出.mp4> [--work-dir <目录>]");
            return ExitCode::from(2);
        }
        let ep_path = &args[2];
        let out_mp4 = PathBuf::from(&args[3]);
        let mut work_dir = std::env::temp_dir().join("yanshi_direct_episode_work");
        let mut j = 4;
        while j < args.len() {
            if args[j] == "--work-dir" {
                if let Some(v) = args.get(j + 1) { work_dir = PathBuf::from(v); }
                j += 2;
            } else {
                j += 1;
            }
        }
        let raw_json = match std::fs::read_to_string(ep_path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[direct-episode] 读取剧集 JSON 失败: {e}");
                return ExitCode::from(2);
            }
        };
        let ep: yanshi_animation::TvEpisodeSpec = match serde_json::from_str(&raw_json) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[direct-episode] 解析 TvEpisodeSpec 失败: {e}");
                return ExitCode::from(2);
            }
        };
        let t_setup = Instant::now();
        let (seq, qc) = match yanshi_animation::build_tv_episode_sequence(&ep, &work_dir) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[direct-episode] 编排多镜头剧集失败: {e}");
                return ExitCode::from(2);
            }
        };
        println!(
            "[direct-episode] 播出质检: passed={} | 镜头数={} | 总帧数={} ({:.2}s) | 拟音事件={} | 字幕条数={} | 音频峰值={:.2} ({:.1} dBFS)",
            qc.passed, qc.cut_count, qc.total_frames, qc.duration_sec, qc.foley_event_count, qc.subtitle_cue_count, qc.audio_peak, qc.audio_rms_dbfs
        );
        for w in &qc.warnings {
            eprintln!("[direct-episode][QC 警告] {w}");
        }
        let opts = ExportOptions {
            format: ExportFormat::Mp4H264,
            crf: 18,
            scale: 1.0,
            ..Default::default()
        };
        let setup_ms = t_setup.elapsed().as_millis();
        let t_render = Instant::now();
        match yanshi_animation::export_shot_sequence(&seq, &out_mp4, opts, None) {
            Ok(rep) => {
                let render_ms = t_render.elapsed().as_millis();
                let per_f = render_ms as f64 / qc.total_frames.max(1) as f64;
                println!(
                    "[direct-episode][PERF] setup={}ms | render+encode={}ms ({:.2} ms/frame, {:.1} fps) | total={}ms",
                    setup_ms, render_ms, per_f, 1000.0 / per_f.max(0.001), setup_ms + render_ms
                );
                println!(
                    "[direct-episode] 剧集成片渲染完成: {} ({}x{} @{}fps, {} 帧, {} 个镜头)",
                    out_mp4.display(), rep.width, rep.height, rep.fps, rep.total_frames, rep.total_shots
                );
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("[direct-episode] 导出剧集 MP4 失败: {e}");
                return ExitCode::from(2);
            }
        }
    }

    if args.get(1).map(|s| s.as_str()) == Some("direct-scene") {
        if args.len() < 4 {
            eprintln!("用法: yanshi-anim direct-scene <多角色场景.json> <输出.mp4> [--work-dir <目录>] [--audio <音轨.wav>] [--auto-foley]");
            return ExitCode::from(2);
        }
        let spec_path = &args[2];
        let out_mp4 = PathBuf::from(&args[3]);
        let mut work_dir = std::env::temp_dir().join("yanshi_direct_scene_work");
        let mut audio_wav: Option<String> = None;
        let mut auto_foley = false;
        let mut j = 4;
        while j < args.len() {
            match args[j].as_str() {
                "--work-dir" => {
                    if let Some(v) = args.get(j + 1) { work_dir = PathBuf::from(v); }
                    j += 2;
                }
                "--audio" => {
                    audio_wav = args.get(j + 1).cloned();
                    j += 2;
                }
                "--auto-foley" => {
                    auto_foley = true;
                    j += 1;
                }
                _ => j += 1,
            }
        }
        let raw_json = match std::fs::read_to_string(spec_path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[direct-scene] 读取场景 JSON 失败: {e}");
                return ExitCode::from(2);
            }
        };
        let spec: StudioSceneSpec = match serde_json::from_str(&raw_json) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[direct-scene] 解析 StudioSceneSpec 失败: {e}");
                return ExitCode::from(2);
            }
        };
        let proj = match build_multi_actor_studio_project(&spec, &work_dir) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("[direct-scene] 编排多角色场景失败: {e}");
                return ExitCode::from(2);
            }
        };
        if auto_foley {
            let foley_path = work_dir.join("scene_auto_foley_mix.wav");
            let base_p = audio_wav.as_deref().map(std::path::Path::new);
            match yanshi_animation::synthesize_scene_foley_wav(&spec, proj.total_frames, base_p, &foley_path) {
                Ok(n_ev) => {
                    println!("[direct-scene] 已合成帧对齐拟音音轨 ({n_ev} 处动作音效): {}", foley_path.display());
                    audio_wav = Some(foley_path.to_string_lossy().to_string());
                }
                Err(e) => eprintln!("[direct-scene] 自动拟音合成跳过: {e}"),
            }
        }
        let mut engine = AnimationEngine::new(proj);
        let opts = ExportOptions {
            format: ExportFormat::Mp4H264,
            crf: 18,
            scale: 1.0,
            ..Default::default()
        };
        let res = if let Some(wav) = audio_wav {
            let clip = AudioClip {
                path: wav,
                start_sec: 0.0,
                volume: 1.0,
                loop_audio: false,
                ..Default::default()
            };
            export_animation_with_audio(&mut engine, &out_mp4, opts, &[clip])
        } else {
            export_animation(&mut engine, &out_mp4, opts)
        };
        match res {
            Ok(rep) => {
                println!(
                    "[direct-scene] 渲染完成: {} ({}x{} @{}fps, {} 帧, 角色数={})",
                    out_mp4.display(), rep.output_width, rep.output_height, rep.fps, rep.frames_rendered, spec.actors.len()
                );
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("[direct-scene] 导出视频失败: {e}");
                return ExitCode::from(2);
            }
        }
    }

    if args.get(1).map(|s| s.as_str()) == Some("extract-scene") {
        if args.len() < 4 {
            eprintln!("用法: yanshi-anim extract-scene <场景画作.png> <输出目录> [--bg-tol 32] [--min-px 250] [--json]\n\
         \x20 yanshi-anim direct-scene <多角色场景.json> <输出.mp4> [--work-dir <目录>] [--audio <音轨.wav>] [--auto-foley]");
            return ExitCode::from(2);
        }
        let img_path = &args[2];
        let out_dir = PathBuf::from(&args[3]);
        let json_mode = args.iter().any(|a| a == "--json");
        let mut bg_tol = 32.0f32;
        let mut min_px = 250usize;
        let mut j = 4;
        while j < args.len() {
            match args[j].as_str() {
                "--bg-tol" => {
                    if let Some(v) = args.get(j + 1).and_then(|s| s.parse::<f32>().ok()) {
                        bg_tol = v.clamp(8.0, 120.0);
                    }
                    j += 2;
                }
                "--min-px" => {
                    if let Some(v) = args.get(j + 1).and_then(|s| s.parse::<usize>().ok()) {
                        min_px = v.max(32);
                    }
                    j += 2;
                }
                _ => j += 1,
            }
        }
        let loaded = match load_image_rgba(img_path) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("[extract-scene] 读取场景画作失败: {e}");
                return ExitCode::from(2);
            }
        };
        let manifest = match extract_scene_layers(&loaded.pixels, loaded.width as usize, loaded.height as usize, &out_dir, bg_tol, min_px) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("[extract-scene] 场景拆解失败: {e}");
                return ExitCode::from(2);
            }
        };
        if json_mode {
            println!("{}", serde_json::to_string_pretty(&manifest).unwrap_or_default());
        } else {
            println!("[extract-scene] 提取 {} 个独立可动物体，干净背景板: {}", manifest.objects.len(), manifest.bg_clean_path);
            for o in &manifest.objects {
                println!("  - {} z={:2} parallax={:.2} pos=({:.0},{:.0}) size={}x{} px={}", o.id, o.z_index, o.parallax_factor, o.world_x, o.world_y, o.width, o.height, o.pixel_count);
            }
        }
        return ExitCode::SUCCESS;
    }

    if args.get(1).map(|s| s.as_str()) == Some("studio-qc") {
        if args.len() < 3 {
            eprintln!("用法: yanshi-anim studio-qc <原画表.png> --rows <r> --cols <c> [--json]\n\
         \x20 yanshi-anim extract-scene <场景画作.png> <输出目录> [--bg-tol 32] [--min-px 250] [--json]\n\
         \x20 yanshi-anim direct-scene <多角色场景.json> <输出.mp4> [--work-dir <目录>] [--audio <音轨.wav>] [--auto-foley]");
            return ExitCode::from(2);
        }
        let img_path = &args[2];
        let json_mode = args.iter().any(|a| a == "--json");
        let mut rows = 2usize;
        let mut cols = 4usize;
        let mut j = 3;
        while j < args.len() {
            match args[j].as_str() {
                "--rows" => {
                    if let Some(v) = args.get(j + 1).and_then(|s| s.parse::<usize>().ok()) {
                        rows = v.max(1);
                    }
                    j += 2;
                }
                "--cols" => {
                    if let Some(v) = args.get(j + 1).and_then(|s| s.parse::<usize>().ok()) {
                        cols = v.max(1);
                    }
                    j += 2;
                }
                _ => j += 1,
            }
        }
        let loaded = match load_image_rgba(img_path) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("[studio-qc] 读取原画表失败: {e}");
                return ExitCode::from(2);
            }
        };
        let cels = extract_cel_grid_preserve_parts(
            &loaded.pixels,
            loaded.width as usize,
            loaded.height as usize,
            rows,
            cols,
            false,
            360,
            false,
        );
        let idxs: Vec<usize> = (0..cels.len()).collect();
        let rep = audit_animation_qc(img_path, &cels, &idxs, 4);
        if json_mode {
            println!("{}", serde_json::to_string_pretty(&rep).unwrap_or_default());
        } else {
            println!(
                "[studio-qc] cels={} passed={} max_area_drop={:.1}% max_frozen={}",
                cels.len(),
                rep.passed,
                rep.max_area_drop_ratio * 100.0,
                rep.max_frozen_run
            );
            for d in &rep.diagnostics {
                eprintln!("  [QC ISSUE] {d}");
            }
        }
        return if rep.passed { ExitCode::SUCCESS } else { ExitCode::from(2) };
    }

    if args.get(1).map(|s| s.as_str()) == Some("preflight") {
        if args.len() < 3 {
            eprintln!("用法: yanshi-anim preflight <cel_manifest.json> [--fix] [--optimize] [--json]\n\
         \x20 yanshi-anim split-parts <角色或画作.png> <输出目录> [--profile cartoon|biped|quadruped] [--bleed 6] [--bg <背景.png>] [--render-demo <out.mp4>] [--json]\n\
         \x20 yanshi-anim studio-qc <原画表.png> --rows <r> --cols <c> [--json]\n\
         \x20 yanshi-anim extract-scene <场景画作.png> <输出目录> [--bg-tol 32] [--min-px 250] [--json]\n\
         \x20 yanshi-anim direct-scene <多角色场景.json> <输出.mp4> [--work-dir <目录>] [--audio <音轨.wav>] [--auto-foley]");
            return ExitCode::from(2);
        }
        let json_mode = args.iter().any(|a| a == "--json");
        let fix_mode = args.iter().any(|a| a == "--fix");
        let opt_mode = args.iter().any(|a| a == "--optimize");
        let manifest = match CelLibraryManifest::load_json(Path::new(&args[2])) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("[preflight] 读取清单失败: {e}");
                return ExitCode::from(2);
            }
        };
        if fix_mode {
            match auto_fix_manifest_hygiene(&manifest, 0.18) {
                Ok((frames, px)) => {
                    if !json_mode {
                        println!("[preflight --fix] 自动修复 {frames} 帧，共清理 {px} 个白边/角标水印像素");
                    }
                }
                Err(e) => {
                    eprintln!("[preflight --fix] 自动修复失败: {e}");
                    return ExitCode::from(2);
                }
            }
        }
        let rep = run_manifest_preflight(&manifest, 0.18);
        if opt_mode {
            let opt = run_preflight_heuristic_suite();
            if json_mode {
                println!("{}", serde_json::to_string_pretty(&opt).unwrap_or_default());
            } else {
                println!(
                    "[preflight --optimize] staging {:.1}->{:.1} (bad_frames {}->{}) | beat={:.1}ms / multi_beat={:.1}ms | retarget {:.1}px->{:.4}px | mix={:.1}LUFS (+{:.1}dB) | cut={:.1}分",
                    opt.staging_before_score,
                    opt.staging_after_score,
                    opt.staging_bad_frames_before,
                    opt.staging_bad_frames_after,
                    opt.beat_sync_error_ms,
                    opt.multi_beat_avg_error_ms,
                    opt.retarget_naive_max_err_px,
                    opt.retarget_fixed_max_err_px,
                    opt.audio_mix_lufs_after,
                    opt.audio_speech_margin_db,
                    opt.cut_continuity_score_after
                );
            }
        }
        if json_mode {
            println!("{}", serde_json::to_string_pretty(&rep).unwrap_or_default());
        } else {
            println!(
                "[preflight] manifest='{}' sequences={} frames={} passed={} p0_errors={} warnings={}",
                rep.manifest_name,
                rep.total_sequences,
                rep.total_frames_checked,
                rep.passed,
                rep.p0_errors.len(),
                rep.warnings.len()
            );
            for e in &rep.p0_errors {
                eprintln!("  [P0 ERROR] {e}");
            }
            for w in rep.warnings.iter().take(20) {
                println!("  [WARN] {w}");
            }
            if rep.warnings.len() > 20 {
                println!("  ... ({} more warnings)", rep.warnings.len() - 20);
            }
        }
        return if rep.passed { ExitCode::SUCCESS } else { ExitCode::from(2) };
    }
    if args.len() < 4 {
        usage();
        return ExitCode::FAILURE;
    }

    let sub = args[1].as_str();
    let mut width: u32 = 640;
    let mut height: u32 = 360;
    let mut fps: u32 = 24;
    let mut frames: u32 = 96;
    let mut scale: f32 = 1.0;
    let mut crf: u32 = 18;
    let mut onion_enabled = false;
    let mut force_overwrite = false;
    let mut save_json: Option<PathBuf> = None;
    let mut from_frame: Option<u32> = None;
    let mut to_frame: Option<u32> = None;

    let mut i = 4;
    while i < args.len() {
        let flag = args[i].as_str();
        let need_val = |flag: &str, idx: usize| -> Result<&str, String> {
            args.get(idx + 1)
                .map(|s| s.as_str())
                .ok_or_else(|| format!("参数 {flag} 缺少取值"))
        };
        let res: Result<usize, String> = match flag {
            "--width" => need_val(flag, i)
                .and_then(|v| parse_u32_bounded(flag, v, 16, 7680))
                .map(|v| {
                    width = v;
                    2
                }),
            "--height" => need_val(flag, i)
                .and_then(|v| parse_u32_bounded(flag, v, 16, 4320))
                .map(|v| {
                    height = v;
                    2
                }),
            "--fps" => need_val(flag, i)
                .and_then(|v| parse_u32_bounded(flag, v, 1, 120))
                .map(|v| {
                    fps = v;
                    2
                }),
            "--frames" => need_val(flag, i)
                .and_then(|v| parse_u32_bounded(flag, v, 1, 36_000))
                .map(|v| {
                    frames = v;
                    2
                }),
            "--scale" => need_val(flag, i)
                .and_then(|v| parse_f32_bounded(flag, v, 0.1, 4.0))
                .map(|v| {
                    scale = v;
                    2
                }),
            "--draft" => {
                scale = 0.5;
                Ok(1)
            }
            "--from-frame" => need_val(flag, i)
                .and_then(|v| parse_u32_bounded(flag, v, 0, 36_000))
                .map(|v| {
                    from_frame = Some(v);
                    2
                }),
            "--to-frame" => need_val(flag, i)
                .and_then(|v| parse_u32_bounded(flag, v, 0, 36_000))
                .map(|v| {
                    to_frame = Some(v);
                    2
                }),
            "--crf" => need_val(flag, i)
                .and_then(|v| parse_u32_bounded(flag, v, 0, 51))
                .map(|v| {
                    crf = v;
                    2
                }),
            "--onion-skin" => {
                onion_enabled = true;
                Ok(1)
            }
            "-f" | "--force" => {
                force_overwrite = true;
                Ok(1)
            }
            "--save-json" => need_val(flag, i).map(|v| {
                save_json = Some(PathBuf::from(v));
                2
            }),
            other => Err(format!("未知参数: {other}")),
        };
        match res {
            Ok(step) => i += step,
            Err(msg) => {
                eprintln!("错误: {msg}");
                usage();
                return ExitCode::FAILURE;
            }
        }
    }

    if sub == "render-seq" {
        let json_path = PathBuf::from(&args[2]);
        let output_path = PathBuf::from(&args[3]);
        let format = match resolve_strict_format(&output_path) {
            Ok(f) => f,
            Err(msg) => {
                eprintln!("错误: {msg}");
                return ExitCode::FAILURE;
            }
        };
        if output_path.exists() && output_path.is_file() && !force_overwrite {
            eprintln!(
                "错误: 输出文件已存在 `{}`，拒绝静默覆盖（如需覆盖请追加 --force / -f）",
                output_path.display()
            );
            return ExitCode::FAILURE;
        }
        let raw = match std::fs::read_to_string(&json_path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("读取多镜头序列文件失败: {e}");
                return ExitCode::FAILURE;
            }
        };
        let seq: ShotSequence = match serde_json::from_str(&raw) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("解析 ShotSequence JSON 失败: {e}");
                return ExitCode::FAILURE;
            }
        };
        let opts = ExportOptions {
            format,
            scale,
            crf,
            onion_skin: OnionSkinConfig {
                enabled: onion_enabled,
                ..Default::default()
            },
            fast_png: true,
            motion_blur_samples: 1,
            shutter_angle_deg: 180.0,
            start_frame: from_frame,
            end_frame: to_frame,
            ..Default::default()
        };
        let t0 = Instant::now();
        eprintln!(
            "开始渲染多镜头序列: {} ({}x{} @ {}fps, {} 镜头, scale={:.2}, 格式 {:?})...",
            output_path.display(),
            seq.width,
            seq.height,
            seq.fps,
            seq.shots.len(),
            scale,
            format
        );
        return match export_shot_sequence(&seq, &output_path, opts, None) {
            Ok(report) => {
                println!(
                    "序列渲染完成: {} | {}x{} | 共 {} 帧 | 耗时 {}ms",
                    output_path.display(),
                    report.width,
                    report.height,
                    report.total_frames,
                    t0.elapsed().as_millis()
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("序列导出失败: {e}");
                ExitCode::FAILURE
            }
        };
    }

    let (project, output_path) = match sub {
        "demo" => {
            let kind = args[2].as_str();
            let out = PathBuf::from(&args[3]);
            let proj = match kind {
                "tadpoles" | "ink" => {
                    presets::tadpoles_looking_for_mama(width, height, fps, frames)
                }
                "product-ad" | "ad" => presets::product_ad_showcase(width, height, fps, frames),
                "cartoon" | "rig" => presets::cartoon_rig_bounce(width, height, fps, frames),
                other => {
                    eprintln!("未知 demo 类型: {other}（可选: tadpoles | product-ad | cartoon）");
                    return ExitCode::FAILURE;
                }
            };
            (proj, out)
        }
        "render" => {
            let json_path = PathBuf::from(&args[2]);
            let out = PathBuf::from(&args[3]);
            let raw = match std::fs::read_to_string(&json_path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("读取工程文件失败: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let proj = match AnimationProject::from_json_str(&raw) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("解析动画 JSON 失败: {e}");
                    return ExitCode::FAILURE;
                }
            };
            (proj, out)
        }
        _ => {
            usage();
            return ExitCode::FAILURE;
        }
    };

    let format = match resolve_strict_format(&output_path) {
        Ok(f) => f,
        Err(msg) => {
            eprintln!("错误: {msg}");
            return ExitCode::FAILURE;
        }
    };

    if output_path.exists() && output_path.is_file() && !force_overwrite {
        eprintln!(
            "错误: 输出文件已存在 `{}`，拒绝静默覆盖（如需覆盖请追加 --force / -f）",
            output_path.display()
        );
        return ExitCode::FAILURE;
    }

    if let Some(json_out) = save_json {
        if json_out.exists() && !force_overwrite {
            eprintln!(
                "错误: JSON 文件已存在 `{}`，拒绝静默覆盖（如需覆盖请追加 --force / -f）",
                json_out.display()
            );
            return ExitCode::FAILURE;
        }
        match project.to_json_pretty() {
            Ok(s) => {
                if let Err(e) = std::fs::write(&json_out, s) {
                    eprintln!("写入 JSON 失败: {e}");
                    return ExitCode::FAILURE;
                }
                println!("已导出动画工程 JSON: {}", json_out.display());
            }
            Err(e) => {
                eprintln!("序列化 JSON 失败: {e}");
                return ExitCode::FAILURE;
            }
        }
    }

    let onion = OnionSkinConfig {
        enabled: onion_enabled,
        ..Default::default()
    };
    let opts = ExportOptions {
        format,
        scale,
        crf,
        onion_skin: onion,
        fast_png: true,
        motion_blur_samples: 1,
        shutter_angle_deg: 180.0,
        start_frame: from_frame,
        end_frame: to_frame,
        ..Default::default()
    };

    let t0 = Instant::now();
    eprintln!(
        "开始渲染: {} ({}x{} @ {}fps, {} 帧, 格式 {:?})...",
        output_path.display(),
        project.width,
        project.height,
        project.fps,
        project.total_frames,
        format
    );
    let mut engine = AnimationEngine::new(project);
    match export_animation(&mut engine, &output_path, opts) {
        Ok(report) => {
            let elapsed_ms = t0.elapsed().as_millis();
            println!(
                "渲染完成: {} | {}x{} @ {}fps | 共 {} 帧 | 格式 {:?} | 耗时 {}ms",
                output_path.display(),
                report.output_width,
                report.output_height,
                report.fps,
                report.frames_rendered,
                report.format,
                elapsed_ms
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("导出失败: {e}");
            ExitCode::FAILURE
        }
    }
}
