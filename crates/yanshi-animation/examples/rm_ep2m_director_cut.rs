//! 2 分钟 TV 导演剪辑版《Rick and Morty: C-137 Dimension X-99》（308 张 2K 唯一原画 + 原生 RGBA 连续口型对白特写！）
//!
//! 真正对齐电视动画《Rick and Morty》一拍一 + 一拍二标准的核心升级：
//! - **308 张唯一 2K 原画（17 套序列）+ 3 套 2K 16:9 背景**（车库 / Dimension X-99 / 异次元穿越漩涡隧道）
//! - **真实 on-2s（12fps）音频驱动逐音素特写口型同步（Lip-Sync Close-Ups）**：
//!   在关键对白段落切入 `rick_lipsync` / `morty_lipsync`（同头位/同发际线/原生透明 RGBA），
//!   直接由 `yanshi_animation::analyze_wav_visemes` 实时映射 Closed/Narrow/TeethF/MidOpen/WideOpen + 自然眨眼 + 打嗝吐舌！
//!   背景实时叠加 **`apply_box_dof_blur`** 浅景深虚化，消除“站桩木偶贴纸感”！
//! - **连贯叙事表演 + 多角度正反打**：彻底告别 `0.8s` 随机乱切动作！全景/中景保持自然动作链，穿插背影/侧身/蹲地/抱膝/挡风等多角度原画！
//! - **严格一拍一（on-1s, 24fps）峰值动作**：2 次开枪爆发、2 次凌空后跳、2 次 8 帧飞扑进传送门、2 次传送门绽放！
//! - **严格一拍二（on-2s, 12fps）循环运动**：8 帧行走退场循环、漩涡循环、红菇怪兽咆哮循环！
//! - **100% Yanshi Rust release 管线**。

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use yanshi_animation::{
    alpha_bbox, analyze_wav_visemes, apply_box_dof_blur, apply_cinema_grade, eval_blink,
    load_image_rgba, render_deformed_cel_puppet, sample_bg_ambient_rgb, to_aligned_cel,
    AlignedCel, CelDrawBuf, CelExposureBeat, CelLibraryManifest, CelPlaybackMode, CelSocket,
    PuppetDeformParams, Viseme,
};

const VW: f32 = 1920.0;
const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const DUR_SEC: f32 = 120.0;
const N_FRAMES: u32 = 2880;

const CELS_DIR: &str = "/dev/shm/rm_ep2m/cels_308";
const GARAGE_BG: &str = "/dev/shm/rm_ep2m/bg_garage_clean.png";
const ALIEN_BG: &str = "/dev/shm/rm_ep2m/bg_alien_clean.png";
const WARP_BG: &str = "/dev/shm/rm_ep2m/bg_warp_clean.png";
const WAV_IN: &str = "/dev/shm/rm_ep2m/ep2m_mix_120s.wav";
const OUT_MP4: &str =
    "/working_dir/c_8b75f4e0bbb530f5/artifacts/file_generation/ttl=63d/output/rick_morty_ep2m_synced_final.mp4";

struct Img {
    #[allow(dead_code)]
    w: u32,
    #[allow(dead_code)]
    h: u32,
    px: Vec<u8>,
}

fn load_bg(path: &str) -> Img {
    let im = load_image_rgba(path).unwrap_or_else(|e| panic!("load {path}: {e}"));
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

/// Map real audio `Viseme` + periodic blink + optional burp/panic to exact 16-frame hand-drawn lip-sync index!
fn map_rick_lipsync(vis: Viseme, blink: f32, t: f32, furious: bool) -> usize {
    if blink > 0.72 {
        return 8; // eyes-closed blinking talking!
    }
    // Iconic Rick drool burp moment right before/after big bragging lines
    if (19.6..20.1).contains(&t) || (60.2..60.6).contains(&t) {
        return 10;
    }
    if furious {
        return match vis {
            Viseme::Closed => 12,
            Viseme::Narrow | Viseme::TeethF => 2,
            _ => 11,
        };
    }
    match vis {
        Viseme::Closed => {
            if t > 100.0 { 15 } else { 0 }
        }
        Viseme::Narrow => 2,
        Viseme::TeethF => 6,
        Viseme::RoundO => 4,
        Viseme::MidOpen => {
            if (t * 3.0).sin() > 0.3 { 4 } else { 1 }
        }
        Viseme::WideOpen => {
            if (t * 2.3).cos() > 0.25 { 7 } else { 3 }
        }
    }
}

fn map_morty_lipsync(vis: Viseme, blink: f32, panic: bool, tired: bool) -> usize {
    if blink > 0.72 {
        return 8; // worried eyes shut blink!
    }
    if tired {
        return match vis {
            Viseme::Closed => 15,
            _ => 13,
        };
    }
    if panic {
        return match vis {
            Viseme::Closed => 4,
            Viseme::Narrow | Viseme::TeethF => 6,
            _ => 7,
        };
    }
    match vis {
        Viseme::Closed => 0,
        Viseme::Narrow => 2,
        Viseme::TeethF => 6,
        Viseme::RoundO => 4,
        Viseme::MidOpen => 3,
        Viseme::WideOpen => 7,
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

fn render_warp_tunnel(src: &[u8], dst: &mut [u8], u: f32) {
    let hw = W as f32 * 0.5;
    let hh = H as f32 * 0.5;
    let (sa, ca) = (u * 4.2).sin_cos();
    let inv_z = 1.0 / (1.0 + (u * std::f32::consts::PI).sin() * 1.15);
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

fn load_speaker_map(path: &str) -> Vec<(char, f32)> {
    let text = std::fs::read_to_string(path).expect("read frame_speaker_24fps.json");
    let v: serde_json::Value = serde_json::from_str(&text).expect("parse speaker json");
    v.as_array().unwrap().iter().map(|it| {
        let a = it.as_array().unwrap();
        let ch = a[0].as_str().unwrap().chars().next().unwrap_or('-');
        let e = a[1].as_f64().unwrap() as f32;
        (ch, e)
    }).collect()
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
    let mut manifest =
        CelLibraryManifest::load_json(Path::new(&format!("{CELS_DIR}/rm_308_manifest.json")))
            .expect("load 308 manifest");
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
    let speaker_map = load_speaker_map("/dev/shm/rm_ep2m/frame_speaker_24fps.json");

    let bg_garage = load_bg(GARAGE_BG);
    let bg_alien = load_bg(ALIEN_BG);
    let bg_warp = load_bg(WARP_BG);
    // Pre-compute DOF-blurred close-up backgrounds using real Yanshi `apply_box_dof_blur`!
    let mut bg_garage_dof = bg_garage.px.clone();
    apply_box_dof_blur(&mut bg_garage_dof, W, H, 10);
    let mut bg_alien_dof = bg_alien.px.clone();
    apply_box_dof_blur(&mut bg_alien_dof, W, H, 10);

    let (ag_u8, _) = sample_bg_ambient_rgb(&bg_garage.px, W, H);
    let (aa_u8, _) = sample_bg_ambient_rgb(&bg_alien.px, W, H);
    let amb_garage = [ag_u8[0] as f32 / 255.0, ag_u8[1] as f32 / 255.0, ag_u8[2] as f32 / 255.0];
    let amb_alien = [aa_u8[0] as f32 / 255.0, aa_u8[1] as f32 / 255.0, aa_u8[2] as f32 / 255.0];

    let mut seqs: BTreeMap<String, Vec<AlignedCel>> = BTreeMap::new();
    for id in [
        "rick", "morty", "rick_talk", "morty_talk", "rick_speak_b", "morty_speak_b",
        "rick_run_walk", "morty_run_walk", "rick_cu", "morty_cu", "rick_alt_act",
        "morty_alt_act", "rick_lipsync", "morty_lipsync", "portal_bloom", "portal_vortex",
        "alien_shroom",
    ] {
        seqs.insert(id.into(), load_sequence(&manifest, id));
    }
    println!(
        "[ep2m-dc] Loaded '{}' ({} sequences, {} total cels!)",
        manifest.name,
        manifest.sequences.len(),
        seqs.values().map(|v| v.len()).sum::<usize>()
    );

    // Coherent, natural narrative arcs in wide/medium shots (ZERO robotic 0.8s random pose teleporting!)
    // Dialogue energy moves into dedicated **TRUE ON-2s CLOSE-UP LIP-SYNC CUTS** right below!
    let rick_beats = vec![
        beat("rick_talk", 0.00, 10.50, 2, 2, 2, CelPlaybackMode::Once),
        beat("rick_talk", 10.50, 19.00, 4, 4, 2, CelPlaybackMode::Once),
        beat("rick_speak_b", 19.00, 25.00, 8, 9, 2, CelPlaybackMode::Once), // Raise flask -> sip -> wipe mouth!
        beat("rick_talk", 25.00, 29.80, 5, 5, 2, CelPlaybackMode::Once),
        beat("rick", 29.80, 31.80, 2, 5, 2, CelPlaybackMode::Once),
        beat("rick", 31.80, 33.25, 6, 7, 2, CelPlaybackMode::Once),
        beat("rick", 33.25, 34.05, 8, 10, 1, CelPlaybackMode::Once),        // Fire #1 ON-1s (24fps)!
        beat("rick", 34.05, 35.60, 11, 13, 2, CelPlaybackMode::Once),       // Recoil recovery ON-2s!
        beat("rick_talk", 35.60, 44.00, 9, 9, 2, CelPlaybackMode::Once),
        beat("rick_talk", 44.00, 52.80, 11, 11, 2, CelPlaybackMode::Once),  // Facepalm
        beat("rick_run_walk", 52.80, 53.80, 8, 15, 1, CelPlaybackMode::Once), // Dive #1 ON-1s!
        beat("rick_alt_act", 55.60, 62.50, 5, 5, 2, CelPlaybackMode::Once), // Crouching inspecting alien dirt!
        beat("rick_talk", 62.50, 68.50, 9, 9, 2, CelPlaybackMode::Once),    // Grand alien tour gesture
        beat("rick_alt_act", 68.50, 77.00, 13, 13, 2, CelPlaybackMode::Once),// Startled jump back!
        beat("rick_alt_act", 77.00, 88.00, 12, 12, 2, CelPlaybackMode::Once),// Bracing against shaking wind!
        beat("rick", 88.00, 91.50, 4, 5, 2, CelPlaybackMode::Once),
        beat("rick", 91.50, 94.20, 6, 7, 2, CelPlaybackMode::Once),
        beat("rick", 94.20, 95.00, 8, 10, 1, CelPlaybackMode::Once),        // Fire #2 ON-1s!
        beat("rick_run_walk", 95.00, 97.60, 8, 15, 1, CelPlaybackMode::Once), // Dive #2 ON-1s!
        beat("rick_alt_act", 97.60, 105.5, 21, 22, 2, CelPlaybackMode::Once),// Wipes dust off shoulder smugly!
        beat("rick_talk", 105.5, 111.5, 14, 14, 2, CelPlaybackMode::Once),
        beat("rick_run_walk", 111.5, 120.5, 0, 7, 2, CelPlaybackMode::Loop), // REAL 8-frame walk cycle ON-2s!
    ];
    let morty_beats = vec![
        beat("morty_talk", 0.00, 11.50, 1, 1, 2, CelPlaybackMode::Once),
        beat("morty_talk", 11.50, 22.00, 4, 4, 2, CelPlaybackMode::Once),
        beat("morty_talk", 22.00, 29.80, 5, 5, 2, CelPlaybackMode::Once),
        beat("morty", 29.80, 33.25, 6, 7, 2, CelPlaybackMode::Once),
        beat("morty", 33.25, 34.10, 8, 11, 1, CelPlaybackMode::Once),       // Jump #1 ON-1s!
        beat("morty", 34.10, 35.60, 12, 13, 2, CelPlaybackMode::Once),
        beat("morty_talk", 35.60, 44.00, 6, 6, 2, CelPlaybackMode::Once),
        beat("morty_alt_act", 44.00, 52.80, 16, 16, 2, CelPlaybackMode::Once), // Plugging both ears!
        beat("morty_run_walk", 52.80, 53.80, 8, 15, 1, CelPlaybackMode::Once),// Dive #1 ON-1s!
        beat("morty_talk", 55.60, 62.50, 8, 8, 2, CelPlaybackMode::Once),
        beat("morty_talk", 62.50, 68.50, 10, 10, 2, CelPlaybackMode::Once),
        beat("morty_alt_act", 68.50, 77.00, 5, 5, 2, CelPlaybackMode::Once), // Fallen on butt shocked!
        beat("morty_alt_act", 77.00, 88.00, 6, 6, 2, CelPlaybackMode::Once), // Sitting hugging knees trembling!
        beat("morty", 88.00, 94.20, 6, 7, 2, CelPlaybackMode::Once),
        beat("morty", 94.20, 95.10, 8, 11, 1, CelPlaybackMode::Once),       // Jump #2 ON-1s!
        beat("morty_run_walk", 95.10, 97.60, 8, 15, 1, CelPlaybackMode::Once),// Dive #2 ON-1s!
        beat("morty_talk", 97.60, 107.0, 14, 14, 2, CelPlaybackMode::Once),
        beat("morty_talk", 107.0, 120.5, 15, 15, 2, CelPlaybackMode::Once),
    ];
    let portal_beats = vec![
        beat("portal_bloom", 33.35, 34.05, 0, 15, 1, CelPlaybackMode::Once),
        beat("portal_vortex", 34.05, 53.80, 0, 15, 2, CelPlaybackMode::Loop),
        beat("portal_bloom", 94.30, 95.00, 0, 15, 1, CelPlaybackMode::Once),
        beat("portal_vortex", 95.00, 117.5, 0, 15, 2, CelPlaybackMode::Loop),
    ];
    let shroom_beats = vec![
        beat("alien_shroom", 55.60, 68.50, 0, 1, 2, CelPlaybackMode::Loop),
        beat("alien_shroom", 68.50, 76.00, 2, 7, 2, CelPlaybackMode::Once),
        beat("alien_shroom", 76.00, 95.80, 8, 15, 2, CelPlaybackMode::Loop),
    ];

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

    // Hold viseme index on-2s (12fps!) for authentic TV animation lip-sync feel!
    let mut last_rick_lip = 0usize;
    let mut last_morty_lip = 0usize;

    for f in 0..N_FRAMES {
        let t = f as f32 / FPS as f32;
        let (vis, talk_e) = visemes.get(f as usize).copied().unwrap_or((Viseme::Closed, 0.0));
        let in_alien = (55.60..95.80).contains(&t);
        let in_crisis = (68.50..95.80).contains(&t);

        let (spk_ch, spk_e) = speaker_map.get(f as usize).copied().unwrap_or(('-', 0.0));
        let r_vis = if spk_ch == 'R' && spk_e > 0.10 { vis } else { Viseme::Closed };
        let m_vis = if spk_ch == 'M' && spk_e > 0.10 { vis } else { Viseme::Closed };

        // Update lip-sync STRICTLY ON-2s (every 2 frames = 12fps), GATED BY TRUE F0 SPEAKER!
        if f % 2 == 0 {
            let br = eval_blink(t, 137);
            let bm = eval_blink(t, 42);
            last_rick_lip = map_rick_lipsync(r_vis, br, t, false);
            last_morty_lip = map_morty_lipsync(m_vis, bm, in_crisis, t > 98.0);
        }

        let mut final_buf = vec![0u8; (W * H * 4) as usize];

        // 1. Psychedelic Warp Tunnel transitions
        if (53.80..55.60).contains(&t) || (95.80..97.60).contains(&t) {
            let u = if t < 70.0 { (t - 53.80) / 1.80 } else { (t - 95.80) / 1.80 };
            render_warp_tunnel(&bg_warp.px, &mut final_buf, u);
            let fl = ((1.0 - (u * 2.0).min(1.0)) + ((u - 0.5).max(0.0) * 2.0)).clamp(0.0, 0.7) * 0.55;
            for px in final_buf.chunks_exact_mut(4) {
                px[0] = (px[0] as f32 + (225.0 - px[0] as f32) * fl) as u8;
                px[1] = (px[1] as f32 + (255.0 - px[1] as f32) * fl) as u8;
                px[2] = (px[2] as f32 + (195.0 - px[2] as f32) * fl) as u8;
            }
            apply_cinema_grade(&mut final_buf, W, H, 0.18, 0.12, 1.0, f);
            stdin.write_all(&final_buf).expect("write warp");
            continue;
        }

        // 2. TRUE TV CLOSE-UP ON-2s LIP-SYNC CUTS (over real Yanshi DOF-blurred background!)
        //    These eliminate static wide-shot monotony AND deliver razor-sharp real lip-sync!
        // EXACT F0-diarized close-up cuts (ZERO wrong-face lip-sync!):
        let cu_mode: Option<(&str, usize, bool)> = if (2.5..9.5).contains(&t) {
            Some(("rick_lipsync", last_rick_lip, false))
        } else if (13.0..14.5).contains(&t) {
            Some(("morty_lipsync", last_morty_lip, false))
        } else if (18.0..24.0).contains(&t) {
            Some(("rick_lipsync", last_rick_lip, false))
        } else if (24.5..28.0).contains(&t) {
            Some(("morty_lipsync", last_morty_lip, false))
        } else if (40.5..45.0).contains(&t) {
            Some(("morty_lipsync", last_morty_lip, false))
        } else if (46.0..48.5).contains(&t) {
            Some(("morty_lipsync", last_morty_lip, false))
        } else if (50.0..51.5).contains(&t) {
            Some(("rick_lipsync", last_rick_lip, false))
        } else if (56.5..58.0).contains(&t) {
            Some(("morty_lipsync", last_morty_lip, true))
        } else if (61.0..62.5).contains(&t) {
            Some(("rick_lipsync", last_rick_lip, true))
        } else if (62.5..65.0).contains(&t) {
            Some(("morty_lipsync", last_morty_lip, true))
        } else if (70.5..77.5).contains(&t) {
            Some(("morty_lipsync", last_morty_lip, true))
        } else if (79.5..85.0).contains(&t) {
            Some(("morty_lipsync", last_morty_lip, true))
        } else if (98.0..99.5).contains(&t) {
            Some(("rick_lipsync", last_rick_lip, false))
        } else if (105.0..107.5).contains(&t) {
            Some(("morty_lipsync", last_morty_lip, false))
        } else if (107.5..111.0).contains(&t) {
            Some(("rick_lipsync", last_rick_lip, false))
        } else {
            None
        };

        if let Some((cid, idx, is_alien)) = cu_mode {
            let bg_dof = if is_alien { &bg_alien_dof } else { &bg_garage_dof };
            final_buf.copy_from_slice(bg_dof);
            if in_crisis && is_alien {
                let p = 0.08 + 0.07 * (t * 4.5).sin().abs();
                for px in final_buf.chunks_exact_mut(4) {
                    px[0] = (px[0] as f32 + (255.0 - px[0] as f32) * p) as u8;
                    px[1] = (px[1] as f32 * (1.0 - p * 0.4)) as u8;
                    px[2] = (px[2] as f32 * (1.0 - p * 0.3)) as u8;
                }
            }
            let cel = &seqs[cid][idx];
            let drift_x = if cid.starts_with("rick") { 680.0 } else { 600.0 } + (t * 0.6).sin() * 14.0;
            let shake = if in_crisis && is_alien { 4.5 } else { 0.0 };
            let pp = PuppetDeformParams {
                foot_x: drift_x + (f as f32 * 4.3).sin() * shake,
                foot_y: 742.0 + (f as f32 * 5.7).cos() * shake,
                scale: 1.40 + talk_e * 0.015,
                breathe: (t * 2.4).sin() * 0.008,
                head_tilt: talk_e * (t * 6.5).sin() * 0.025,
                ambient_rgb: if is_alien { amb_alien } else { amb_garage },
                ambient_strength: 0.14,
                rim_rgb: if in_crisis && is_alien { [255, 92, 122] } else { [96, 255, 118] },
                rim_dir_x: 1.0,
                rim_strength: if in_crisis && is_alien { 0.32 } else if (35.6..53.8).contains(&t) { 0.28 } else { 0.08 },
                shadow_opacity: 0.0,
                scene_luma_scale: 0.98,
                ink_tint_rgb: [28, 26, 22],
                light_wrap_strength: 0.12,
                ..Default::default()
            };
            render_deformed_cel_puppet(&mut final_buf, W, H, &cel.rgba, cel.width, cel.height, &pp, None);
            apply_cinema_grade(&mut final_buf, W, H, 0.12, 0.16, 1.2, f);
            stdin.write_all(&final_buf).expect("write cu");
            continue;
        }

        // 3. WIDE & MEDIUM ACTION / STORY SHOTS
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
            }
        }

        // Morty
        let m_res = manifest.evaluate_timesheet(&morty_beats, t, FPS).unwrap_or_else(|| panic!("no morty beat at t={t:.2}"));
        let m_cel = &seqs[&m_res.clip_id][m_res.frame_index];
        let j1 = (33.25..=34.05).contains(&t);
        let j2 = (94.20..=95.00).contains(&t);
        let d1 = (52.80..53.80).contains(&t);
        let d2 = (95.10..95.80).contains(&t);
        let m_jump_u = if j1 { ((t - 33.25) / 0.80 * std::f32::consts::PI).sin() } else if j2 { ((t - 94.20) / 0.80 * std::f32::consts::PI).sin() } else { 0.0 };
        let dive_u = if d1 { (t - 52.80) / 1.00 } else if d2 { (t - 95.10) / 0.70 } else { 0.0 };
        let m_x = if d1 || d2 { 620.0 + (1545.0 - 620.0) * dive_u } else if j1 { 640.0 - ((t - 33.25) / 0.80) * 95.0 } else if j2 { 640.0 - ((t - 94.20) / 0.80) * 95.0 } else { 620.0 };
        let m_fy = if d1 || d2 { 940.0 - (940.0 - 710.0) * dive_u } else { 994.0 - m_jump_u * 44.0 };
        let m_sc = if d1 || d2 { 1.02 * (1.0 - 0.70 * dive_u * dive_u) } else { 1.02 };
        let mp = PuppetDeformParams {
            foot_x: m_x * s,
            foot_y: m_fy * s,
            scale: m_sc * s,
            breathe: (t * 2.6).sin() * 0.011,
            ambient_rgb: amb,
            ambient_strength: if in_alien { 0.28 } else { 0.20 },
            rim_rgb: if in_crisis { [255, 88, 120] } else { [96, 255, 118] },
            rim_dir_x: 1.0,
            rim_strength: if in_crisis { 0.28 } else { portal_glow * 0.65 },
            shadow_opacity: if j1 || j2 || d1 || d2 { 0.0 } else { 0.52 },
            scene_luma_scale: 0.95,
            ink_tint_rgb: [28, 26, 22],
            light_wrap_strength: 0.14,
            ..Default::default()
        };
        render_deformed_cel_puppet(&mut buf, W, H, &m_cel.rgba, m_cel.width, m_cel.height, &mp, None);

        // Rick
        let r_res = manifest.evaluate_timesheet(&rick_beats, t, FPS).unwrap_or_else(|| panic!("no rick beat at t={t:.2}"));
        let r_cel = &seqs[&r_res.clip_id][r_res.frame_index];
        let r_rec = if (33.25..=33.85).contains(&t) { -((t - 33.25) / 0.60 * std::f32::consts::PI).sin() * 26.0 } else if (94.20..=94.80).contains(&t) { -((t - 94.20) / 0.60 * std::f32::consts::PI).sin() * 26.0 } else { 0.0 };
        let walk_out_u = if t >= 111.5 { ((t - 111.5) / 8.5).clamp(0.0, 1.0) } else { 0.0 };
        let r_x = if d1 || d2 { 1020.0 + (1545.0 - 1020.0) * dive_u } else { 1020.0 + r_rec + walk_out_u * 290.0 };
        let r_fy = if d1 || d2 { 945.0 - (945.0 - 710.0) * dive_u } else { 998.0 };
        let r_sc = if d1 || d2 { 1.24 * (1.0 - 0.70 * dive_u * dive_u) } else { 1.24 };
        let rp = PuppetDeformParams {
            foot_x: r_x * s,
            foot_y: r_fy * s,
            scale: r_sc * s,
            breathe: (t * 2.1).sin() * 0.011,
            ambient_rgb: amb,
            ambient_strength: if in_alien { 0.28 } else { 0.20 },
            rim_rgb: if in_crisis { [255, 88, 120] } else { [96, 255, 118] },
            rim_dir_x: 1.0,
            rim_strength: if in_crisis { 0.30 } else { portal_glow * 0.72 },
            shadow_opacity: if d1 || d2 { 0.0 } else { 0.54 },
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
                .and_then(|e| e.resolve_socket("muzzle", r_res.frame_index, r_cel.width, r_cel.height, r_x * s, 998.0 * s, 1.24 * s, false))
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
        }

        let (cx, cy, zoom) = if (31.8..36.2).contains(&t) || (92.0..95.8).contains(&t) {
            (1180.0, 625.0, 1.24)
        } else {
            (960.0 + (t * 0.35).sin() * 14.0, 560.0, 1.03 + (t * 0.25).sin().abs() * 0.04)
        };
        let shake = if fire1 || fire2 { 11.0 } else if in_crisis { 4.2 } else { 0.25 };
        apply_camera(&buf, &mut final_buf, cx, cy, zoom, (f as f32 * 4.7).sin() * shake, (f as f32 * 5.9).cos() * shake);

        let fade_k = if t < 0.7 { (t / 0.7).clamp(0.0, 1.0) } else if t >= 117.0 { ((120.0 - t) / 3.0).clamp(0.0, 1.0) } else { 1.0 };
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
    println!("[DIRECTOR CUT DONE] {OUT_MP4} ({W}x{H}, {N_FRAMES} frames, {DUR_SEC:.1}s @ {FPS}fps, 308 unique cels + real on-2s close-up lip-sync!)");
}
