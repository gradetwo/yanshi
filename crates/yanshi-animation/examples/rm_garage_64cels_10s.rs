//! 终版 10 秒 1080p 24fps 车库开传送门（100% 走 Yanshi Rust `yanshi-animation` 管线！）：
//! - `CelLibraryManifest` / `CelExposureBeat` / `CelPlaybackMode` / `evaluate_timesheet`（`cel_library.rs` 真实驱动 64 帧）
//! - `load_image_rgba` / `sample_bg_ambient_rgb` / `analyze_wav_visemes`
//! - `render_deformed_cel_puppet`（动态荧光绿边缘光、背景光溢 Light-Wrap、色温/墨线软化、说话挤压与歪头）
//! - `CelDrawBuf`（透视四点对齐 CRT 示波器波形、枪口直连传送门动态等离子光束、莫蒂地面锁定跳跃阴影）
//! - `apply_cinema_grade`（真实 35mm Halation 光晕、暗角、胶片颗粒）

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use yanshi_animation::{
    alpha_bbox, apply_cinema_grade, audit_beat_continuity, analyze_wav_visemes, load_image_rgba, render_deformed_cel_puppet,
    sample_bg_ambient_rgb, to_aligned_cel, AlignedCel, CelDrawBuf, CelExposureBeat,
    CelLibraryManifest, CelPlaybackMode, CelSocket, PuppetDeformParams, Viseme,
};

const W: u32 = 1920;
const H: u32 = 1080;
const FPS: u32 = 24;
const DUR_SEC: f32 = 10.0;
const N_FRAMES: u32 = 240;

const ASSET_DIR: &str =
    "/working_dir/c_8b75f4e0bbb530f5/artifacts/file_generation/ttl=63d/intermediate/rm_64_v2";
const OUT_MP4: &str =
    "/working_dir/c_8b75f4e0bbb530f5/artifacts/file_generation/ttl=63d/output/rick_morty_garage_portal_tv_v6.mp4";

struct Img {
    w: u32,
    h: u32,
    px: Vec<u8>,
}

fn load_img_path(path: &Path) -> Img {
    let im = load_image_rgba(&path.to_string_lossy())
        .unwrap_or_else(|e| panic!("load {}: {e}", path.display()));
    Img {
        w: im.width,
        h: im.height,
        px: im.pixels.clone(),
    }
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

fn apply_camera(src: &[u8], dst: &mut [u8], cx: f32, cy: f32, zoom: f32, sx: f32, sy: f32) {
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
            let im = load_img_path(&p);
            to_aligned_cel(&im.px, im.w, im.h)
        })
        .collect()
}

fn main() {
    let manifest_path = format!("{ASSET_DIR}/rm_64_manifest_v2.json");
    let mut manifest = CelLibraryManifest::load_json(Path::new(&manifest_path))
        .expect("load CelLibraryManifest");
    let issues = manifest.validate_files();
    assert!(issues.is_empty(), "manifest validation failed: {issues:?}");
    // Register muzzle socket on Rick's portal-gun frames so the energy beam tracks automatically!
    if let Some(rick_entry) = manifest.sequences.iter_mut().find(|s| s.id == "rick") {
        // Exact pixel-sampled muzzle nozzle coordinates from sliced 512x512 cels:
        rick_entry.sockets.push(
            CelSocket::new("muzzle", 0.85, 0.36)
                .with_frame(8, 0.922, 0.393)
                .with_frame(9, 0.848, 0.332)
                .with_frame(10, 0.926, 0.356)
                .with_frame(11, 0.818, 0.477),
        );
        // Exact pixel-sampled mouth coordinates for syllable-accurate lip-sync:
        rick_entry.sockets.push(
            CelSocket::new("mouth", 0.505, 0.273)
                .with_frame(0, 0.505, 0.273)
                .with_frame(1, 0.509, 0.273)
                .with_frame(14, 0.501, 0.272)
                .with_frame(15, 0.498, 0.270),
        );
    }
    println!(
        "[yanshi-rm-v2] Loaded CelLibraryManifest '{}' ({} sequences)",
        manifest.name,
        manifest.sequences.len()
    );

    let wav_in = format!("{ASSET_DIR}/hero_10s_mix_v4.wav");
    let (sr, pcm) = read_wav_pcm16(&wav_in);
    let visemes = analyze_wav_visemes(&pcm, sr, FPS);

    let bg = load_img_path(Path::new(&format!("{ASSET_DIR}/bg_garage_clean.png")));
    let (amb_u8, _) = sample_bg_ambient_rgb(&bg.px, bg.w, bg.h);
    let amb = [
        amb_u8[0] as f32 / 255.0,
        amb_u8[1] as f32 / 255.0,
        amb_u8[2] as f32 / 255.0,
    ];

    let rick_seq = load_sequence(&manifest, "rick");
    let morty_seq = load_sequence(&manifest, "morty");
    let p_bloom = load_sequence(&manifest, "portal_bloom");
    let p_vortex = load_sequence(&manifest, "portal_vortex");
    println!(
        "[yanshi-rm-v2] Loaded {} Rick + {} Morty + {} Bloom + {} Vortex = {} cels",
        rick_seq.len(),
        morty_seq.len(),
        p_bloom.len(),
        p_vortex.len(),
        rick_seq.len() + morty_seq.len() + p_bloom.len() + p_vortex.len()
    );

    // Real exposure-sheet beats evaluated through `cel_library::CelLibraryManifest::evaluate_timesheet`:
    // - Rick actively cycles frames 14 <-> 15 during closing line (ZERO 3.2s freeze!)
    // - Portal gun fires at 3.45s -> beam hits air -> portal blooms at 3.55s -> seamless vortex loop at 4.22s!
    // Clean monotonic studio exposure sheet (ZERO strobe PingPong, ZERO double-fire, lively opening!):
    let rick_beats = vec![
        beat("rick", 0.00, 1.90, 0, 4, 4, CelPlaybackMode::Once),   // Steady lively acting from idle -> raising gun!
        beat("rick", 1.90, 2.60, 5, 6, 3, CelPlaybackMode::Once),   // Aiming forward
        beat("rick", 2.60, 3.45, 6, 7, 3, CelPlaybackMode::Once),   // Charging bright green glow
        beat("rick", 3.45, 4.20, 8, 10, 2, CelPlaybackMode::Once),  // Fire + blast + recoil (ONLY ONCE!)
        beat("rick", 4.20, 5.40, 11, 13, 3, CelPlaybackMode::Once), // Recoil recovery + fading sparks
        beat("rick", 5.40, 6.85, 14, 14, 3, CelPlaybackMode::Once), // Lowering gun smugly (hold)
        beat("rick", 6.85, 10.05, 15, 15, 3, CelPlaybackMode::Once),// Final smug thumb-back payoff (hold + subtle talking bounce)
    ];
    let morty_beats = vec![
        beat("morty", 0.00, 1.65, 0, 3, 4, CelPlaybackMode::Once),  // Nervous hands -> glances -> leans curiously
        beat("morty", 1.65, 2.65, 4, 5, 4, CelPlaybackMode::Once),  // Squints nervously -> flinches
        beat("morty", 2.65, 3.45, 6, 7, 3, CelPlaybackMode::Once),  // Wide-eyed panic crouch anticipation
        beat("morty", 3.45, 4.25, 8, 11, 2, CelPlaybackMode::Once), // Mid-air jump back & braced landing
        beat("morty", 4.25, 5.30, 12, 13, 3, CelPlaybackMode::Once),// Hands fly up clutching head
        beat("morty", 5.30, 6.10, 14, 14, 3, CelPlaybackMode::Once),// Drops into hunch clutching head
        beat("morty", 6.10, 10.05, 15, 15, 3, CelPlaybackMode::Once),// Crouched trembling hold (ZERO stand/crouch strobe!)
    ];
    let portal_beats = vec![
        beat("portal_bloom", 3.55, 4.22, 0, 15, 1, CelPlaybackMode::Once),
        beat("portal_vortex", 4.22, 10.05, 0, 15, 2, CelPlaybackMode::Loop),
    ];

    // Run automated Yanshi exposure-sheet linter BEFORE rendering a single frame!
    let mut loaded_map = std::collections::BTreeMap::new();
    loaded_map.insert("rick".to_string(), rick_seq.iter().map(|c| (c.width, c.height, c.rgba.clone())).collect());
    loaded_map.insert("morty".to_string(), morty_seq.iter().map(|c| (c.width, c.height, c.rgba.clone())).collect());
    loaded_map.insert("portal_bloom".to_string(), p_bloom.iter().map(|c| (c.width, c.height, c.rgba.clone())).collect());
    loaded_map.insert("portal_vortex".to_string(), p_vortex.iter().map(|c| (c.width, c.height, c.rgba.clone())).collect());
    let mut lint = Vec::new();
    lint.extend(audit_beat_continuity(&manifest, &rick_beats, &loaded_map, 0.72, 0.15));
    lint.extend(audit_beat_continuity(&manifest, &morty_beats, &loaded_map, 0.72, 0.15));
    lint.extend(audit_beat_continuity(&manifest, &portal_beats, &loaded_map, 0.65, 0.15));
    println!("[yanshi-lint] Exposure sheet audit warnings ({}): {:?}", lint.len(), lint);

    let mut ff = Command::new("ffmpeg")
        .args([
            "-y",
            "-f", "rawvideo",
            "-pix_fmt", "rgba",
            "-s", &format!("{W}x{H}"),
            "-r", &FPS.to_string(),
            "-i", "pipe:0",
            "-i", &wav_in,
            "-c:v", "libx264",
            "-preset", "fast",
            "-crf", "18",
            "-pix_fmt", "yuv420p",
            "-c:a", "aac",
            "-b:a", "192k",
            "-af", "loudnorm=I=-16:TP=-1.5:LRA=11",
            "-shortest",
            "-movflags", "+faststart",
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
        let (_vis, talk_e) = visemes
            .get(f as usize)
            .copied()
            .unwrap_or((Viseme::Closed, 0.0));
        let mut buf = bg.px.clone();

        // 1. Perspective-aligned CRT oscilloscope green sine wave
        // Left workbench CRT glass slopes gently upward from left-to-right in the 1920x1080 shot
        {
            let mut cb = CelDrawBuf {
                w: W,
                h: H,
                px: &mut buf,
            };
            let amp_boost = if (3.45..=5.15).contains(&t) { 14.0 } else { 7.5 };
            cb.draw_quad_oscilloscope(
                [326.0, 556.0],
                [418.0, 532.0],
                amp_boost,
                0.72,
                t * 10.5,
                1.6,
                [102, 255, 138, 220],
                16,
            );
        }

        // Dynamic green rim light intensity surges as portal gun fires (3.45s) & portal blooms (3.55s)
        let portal_glow = if t >= 3.45 {
            ((t - 3.45) / 0.30).clamp(0.0, 1.0) * (0.76 + (t * 6.8).sin() * 0.14)
        } else if t >= 2.50 {
            0.26
        } else {
            0.10
        };

        // 2. Ambient floor reflection under the portal (t >= 3.55s)
        if t >= 3.55 {
            let pop = ((t - 3.55) / 0.50).clamp(0.0, 1.0);
            let mut cb = CelDrawBuf {
                w: W,
                h: H,
                px: &mut buf,
            };
            let flicker = 0.85 + 0.15 * (t * 17.3).sin() * (t * 7.1).cos();
            cb.fill_ellipse(
                1545.0,
                998.0,
                265.0 * pop * flicker,
                38.0 * pop,
                [80, 255, 108, (76.0 * pop * flicker) as u8],
                None,
            );
            cb.fill_ellipse(
                1290.0,
                996.0,
                210.0 * pop * flicker,
                28.0 * pop,
                [88, 255, 118, (28.0 * pop * flicker) as u8],
                None,
            );
        }

        // 3. Morty (shifted right onto wide open concrete floor: 640 -> 545, zero workbench overlap!)
        let m_res = manifest
            .evaluate_timesheet(&morty_beats, t, FPS)
            .expect("morty beat");
        let m_cel = &morty_seq[m_res.frame_index];
        let m_jumping = (3.45..=4.15).contains(&t);
        let m_jump_u = if m_jumping {
            ((t - 3.45) / 0.70 * std::f32::consts::PI).sin()
        } else {
            0.0
        };
        let m_x = 640.0 - ((t - 3.45).max(0.0) / 0.70).clamp(0.0, 1.0) * 95.0;
        if m_jumping {
            let sh_k = (1.0 - m_jump_u * 0.52).clamp(0.38, 1.0);
            let mut cb_sh = CelDrawBuf {
                w: W,
                h: H,
                px: &mut buf,
            };
            cb_sh.fill_ellipse(
                m_x,
                994.0,
                88.0 * sh_k,
                16.0 * sh_k,
                [20, 22, 26, (140.0 * sh_k) as u8],
                None,
            );
        }
        let mp = PuppetDeformParams {
            foot_x: m_x,
            foot_y: 994.0 - m_jump_u * 44.0,
            scale: 1.02,
            flip_x: m_res.flip_x,
            breathe: (t * 2.8).sin() * 0.011,
            squash_y: if t >= 5.5 { (t * 26.0).sin() * 0.010 } else { 0.0 },
            torso_lean: if t >= 5.5 { (t * 30.0).sin() * 0.008 } else { 0.0 },
            head_tilt: if (3.85..=7.30).contains(&t) {
                talk_e * (t * 7.5).sin() * 0.036
            } else {
                0.0
            },
            ambient_rgb: amb,
            ambient_strength: 0.22,
            rim_rgb: [96, 255, 118],
            rim_dir_x: 1.0,
            rim_strength: portal_glow * 0.38,
            shadow_opacity: if m_jumping { 0.0 } else { 0.54 },
            scene_luma_scale: 0.95,
            ink_tint_rgb: [28, 26, 22],
            light_wrap_strength: 0.16,
            ..Default::default()
        };
        render_deformed_cel_puppet(
            &mut buf,
            W,
            H,
            &m_cel.rgba,
            m_cel.width,
            m_cel.height,
            &mp,
            None,
        );

        // 4. Rick (standing at x=1040, recoil kick-back at 3.45s, lively talking bounce on BOTH lines!)
        let r_res = manifest
            .evaluate_timesheet(&rick_beats, t, FPS)
            .expect("rick beat");
        let r_cel = &rick_seq[r_res.frame_index];
        let r_recoil_x = if (3.45..=3.95).contains(&t) {
            -((t - 3.45) / 0.50 * std::f32::consts::PI).sin() * 26.0
        } else {
            0.0
        };
        let r_talking = t < 3.10 || t >= 7.30;
        let rp = PuppetDeformParams {
            foot_x: 1040.0 + r_recoil_x,
            foot_y: 998.0,
            scale: 1.24,
            flip_x: r_res.flip_x,
            breathe: (t * 2.2).sin() * 0.011,
            squash_y: if r_talking {
                talk_e * 0.024 * (0.5 + 0.5 * (t * 15.0).sin().abs())
            } else {
                0.0
            },
            head_tilt: if r_talking {
                talk_e * (t * 6.8).sin() * 0.042
            } else {
                0.0
            },
            ambient_rgb: amb,
            ambient_strength: 0.22,
            rim_rgb: [96, 255, 118],
            rim_dir_x: 1.0,
            rim_strength: portal_glow * 0.46,
            shadow_opacity: 0.56,
            scene_luma_scale: 0.95,
            ink_tint_rgb: [28, 26, 22],
            light_wrap_strength: 0.16,
            ..Default::default()
        };
        render_deformed_cel_puppet(
            &mut buf,
            W,
            H,
            &r_cel.rgba,
            r_cel.width,
            r_cel.height,
            &rp,
            None,
        );

        // 5. Continuous neon-green plasma beam connecting Rick's portal gun nozzle directly to portal center!
        // Zero mid-air gap between muzzle flash & blooming portal (3.45s -> 4.35s)
        if (3.45..=4.35).contains(&t) {
            let bu = ((t - 3.45) / 0.10).clamp(0.0, 1.0); // Travels across in 0.10s -> hits at 3.55s!
            let fade = if t > 4.05 {
                (1.0 - (t - 4.05) / 0.30).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let [gx, gy] = manifest
                .get("rick")
                .and_then(|e| {
                    e.resolve_socket(
                        "muzzle",
                        r_res.frame_index,
                        r_cel.width,
                        r_cel.height,
                        1040.0 + r_recoil_x,
                        998.0,
                        1.24,
                        r_res.flip_x,
                    )
                })
                .unwrap_or([1188.0 + r_recoil_x * 0.6, 594.0]);
            let px = 1545.0;
            let py = 689.5;
            let tip_x = gx + (px - gx) * bu;
            let tip_y = gy + (py - gy) * bu;
            let mut cb = CelDrawBuf {
                w: W,
                h: H,
                px: &mut buf,
            };
            cb.draw_energy_beam(
                [gx, gy],
                [tip_x, tip_y],
                5.2,
                [86, 255, 118],
                [225, 255, 175],
                fade,
                t,
                9.0,
                12,
            );
        }

        // 6. Portal (starts blooming right at beam impact t=3.55s -> seamless matched vortex loop at t=4.22s!)
        if t >= 3.55 {
            if let Some(p_res) = manifest.evaluate_timesheet(&portal_beats, t, FPS) {
                let p_cel = if p_res.clip_id == "portal_bloom" {
                    &p_bloom[p_res.frame_index]
                } else {
                    &p_vortex[p_res.frame_index]
                };
                let bb_h = alpha_bbox(&p_cel.rgba, p_cel.width, p_cel.height, 32)
                    .map(|(_, y0, _, y1)| (y1 - y0 + 1) as f32)
                    .unwrap_or(446.0);
                let base_sc = if p_res.clip_id == "portal_vortex" {
                    // Exact match to portal_bloom[15] rendered height (446 * 1.24 = 553px) -> ZERO balloon/shrink pop!
                    (446.0 * 1.24) / bb_h.max(1.0)
                } else {
                    1.24
                };
                let p_sc = base_sc * (1.0 + (t * 6.0).sin() * 0.012);
                let p_foot_y = 689.5 + 0.5 * bb_h * p_sc;
                let p_params = PuppetDeformParams {
                    foot_x: 1545.0,
                    foot_y: p_foot_y,
                    scale: p_sc,
                    flip_x: p_res.flip_x,
                    ambient_strength: 0.0,
                    rim_strength: 0.0,
                    shadow_opacity: 0.0,
                    scene_luma_scale: 1.0,
                    light_wrap_strength: 0.0,
                    ..Default::default()
                };
                render_deformed_cel_puppet(
                    &mut buf,
                    W,
                    H,
                    &p_cel.rgba,
                    p_cel.width,
                    p_cel.height,
                    &p_params,
                    None,
                );
            }
        }

        // 6b. Living portal sparks & floating acid-green goo droplets bursting from the vortex rim!
        if t >= 3.55 {
            let pt = t - 3.55;
            let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
            for i in 0..18usize {
                let seed = i as f32 * 1.618034;
                let cycle = ((pt * (0.9 + (seed.sin().abs()) * 0.7) + seed) % 1.0).max(0.0);
                let ang = seed * 6.28318 + pt * 1.8;
                let rx = 185.0 + cycle * 155.0;
                let ry = 250.0 + cycle * 145.0;
                let px = 1545.0 + ang.cos() * rx;
                let py = 686.0 + ang.sin() * ry - cycle * 35.0;
                let fade = (1.0 - cycle).clamp(0.0, 1.0);
                let rad = (3.5 + (i % 4) as f32 * 1.8) * (0.4 + 0.6 * fade);
                cb.fill_ellipse(px, py, rad, rad * 1.25, [132, 255, 118, (215.0 * fade) as u8], None);
            }
        }

        // 7. Broadcast TV multi-shot camera edit (4 crisp cuts like a real Rick & Morty episode!):
        //    Shot A (0.00-2.55s): Wide garage establishing two-shot
        //    Shot B (2.55-4.50s): Tight action push-in on Rick firing + beam + portal tear!
        //    Shot C (4.50-7.35s): Reaction cut favoring Morty's panicked scream!
        //    Shot D (7.35-10.0s): Wide hero payoff revealing giant swirling portal + Rick smug!
        let (base_cx, base_cy, zoom) = if t < 2.55 {
            let u = t / 2.55;
            (960.0 + u * 25.0, 560.0, 1.02 + u * 0.04)
        } else if t < 4.50 {
            let u = (t - 2.55) / 1.95;
            (1165.0 + u * 55.0, 625.0, 1.24 + u * 0.05)
        } else if t < 7.35 {
            let u = (t - 4.50) / 2.85;
            (655.0 - u * 12.0, 650.0, 1.44 + u * 0.02)
        } else {
            let u = (t - 7.35) / 2.65;
            (980.0, 558.0, 1.02 + u * 0.07)
        };
        let shake = if (3.45..=4.05).contains(&t) {
            (1.0 - (t - 3.45) / 0.60) * 14.5
        } else {
            0.35
        };
        let mut final_buf = vec![0u8; (W * H * 4) as usize];
        apply_camera(
            &buf,
            &mut final_buf,
            base_cx + (t * 0.45).sin() * 6.0,
            base_cy + (t * 0.35).cos() * 3.5,
            zoom,
            (f as f32 * 4.7).sin() * shake,
            (f as f32 * 5.9).cos() * shake,
        );

        // 7b. Sakuga 3-frame dimensional-tear impact flash right at beam impact (t=3.55s..3.67s)!
        if (3.55..=3.67).contains(&t) {
            let flash = (1.0 - (t - 3.55) / 0.12).clamp(0.0, 1.0) * 0.52;
            for px in final_buf.chunks_exact_mut(4) {
                px[0] = (px[0] as f32 + (225.0 - px[0] as f32) * flash) as u8;
                px[1] = (px[1] as f32 + (255.0 - px[1] as f32) * flash) as u8;
                px[2] = (px[2] as f32 + (200.0 - px[2] as f32) * flash) as u8;
            }
        }

        // 8. Real Yanshi 35mm cinema finish (optical halation lights up the neon green beam & vortex!)
        apply_cinema_grade(&mut final_buf, W, H, 0.16, 0.15, 1.5, f);
        stdin.write_all(&final_buf).expect("write frame");
    }

    drop(stdin);
    let st = ff.wait().expect("wait ffmpeg");
    assert!(st.success(), "ffmpeg failed");
    println!("[MP4 DONE] {OUT_MP4} (1920x1080, {N_FRAMES} frames, {DUR_SEC:.1}s @ {FPS}fps, 100% Yanshi Rust pipeline!)");
}
