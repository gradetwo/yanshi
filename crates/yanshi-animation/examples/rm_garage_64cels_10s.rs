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
    apply_cinema_grade, analyze_wav_visemes, load_image_rgba, render_deformed_cel_puppet,
    sample_bg_ambient_rgb, to_aligned_cel, AlignedCel, CelDrawBuf, CelExposureBeat,
    CelLibraryManifest, CelPlaybackMode, PuppetDeformParams, Viseme,
};

const W: u32 = 1920;
const H: u32 = 1080;
const FPS: u32 = 24;
const DUR_SEC: f32 = 10.0;
const N_FRAMES: u32 = 240;

const ASSET_DIR: &str =
    "/working_dir/c_8b75f4e0bbb530f5/artifacts/file_generation/ttl=63d/intermediate/rm_64_v2";
const OUT_MP4: &str =
    "/working_dir/c_8b75f4e0bbb530f5/artifacts/file_generation/ttl=63d/output/rick_morty_garage_portal_64cels_10s_v2.mp4";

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
    let manifest = CelLibraryManifest::load_json(Path::new(&manifest_path))
        .expect("load CelLibraryManifest");
    println!(
        "[yanshi-rm-v2] Loaded CelLibraryManifest '{}' ({} sequences)",
        manifest.name,
        manifest.sequences.len()
    );

    let wav_in = format!("{ASSET_DIR}/hero_10s_mix_v2.wav");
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
    let rick_beats = vec![
        beat("rick", 0.00, 1.55, 0, 1, 3, CelPlaybackMode::PingPong),
        beat("rick", 1.55, 2.50, 2, 5, 3, CelPlaybackMode::Once),
        beat("rick", 2.50, 3.45, 6, 7, 2, CelPlaybackMode::Once),
        beat("rick", 3.45, 4.30, 8, 11, 2, CelPlaybackMode::Once),
        beat("rick", 4.30, 5.35, 10, 11, 2, CelPlaybackMode::PingPong),
        beat("rick", 5.35, 6.90, 12, 14, 3, CelPlaybackMode::Once),
        beat("rick", 6.90, 10.05, 14, 15, 3, CelPlaybackMode::PingPong),
    ];
    let morty_beats = vec![
        beat("morty", 0.00, 1.45, 0, 2, 3, CelPlaybackMode::PingPong),
        beat("morty", 1.45, 2.70, 3, 5, 3, CelPlaybackMode::Once),
        beat("morty", 2.70, 3.45, 6, 7, 2, CelPlaybackMode::Once),
        beat("morty", 3.45, 4.25, 8, 11, 2, CelPlaybackMode::Once),
        beat("morty", 4.25, 5.45, 12, 13, 2, CelPlaybackMode::Once),
        beat("morty", 5.45, 10.05, 14, 15, 2, CelPlaybackMode::PingPong),
    ];
    let portal_beats = vec![
        beat("portal_bloom", 3.55, 4.22, 0, 15, 1, CelPlaybackMode::Once),
        beat("portal_vortex", 4.22, 10.05, 0, 15, 2, CelPlaybackMode::Loop),
    ];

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
            let x0_scr = 326.0f32;
            let y0_scr = 556.0f32;
            let x1_scr = 418.0f32;
            let y1_scr = 532.0f32;
            for k in 0..16 {
                let u0 = k as f32 / 16.0;
                let u1 = (k + 1) as f32 / 16.0;
                let bx0 = x0_scr + (x1_scr - x0_scr) * u0;
                let by0 = y0_scr + (y1_scr - y0_scr) * u0;
                let bx1 = x0_scr + (x1_scr - x0_scr) * u1;
                let by1 = y0_scr + (y1_scr - y0_scr) * u1;
                let w0 = (t * 10.5 + k as f32 * 0.72).sin() * amp_boost;
                let w1 = (t * 10.5 + (k + 1) as f32 * 0.72).sin() * amp_boost;
                cb.fill_capsule(
                    [bx0, by0 + w0],
                    [bx1, by1 + w1],
                    1.6,
                    [102, 255, 138, 220],
                    None,
                );
            }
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
            cb.fill_ellipse(
                1545.0,
                998.0,
                235.0 * pop,
                34.0 * pop,
                [80, 255, 108, (68.0 * pop) as u8],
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
            rim_strength: portal_glow * 0.80,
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
            rim_strength: portal_glow * 0.95,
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
            let gx = 1188.0 + r_recoil_x * 0.6;
            let gy = 594.0;
            let px = 1545.0;
            let py = 656.0;
            let tip_x = gx + (px - gx) * bu;
            let tip_y = gy + (py - gy) * bu;
            let mut cb = CelDrawBuf {
                w: W,
                h: H,
                px: &mut buf,
            };
            let segs = 12usize;
            for k in 0..segs {
                let s0 = k as f32 / segs as f32;
                let s1 = (k + 1) as f32 / segs as f32;
                let j0 = if k == 0 || k == segs {
                    0.0
                } else {
                    (t * 48.0 + k as f32 * 2.1).sin() * 9.0
                };
                let j1 = if k + 1 == segs {
                    0.0
                } else {
                    (t * 48.0 + (k + 1) as f32 * 2.1).sin() * 9.0
                };
                let p0 = [gx + (tip_x - gx) * s0, gy + (tip_y - gy) * s0 + j0];
                let p1 = [gx + (tip_x - gx) * s1, gy + (tip_y - gy) * s1 + j1];
                // Outer neon green aura
                cb.fill_capsule(p0, p1, 14.0 * fade, [86, 255, 118, (110.0 * fade) as u8], None);
                // Bright yellow-white plasma core
                cb.fill_capsule(p0, p1, 5.2 * fade, [225, 255, 175, (235.0 * fade) as u8], None);
            }
        }

        // 6. Portal (starts blooming right at beam impact t=3.55s -> seamless matched vortex loop at t=4.22s!)
        if t >= 3.55 {
            if let Some(p_res) = manifest.evaluate_timesheet(&portal_beats, t, FPS) {
                let p_cel = if p_res.clip_id == "portal_bloom" {
                    &p_bloom[p_res.frame_index]
                } else {
                    &p_vortex[p_res.frame_index]
                };
                let p_sc = 1.24 * (1.0 + (t * 6.0).sin() * 0.015);
                let p_params = PuppetDeformParams {
                    foot_x: 1545.0,
                    foot_y: 966.0,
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

        // 7. Cinematic camera push-in + impact recoil shake at t=3.45s
        let zoom = 1.01 + (t / DUR_SEC) * 0.06;
        let shake = if (3.45..=4.05).contains(&t) {
            (1.0 - (t - 3.45) / 0.60) * 12.5
        } else {
            0.35
        };
        let mut final_buf = vec![0u8; (W * H * 4) as usize];
        apply_camera(
            &buf,
            &mut final_buf,
            W as f32 * 0.5 + (t * 0.45).sin() * 10.0,
            H as f32 * 0.5 + (t * 0.35).cos() * 5.0,
            zoom,
            (f as f32 * 4.7).sin() * shake,
            (f as f32 * 5.9).cos() * shake,
        );

        // 8. Real Yanshi 35mm cinema finish (optical halation lights up the neon green beam & vortex!)
        apply_cinema_grade(&mut final_buf, W, H, 0.16, 0.15, 1.5, f);
        stdin.write_all(&final_buf).expect("write frame");
    }

    drop(stdin);
    let st = ff.wait().expect("wait ffmpeg");
    assert!(st.success(), "ffmpeg failed");
    println!("[MP4 DONE] {OUT_MP4} (1920x1080, {N_FRAMES} frames, {DUR_SEC:.1}s @ {FPS}fps, 100% Yanshi Rust pipeline!)");
}
