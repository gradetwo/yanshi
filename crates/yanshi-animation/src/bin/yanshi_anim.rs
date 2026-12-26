//! `yanshi-anim` — 偃师动画视频渲染与实验 CLI。
//!
//! 用法示例：
//! - `yanshi-anim demo tadpoles out.mp4 [--width 640] [--height 360] [--fps 24] [--frames 96] [--save-json proj.json]`
//! - `yanshi-anim demo product-ad out.mp4`
//! - `yanshi-anim demo cartoon out.mp4`
//! - `yanshi-anim render project.json out.mp4 [--scale 1.0] [--onion-skin]`

use std::path::PathBuf;
use std::process::ExitCode;

use yanshi_animation::{
    export_animation, presets, AnimationEngine, AnimationProject, ExportFormat, ExportOptions,
    OnionSkinConfig,
};

fn usage() {
    eprintln!(
        "用法:\n\
         \x20 yanshi-anim demo <tadpoles|product-ad|cartoon> <输出路径(.mp4|.webm|.mov|.gif|.apng|目录)> [选项]\n\
         \x20 yanshi-anim render <工程.json> <输出路径> [选项]\n\n\
         选项:\n\
         \x20 --width <px>        画布宽（默认 640）\n\
         \x20 --height <px>       画布高（默认 360）\n\
         \x20 --fps <n>           帧率（默认 24）\n\
         \x20 --frames <n>        总帧数（默认 96）\n\
         \x20 --scale <f>         预览缩放倍率（默认 1.0）\n\
         \x20 --crf <n>           编码质量 CRF（默认 18）\n\
         \x20 --onion-skin        开启洋葱皮叠加调试\n\
         \x20 --save-json <path>  导出动画工程 JSON 文件"
    );
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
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
    let mut save_json: Option<PathBuf> = None;

    let mut i = 4;
    while i < args.len() {
        match args[i].as_str() {
            "--width" if i + 1 < args.len() => {
                width = args[i + 1].parse().unwrap_or(width);
                i += 2;
            }
            "--height" if i + 1 < args.len() => {
                height = args[i + 1].parse().unwrap_or(height);
                i += 2;
            }
            "--fps" if i + 1 < args.len() => {
                fps = args[i + 1].parse().unwrap_or(fps);
                i += 2;
            }
            "--frames" if i + 1 < args.len() => {
                frames = args[i + 1].parse().unwrap_or(frames);
                i += 2;
            }
            "--scale" if i + 1 < args.len() => {
                scale = args[i + 1].parse().unwrap_or(scale);
                i += 2;
            }
            "--crf" if i + 1 < args.len() => {
                crf = args[i + 1].parse().unwrap_or(crf);
                i += 2;
            }
            "--onion-skin" => {
                onion_enabled = true;
                i += 1;
            }
            "--save-json" if i + 1 < args.len() => {
                save_json = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            other => {
                eprintln!("未知参数: {other}");
                usage();
                return ExitCode::FAILURE;
            }
        }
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

    if let Some(json_out) = save_json {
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

    let format = ExportFormat::from_path(&output_path);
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
        start_frame: None,
        end_frame: None,
    };

    let mut engine = AnimationEngine::new(project);
    match export_animation(&mut engine, &output_path, opts) {
        Ok(report) => {
            println!(
                "渲染完成: {} | {}x{} @ {}fps | 共 {} 帧 | 格式 {:?}",
                output_path.display(),
                report.output_width,
                report.output_height,
                report.fps,
                report.frames_rendered,
                report.format
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("导出失败: {e}");
            ExitCode::FAILURE
        }
    }
}
