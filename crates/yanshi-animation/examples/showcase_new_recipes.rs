//! 导出 3 套新风格配方卡（`recipe_guofeng_darkroom` / `recipe_indie_selective_rain` / `recipe_riso_synth_panel`）
//! 的 1280x720 @ 24fps 实拍预览 MP4 与事件驱动智能联系表 PNG。

use std::path::PathBuf;
use std::time::Instant;

use yanshi_animation::{
    export_animation, shot_recipes, AnimationEngine, ExportFormat, ExportOptions,
};

fn main() {
    let w = 1280u32;
    let h = 720u32;
    let fps = 24u32;
    let total_frames = 72u32;

    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).expect("create output dir");

    let items = [
        (
            "recipe_guofeng_darkroom",
            shot_recipes::recipe_guofeng_darkroom(w, h, fps, total_frames),
        ),
        (
            "recipe_indie_selective_rain",
            shot_recipes::recipe_indie_selective_rain(w, h, fps, total_frames),
        ),
        (
            "recipe_riso_synth_panel",
            shot_recipes::recipe_riso_synth_panel(w, h, fps, total_frames),
        ),
    ];

    for (name, proj) in items {
        let mp4_path = out_dir.join(format!("{name}.mp4"));
        let sheet_path = out_dir.join(format!("{name}_sheet.png"));

        let mut engine = AnimationEngine::new(proj);
        let t0 = Instant::now();
        let report = export_animation(
            &mut engine,
            &mp4_path,
            ExportOptions {
                format: ExportFormat::Mp4H264,
                crf: 18,
                ..Default::default()
            },
        )
        .expect("export recipe mp4");
        let ms = t0.elapsed().as_millis();
        let size = std::fs::metadata(&mp4_path).map(|m| m.len()).unwrap_or(0);
        println!(
            "[{name}.mp4] {}x{} @ {}fps ({} frames, {} bytes) in {} ms",
            report.output_width, report.output_height, report.fps, report.frames_rendered, size, ms
        );

        let (sw, sh, rgba) = engine.render_smart_contact_sheet(6, 3, 420);
        let png = yanshi_render::png::encode_png_fast(sw, sh, &rgba).expect("encode sheet png");
        std::fs::write(&sheet_path, &png).expect("save sheet png");
        println!("[{name}_sheet.png] {}x{} ({} bytes)", sw, sh, png.len());
    }
}
