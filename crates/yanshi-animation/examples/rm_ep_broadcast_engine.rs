//! Yanshi 广播级动画引擎全链路实测（`rm_ep_broadcast_engine.rs`）：
//!
//! 100% 在 Yanshi Rust 引擎内完成（零外部 Python 音频合成脚本）：
//! - **原生拟音与配乐**：`render_foley_wav` 合成 `SciFiGunClick`（举枪上膛）、`PortalTear`（双次撕裂）、
//!   `WarpWhoosh`（双次虫洞穿越）、`MonsterRoar`（外星红菇咆哮）、`Footstep`（结尾迈步脚步声）、
//!   `FluorescentHum`（车库灯底噪）与 `SciFiUnderscore`（科幻喜剧合成器配乐）；
//! - **广播级侧链闪避**：`mix_dialogue_with_ducking` 自动在对白发声时平滑压低配乐与底噪、停顿时回升；
//! - **180° 轴线与视线对焦**：`compute_eye_line_flip_x` 让瑞克对莫蒂说话时真正转身朝左面对面交流，
//!   举枪/指向传送门时自然转身朝右，彻底消灭“背对着对方对空气演讲”；
//! - **真实过肩镜（OTS）**：在关键吐槽对白切入过肩前景虚化（`apply_box_dof_blur` 虚化听者背影肩部 + 清晰中景说话者）；
//! - **电影弹簧机位**：`CameraSpringRig` 阻尼惯性推拉 + 瞬时冲量震屏；
//! - **前置双独立干声分轨口型**（瑞克 `1.5×` 半眯眼一致口型集、莫蒂 `1.0×`）+ 结尾 `reverse: true` 倒放关闭传送门！

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use yanshi_animation::{
    alpha_bbox, analyze_wav_visemes, apply_box_dof_blur, apply_cinema_grade,
    compute_eye_line_flip_x, eval_blink, load_image_rgba, mix_dialogue_with_ducking,
    render_deformed_cel_puppet, render_foley_wav, sample_bg_ambient_rgb, to_aligned_cel,
    AlignedCel, CameraSpringRig, CelDrawBuf, CelExposureBeat, CelLibraryManifest, CelPlaybackMode,
    CelSocket, FoleyCue, FoleyKind, PuppetDeformParams, Viseme,
};

const VW: f32 = 1920.0;
const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;

const CELS_DIR: &str = "/dev/shm/rm_ep2m/cels_308";
const GARAGE_BG: &str = "/dev/shm/rm_ep2m/bg_garage_clean.png";
const ALIEN_BG: &str = "/dev/shm/rm_ep2m/bg_alien_clean.png";
const WARP_BG: &str = "/dev/shm/rm_ep2m/bg_warp_clean.png";
const STEM_RICK: &str = "/dev/shm/rm_ep2m/stem_rick_dry.wav";
const STEM_MORTY: &str = "/dev/shm/rm_ep2m/stem_morty_dry.wav";
const GT_JSON: &str = "/dev/shm/rm_ep2m/ground_truth_timeline_v2.json";
const FOLEY_WAV: &str = "/dev/shm/rm_ep2m/yanshi_native_foley_bgm.wav";
const MASTER_WAV: &str = "/dev/shm/rm_ep2m/yanshi_broadcast_master.wav";
const OUT_MP4: &str =
    "/working_dir/c_8b75f4e0bbb530f5/artifacts/file_generation/ttl=63d/output/rick_morty_yanshi_broadcast_v2.mp4";

struct Img {
    px: Vec<u8>,
}

fn load_bg(path: &str) -> Img {
    let im = load_image_rgba(path).unwrap_or_else(|e| panic!("load {path}: {e}"));
    Img {
        px: im.pixels.clone(),
    }
}

fn read_wav_pcm16_mono(path: &str) -> (u32, Vec<i16>) {
    let bytes = std::fs::read(path).expect("read wav");
    let ch = u16::from_le_bytes([bytes[22], bytes[23]]) as usize;
    let sr = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    let mut pos = 12usize;
    while pos + 8 <= bytes.len() {
        let tag = &bytes[pos..pos + 4];
        let sz = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]])
            as usize;
        if tag == b"data" {
            let end = (pos + 8 + sz).min(bytes.len());
            let mut out = Vec::new();
            if ch == 2 {
                for ch4 in bytes[pos + 8..end].chunks_exact(4) {
                    let l = i16::from_le_bytes([ch4[0], ch4[1]]) as i32;
                    let r = i16::from_le_bytes([ch4[2], ch4[3]]) as i32;
                    out.push(((l + r) / 2) as i16);
                }
            } else {
                for ch2 in bytes[pos + 8..end].chunks_exact(2) {
                    out.push(i16::from_le_bytes([ch2[0], ch2[1]]));
                }
            }
            return (sr, out);
        }
        pos += 8 + sz;
    }
    (sr, Vec::new())
}

fn write_wav_mono(path: &str, samples: &[f32], sr: u32) {
    let data_bytes = (samples.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&sr.to_le_bytes());
    wav.extend_from_slice(&(sr * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        let q = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        wav.extend_from_slice(&q.to_le_bytes());
    }
    std::fs::write(path, wav).expect("write master wav");
}

fn resample_linear(src: &[f32], target_len: usize) -> Vec<f32> {
    if src.is_empty() || target_len == 0 {
        return vec![0.0; target_len];
    }
    let ratio = (src.len() - 1) as f32 / (target_len.saturating_sub(1).max(1)) as f32;
    (0..target_len)
        .map(|i| {
            let fx = i as f32 * ratio;
            let i0 = fx.floor() as usize;
            let i1 = (i0 + 1).min(src.len() - 1);
            let t = fx - i0 as f32;
            src[i0] * (1.0 - t) + src[i1] * t
        })
        .collect()
}

fn map_rick_lip(vis: Viseme, blink: f32, t: f32, smug_ending: bool, urgent: bool) -> usize {
    if blink > 0.72 {
        return 8;
    }
    if urgent {
        return match vis {
            Viseme::Closed => 12,
            Viseme::Narrow | Viseme::TeethF => 2,
            Viseme::RoundO | Viseme::MidOpen => 10,
            Viseme::WideOpen => 11,
        };
    }
    match vis {
        Viseme::Closed => {
            if smug_ending {
                14
            } else if (t * 0.7).sin() > 0.4 {
                9
            } else {
                0
            }
        }
        Viseme::Narrow => 2,
        Viseme::TeethF => 6,
        Viseme::RoundO => 1,
        Viseme::MidOpen => if (t * 3.2).sin() > 0.35 { 12 } else { 1 },
        Viseme::WideOpen => if (t * 2.5).cos() > 0.45 { 10 } else { 2 },
    }
}

fn map_morty_lip(vis: Viseme, blink: f32, panic: bool, tired: bool) -> usize {
    if blink > 0.72 {
        return 8;
    }
    if tired {
        return match vis {
            Viseme::Closed => 15,
            _ => 13,
        };
    }
    if panic {
        return match vis {
            Viseme::Closed => 6,
            Viseme::Narrow | Viseme::TeethF => 2,
            Viseme::RoundO => 4,
            _ => 7,
        };
    }
    match vis {
        Viseme::Closed => 0,
        Viseme::Narrow => 1,
        Viseme::TeethF => 6,
        Viseme::RoundO => 4,
        Viseme::MidOpen => 3,
        Viseme::WideOpen => 7,
    }
}

fn beat_ex(
    clip_id: &str,
    start_sec: f32,
    end_sec: f32,
    sf: usize,
    ef: usize,
    hold: u32,
    mode: CelPlaybackMode,
    reverse: bool,
) -> CelExposureBeat {
    CelExposureBeat {
        clip_id: clip_id.into(),
        start_sec,
        end_sec,
        hold_frames: hold,
        mode,
        speed: 1.0,
        reverse,
        flip_x: false,
        frame_offset: 0,
        start_frame: Some(sf),
        end_frame: Some(ef),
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
    let (sa, ca) = (u * 3.8).sin_cos();
    let inv_z = 1.0 / (1.55 + (u * std::f32::consts::PI).sin() * 0.85);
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
    let gt: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(GT_JSON).expect("read gt")).expect("parse gt");
    let total_dur = gt["total_dur"].as_f64().unwrap() as f32;
    let n_frames = gt["n_frames"].as_u64().unwrap() as u32;
    let tear1 = gt["tear1_t"].as_f64().unwrap() as f32;
    let dive1 = gt["dive1_t"].as_f64().unwrap() as f32;
    let warp1 = gt["warp1_t"].as_f64().unwrap() as f32;
    let tear2 = gt["tear2_t"].as_f64().unwrap() as f32;
    let dive2 = gt["dive2_t"].as_f64().unwrap() as f32;
    let warp2 = gt["warp2_t"].as_f64().unwrap() as f32;
    let ln = |k: &str| -> (f32, f32) {
        (
            gt["lines"][k]["start"].as_f64().unwrap() as f32,
            gt["lines"][k]["end"].as_f64().unwrap() as f32,
        )
    };
    let r1 = ln("r1");
    let m1 = ln("m1");
    let r2 = ln("r2");
    let m2 = ln("m2");
    let r3a = ln("r3a");
    let r3b = ln("r3b");
    let m3 = ln("m3");
    let r4 = ln("r4");
    let m4 = ln("m4");
    let r5 = ln("r5");

    // === 1. NATIVE YANSHI FOLEY + SCI-FI UNDERSCORE BGM + SIDECHAIN DUCKING ===
    let (sr_r, pcm_r) = read_wav_pcm16_mono(STEM_RICK);
    let (sr_m, pcm_m) = read_wav_pcm16_mono(STEM_MORTY);
    assert_eq!(sr_r, sr_m);
    let vis_rick = analyze_wav_visemes(&pcm_r, sr_r, FPS);
    let vis_morty = analyze_wav_visemes(&pcm_m, sr_m, FPS);

    let mut cues = vec![
        // Quirky Adult Swim sci-fi underscore BGM (will auto-duck under dialogue!)
        FoleyCue::new(FoleyKind::SciFiUnderscore, 0.0).duration(total_dur - 1.5).gain(0.42),
        // Garage fluorescent hum beds
        FoleyCue::new(FoleyKind::FluorescentHum, 0.0).duration(warp1).gain(0.22),
        FoleyCue::new(FoleyKind::FluorescentHum, warp2 + 1.5).duration(total_dur - warp2 - 2.0).gain(0.22),
        // Mechanical portal gun cock/charge clicks before BOTH fires
        FoleyCue::new(FoleyKind::SciFiGunClick, tear1 - 1.2).gain(0.70),
        FoleyCue::new(FoleyKind::SciFiGunClick, tear2 - 1.0).gain(0.70),
        // Dimensional Portal Tears + Warp Whooshes
        FoleyCue::new(FoleyKind::PortalTear, tear1).duration(2.2).gain(0.95),
        FoleyCue::new(FoleyKind::WarpWhoosh, warp1).duration(1.5).gain(0.88),
        FoleyCue::new(FoleyKind::PortalTear, tear2).duration(1.8).gain(0.95),
        FoleyCue::new(FoleyKind::WarpWhoosh, warp2).duration(1.5).gain(0.88),
        // Roaring crimson alien mushroom monster!
        FoleyCue::new(FoleyKind::MonsterRoar, m3.0 + 3.2).duration(2.6).gain(0.82).pan(0.55),
        FoleyCue::new(FoleyKind::MonsterRoar, m3.0 + 9.0).duration(2.4).gain(0.86).pan(0.55),
        // Rick's footsteps walking into portal at the end
        FoleyCue::new(FoleyKind::Footstep, r5.1).gain(0.55),
        FoleyCue::new(FoleyKind::Footstep, r5.1 + 0.35).gain(0.55),
        FoleyCue::new(FoleyKind::Footstep, r5.1 + 0.70).gain(0.55),
        // Portal snap-close pop!
        FoleyCue::new(FoleyKind::ComicPop, total_dur - 1.45).gain(0.65).pitch(0.75),
    ];
    let _ = render_foley_wav(&cues, total_dur, Path::new(FOLEY_WAV)).expect("render native foley");
    cues.clear();

    let (_sr_f, pcm_f) = read_wav_pcm16_mono(FOLEY_WAV);
    let n_out = pcm_r.len().max(pcm_m.len());
    let dlg_f32: Vec<f32> = (0..n_out)
        .map(|i| {
            let a = pcm_r.get(i).copied().unwrap_or(0) as f32 / 32768.0;
            let b = pcm_m.get(i).copied().unwrap_or(0) as f32 / 32768.0;
            (a + b).clamp(-1.0, 1.0)
        })
        .collect();
    let foley_f32_raw: Vec<f32> = pcm_f.iter().map(|&x| x as f32 / 32768.0).collect();
    let foley_f32 = resample_linear(&foley_f32_raw, n_out);
    let mut master = mix_dialogue_with_ducking(&dlg_f32, &foley_f32, sr_r, 0.28, 0.015, 0.22);
    // Smooth fade-out last 1.4s
    let fade_samples = (sr_r as f32 * 1.4) as usize;
    for i in 0..fade_samples.min(master.len()) {
        let idx = master.len() - 1 - i;
        master[idx] *= i as f32 / fade_samples.max(1) as f32;
    }
    write_wav_mono(MASTER_WAV, &master, sr_r);
    println!("[broadcast-v2] Mixed native Yanshi Foley + SciFiUnderscore BGM with sidechain ducking -> {MASTER_WAV}");

    // === 2. LOAD 308-CEL MANIFEST + PRE-BLURRED DOF & OTS FOREGROUND ASSETS ===
    let mut manifest =
        CelLibraryManifest::load_json(Path::new(&format!("{CELS_DIR}/rm_308_manifest.json")))
            .expect("load manifest");
    assert!(manifest.validate_files().is_empty());
    if let Some(e) = manifest.sequences.iter_mut().find(|e| e.id == "rick") {
        e.sockets.push(
            CelSocket::new("muzzle", 0.85, 0.36)
                .with_frame(8, 0.922, 0.393)
                .with_frame(9, 0.848, 0.332)
                .with_frame(10, 0.926, 0.356)
                .with_frame(11, 0.818, 0.477),
        );
    }

    let bg_garage = load_bg(GARAGE_BG);
    let bg_alien = load_bg(ALIEN_BG);
    let bg_warp = load_bg(WARP_BG);
    let mut bg_garage_dof = bg_garage.px.clone();
    apply_box_dof_blur(&mut bg_garage_dof, W, H, 10);
    let mut bg_alien_dof = bg_alien.px.clone();
    apply_box_dof_blur(&mut bg_alien_dof, W, H, 10);
    let (ag_u8, _) = sample_bg_ambient_rgb(&bg_garage.px, W, H);
    let (aa_u8, _) = sample_bg_ambient_rgb(&bg_alien.px, W, H);
    let amb_g = [ag_u8[0] as f32 / 255.0, ag_u8[1] as f32 / 255.0, ag_u8[2] as f32 / 255.0];
    let amb_a = [aa_u8[0] as f32 / 255.0, aa_u8[1] as f32 / 255.0, aa_u8[2] as f32 / 255.0];

    let mut seqs: BTreeMap<String, Vec<AlignedCel>> = BTreeMap::new();
    for id in [
        "rick", "morty", "rick_talk", "morty_talk", "rick_speak_b", "morty_speak_b",
        "rick_alt_act", "morty_alt_act", "rick_run_walk", "morty_run_walk",
        "rick_lipsync", "morty_lipsync", "portal_bloom", "portal_vortex", "alien_shroom",
    ] {
        seqs.insert(id.into(), load_sequence(&manifest, id));
    }

    // Pre-blur OTS foreground shoulder silhouettes (rick_alt_act[1] & morty_alt_act[1]) for true 3D depth OTS shots!
    let mut ots_rick_fg = seqs["rick_alt_act"][1].clone();
    apply_box_dof_blur(&mut ots_rick_fg.rgba, ots_rick_fg.width, ots_rick_fg.height, 8);
    let mut ots_morty_fg = seqs["morty_alt_act"][1].clone();
    apply_box_dof_blur(&mut ots_morty_fg.rgba, ots_morty_fg.width, ots_morty_fg.height, 8);

    let portal_close_t = total_dur - 1.55;
    let portal_beats = vec![
        beat_ex("portal_bloom", tear1 + 0.10, tear1 + 0.78, 0, 15, 1, CelPlaybackMode::Once, false),
        beat_ex("portal_vortex", tear1 + 0.78, warp1, 0, 15, 2, CelPlaybackMode::Loop, false),
        beat_ex("portal_bloom", tear2 + 0.10, tear2 + 0.78, 0, 15, 1, CelPlaybackMode::Once, false),
        beat_ex("portal_vortex", tear2 + 0.78, portal_close_t, 0, 15, 2, CelPlaybackMode::Loop, false),
        beat_ex("portal_bloom", portal_close_t, portal_close_t + 0.70, 0, 15, 1, CelPlaybackMode::Once, true),
    ];
    let shroom_beats = vec![
        beat_ex("alien_shroom", warp1 + 1.5, m3.0 + 3.0, 0, 1, 2, CelPlaybackMode::Loop, false),
        beat_ex("alien_shroom", m3.0 + 3.0, m3.0 + 7.5, 2, 7, 2, CelPlaybackMode::Once, false),
        beat_ex("alien_shroom", m3.0 + 7.5, warp2, 8, 15, 2, CelPlaybackMode::Loop, false),
    ];

    let rick_wide_beats = vec![
        beat_ex("rick_talk", 0.00, 2.20, 1, 2, 16, CelPlaybackMode::Once, false),
        beat_ex("rick_talk", 2.20, 6.69, 3, 4, 24, CelPlaybackMode::Once, false),
        beat_ex("rick_talk", 6.69, 10.80, 5, 6, 24, CelPlaybackMode::Once, false),
        beat_ex("rick_speak_b", 10.80, 13.84, 8, 9, 20, CelPlaybackMode::Once, false),
        beat_ex("rick_talk", 13.84, 16.40, 2, 3, 20, CelPlaybackMode::Once, false),
        beat_ex("rick", 16.40, 18.20, 2, 5, 10, CelPlaybackMode::Once, false),
        beat_ex("rick", 18.20, tear1, 6, 7, 10, CelPlaybackMode::Once, false),
        beat_ex("rick", tear1, tear1 + 0.85, 8, 10, 1, CelPlaybackMode::Once, false),
        beat_ex("rick", tear1 + 0.85, m2.0, 11, 13, 6, CelPlaybackMode::Once, false),
        beat_ex("rick_talk", m2.0, m2.0 + 4.5, 9, 10, 24, CelPlaybackMode::Once, false),
        beat_ex("rick_talk", m2.0 + 4.5, r3a.0, 11, 11, 12, CelPlaybackMode::Once, false),
        beat_ex("rick_speak_b", r3a.0, r3a.0 + 2.0, 6, 7, 16, CelPlaybackMode::Once, false),
        beat_ex("rick_alt_act", r3a.0 + 2.0, dive1, 15, 15, 12, CelPlaybackMode::Once, false),
        beat_ex("rick_run_walk", dive1, warp1, 8, 15, 1, CelPlaybackMode::Once, false),
        beat_ex("rick_talk", warp1 + 1.5, r3b.0 + 2.4, 9, 9, 12, CelPlaybackMode::Once, false),
        beat_ex("rick_alt_act", r3b.0 + 2.4, m3.0 + 3.0, 5, 6, 24, CelPlaybackMode::Once, false),
        beat_ex("rick_alt_act", m3.0 + 3.0, m3.0 + 6.5, 13, 13, 12, CelPlaybackMode::Once, false),
        beat_ex("rick_alt_act", m3.0 + 6.5, r4.0, 12, 12, 12, CelPlaybackMode::Once, false),
        beat_ex("rick_talk", r4.0, tear2 - 2.2, 12, 13, 16, CelPlaybackMode::Once, false),
        beat_ex("rick", tear2 - 2.2, tear2, 5, 7, 10, CelPlaybackMode::Once, false),
        beat_ex("rick", tear2, tear2 + 0.85, 8, 10, 1, CelPlaybackMode::Once, false),
        beat_ex("rick", tear2 + 0.85, dive2, 11, 12, 4, CelPlaybackMode::Once, false),
        beat_ex("rick_run_walk", dive2, warp2, 8, 15, 1, CelPlaybackMode::Once, false),
        beat_ex("rick_alt_act", warp2 + 1.5, m4.0 + 3.5, 21, 22, 24, CelPlaybackMode::Once, false),
        beat_ex("rick_speak_b", m4.0 + 3.5, m4.0 + 7.5, 8, 9, 24, CelPlaybackMode::Once, false),
        beat_ex("rick_talk", m4.0 + 7.5, r5.1 - 0.2, 14, 15, 24, CelPlaybackMode::Once, false),
        beat_ex("rick_run_walk", r5.1 - 0.2, total_dur + 1.0, 0, 7, 2, CelPlaybackMode::Loop, false),
    ];
    let morty_wide_beats = vec![
        beat_ex("morty_talk", 0.00, 3.80, 0, 1, 24, CelPlaybackMode::Once, false),
        beat_ex("morty_talk", 3.80, m1.0, 4, 4, 12, CelPlaybackMode::Once, false),
        beat_ex("morty_talk", m1.0, m1.0 + 3.5, 2, 3, 24, CelPlaybackMode::Once, false),
        beat_ex("morty_speak_b", m1.0 + 3.5, r2.0, 2, 3, 24, CelPlaybackMode::Once, false),
        beat_ex("morty_talk", r2.0, 17.50, 5, 5, 12, CelPlaybackMode::Once, false),
        beat_ex("morty", 17.50, tear1, 6, 7, 14, CelPlaybackMode::Once, false),
        beat_ex("morty", tear1, tear1 + 0.85, 8, 11, 1, CelPlaybackMode::Once, false),
        beat_ex("morty", tear1 + 0.85, m2.0, 12, 13, 6, CelPlaybackMode::Once, false),
        beat_ex("morty_talk", m2.0, m2.0 + 4.8, 6, 7, 24, CelPlaybackMode::Once, false),
        beat_ex("morty_speak_b", m2.0 + 4.8, r3a.0, 15, 15, 12, CelPlaybackMode::Once, false),
        beat_ex("morty_alt_act", r3a.0, dive1, 16, 16, 12, CelPlaybackMode::Once, false),
        beat_ex("morty_run_walk", dive1, warp1, 8, 15, 1, CelPlaybackMode::Once, false),
        beat_ex("morty_talk", warp1 + 1.5, m3.0, 8, 9, 24, CelPlaybackMode::Once, false),
        beat_ex("morty_talk", m3.0, m3.0 + 3.0, 10, 11, 24, CelPlaybackMode::Once, false),
        beat_ex("morty_alt_act", m3.0 + 3.0, m3.0 + 6.5, 5, 5, 12, CelPlaybackMode::Once, false),
        beat_ex("morty_alt_act", m3.0 + 6.5, r4.0, 6, 6, 12, CelPlaybackMode::Once, false),
        beat_ex("morty_talk", r4.0, tear2 - 1.8, 13, 13, 12, CelPlaybackMode::Once, false),
        beat_ex("morty", tear2 - 1.8, tear2, 6, 7, 10, CelPlaybackMode::Once, false),
        beat_ex("morty", tear2, tear2 + 0.85, 8, 11, 1, CelPlaybackMode::Once, false),
        beat_ex("morty", tear2 + 0.85, dive2, 12, 13, 4, CelPlaybackMode::Once, false),
        beat_ex("morty_run_walk", dive2, warp2, 8, 15, 1, CelPlaybackMode::Once, false),
        beat_ex("morty_talk", warp2 + 1.5, m4.0 + 4.5, 14, 14, 12, CelPlaybackMode::Once, false),
        beat_ex("morty_speak_b", m4.0 + 4.5, r5.0, 5, 13, 24, CelPlaybackMode::Once, false),
        beat_ex("morty_talk", r5.0, total_dur + 1.0, 15, 15, 12, CelPlaybackMode::Once, false),
    ];

    let mut ff = Command::new("ffmpeg")
        .args([
            "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{W}x{H}"), "-r", &FPS.to_string(),
            "-i", "pipe:0", "-i", MASTER_WAV,
            "-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p",
            "-c:a", "aac", "-b:a", "192k", "-af", "loudnorm=I=-16:TP=-1.5:LRA=11",
            "-shortest", "-movflags", "+faststart", OUT_MP4,
        ])
        .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("ffmpeg");
    let mut stdin = ff.stdin.take().unwrap();

    let mut cam = CameraSpringRig::new(960.0, 575.0, 1.03);
    let mut last_r_lip = 0usize;
    let mut last_m_lip = 0usize;

    for f in 0..n_frames {
        let t = f as f32 / FPS as f32;
        let dt = 1.0 / FPS as f32;
        let (vr, er) = vis_rick.get(f as usize).copied().unwrap_or((Viseme::Closed, 0.0));
        let (vm, em) = vis_morty.get(f as usize).copied().unwrap_or((Viseme::Closed, 0.0));
        let in_alien = t >= warp1 + 1.5 && t < warp2;
        let in_crisis = t >= m3.0 + 3.0 && t < warp2;

        if f % 2 == 0 {
            last_r_lip = map_rick_lip(vr, eval_blink(t, 137), t, t >= r5.0, in_crisis);
            last_m_lip = map_morty_lip(vm, eval_blink(t, 42), in_crisis, t >= m4.0);
        }

        // Trigger camera spring impulse shakes on portal tears & monster roars!
        if (t - tear1).abs() < 0.03 || (t - tear2).abs() < 0.03 {
            cam.trigger_shake(14.0);
        }
        if (t - (m3.0 + 3.2)).abs() < 0.03 || (t - (m3.0 + 9.0)).abs() < 0.03 {
            cam.trigger_shake(7.0);
        }

        let mut final_buf = vec![0u8; (W * H * 4) as usize];

        // 1. Warp Tunnel Transitions
        if (warp1..(warp1 + 1.5)).contains(&t) || (warp2..(warp2 + 1.5)).contains(&t) {
            let u = if t < warp2 { (t - warp1) / 1.5 } else { (t - warp2) / 1.5 };
            render_warp_tunnel(&bg_warp.px, &mut final_buf, u);
            let fl = ((1.0 - (u * 2.0).min(1.0)) + ((u - 0.5).max(0.0) * 2.0)).clamp(0.0, 0.7) * 0.50;
            for px in final_buf.chunks_exact_mut(4) {
                px[0] = (px[0] as f32 + (225.0 - px[0] as f32) * fl) as u8;
                px[1] = (px[1] as f32 + (255.0 - px[1] as f32) * fl) as u8;
                px[2] = (px[2] as f32 + (195.0 - px[2] as f32) * fl) as u8;
            }
            apply_cinema_grade(&mut final_buf, W, H, 0.16, 0.12, 1.0, f);
            stdin.write_all(&final_buf).expect("write warp");
            continue;
        }

        // 2. TRUE OVER-THE-SHOULDER (OTS) + REACTION CLOSE-UPS (with blurred foreground shoulder!)
        //    OTS = ("speaker_lipsync", idx, is_alien, show_ots_fg)
        let cu_ots: Option<(&str, usize, bool, bool)> =
            if t >= r1.0 + 1.5 && t < r1.0 + 4.3 { Some(("rick_lipsync", last_r_lip, false, true)) }   // OTS over Morty's shoulder!
            else if t >= m1.0 + 1.2 && t < m1.0 + 4.2 { Some(("morty_lipsync", last_m_lip, false, true)) } // OTS over Rick's shoulder!
            else if t >= m2.0 + 1.6 && t < m2.0 + 5.0 { Some(("morty_lipsync", last_m_lip, false, true)) } // OTS arguing!
            else if t >= m3.0 + 7.0 && t < m3.0 + 11.2 { Some(("morty_lipsync", last_m_lip, true, false)) } // Pure panic CU!
            else if t >= r4.0 + 0.5 && t < r4.0 + 3.0 { Some(("rick_lipsync", last_r_lip, true, true)) }    // OTS alien realization!
            else if t >= m4.0 + 2.5 && t < m4.0 + 6.0 { Some(("morty_lipsync", last_m_lip, false, true)) }  // OTS exhausted!
            else if t >= r5.0 + 0.1 && t < r5.1 - 0.1 { Some(("rick_lipsync", last_r_lip, false, false)) }  // Smug punchline CU!
            else { None };

        if let Some((cid, idx, is_al, show_ots)) = cu_ots {
            final_buf.copy_from_slice(if is_al { &bg_alien_dof } else { &bg_garage_dof });
            if in_crisis && is_al {
                let p = 0.08 + 0.07 * (t * 4.5).sin().abs();
                for px in final_buf.chunks_exact_mut(4) {
                    px[0] = (px[0] as f32 + (255.0 - px[0] as f32) * p) as u8;
                    px[1] = (px[1] as f32 * (1.0 - p * 0.4)) as u8;
                    px[2] = (px[2] as f32 * (1.0 - p * 0.3)) as u8;
                }
            }
            let cel = &seqs[cid][idx];
            let is_rick_spk = cid.starts_with("rick");
            let shake = if in_crisis && is_al { 4.0 } else { 0.0 };
            let pp = PuppetDeformParams {
                foot_x: (if is_rick_spk { 760.0 } else { 520.0 }) + (t * 0.6).sin() * 10.0 + (f as f32 * 4.3).sin() * shake,
                foot_y: 742.0 + (f as f32 * 5.7).cos() * shake,
                scale: if show_ots { 1.32 } else { 1.40 },
                flip_x: is_rick_spk && show_ots, // Rick faces LEFT toward Morty's foreground shoulder in OTS!
                breathe: (t * 2.4).sin() * 0.008,
                ambient_rgb: if is_al { amb_a } else { amb_g },
                ambient_strength: 0.14,
                rim_rgb: if in_crisis && is_al { [255, 92, 122] } else { [96, 255, 118] },
                rim_dir_x: 1.0,
                rim_strength: if in_crisis && is_al { 0.30 } else { 0.08 },
                shadow_opacity: 0.0, scene_luma_scale: 0.98, ink_tint_rgb: [28, 26, 22], light_wrap_strength: 0.12,
                ..Default::default()
            };
            render_deformed_cel_puppet(&mut final_buf, W, H, &cel.rgba, cel.width, cel.height, &pp, None);

            // True Over-The-Shoulder blurred foreground listener!
            if show_ots {
                let fg = if is_rick_spk { &ots_morty_fg } else { &ots_rick_fg };
                let fg_p = PuppetDeformParams {
                    foot_x: if is_rick_spk { 165.0 } else { 1125.0 },
                    foot_y: 1180.0,
                    scale: 2.15,
                    flip_x: !is_rick_spk,
                    shadow_opacity: 0.0,
                    scene_luma_scale: 0.72, // Darker foreground silhouette for cinema depth!
                    ambient_strength: 0.0,
                    rim_strength: 0.0,
                    light_wrap_strength: 0.0,
                    ..Default::default()
                };
                render_deformed_cel_puppet(&mut final_buf, W, H, &fg.rgba, fg.width, fg.height, &fg_p, None);
            }

            apply_cinema_grade(&mut final_buf, W, H, 0.12, 0.15, 1.2, f);
            stdin.write_all(&final_buf).expect("write cu/ots");
            continue;
        }

        // 3. Wide / Medium Shots with TRUE 180° Eye-Line Facing (`compute_eye_line_flip_x`) + `CameraSpringRig`!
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
            cb.draw_quad_oscilloscope(
                [326.0 * s, 556.0 * s], [418.0 * s, 532.0 * s],
                if (tear1..tear1 + 2.0).contains(&t) { 14.0 * s } else { 7.5 * s },
                0.72, t * 10.5, 1.5, [102, 255, 138, 220], 14,
            );
        }

        let portal_x = if in_alien { 1445.0 } else { 1545.0 };
        let portal_active = (tear1 + 0.10..warp1).contains(&t) || (tear2 + 0.10..portal_close_t + 0.70).contains(&t);
        let fire1 = (tear1..(tear1 + 0.85)).contains(&t);
        let fire2 = (tear2..(tear2 + 0.85)).contains(&t);
        let d1 = (dive1..warp1).contains(&t);
        let d2 = (dive2..warp2).contains(&t);
        let dive_u = if d1 { (t - dive1) / (warp1 - dive1) } else if d2 { (t - dive2) / (warp2 - dive2) } else { 0.0 };
        let amb = if in_alien { amb_a } else { amb_g };

        if portal_active {
            let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
            let fl = 0.85 + 0.15 * (t * 14.0).sin();
            cb.fill_ellipse(portal_x * s, 998.0 * s, 235.0 * s * fl, 32.0 * s, [80, 255, 108, (64.0 * fl) as u8], None);
        }

        if in_alien {
            if let Some(sh_res) = manifest.evaluate_timesheet(&shroom_beats, t, FPS) {
                let sh_cel = &seqs["alien_shroom"][sh_res.frame_index];
                let sp = PuppetDeformParams {
                    foot_x: 1805.0 * s, foot_y: 805.0 * s, scale: 0.72 * s,
                    breathe: if in_crisis { (t * 9.0).sin() * 0.024 } else { (t * 2.0).sin() * 0.01 },
                    ambient_rgb: amb, ambient_strength: 0.34,
                    rim_rgb: [255, 96, 122], rim_strength: if in_crisis { 0.28 } else { 0.0 },
                    shadow_opacity: 0.34, scene_luma_scale: 0.92, ink_tint_rgb: [58, 36, 48], light_wrap_strength: 0.20,
                    ..Default::default()
                };
                render_deformed_cel_puppet(&mut buf, W, H, &sh_cel.rgba, sh_cel.width, sh_cel.height, &sp, None);
                if in_crisis {
                    let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
                    for i in 0..10usize {
                        let sd = i as f32 * 2.13;
                        let cyc = ((t * (0.45 + (sd.sin().abs()) * 0.35) + sd) % 1.0).max(0.0);
                        let px = (1805.0 + (sd + t * 1.4).sin() * (45.0 + cyc * 75.0)) * s;
                        let py = (690.0 - cyc * 230.0) * s;
                        let fd = (1.0 - cyc).clamp(0.0, 1.0);
                        let r = (3.2 + (i % 3) as f32 * 1.3) * s;
                        cb.fill_ellipse(px, py, r, r, [255, 190, 96, (185.0 * fd) as u8], None);
                    }
                }
            }
        }

        // Morty
        let m_res = manifest.evaluate_timesheet(&morty_wide_beats, t, FPS).unwrap();
        let m_cel = &seqs[&m_res.clip_id][m_res.frame_index];
        let m_jump_u = if fire1 { ((t - tear1) / 0.85 * std::f32::consts::PI).sin() } else if fire2 { ((t - tear2) / 0.85 * std::f32::consts::PI).sin() } else { 0.0 };
        let m_x = if d1 || d2 { 620.0 + (portal_x - 620.0) * dive_u } else if fire1 { 640.0 - ((t - tear1) / 0.85) * 90.0 } else if fire2 { 640.0 - ((t - tear2) / 0.85) * 90.0 } else { 620.0 };
        let m_fy = if d1 || d2 { 940.0 - (940.0 - 700.0) * dive_u } else { 994.0 - m_jump_u * 48.0 };
        let m_sc = if d1 || d2 { 1.02 * (1.0 - 0.55 * dive_u * dive_u) } else { 1.02 };

        if fire1 || fire2 {
            let sh_k = (1.0 - m_jump_u * 0.52).clamp(0.38, 1.0);
            let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
            cb.fill_ellipse(m_x * s, 994.0 * s, 86.0 * s * sh_k, 16.0 * s * sh_k, [20, 22, 26, (135.0 * sh_k) as u8], None);
        }
        if !(d1 || d2) || dive_u < 0.78 {
            let mp = PuppetDeformParams {
                foot_x: m_x * s, foot_y: m_fy * s, scale: m_sc * s,
                breathe: (t * 2.5).sin() * 0.011,
                squash_y: em * 0.016, head_tilt: em * (t * 6.0).sin() * 0.025,
                ambient_rgb: amb, ambient_strength: 0.22,
                rim_rgb: if in_crisis { [255, 88, 120] } else { [96, 255, 118] }, rim_dir_x: 1.0,
                rim_strength: if portal_active { 0.34 } else { 0.06 },
                shadow_opacity: if d1 || d2 || fire1 || fire2 { 0.0 } else { 0.52 },
                scene_luma_scale: 0.95, ink_tint_rgb: [28, 26, 22], light_wrap_strength: 0.14,
                ..Default::default()
            };
            render_deformed_cel_puppet(&mut buf, W, H, &m_cel.rgba, m_cel.width, m_cel.height, &mp, None);
        }

        // Rick — TRUE 180° EYE-LINE RULE via `compute_eye_line_flip_x`!
        // Rick faces LEFT toward Morty during face-to-face banter, and RIGHT toward the portal/monster during action!
        let r_res = manifest.evaluate_timesheet(&rick_wide_beats, t, FPS).unwrap();
        let r_cel = &seqs[&r_res.clip_id][r_res.frame_index];
        let r_rec = if fire1 { -((t - tear1) / 0.85 * std::f32::consts::PI).sin() * 24.0 } else if fire2 { -((t - tear2) / 0.85 * std::f32::consts::PI).sin() * 24.0 } else { 0.0 };
        let walk_u = if t >= r5.1 - 0.2 { ((t - (r5.1 - 0.2)) / (portal_close_t - (r5.1 - 0.2)).max(0.5)).clamp(0.0, 1.0) } else { 0.0 };
        let rick_entered_end = t >= portal_close_t - 0.12;
        let r_x = if d1 || d2 { 1020.0 + (portal_x - 1020.0) * dive_u } else if t >= r5.1 - 0.2 { 1020.0 + (portal_x - 1020.0) * walk_u } else { 1020.0 + r_rec };
        let r_fy = if d1 || d2 { 945.0 - (945.0 - 700.0) * dive_u } else { 998.0 };
        let r_sc = if d1 || d2 { 1.24 * (1.0 - 0.55 * dive_u * dive_u) } else if t >= r5.1 - 0.2 { 1.24 * (1.0 - 0.25 * walk_u * walk_u) } else { 1.24 };

        let rick_look_target_x = if t < 16.4 || (m2.0..dive1).contains(&t) || (warp2 + 1.5..r5.1 - 0.2).contains(&t) {
            m_x // Face Morty directly!
        } else {
            portal_x // Face Portal / Monster!
        };
        let rick_flip_x = compute_eye_line_flip_x(r_x, rick_look_target_x, true);

        if !rick_entered_end && (!(d1 || d2) || dive_u < 0.78) {
            let rp = PuppetDeformParams {
                foot_x: r_x * s, foot_y: r_fy * s, scale: r_sc * s,
                flip_x: rick_flip_x,
                breathe: (t * 2.1).sin() * 0.011,
                squash_y: er * 0.018, head_tilt: er * (t * 6.5).sin() * 0.028,
                ambient_rgb: amb, ambient_strength: 0.22,
                rim_rgb: if in_crisis { [255, 88, 120] } else { [96, 255, 118] }, rim_dir_x: 1.0,
                rim_strength: if portal_active { 0.38 } else { 0.06 },
                shadow_opacity: if d1 || d2 { 0.0 } else { 0.54 },
                scene_luma_scale: 0.95, ink_tint_rgb: [28, 26, 22], light_wrap_strength: 0.14,
                ..Default::default()
            };
            render_deformed_cel_puppet(&mut buf, W, H, &r_cel.rgba, r_cel.width, r_cel.height, &rp, None);
        }

        if fire1 || fire2 {
            let t0 = if fire1 { tear1 } else { tear2 };
            let bu = ((t - t0) / 0.10).clamp(0.0, 1.0);
            let fade = if t > t0 + 0.55 { (1.0 - (t - (t0 + 0.55)) / 0.30).clamp(0.0, 1.0) } else { 1.0 };
            let [gx, gy] = manifest
                .get("rick")
                .and_then(|e| e.resolve_socket("muzzle", r_res.frame_index, r_cel.width, r_cel.height, r_x * s, 998.0 * s, 1.24 * s, false))
                .unwrap_or([1188.0 * s, 594.0 * s]);
            let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
            cb.draw_energy_beam([gx, gy], [gx + (portal_x * s - gx) * bu, gy + (689.5 * s - gy) * bu], 4.0, [86, 255, 118], [225, 255, 175], fade, t, 7.0, 12);
        }

        if portal_active {
            if let Some(p_res) = manifest.evaluate_timesheet(&portal_beats, t, FPS) {
                let p_cel = &seqs[&p_res.clip_id][p_res.frame_index];
                let bb_h = alpha_bbox(&p_cel.rgba, p_cel.width, p_cel.height, 32).map(|(_, y0, _, y1)| (y1 - y0 + 1) as f32).unwrap_or(446.0);
                let base_sc = if p_res.clip_id == "portal_vortex" { (446.0 * 1.24) / bb_h.max(1.0) } else { 1.24 };
                let p_sc = base_sc * s * (1.0 + (t * 6.0).sin() * 0.012);
                let pp = PuppetDeformParams {
                    foot_x: portal_x * s, foot_y: 689.5 * s + 0.5 * bb_h * p_sc, scale: p_sc,
                    shadow_opacity: 0.0, scene_luma_scale: 1.0, ambient_strength: 0.0, rim_strength: 0.0, light_wrap_strength: 0.0,
                    ..Default::default()
                };
                render_deformed_cel_puppet(&mut buf, W, H, &p_cel.rgba, p_cel.width, p_cel.height, &pp, None);
            }
            if t < portal_close_t {
                let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
                for i in 0..12usize {
                    let seed = i as f32 * 1.618034;
                    let cyc = ((t * (0.9 + (seed.sin().abs()) * 0.6) + seed) % 1.0).max(0.0);
                    let ang = seed * 6.28318 + t * 1.7;
                    let px = (portal_x + ang.cos() * (175.0 + cyc * 135.0)) * s;
                    let py = (686.0 + ang.sin() * (240.0 + cyc * 125.0) - cyc * 28.0) * s;
                    let fd = (1.0 - cyc).clamp(0.0, 1.0);
                    let rad = (3.0 + (i % 4) as f32 * 1.4) * s * (0.4 + 0.6 * fd);
                    cb.fill_ellipse(px, py, rad, rad * 1.25, [132, 255, 118, (200.0 * fd) as u8], None);
                }
            }
        }

        // Smooth cinema inertia via `CameraSpringRig`!
        let (tgt_cx, tgt_cy, tgt_zoom) = if fire1 || fire2 {
            (1140.0, 585.0, 1.24)
        } else if d1 || d2 {
            (1140.0, 575.0, 1.16)
        } else {
            (960.0 + (t * 0.3).sin() * 14.0, 570.0, 1.03 + (t * 0.25).sin().abs() * 0.03)
        };
        let (cx, cy, zoom, sx, sy) = cam.step(tgt_cx, tgt_cy, tgt_zoom, dt, f);
        apply_camera(&buf, &mut final_buf, cx, cy, zoom, sx, sy);

        if (tear1 + 0.08..=tear1 + 0.22).contains(&t) || (tear2 + 0.08..=tear2 + 0.22).contains(&t) {
            let t0 = if t < 40.0 { tear1 + 0.08 } else { tear2 + 0.08 };
            let flash = (1.0 - (t - t0) / 0.14).clamp(0.0, 1.0) * 0.50;
            for px in final_buf.chunks_exact_mut(4) {
                px[0] = (px[0] as f32 + (220.0 - px[0] as f32) * flash) as u8;
                px[1] = (px[1] as f32 + (255.0 - px[1] as f32) * flash) as u8;
                px[2] = (px[2] as f32 + (195.0 - px[2] as f32) * flash) as u8;
            }
        }

        let fade_k = if t < 0.5 { (t / 0.5).clamp(0.0, 1.0) } else if t >= total_dur - 1.2 { ((total_dur - t) / 1.2).clamp(0.0, 1.0) } else { 1.0 };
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
    assert!(st.success());
    println!("[BROADCAST V2 DONE] {OUT_MP4} ({W}x{H}, {n_frames} frames, {total_dur:.2}s @ {FPS}fps, 100% Yanshi Native Foley + Ducking BGM + OTS + Eye-Line + CameraSpringRig!)");
}
