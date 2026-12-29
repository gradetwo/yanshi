//! 使用升级版 `yanshi_animation::motion_bridge`（多线程并行 + 可分离 O(W*H) 羽化 +
//! 脚底接地 `BottomCenter` + `SmearHandoff` 实色保真换姿 + 并行镜头裁切缩放）
//! 合成 10 镜头《追帽归家》无声短片并输出性能计时与 6 宫格中段审查图。

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Instant;
use yanshi_animation::load_image_rgba;
use yanshi_animation::motion_bridge::{
    crop_scale_rgba_parallel, extract_foreground_components, interpolate_multi_sprite_bridge,
    AnchorMode, MotionBridgeConfig, TransitionBlendMode,
};

fn ease_io(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn save_raw_png(path: &str, w: u32, h: u32, rgba: &[u8]) {
    let mut child = Command::new("ffmpeg")
        .args([
            "-y", "-f", "rawvideo", "-pix_fmt", "rgba",
            "-s", &format!("{w}x{h}"), "-i", "-", path,
        ])
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("ffmpeg png");
    child.stdin.take().unwrap().write_all(rgba).unwrap();
    assert!(child.wait().unwrap().success());
}

fn main() {
    let t_total = Instant::now();
    let out_dir = "/working_dir/c_7c276f4489b9973d/artifacts/file_generation/ttl=63d/output";
    let bg_loaded = load_image_rgba(&format!("{out_dir}/story_empty_plate.png")).expect("load bg");
    let (w, h, bg_rgba) = (bg_loaded.width, bg_loaded.height, bg_loaded.pixels.clone());

    let ordered = [
        ("KF1", format!("{out_dir}/ghibli_v4_KF1.png")),
        ("S1_run", format!("{out_dir}/story_S1_run.png")),
        ("S1_5_lift", format!("{out_dir}/story_S1_5_lift.png")),
        ("S2_blow", format!("{out_dir}/story_S2_blow.png")),
        ("S3_land", format!("{out_dir}/story_S3_land.png")),
        ("S4_pickup", format!("{out_dir}/story_S4_pickup.png")),
        ("S4_5_gate", format!("{out_dir}/story_S4_5_gate.png")),
        ("S5_path", format!("{out_dir}/story_S5_path.png")),
        ("S5_5_door", format!("{out_dir}/story_S5_5_door.png")),
        ("S6_enter", format!("{out_dir}/story_S6_enter.png")),
    ];

    let cfg = MotionBridgeConfig {
        diff_thresh: 24.0,
        feather_px: 2,
        min_component_area: 260,
        max_components: 3,
        n_between: 24,
        stride_bob_px: 5.0,
        stride_freq: 2.0,
        lean_deg: 2.2,
        ease_in_out: true,
        anchor_mode: AnchorMode::BottomCenter,
        blend_mode: TransitionBlendMode::SmearHandoff,
        sigmoid_sharpness: 12.0,
        smear_strength: 0.32,
    };

    let t_extract = Instant::now();
    let mut comps_all = Vec::new();
    let mut kfs = Vec::new();
    for (lb, p) in &ordered {
        let loaded = load_image_rgba(p).unwrap_or_else(|e| panic!("load {lb}: {e}"));
        assert_eq!((loaded.width, loaded.height), (w, h), "size mismatch for {lb}");
        let cs = extract_foreground_components(
            &loaded.pixels,
            &bg_rgba,
            w,
            h,
            cfg.diff_thresh,
            cfg.feather_px,
            cfg.min_component_area,
            cfg.max_components,
        );
        comps_all.push(cs);
        kfs.push(loaded.pixels.clone());
    }
    println!(
        "[PERF] Foreground component extraction (10x 1280x720): {:.2}s",
        t_extract.elapsed().as_secs_f32()
    );

    let t_interp = Instant::now();
    let mut all_frames: Vec<Vec<u8>> = Vec::with_capacity(298);
    for _ in 0..24 {
        all_frames.push(kfs[0].clone());
    }

    let tmp_qa = "/tmp/v5_bridge_qa";
    std::fs::create_dir_all(tmp_qa).ok();
    let mut qa_idx = 0usize;
    for i in 0..kfs.len() - 1 {
        let lb0 = ordered[i].0;
        let lb1 = ordered[i + 1].0;
        all_frames.push(kfs[i].clone());
        if !comps_all[i].is_empty() && !comps_all[i + 1].is_empty() {
            let mids = interpolate_multi_sprite_bridge(
                &bg_rgba,
                w,
                h,
                &comps_all[i],
                &comps_all[i + 1],
                &cfg,
            );
            if matches!(i, 0 | 2 | 3 | 4 | 5 | 7) {
                let p = format!("{tmp_qa}/m_{qa_idx}.png");
                // Sample at 45% (right in active stride/handoff!) for honest visual QA
                save_raw_png(&p, w, h, &mids[(mids.len() * 45) / 100]);
                println!("  [QA] {lb0}->{lb1} -> {p}");
                qa_idx += 1;
            }
            all_frames.extend(mids);
        }
    }
    all_frames.push(kfs[kfs.len() - 1].clone());
    for _ in 0..48 {
        all_frames.push(kfs[kfs.len() - 1].clone());
    }
    println!(
        "[PERF] Parallel motion_bridge synthesis ({} frames): {:.2}s",
        all_frames.len(),
        t_interp.elapsed().as_secs_f32()
    );

    let t_encode = Instant::now();
    let total_f = all_frames.len();
    let out_mp4 = format!("{out_dir}/ghibli_story_v5_bridge.mp4");
    let mut child = Command::new("ffmpeg")
        .args([
            "-y", "-f", "rawvideo", "-pix_fmt", "rgba",
            "-s", &format!("{w}x{h}"), "-r", "24", "-i", "-",
            "-c:v", "libx264", "-preset", "medium", "-crf", "18", "-pix_fmt", "yuv420p",
            "-movflags", "+faststart", "-an", &out_mp4,
        ])
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn ffmpeg");
    let mut stdin = child.stdin.take().unwrap();
    for (fi, fr) in all_frames.iter().enumerate() {
        let t = fi as f32 / (total_f.saturating_sub(1).max(1)) as f32;
        let te = ease_io(t);
        let scale = 1.0 + 0.11 * te;
        let tx = -54.0 * te;
        let cw = w as f32 / scale;
        let ch = h as f32 / scale;
        let cx = w as f32 * 0.5 - tx / scale;
        let cy = h as f32 * 0.5;
        let x0 = (cx - cw * 0.5).clamp(0.0, w as f32 - cw);
        let y0 = (cy - ch * 0.5).clamp(0.0, h as f32 - ch);
        let out_fr = crop_scale_rgba_parallel(fr, w, h, x0, y0, cw, ch);
        stdin.write_all(&out_fr).expect("write frame");
    }
    drop(stdin);
    assert!(child.wait().unwrap().success());
    println!(
        "[PERF] Parallel camera crop-scale + H.264 encode: {:.2}s | Total: {:.2}s -> {}",
        t_encode.elapsed().as_secs_f32(),
        t_total.elapsed().as_secs_f32(),
        out_mp4
    );
}
