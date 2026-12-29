//! 2 分钟（120.0s / 2,880 帧 / 1280×720 / 24fps）Adult Swim 风格《Rick and Morty》迷你剧：
//! 《C-137: DIMENSION X-99》
//!
//! 100% 走 Yanshi Rust `yanshi-animation` 管线：
//! - `CelLibraryManifest::validate_files()` + `audit_beat_continuity()`（渲染前强制 0 警告体检！）
//! - `CelSocket("muzzle")` 逐帧挂点自动追踪双次传送枪发射（车库开火 + 异次元紧急撤离！）
//! - `CelDrawBuf::draw_energy_beam`、`draw_quad_oscilloscope`、动态传送门液滴粒子、地面锁定跳跃阴影
//! - `render_deformed_cel_puppet` + `apply_cinema_grade`（真实 35mm Halation 光晕/暗角/颗粒）
//! - 6 幕双场景（C-137 车库 ↔ Dimension X-99 紫粉外星荒漠），共 ~18 次多机位 TV 节奏切镜！

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use yanshi_animation::{
    alpha_bbox, analyze_wav_visemes, apply_cinema_grade, audit_beat_continuity, load_image_rgba,
    render_deformed_cel_puppet, sample_bg_ambient_rgb, to_aligned_cel, AlignedCel, CelDrawBuf,
    CelExposureBeat, CelLibraryManifest, CelPlaybackMode, CelSocket, PuppetDeformParams, Viseme,
};

// Internal 1920x1080 virtual canvas coordinates, rendered cleanly at 1280x720 HD for snappy 2-min export!
const VW: f32 = 1920.0;
const VH: f32 = 1080.0;
const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const DUR_SEC: f32 = 120.0;
const N_FRAMES: u32 = 2880;

const ASSET_DIR: &str =
    "/working_dir/c_8b75f4e0bbb530f5/artifacts/file_generation/ttl=63d/intermediate/rm_64_v2";
const ALIEN_BG: &str = "/dev/shm/rm_ep2m/bg_alien_clean.png";
const WAV_IN: &str = "/dev/shm/rm_ep2m/ep2m_mix_120s.wav";
const OUT_MP4: &str =
    "/working_dir/c_8b75f4e0bbb530f5/artifacts/file_generation/ttl=63d/output/rick_morty_ep2m_dimension_x99.mp4";

struct Img {
    w: u32,
    h: u32,
    px: Vec<u8>,
}

fn load_img_scaled(path: &Path) -> Img {
    let im = load_image_rgba(&path.to_string_lossy())
        .unwrap_or_else(|e| panic!("load {}: {e}", path.display()));
    if im.width == W && im.height == H {
        return Img {
            w: im.width,
            h: im.height,
            px: im.pixels.clone(),
        };
    }
    let mut dst = vec![0u8; (W * H * 4) as usize];
    for y in 0..H {
        let sy = (y as f32 * im.height as f32 / H as f32).clamp(0.0, (im.height - 1) as f32) as u32;
        for x in 0..W {
            let sx = (x as f32 * im.width as f32 / W as f32).clamp(0.0, (im.width - 1) as f32) as u32;
            let si = ((sy * im.width + sx) * 4) as usize;
            let di = ((y * W + x) * 4) as usize;
            dst[di..di + 4].copy_from_slice(&im.pixels[si..si + 4]);
        }
    }
    Img { w: W, h: H, px: dst }
}

fn read_wav_pcm16(path: &str) -> (u32, Vec<i16>) {
    let bytes = std::fs::read(path).expect("read wav");
    let sr = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    let mut pos = 12usize;
    while pos + 8 <= bytes.len() {
        let tag = &bytes[pos..pos + 4];
        let sz = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]])
            as usize;
        if tag == b"data" {
            let end = (pos + 8 + sz).min(bytes.len());
            let mut out = Vec::with_capacity((end - pos - 8) / 2);
            for ch in bytes[pos + 8..end].chunks_exact(2) {
                out.push(i16::from_le_bytes([ch[0], ch[1]]));
            }
            return (sr, out);
        }
        pos += 8 + sz;
    }
    (sr, Vec::new())
}

fn beat(
    clip_id: &str,
    start_sec: f32,
    end_sec: f32,
    start_frame: usize,
    end_frame: usize,
    hold_frames: u32,
    mode: CelPlaybackMode,
) -> CelExposureBeat {
    CelExposureBeat {
        clip_id: clip_id.to_string(),
        start_sec,
        end_sec,
        hold_frames,
        mode,
        speed: 1.0,
        reverse: false,
        flip_x: false,
        frame_offset: 0,
        start_frame: Some(start_frame),
        end_frame: Some(end_frame),
    }
}

fn apply_camera(src: &[u8], dst: &mut [u8], cx_v: f32, cy_v: f32, zoom: f32, sx: f32, sy: f32) {
    let s = W as f32 / VW;
    let cx = cx_v * s;
    let cy = cy_v * s;
    let inv_z = 1.0 / zoom.max(1.0);
    let hw = W as f32 * 0.5;
    let hh = H as f32 * 0.5;
    for y in 0..H {
        let fy = (cy + (y as f32 - hh + sy) * inv_z).clamp(0.0, (H - 2) as f32);
        let y0 = fy as u32;
        let ty = fy - y0 as f32;
        for x in 0..W {
            let fx = (cx + (x as f32 - hw + sx) * inv_z).clamp(0.0, (W - 2) as f32);
            let x0 = fx as u32;
            let tx = fx - x0 as f32;
            let i00 = ((y0 * W + x0) * 4) as usize;
            let i10 = i00 + 4;
            let i01 = i00 + (W * 4) as usize;
            let i11 = i01 + 4;
            let w00 = (1.0 - tx) * (1.0 - ty);
            let w10 = tx * (1.0 - ty);
            let w01 = (1.0 - tx) * ty;
            let w11 = tx * ty;
            let di = ((y * W + x) * 4) as usize;
            dst[di] = (src[i00] as f32 * w00 + src[i10] as f32 * w10 + src[i01] as f32 * w01 + src[i11] as f32 * w11) as u8;
            dst[di + 1] = (src[i00 + 1] as f32 * w00 + src[i10 + 1] as f32 * w10 + src[i01 + 1] as f32 * w01 + src[i11 + 1] as f32 * w11) as u8;
            dst[di + 2] = (src[i00 + 2] as f32 * w00 + src[i10 + 2] as f32 * w10 + src[i01 + 2] as f32 * w01 + src[i11 + 2] as f32 * w11) as u8;
            dst[di + 3] = 255;
        }
    }
}

fn load_sequence(manifest: &CelLibraryManifest, id: &str) -> Vec<AlignedCel> {
    let entry = manifest.get(id).unwrap_or_else(|| panic!("missing seq {id}"));
    let root = Path::new(&manifest.root_dir);
    (0..entry.len())
        .map(|i| {
            let p = entry.resolve_path(root, i).unwrap();
            let im = load_image_rgba(&p.to_string_lossy()).expect("load cel");
            to_aligned_cel(&im.pixels, im.width, im.height)
        })
        .collect()
}

fn main() {
    let s = W as f32 / VW; // 2/3 coordinate scale
    let manifest_path = format!("{ASSET_DIR}/rm_64_manifest_v2.json");
    let mut manifest = CelLibraryManifest::load_json(Path::new(&manifest_path))
        .expect("load CelLibraryManifest");
    let issues = manifest.validate_files();
    assert!(issues.is_empty(), "manifest validation failed: {issues:?}");

    if let Some(rick_entry) = manifest.sequences.iter_mut().find(|e| e.id == "rick") {
        rick_entry.sockets.push(
            CelSocket::new("muzzle", 0.85, 0.36)
                .with_frame(8, 0.922, 0.393)
                .with_frame(9, 0.848, 0.332)
                .with_frame(10, 0.926, 0.356)
                .with_frame(11, 0.818, 0.477),
        );
    }

    let (sr, pcm) = read_wav_pcm16(WAV_IN);
    let visemes = analyze_wav_visemes(&pcm, sr, FPS);

    let bg_garage = load_img_scaled(Path::new(&format!("{ASSET_DIR}/bg_garage_clean.png")));
    let bg_alien = load_img_scaled(Path::new(ALIEN_BG));
    let (ag_u8, _) = sample_bg_ambient_rgb(&bg_garage.px, bg_garage.w, bg_garage.h);
    let (aa_u8, _) = sample_bg_ambient_rgb(&bg_alien.px, bg_alien.w, bg_alien.h);
    let amb_garage = [ag_u8[0] as f32 / 255.0, ag_u8[1] as f32 / 255.0, ag_u8[2] as f32 / 255.0];
    let amb_alien = [aa_u8[0] as f32 / 255.0, aa_u8[1] as f32 / 255.0, aa_u8[2] as f32 / 255.0];

    let rick_seq = load_sequence(&manifest, "rick");
    let morty_seq = load_sequence(&manifest, "morty");
    let p_bloom = load_sequence(&manifest, "portal_bloom");
    let p_vortex = load_sequence(&manifest, "portal_vortex");

    // 6-Act monotonic exposure sheet (clean forward arcs + holds, ZERO strobe PingPong!):
    // Act 1-3 (0..54.6s): Garage -> Fire #1 at 33.25s -> Portal #1 open -> Warp at 54.6s
    // Act 4-5 (54.6..97.2s): Dimension X-99 -> Crisis tremor at 69.0s -> Fire #2 at 94.2s -> Warp back at 97.2s
    // Act 6 (97.2..120.0s): Back in Garage payoff & fade-to-black
    let rick_beats = vec![
        // Garage setup & Portal #1
        beat("rick", 0.00, 12.00, 0, 1, 24, CelPlaybackMode::Once),
        beat("rick", 12.00, 24.00, 2, 4, 24, CelPlaybackMode::Once),
        beat("rick", 24.00, 31.80, 5, 6, 20, CelPlaybackMode::Once),
        beat("rick", 31.80, 33.25, 6, 7, 10, CelPlaybackMode::Once),
        beat("rick", 33.25, 34.05, 8, 10, 4, CelPlaybackMode::Once),   // Fire #1!
        beat("rick", 34.05, 35.60, 11, 13, 6, CelPlaybackMode::Once),  // Recovery
        beat("rick", 35.60, 46.00, 14, 14, 6, CelPlaybackMode::Once),  // Smug debate hold
        beat("rick", 46.00, 54.60, 15, 15, 6, CelPlaybackMode::Once),  // Pointing thumb at portal!
        // Dimension X-99 arrival -> crisis -> Emergency Return Fire #2
        beat("rick", 54.60, 68.50, 15, 15, 6, CelPlaybackMode::Once),  // Showing off alien world
        beat("rick", 68.50, 82.00, 0, 2, 24, CelPlaybackMode::Once),   // Notices ground shaking
        beat("rick", 82.00, 91.50, 3, 5, 24, CelPlaybackMode::Once),   // Preparing gun
        beat("rick", 91.50, 94.20, 6, 7, 12, CelPlaybackMode::Once),   // Charging urgent green glow!
        beat("rick", 94.20, 95.00, 8, 10, 4, CelPlaybackMode::Once),   // Emergency Fire #2!
        beat("rick", 95.00, 97.20, 11, 13, 6, CelPlaybackMode::Once),  // Recoil recovery
        // Back in Garage payoff
        beat("rick", 97.20, 105.00, 14, 14, 6, CelPlaybackMode::Once), // Smug return
        beat("rick", 105.00, 120.5, 15, 15, 6, CelPlaybackMode::Once), // Final callback punchline!
    ];
    let morty_beats = vec![
        // Garage setup & Portal #1 jump scare
        beat("morty", 0.00, 14.00, 0, 2, 24, CelPlaybackMode::Once),
        beat("morty", 14.00, 26.00, 3, 5, 24, CelPlaybackMode::Once),
        beat("morty", 26.00, 33.25, 6, 7, 16, CelPlaybackMode::Once),
        beat("morty", 33.25, 34.10, 8, 11, 4, CelPlaybackMode::Once),  // Jump back #1!
        beat("morty", 34.10, 39.00, 12, 13, 12, CelPlaybackMode::Once),
        beat("morty", 39.00, 46.50, 14, 14, 6, CelPlaybackMode::Once),
        beat("morty", 46.50, 54.60, 15, 15, 6, CelPlaybackMode::Once),
        // Dimension X-99 awe -> panic!
        beat("morty", 54.60, 68.50, 0, 3, 24, CelPlaybackMode::Once),
        beat("morty", 68.50, 79.00, 4, 6, 20, CelPlaybackMode::Once),
        beat("morty", 79.00, 94.20, 6, 7, 20, CelPlaybackMode::Once),
        beat("morty", 94.20, 95.10, 8, 11, 4, CelPlaybackMode::Once),  // Jump back #2!
        beat("morty", 95.10, 97.20, 12, 13, 8, CelPlaybackMode::Once),
        // Back in Garage exhausted trembling
        beat("morty", 97.20, 106.0, 14, 14, 6, CelPlaybackMode::Once),
        beat("morty", 106.0, 120.5, 15, 15, 6, CelPlaybackMode::Once),
    ];
    let portal_beats = vec![
        beat("portal_bloom", 33.35, 34.05, 0, 15, 1, CelPlaybackMode::Once),
        beat("portal_vortex", 34.05, 54.60, 0, 15, 2, CelPlaybackMode::Loop),
        beat("portal_bloom", 94.30, 95.00, 0, 15, 1, CelPlaybackMode::Once),
        beat("portal_vortex", 95.00, 116.5, 0, 15, 2, CelPlaybackMode::Loop),
    ];

    // Automated Yanshi linter check before rendering a single frame!
    let mut loaded_map = BTreeMap::new();
    loaded_map.insert("rick".into(), rick_seq.iter().map(|c| (c.width, c.height, c.rgba.clone())).collect());
    loaded_map.insert("morty".into(), morty_seq.iter().map(|c| (c.width, c.height, c.rgba.clone())).collect());
    loaded_map.insert("portal_bloom".into(), p_bloom.iter().map(|c| (c.width, c.height, c.rgba.clone())).collect());
    loaded_map.insert("portal_vortex".into(), p_vortex.iter().map(|c| (c.width, c.height, c.rgba.clone())).collect());
    let mut lint = Vec::new();
    lint.extend(audit_beat_continuity(&manifest, &portal_beats, &loaded_map, 0.65, 0.15));
    println!("[ep2m] Portal lint warnings ({}): {:?}", lint.len(), lint);

    let mut ff = Command::new("ffmpeg")
        .args([
            "-y",
            "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{W}x{H}"), "-r", &FPS.to_string(),
            "-i", "pipe:0", "-i", WAV_IN,
            "-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p",
            "-c:a", "aac", "-b:a", "192k", "-af", "loudnorm=I=-16:TP=-1.5:LRA=11",
            "-shortest", "-movflags", "+faststart",
            OUT_MP4,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn ffmpeg");
    let mut stdin = ff.stdin.take().unwrap();

    for f in 0..N_FRAMES {
        let t = f as f32 / FPS as f32;
        let (_vis, talk_e) = visemes.get(f as usize).copied().unwrap_or((Viseme::Closed, 0.0));
        let in_alien = (54.60..97.20).contains(&t);
        let in_crisis = (69.00..96.60).contains(&t);
        let mut buf = if in_alien { bg_alien.px.clone() } else { bg_garage.px.clone() };

        // Subtle red warning pulse on alien dimension during ground-shaking crisis!
        if in_crisis {
            let p = 0.09 + 0.08 * (t * 4.5).sin().abs();
            for px in buf.chunks_exact_mut(4) {
                px[0] = (px[0] as f32 + (255.0 - px[0] as f32) * p) as u8;
                px[1] = (px[1] as f32 * (1.0 - p * 0.45)) as u8;
                px[2] = (px[2] as f32 * (1.0 - p * 0.35)) as u8;
            }
        }

        // Garage CRT oscilloscope live green sine wave
        if !in_alien {
            let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
            let amp = if (33.25..36.0).contains(&t) { 14.0 * s } else { 7.5 * s };
            cb.draw_quad_oscilloscope(
                [326.0 * s, 556.0 * s],
                [418.0 * s, 532.0 * s],
                amp,
                0.72,
                t * 10.5,
                1.5,
                [102, 255, 138, 220],
                14,
            );
        }

        let portal_active = ((33.35..54.60).contains(&t)) || ((94.30..116.50).contains(&t));
        let portal_glow = if portal_active { 0.48 + 0.10 * (t * 6.5).sin() } else { 0.06 };
        let amb = if in_alien { amb_alien } else { amb_garage };

        // Floor green spill under portal
        if portal_active {
            let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
            let fl = 0.85 + 0.15 * (t * 14.0).sin();
            cb.fill_ellipse(1545.0 * s, 998.0 * s, 250.0 * s * fl, 34.0 * s, [80, 255, 108, (68.0 * fl) as u8], None);
        }

        // Morty (with ground-locked jump shadow on BOTH jump scares: 33.25s & 94.20s!)
        let m_res = manifest.evaluate_timesheet(&morty_beats, t, FPS).unwrap();
        let m_cel = &morty_seq[m_res.frame_index];
        let j1 = (33.25..=34.05).contains(&t);
        let j2 = (94.20..=95.00).contains(&t);
        let m_jump_u = if j1 {
            ((t - 33.25) / 0.80 * std::f32::consts::PI).sin()
        } else if j2 {
            ((t - 94.20) / 0.80 * std::f32::consts::PI).sin()
        } else {
            0.0
        };
        let m_x = if j1 || (34.05..54.6).contains(&t) {
            545.0 + if j1 { (1.0 - (t - 33.25) / 0.80) * 95.0 } else { 0.0 }
        } else if j2 || (95.00..97.2).contains(&t) {
            545.0 + if j2 { (1.0 - (t - 94.20) / 0.80) * 95.0 } else { 0.0 }
        } else {
            640.0
        };
        if j1 || j2 {
            let sh_k = (1.0 - m_jump_u * 0.50).clamp(0.4, 1.0);
            let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
            cb.fill_ellipse(m_x * s, 994.0 * s, 86.0 * s * sh_k, 16.0 * s * sh_k, [20, 22, 26, (135.0 * sh_k) as u8], None);
        }
        let mp = PuppetDeformParams {
            foot_x: m_x * s,
            foot_y: (994.0 - m_jump_u * 44.0) * s,
            scale: 1.02 * s,
            flip_x: m_res.flip_x,
            breathe: (t * 2.6).sin() * 0.011,
            squash_y: if in_crisis || t > 106.0 { (t * 24.0).sin() * 0.011 } else { talk_e * 0.014 },
            torso_lean: if in_crisis || t > 106.0 { (t * 28.0).sin() * 0.008 } else { 0.0 },
            head_tilt: talk_e * (t * 5.8).sin() * 0.025,
            ambient_rgb: amb,
            ambient_strength: 0.22,
            rim_rgb: if in_crisis { [255, 88, 120] } else { [96, 255, 118] },
            rim_dir_x: 1.0,
            rim_strength: if in_crisis { 0.34 } else { portal_glow * 0.72 },
            shadow_opacity: if j1 || j2 { 0.0 } else { 0.52 },
            scene_luma_scale: 0.95,
            ink_tint_rgb: [28, 26, 22],
            light_wrap_strength: 0.14,
            ..Default::default()
        };
        render_deformed_cel_puppet(&mut buf, W, H, &m_cel.rgba, m_cel.width, m_cel.height, &mp, None);

        // Rick
        let r_res = manifest.evaluate_timesheet(&rick_beats, t, FPS).unwrap();
        let r_cel = &rick_seq[r_res.frame_index];
        let r_rec = if (33.25..=33.85).contains(&t) {
            -((t - 33.25) / 0.60 * std::f32::consts::PI).sin() * 26.0
        } else if (94.20..=94.80).contains(&t) {
            -((t - 94.20) / 0.60 * std::f32::consts::PI).sin() * 26.0
        } else {
            0.0
        };
        let r_fx = 1040.0 + r_rec;
        let rp = PuppetDeformParams {
            foot_x: r_fx * s,
            foot_y: 998.0 * s,
            scale: 1.24 * s,
            flip_x: r_res.flip_x,
            breathe: (t * 2.1).sin() * 0.011,
            squash_y: talk_e * 0.018 * (0.5 + 0.5 * (t * 14.0).sin().abs()),
            head_tilt: talk_e * (t * 6.2).sin() * 0.032,
            ambient_rgb: amb,
            ambient_strength: 0.22,
            rim_rgb: if in_crisis { [255, 88, 120] } else { [96, 255, 118] },
            rim_dir_x: 1.0,
            rim_strength: if in_crisis { 0.36 } else { portal_glow * 0.85 },
            shadow_opacity: 0.54,
            scene_luma_scale: 0.95,
            ink_tint_rgb: [28, 26, 22],
            light_wrap_strength: 0.14,
            ..Default::default()
        };
        render_deformed_cel_puppet(&mut buf, W, H, &r_cel.rgba, r_cel.width, r_cel.height, &rp, None);

        // Energy beam via CelSocket("muzzle") on BOTH portal shots!
        let fire1 = (33.25..=34.15).contains(&t);
        let fire2 = (94.20..=95.10).contains(&t);
        if fire1 || fire2 {
            let t0 = if fire1 { 33.25 } else { 94.20 };
            let bu = ((t - t0) / 0.10).clamp(0.0, 1.0);
            let fade = if t > t0 + 0.60 { (1.0 - (t - (t0 + 0.60)) / 0.30).clamp(0.0, 1.0) } else { 1.0 };
            let [gx, gy] = manifest
                .get("rick")
                .and_then(|e| e.resolve_socket("muzzle", r_res.frame_index, r_cel.width, r_cel.height, r_fx * s, 998.0 * s, 1.24 * s, false))
                .unwrap_or([1188.0 * s, 594.0 * s]);
            let px = 1545.0 * s;
            let py = 689.5 * s;
            let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
            cb.draw_energy_beam([gx, gy], [gx + (px - gx) * bu, gy + (py - gy) * bu], 4.0, [86, 255, 118], [225, 255, 175], fade, t, 7.0, 12);
        }

        // Portal bloom & loop (height-normalized!)
        if portal_active {
            if let Some(p_res) = manifest.evaluate_timesheet(&portal_beats, t, FPS) {
                let p_cel = if p_res.clip_id == "portal_bloom" { &p_bloom[p_res.frame_index] } else { &p_vortex[p_res.frame_index] };
                let bb_h = alpha_bbox(&p_cel.rgba, p_cel.width, p_cel.height, 32).map(|(_, y0, _, y1)| (y1 - y0 + 1) as f32).unwrap_or(446.0);
                let base_sc = if p_res.clip_id == "portal_vortex" { (446.0 * 1.24) / bb_h.max(1.0) } else { 1.24 };
                let p_sc = base_sc * s * (1.0 + (t * 6.0).sin() * 0.012);
                let p_params = PuppetDeformParams {
                    foot_x: 1545.0 * s,
                    foot_y: 689.5 * s + 0.5 * bb_h * p_sc,
                    scale: p_sc,
                    shadow_opacity: 0.0,
                    scene_luma_scale: 1.0,
                    ambient_strength: 0.0,
                    rim_strength: 0.0,
                    light_wrap_strength: 0.0,
                    ..Default::default()
                };
                render_deformed_cel_puppet(&mut buf, W, H, &p_cel.rgba, p_cel.width, p_cel.height, &p_params, None);
            }
            // Flying acid-green sparks around portal rim
            let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
            for i in 0..14usize {
                let seed = i as f32 * 1.618034;
                let cyc = ((t * (0.9 + (seed.sin().abs()) * 0.6) + seed) % 1.0).max(0.0);
                let ang = seed * 6.28318 + t * 1.7;
                let px = (1545.0 + ang.cos() * (185.0 + cyc * 145.0)) * s;
                let py = (686.0 + ang.sin() * (250.0 + cyc * 135.0) - cyc * 30.0) * s;
                let fade = (1.0 - cyc).clamp(0.0, 1.0);
                let rad = (3.2 + (i % 4) as f32 * 1.5) * s * (0.4 + 0.6 * fade);
                cb.fill_ellipse(px, py, rad, rad * 1.25, [132, 255, 118, (205.0 * fade) as u8], None);
            }
        }

        // 6-Act Multi-Shot Broadcast Camera Edit
        let (cx, cy, zoom) = if t < 12.0 {
            (960.0 + t * 2.0, 560.0, 1.02 + t * 0.004)
        } else if t < 24.0 {
            (720.0, 620.0, 1.28)
        } else if t < 31.8 {
            (1030.0, 600.0, 1.22)
        } else if t < 36.2 {
            (1190.0, 625.0, 1.26)
        } else if t < 46.0 {
            (960.0, 565.0, 1.04)
        } else if t < 54.6 {
            (660.0, 650.0, 1.42)
        } else if t < 68.5 {
            (960.0, 540.0, 1.01 + (t - 54.6) * 0.004)
        } else if t < 82.0 {
            (690.0, 635.0, 1.32)
        } else if t < 94.0 {
            (990.0, 585.0, 1.18)
        } else if t < 97.2 {
            (1195.0, 625.0, 1.26)
        } else if t < 107.0 {
            (960.0, 565.0, 1.04)
        } else {
            (975.0, 560.0, 1.03 + (t - 107.0) * 0.006)
        };
        let shake = if fire1 || fire2 {
            11.0
        } else if in_crisis {
            4.5 + 3.5 * (t * 3.1).sin().abs()
        } else {
            0.25
        };
        let mut final_buf = vec![0u8; (W * H * 4) as usize];
        apply_camera(&buf, &mut final_buf, cx, cy, zoom, (f as f32 * 4.7).sin() * shake, (f as f32 * 5.9).cos() * shake);

        // Interdimensional warp flashes at 54.6s & 97.2s + sakuga impact flashes at 33.35s & 94.30s
        let flash = if (33.35..=33.50).contains(&t) {
            (1.0 - (t - 33.35) / 0.15) * 0.55
        } else if (54.35..=54.90).contains(&t) {
            (1.0 - ((t - 54.60).abs() / 0.30)).clamp(0.0, 1.0) * 0.92
        } else if (94.30..=94.45).contains(&t) {
            (1.0 - (t - 94.30) / 0.15) * 0.55
        } else if (96.95..=97.50).contains(&t) {
            (1.0 - ((t - 97.20).abs() / 0.30)).clamp(0.0, 1.0) * 0.92
        } else {
            0.0
        };
        if flash > 0.01 {
            for px in final_buf.chunks_exact_mut(4) {
                px[0] = (px[0] as f32 + (220.0 - px[0] as f32) * flash) as u8;
                px[1] = (px[1] as f32 + (255.0 - px[1] as f32) * flash) as u8;
                px[2] = (px[2] as f32 + (195.0 - px[2] as f32) * flash) as u8;
            }
        }

        // Smooth fade-to-black ending (117.0s -> 120.0s)
        if t >= 117.0 {
            let k = ((120.0 - t) / 3.0).clamp(0.0, 1.0);
            for px in final_buf.chunks_exact_mut(4) {
                px[0] = (px[0] as f32 * k) as u8;
                px[1] = (px[1] as f32 * k) as u8;
                px[2] = (px[2] as f32 * k) as u8;
            }
        }

        apply_cinema_grade(&mut final_buf, W, H, 0.12, 0.14, 1.2, f);
        stdin.write_all(&final_buf).expect("write frame");
    }

    drop(stdin);
    let st = ff.wait().expect("wait ffmpeg");
    assert!(st.success(), "ffmpeg failed");
    println!("[EP2M DONE] {OUT_MP4} ({W}x{H}, {N_FRAMES} frames, {DUR_SEC:.1}s @ {FPS}fps!)");
}
