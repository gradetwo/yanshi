//! 用 `yanshi_animation::motion_bridge` 多连通域独立配对追踪将 10 张纯 `yanshi-mcp`
//! 关键帧合成为去噪、无分身重影、身体追身体/飞帽追飞帽的连续奔跑短片（无声 MP4 + 中间帧 6 宫格审查图）。

use std::io::Write;
use std::process::{Command, Stdio};
use yanshi_animation::load_image_rgba;
use yanshi_animation::motion_bridge::{
    extract_foreground_components, interpolate_multi_sprite_bridge, MotionBridgeConfig,
};

fn ease_io(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn crop_scale_rgba(src: &[u8], w: u32, h: u32, x0: f32, y0: f32, cw: f32, ch: f32) -> Vec<u8> {
    let mut out = vec![0u8; (w * h * 4) as usize];
    for dy in 0..h {
        let sy = (y0 + (dy as f32 / h as f32) * ch).clamp(0.0, (h - 1) as f32);
        let sy0 = sy.floor() as u32;
        let sy1 = (sy0 + 1).min(h - 1);
        let fy = sy - sy0 as f32;
        for dx in 0..w {
            let sx = (x0 + (dx as f32 / w as f32) * cw).clamp(0.0, (w - 1) as f32);
            let sx0 = sx.floor() as u32;
            let sx1 = (sx0 + 1).min(w - 1);
            let fx = sx - sx0 as f32;
            let i00 = ((sy0 * w + sx0) * 4) as usize;
            let i10 = ((sy0 * w + sx1) * 4) as usize;
            let i01 = ((sy1 * w + sx0) * 4) as usize;
            let i11 = ((sy1 * w + sx1) * 4) as usize;
            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;
            let di = ((dy * w + dx) * 4) as usize;
            for c in 0..4 {
                out[di + c] = (src[i00 + c] as f32 * w00
                    + src[i10 + c] as f32 * w10
                    + src[i01 + c] as f32 * w01
                    + src[i11 + c] as f32 * w11)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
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
        lean_deg: 2.0,
        ease_in_out: true,
    };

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
        println!("  [SHOT] {lb:10} -> {} components:", cs.len());
        for (ci, s) in cs.iter().enumerate() {
            println!(
                "      #{ci}: bbox=({},{}) {}x{} centroid=({:.1},{:.1}) mass={:.0}",
                s.x0, s.y0, s.width, s.height, s.cx, s.cy, s.mass
            );
        }
        comps_all.push(cs);
        kfs.push(loaded.pixels.clone());
    }

    let mut all_frames: Vec<Vec<u8>> = Vec::new();
    for _ in 0..24 {
        all_frames.push(kfs[0].clone());
    }

    let tmp_qa = "/tmp/multi_bridge_qa";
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
                save_raw_png(&p, w, h, &mids[mids.len() / 2]);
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

    let total_f = all_frames.len();
    println!("Total frames: {total_f} ({:.2}s @ 24fps)", total_f as f32 / 24.0);

    let out_mp4 = format!("{out_dir}/ghibli_story_multi_bridge.mp4");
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
        let out_fr = crop_scale_rgba(fr, w, h, x0, y0, cw, ch);
        stdin.write_all(&out_fr).expect("write frame");
    }
    drop(stdin);
    assert!(child.wait().unwrap().success());
    println!("Saved MP4: {out_mp4}");
}
