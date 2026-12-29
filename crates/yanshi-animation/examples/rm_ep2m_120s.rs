//! 2 分钟 TV 标准（120.0s / 2,880 帧 / 1280×720 / 24fps）《Rick and Morty: C-137 Dimension X-99》
//!
//! 升级为 **112 张 2K 连续手绘原画 + 3 套 2K 场景（车库 / Dimension X-99 / 异次元穿越漩涡隧道）**：
//! - `rick_talk` (16 帧): 演说、指点、插腰、耸肩、抱臂白眼、掏酒壶、摊手介绍、捂脸、冷汗、大笑、插兜眨眼
//! - `morty_talk` (16 帧): 眨眼、恳求、抱怨指人、耸肩、摸脖子、抱臂瞪眼、星星眼惊叹、指行星、发抖、虚脱
//! - `rick` (16 帧) + `morty` (16 帧): 举枪蓄力→`CelSocket` 枪口追踪开火→后坐力回收 + 凌空后跳落地
//! - `portal_bloom` (16 帧) + `portal_vortex` (16 帧): 同风格细黑描边高度归一化无缝衔接
//! - `alien_shroom` (16 帧): 异次元休眠紫菇 → 颤动裂开变红 → 长出触手睁眼 → 狂怒咆哮喷孢子怪兽！
//!
//! 100% 走 Yanshi Rust `yanshi-animation` release 管线。

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use yanshi_animation::{
    alpha_bbox, analyze_wav_visemes, apply_cinema_grade, audit_beat_continuity, load_image_rgba,
    render_deformed_cel_puppet, sample_bg_ambient_rgb, to_aligned_cel, AlignedCel, CelDrawBuf,
    CelExposureBeat, CelLibraryManifest, CelPlaybackMode, CelSocket, PuppetDeformParams, Viseme,
};

const VW: f32 = 1920.0;
const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const DUR_SEC: f32 = 120.0;
const N_FRAMES: u32 = 2880;

const CELS_DIR: &str = "/dev/shm/rm_ep2m/cels_112";
const GARAGE_BG: &str =
    "/working_dir/c_8b75f4e0bbb530f5/artifacts/file_generation/ttl=63d/intermediate/rm_64_v2/bg_garage_clean.png";
const ALIEN_BG: &str = "/dev/shm/rm_ep2m/bg_alien_clean.png";
const WARP_BG: &str = "/dev/shm/rm_ep2m/bg_warp_clean.png";
const WAV_IN: &str = "/dev/shm/rm_ep2m/ep2m_mix_120s.wav";
const OUT_MP4: &str =
    "/working_dir/c_8b75f4e0bbb530f5/artifacts/file_generation/ttl=63d/output/rick_morty_ep2m_tv_final.mp4";

struct Img {
    w: u32,
    h: u32,
    px: Vec<u8>,
}

fn load_img_scaled(path: &Path) -> Img {
    let im = load_image_rgba(&path.to_string_lossy())
        .unwrap_or_else(|e| panic!("load {}: {e}", path.display()));
    if im.width == W && im.height == H {
        return Img { w: im.width, h: im.height, px: im.pixels.clone() };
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
        let sz = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]) as usize;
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

fn beat(clip_id: &str, start_sec: f32, end_sec: f32, start_frame: usize, end_frame: usize, hold_frames: u32, mode: CelPlaybackMode) -> CelExposureBeat {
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

/// Swirling zoom-spin psychedelic warp tunnel transition (real Rick & Morty portal jump feel!)
fn render_warp_tunnel(src: &[u8], dst: &mut [u8], u: f32) {
    let hw = W as f32 * 0.5;
    let hh = H as f32 * 0.5;
    let ang = u * 4.2;
    let (sa, ca) = ang.sin_cos();
    let zoom = 1.0 + (u * std::f32::consts::PI).sin() * 1.15;
    let inv_z = 1.0 / zoom;
    for y in 0..H {
        let dy = (y as f32 - hh) * inv_z;
        for x in 0..W {
            let dx = (x as f32 - hw) * inv_z;
            let sx = (hw + dx * ca - dy * sa).clamp(0.0, (W - 2) as f32) as u32;
            let sy = (hh + dx * sa + dy * ca).clamp(0.0, (H - 2) as f32) as u32;
            let si = ((sy * W + sx) * 4) as usize;
            let di = ((y * W + x) * 4) as usize;
            dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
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
    let s = W as f32 / VW;
    let manifest_path = format!("{CELS_DIR}/rm_112_manifest.json");
    let mut manifest = CelLibraryManifest::load_json(Path::new(&manifest_path)).expect("load 112-cel manifest");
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

    let bg_garage = load_img_scaled(Path::new(GARAGE_BG));
    let bg_alien = load_img_scaled(Path::new(ALIEN_BG));
    let bg_warp = load_img_scaled(Path::new(WARP_BG));
    let (ag_u8, _) = sample_bg_ambient_rgb(&bg_garage.px, bg_garage.w, bg_garage.h);
    let (aa_u8, _) = sample_bg_ambient_rgb(&bg_alien.px, bg_alien.w, bg_alien.h);
    let amb_garage = [ag_u8[0] as f32 / 255.0, ag_u8[1] as f32 / 255.0, ag_u8[2] as f32 / 255.0];
    let amb_alien = [aa_u8[0] as f32 / 255.0, aa_u8[1] as f32 / 255.0, aa_u8[2] as f32 / 255.0];

    let mut seqs: BTreeMap<String, Vec<AlignedCel>> = BTreeMap::new();
    for id in ["rick", "morty", "rick_talk", "morty_talk", "portal_bloom", "portal_vortex", "alien_shroom"] {
        seqs.insert(id.into(), load_sequence(&manifest, id));
    }
    println!(
        "[ep2m-tv] Loaded 112-cel manifest '{}' ({} sequences)",
        manifest.name,
        manifest.sequences.len()
    );

    // Rich TV sitcom acting choreography across ALL 112 cels!
    let rick_beats = vec![
        // Act 1: Cold open lecturing banter (uses rick_talk 0..8!)
        beat("rick_talk", 0.00, 3.00, 0, 0, 6, CelPlaybackMode::Once),   // Neutral listening
        beat("rick_talk", 3.00, 6.50, 1, 1, 6, CelPlaybackMode::Once),   // Talking open mouth
        beat("rick_talk", 6.50, 10.50, 2, 2, 6, CelPlaybackMode::Once),  // Wagging finger lecturing
        beat("rick_talk", 10.50, 14.50, 3, 3, 6, CelPlaybackMode::Once), // Pointing forward-right
        beat("rick_talk", 14.50, 18.50, 4, 4, 6, CelPlaybackMode::Once), // Hands on hips smug
        beat("rick_talk", 18.50, 22.50, 5, 5, 6, CelPlaybackMode::Once), // Shrugging palms up
        beat("rick_talk", 22.50, 26.50, 6, 6, 6, CelPlaybackMode::Once), // Rolling eyes crossed arms
        beat("rick_talk", 26.50, 29.80, 7, 7, 6, CelPlaybackMode::Once), // Pulling out flask
        // Act 2: Pulls portal gun & fires Tear #1!
        beat("rick", 29.80, 31.80, 2, 5, 10, CelPlaybackMode::Once),
        beat("rick", 31.80, 33.25, 6, 7, 8, CelPlaybackMode::Once),
        beat("rick", 33.25, 34.05, 8, 10, 4, CelPlaybackMode::Once),     // Fire #1!
        beat("rick", 34.05, 35.60, 11, 13, 6, CelPlaybackMode::Once),    // Recovery
        // Act 3: Debate who jumps in first!
        beat("rick_talk", 35.60, 40.50, 9, 9, 6, CelPlaybackMode::Once), // Grand gesture showing off portal
        beat("rick_talk", 40.50, 46.00, 10, 10, 6, CelPlaybackMode::Once),// Dismissive wave bored
        beat("rick_talk", 46.00, 53.80, 11, 11, 6, CelPlaybackMode::Once),// Facepalm exasperated!
        // Act 4: Dimension X-99 tour!
        beat("rick_talk", 55.60, 61.50, 8, 8, 6, CelPlaybackMode::Once), // Casual flask sip talk
        beat("rick_talk", 61.50, 68.50, 9, 9, 6, CelPlaybackMode::Once), // Grand tour gesture!
        // Act 5: Crisis realization & emergency return gun!
        beat("rick_talk", 68.50, 75.50, 12, 12, 6, CelPlaybackMode::Once),// Sweatdrop shock realization!
        beat("rick_talk", 75.50, 82.00, 13, 13, 6, CelPlaybackMode::Once),// Squinting gripping chin
        beat("rick", 82.00, 91.50, 3, 5, 24, CelPlaybackMode::Once),
        beat("rick", 91.50, 94.20, 6, 7, 12, CelPlaybackMode::Once),
        beat("rick", 94.20, 95.00, 8, 10, 4, CelPlaybackMode::Once),     // Emergency Fire #2!
        beat("rick", 95.00, 96.40, 11, 13, 6, CelPlaybackMode::Once),
        // Act 6: Garage payoff punchline!
        beat("rick_talk", 98.00, 104.5, 4, 4, 6, CelPlaybackMode::Once), // Hands on hips smug return
        beat("rick_talk", 104.5, 111.5, 14, 14, 6, CelPlaybackMode::Once),// Laughing wide open!
        beat("rick_talk", 111.5, 120.5, 15, 15, 6, CelPlaybackMode::Once),// Winking walking off hands in pockets!
    ];

    let morty_beats = vec![
        // Act 1: Nervous arguing!
        beat("morty_talk", 0.00, 4.50, 0, 0, 6, CelPlaybackMode::Once),
        beat("morty_talk", 4.50, 9.00, 1, 1, 6, CelPlaybackMode::Once),   // Pleading palms up
        beat("morty_talk", 9.00, 14.00, 2, 2, 6, CelPlaybackMode::Once),  // Pointing complaining!
        beat("morty_talk", 14.00, 19.00, 3, 3, 6, CelPlaybackMode::Once), // Desperate shrug
        beat("morty_talk", 19.00, 24.50, 4, 4, 6, CelPlaybackMode::Once), // Rubbing back of neck
        beat("morty_talk", 24.50, 29.80, 5, 5, 6, CelPlaybackMode::Once), // Glaring arms crossed
        // Act 2: Panic crouch & Jump #1!
        beat("morty", 29.80, 33.25, 6, 7, 14, CelPlaybackMode::Once),
        beat("morty", 33.25, 34.10, 8, 11, 4, CelPlaybackMode::Once),     // Jump back #1!
        beat("morty", 34.10, 36.20, 12, 13, 6, CelPlaybackMode::Once),
        // Act 3: Reluctant argument!
        beat("morty_talk", 36.20, 42.50, 6, 6, 6, CelPlaybackMode::Once), // Hands on hips exasperated!
        beat("morty_talk", 42.50, 48.00, 7, 7, 6, CelPlaybackMode::Once), // Skeptical squint
        beat("morty_talk", 48.00, 53.80, 12, 12, 6, CelPlaybackMode::Once),// Trembling knees grabbing shirt
        // Act 4: Alien awe!
        beat("morty_talk", 55.60, 60.00, 8, 8, 6, CelPlaybackMode::Once), // Starry-eyed awe!
        beat("morty_talk", 60.00, 64.50, 9, 9, 6, CelPlaybackMode::Once), // Jaw dropped wonder
        beat("morty_talk", 64.50, 68.50, 10, 10, 6, CelPlaybackMode::Once),// Pointing up at twin planets!
        // Act 5: Mushroom monster panic!
        beat("morty_talk", 68.50, 74.00, 11, 11, 6, CelPlaybackMode::Once),// Freezes stiff glancing down!
        beat("morty_talk", 74.00, 81.50, 12, 12, 6, CelPlaybackMode::Once),// Trembling knees
        beat("morty_talk", 81.50, 90.00, 13, 13, 6, CelPlaybackMode::Once),// Waving arms screaming!
        beat("morty", 90.00, 94.20, 6, 7, 14, CelPlaybackMode::Once),
        beat("morty", 94.20, 95.10, 8, 11, 4, CelPlaybackMode::Once),     // Jump back #2!
        beat("morty", 95.10, 96.40, 12, 13, 6, CelPlaybackMode::Once),
        // Act 6: Exhausted garage payoff!
        beat("morty_talk", 98.00, 107.0, 14, 14, 6, CelPlaybackMode::Once),// Slumped exhausted!
        beat("morty_talk", 107.0, 120.5, 15, 15, 6, CelPlaybackMode::Once),// Stubbornly crossed arms looking away!
    ];

    let portal_beats = vec![
        beat("portal_bloom", 33.35, 34.05, 0, 15, 1, CelPlaybackMode::Once),
        beat("portal_vortex", 34.05, 53.80, 0, 15, 2, CelPlaybackMode::Loop),
        beat("portal_bloom", 94.30, 95.00, 0, 15, 1, CelPlaybackMode::Once),
        beat("portal_vortex", 95.00, 117.5, 0, 15, 2, CelPlaybackMode::Loop),
    ];

    let shroom_beats = vec![
        beat("alien_shroom", 55.60, 68.50, 0, 1, 24, CelPlaybackMode::Once), // Innocent dormant bud!
        beat("alien_shroom", 68.50, 76.00, 2, 7, 16, CelPlaybackMode::Once), // Cracks open, turns red, teeth!
        beat("alien_shroom", 76.00, 96.40, 8, 15, 4, CelPlaybackMode::Loop), // Raging crimson spore monster!
    ];

    let mut loaded_map = BTreeMap::new();
    for (k, v) in &seqs {
        loaded_map.insert(k.clone(), v.iter().map(|c| (c.width, c.height, c.rgba.clone())).collect());
    }
    let shroom_lint = audit_beat_continuity(&manifest, &shroom_beats, &loaded_map, 0.55, 0.50);
    println!("[ep2m-tv] alien_shroom lint warnings ({}): {:?}", shroom_lint.len(), shroom_lint);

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
        let in_warp1 = (53.80..55.60).contains(&t);
        let in_warp2 = (96.40..98.00).contains(&t);

        let mut final_buf = vec![0u8; (W * H * 4) as usize];

        if in_warp1 || in_warp2 {
            let u = if in_warp1 { (t - 53.80) / 1.80 } else { (t - 96.40) / 1.60 };
            render_warp_tunnel(&bg_warp.px, &mut final_buf, u);
            // Soft bright edge flash entering/exiting tunnel
            let fl = ((1.0 - (u * 2.0).min(1.0)) + ((u - 0.5).max(0.0) * 2.0)) * 0.55;
            let fl = fl.clamp(0.0, 0.72);
            for px in final_buf.chunks_exact_mut(4) {
                px[0] = (px[0] as f32 + (225.0 - px[0] as f32) * fl) as u8;
                px[1] = (px[1] as f32 + (255.0 - px[1] as f32) * fl) as u8;
                px[2] = (px[2] as f32 + (195.0 - px[2] as f32) * fl) as u8;
            }
            apply_cinema_grade(&mut final_buf, W, H, 0.18, 0.12, 1.0, f);
            stdin.write_all(&final_buf).expect("write warp frame");
            continue;
        }

        let (_vis, talk_e) = visemes.get(f as usize).copied().unwrap_or((Viseme::Closed, 0.0));
        let in_alien = (55.60..96.40).contains(&t);
        let in_crisis = (68.50..96.40).contains(&t);
        let mut buf = if in_alien { bg_alien.px.clone() } else { bg_garage.px.clone() };

        if in_crisis {
            let p = 0.08 + 0.07 * (t * 4.5).sin().abs();
            for px in buf.chunks_exact_mut(4) {
                px[0] = (px[0] as f32 + (255.0 - px[0] as f32) * p) as u8;
                px[1] = (px[1] as f32 * (1.0 - p * 0.42)) as u8;
                px[2] = (px[2] as f32 * (1.0 - p * 0.34)) as u8;
            }
        }

        if !in_alien {
            let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
            let amp = if (33.25..36.0).contains(&t) { 14.0 * s } else { 7.5 * s };
            cb.draw_quad_oscilloscope([326.0 * s, 556.0 * s], [418.0 * s, 532.0 * s], amp, 0.72, t * 10.5, 1.5, [102, 255, 138, 220], 14);
        }

        let portal_active = (33.35..53.80).contains(&t) || (94.30..117.50).contains(&t);
        let portal_glow = if portal_active { 0.46 + 0.08 * (t * 6.5).sin() } else { 0.06 };
        let amb = if in_alien { amb_alien } else { amb_garage };

        if portal_active {
            let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
            let fl = 0.85 + 0.15 * (t * 14.0).sin();
            cb.fill_ellipse(1545.0 * s, 998.0 * s, 250.0 * s * fl, 34.0 * s, [80, 255, 108, (64.0 * fl) as u8], None);
        }

        // Alien sentient mushroom monster in clear midground right (x=1735, y=815) -> 100% OPEN shooting lane Rick(1020)->Portal(1545)!
        if in_alien {
            if let Some(sh_res) = manifest.evaluate_timesheet(&shroom_beats, t, FPS) {
                let sh_cel = &seqs["alien_shroom"][sh_res.frame_index];
                let sp = PuppetDeformParams {
                    foot_x: 1735.0 * s,
                    foot_y: 815.0 * s,
                    scale: 0.80 * s,
                    breathe: if in_crisis { (t * 9.0).sin() * 0.024 } else { (t * 2.0).sin() * 0.010 },
                    ambient_rgb: amb,
                    ambient_strength: 0.34,
                    rim_rgb: [255, 96, 122],
                    rim_strength: if in_crisis { 0.28 } else { 0.0 },
                    shadow_opacity: 0.36,
                    scene_luma_scale: 0.92,
                    ink_tint_rgb: [58, 36, 48],
                    light_wrap_strength: 0.20,
                    ..Default::default()
                };
                render_deformed_cel_puppet(&mut buf, W, H, &sh_cel.rgba, sh_cel.width, sh_cel.height, &sp, None);
                // Floating glowing red/yellow crisis spores rising from the roaring monster
                if in_crisis {
                    let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
                    for i in 0..10usize {
                        let sd = i as f32 * 2.13;
                        let cyc = ((t * (0.45 + (sd.sin().abs()) * 0.35) + sd) % 1.0).max(0.0);
                        let px = (1735.0 + (sd + t * 1.4).sin() * (55.0 + cyc * 90.0)) * s;
                        let py = (690.0 - cyc * 240.0) * s;
                        let fd = (1.0 - cyc).clamp(0.0, 1.0);
                        let r = (3.5 + (i % 3) as f32 * 1.4) * s;
                        cb.fill_ellipse(px, py, r, r, [255, 190, 96, (185.0 * fd) as u8], None);
                    }
                }
            }
        }

        // Morty
        let m_res = manifest.evaluate_timesheet(&morty_beats, t, FPS).unwrap();
        let m_cel = &seqs[&m_res.clip_id][m_res.frame_index];
        let j1 = (33.25..=34.05).contains(&t);
        let j2 = (94.20..=95.00).contains(&t);
        let m_jump_u = if j1 {
            ((t - 33.25) / 0.80 * std::f32::consts::PI).sin()
        } else if j2 {
            ((t - 94.20) / 0.80 * std::f32::consts::PI).sin()
        } else {
            0.0
        };
        let suck1 = if (53.20..53.80).contains(&t) { ((t - 53.20) / 0.60).clamp(0.0, 1.0) } else { 0.0 };
        let suck2 = if (95.80..96.40).contains(&t) { ((t - 95.80) / 0.60).clamp(0.0, 1.0) } else { 0.0 };
        let suck = (suck1 + suck2).clamp(0.0, 1.0);
        let suck_e = suck * suck;

        let base_m_x = if j1 { 640.0 - ((t - 33.25) / 0.80) * 95.0 } else if j2 { 640.0 - ((t - 94.20) / 0.80) * 95.0 } else { 620.0 };
        let m_x = base_m_x + (1545.0 - base_m_x) * suck_e;
        let m_fy = (994.0 - m_jump_u * 44.0) + (730.0 - 994.0) * suck_e;
        let m_sc = 1.02 * (1.0 - 0.82 * suck_e);
        if j1 || j2 {
            let sh_k = (1.0 - m_jump_u * 0.50).clamp(0.4, 1.0);
            let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
            cb.fill_ellipse(m_x * s, 994.0 * s, 86.0 * s * sh_k, 16.0 * s * sh_k, [20, 22, 26, (135.0 * sh_k) as u8], None);
        }
        let mp = PuppetDeformParams {
            foot_x: m_x * s,
            foot_y: m_fy * s,
            scale: m_sc * s,
            breathe: (t * 2.6).sin() * 0.011,
            squash_y: if in_crisis { (t * 22.0).sin() * 0.011 } else { talk_e * 0.015 },
            torso_lean: if in_crisis { (t * 26.0).sin() * 0.008 } else { 0.0 },
            head_tilt: talk_e * (t * 5.8).sin() * 0.025,
            ambient_rgb: amb,
            ambient_strength: if in_alien { 0.28 } else { 0.20 },
            rim_rgb: if in_crisis { [255, 88, 120] } else { [96, 255, 118] },
            rim_dir_x: 1.0,
            rim_strength: if in_crisis { 0.28 } else { portal_glow * 0.65 },
            shadow_opacity: if j1 || j2 { 0.0 } else { 0.52 },
            scene_luma_scale: 0.95,
            ink_tint_rgb: [28, 26, 22],
            light_wrap_strength: if in_alien { 0.18 } else { 0.14 },
            ..Default::default()
        };
        render_deformed_cel_puppet(&mut buf, W, H, &m_cel.rgba, m_cel.width, m_cel.height, &mp, None);

        // Rick
        let r_res = manifest.evaluate_timesheet(&rick_beats, t, FPS).unwrap();
        let r_cel = &seqs[&r_res.clip_id][r_res.frame_index];
        let r_rec = if (33.25..=33.85).contains(&t) {
            -((t - 33.25) / 0.60 * std::f32::consts::PI).sin() * 26.0
        } else if (94.20..=94.80).contains(&t) {
            -((t - 94.20) / 0.60 * std::f32::consts::PI).sin() * 26.0
        } else {
            0.0
        };
        let walk_out_u = if t >= 111.5 { ((t - 111.5) / 8.5).clamp(0.0, 1.0) } else { 0.0 };
        let walk_bob = if t >= 111.5 && t < 117.5 { -((t * 6.5).sin().abs()) * 7.0 } else { 0.0 };
        let base_r_x = 1020.0 + r_rec + walk_out_u * 290.0;
        let r_fx = base_r_x + (1545.0 - base_r_x) * suck_e;
        let r_fy = (998.0 + walk_bob) + (735.0 - 998.0) * suck_e;
        let r_sc = 1.24 * (1.0 - 0.82 * suck_e);
        let rp = PuppetDeformParams {
            foot_x: r_fx * s,
            foot_y: r_fy * s,
            scale: r_sc * s,
            breathe: (t * 2.1).sin() * 0.011,
            squash_y: talk_e * 0.018 * (0.5 + 0.5 * (t * 14.0).sin().abs()),
            head_tilt: talk_e * (t * 6.2).sin() * 0.030,
            ambient_rgb: amb,
            ambient_strength: if in_alien { 0.28 } else { 0.20 },
            rim_rgb: if in_crisis { [255, 88, 120] } else { [96, 255, 118] },
            rim_dir_x: 1.0,
            rim_strength: if in_crisis { 0.30 } else { portal_glow * 0.72 },
            shadow_opacity: 0.54,
            scene_luma_scale: 0.95,
            ink_tint_rgb: [28, 26, 22],
            light_wrap_strength: if in_alien { 0.18 } else { 0.14 },
            ..Default::default()
        };
        render_deformed_cel_puppet(&mut buf, W, H, &r_cel.rgba, r_cel.width, r_cel.height, &rp, None);

        // Energy beam via CelSocket("muzzle") on BOTH shots!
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
            let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
            cb.draw_energy_beam([gx, gy], [gx + (1545.0 * s - gx) * bu, gy + (689.5 * s - gy) * bu], 4.0, [86, 255, 118], [225, 255, 175], fade, t, 7.0, 12);
        }

        // Portal bloom & loop (height-normalized!)
        if portal_active {
            if let Some(p_res) = manifest.evaluate_timesheet(&portal_beats, t, FPS) {
                let p_cel = &seqs[&p_res.clip_id][p_res.frame_index];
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

        // Dynamic TV multi-shot camera edit
        let (cx, cy, zoom) = if t < 10.5 {
            (960.0 + t * 2.0, 560.0, 1.02 + t * 0.004)
        } else if t < 22.5 {
            (710.0 + (t - 10.5) * 3.0, 620.0, 1.28 + (t - 10.5) * 0.003)
        } else if t < 29.8 {
            (1020.0 + (t - 22.5) * 2.5, 600.0, 1.22 + (t - 22.5) * 0.004)
        } else if t < 36.2 {
            (1180.0, 625.0, 1.26 + (t - 29.8) * 0.005)
        } else if t < 46.0 {
            (960.0, 565.0, 1.04 + (t - 36.2) * 0.003)
        } else if t < 53.8 {
            (655.0 + (t - 46.0) * 18.0 * suck_e, 650.0, 1.42 - suck_e * 0.25)
        } else if t < 68.5 {
            (980.0 + (t - 55.6) * 2.0, 540.0, 1.02 + (t - 55.6) * 0.004)
        } else if t < 82.0 {
            (1080.0 + (t - 68.5) * 2.5, 585.0, 1.08 + (t - 68.5) * 0.004)
        } else if t < 94.0 {
            (1020.0, 575.0, 1.06 + (t - 82.0) * 0.004)
        } else if t < 96.4 {
            (1185.0, 625.0, 1.24 - suck_e * 0.14)
        } else if t < 107.0 {
            (960.0, 565.0, 1.04 + (t - 98.0) * 0.003)
        } else {
            (975.0, 560.0, 1.03 + (t - 107.0) * 0.006)
        };
        let shake = if fire1 || fire2 { 11.0 } else if in_crisis { 4.2 + 3.0 * (t * 3.1).sin().abs() } else { 0.25 };
        apply_camera(&buf, &mut final_buf, cx, cy, zoom, (f as f32 * 4.7).sin() * shake, (f as f32 * 5.9).cos() * shake);

        if (33.35..=33.50).contains(&t) || (94.30..=94.45).contains(&t) {
            let t0 = if t < 50.0 { 33.35 } else { 94.30 };
            let flash = (1.0 - (t - t0) / 0.15) * 0.55;
            for px in final_buf.chunks_exact_mut(4) {
                px[0] = (px[0] as f32 + (220.0 - px[0] as f32) * flash) as u8;
                px[1] = (px[1] as f32 + (255.0 - px[1] as f32) * flash) as u8;
                px[2] = (px[2] as f32 + (195.0 - px[2] as f32) * flash) as u8;
            }
        }
        let fade_k = if t < 0.7 {
            (t / 0.7).clamp(0.0, 1.0)
        } else if t >= 117.0 {
            ((120.0 - t) / 3.0).clamp(0.0, 1.0)
        } else {
            1.0
        };
        if fade_k < 0.999 {
            for px in final_buf.chunks_exact_mut(4) {
                px[0] = (px[0] as f32 * fade_k) as u8;
                px[1] = (px[1] as f32 * fade_k) as u8;
                px[2] = (px[2] as f32 * fade_k) as u8;
            }
        }

        apply_cinema_grade(&mut final_buf, W, H, 0.12, 0.14, 1.2, f);
        stdin.write_all(&final_buf).expect("write frame");
    }

    drop(stdin);
    let st = ff.wait().expect("wait ffmpeg");
    assert!(st.success(), "ffmpeg failed");
    println!("[EP2M-TV DONE] {OUT_MP4} ({W}x{H}, {N_FRAMES} frames, {DUR_SEC:.1}s @ {FPS}fps, 112 cels + 3 BGs!)");
}
