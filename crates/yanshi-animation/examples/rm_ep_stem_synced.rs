//! 《Rick and Morty: C-137 Dimension X-99》终极电视版（双独立干声分轨 + 瑞克 1.5× + 零重叠穿越 + 30% 特写黄金比例）
//!
//! 100% 走 Yanshi Rust `yanshi-animation` release 管线。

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

const CELS_DIR: &str = "/dev/shm/rm_ep2m/cels_308";
const GARAGE_BG: &str = "/dev/shm/rm_ep2m/bg_garage_clean.png";
const ALIEN_BG: &str = "/dev/shm/rm_ep2m/bg_alien_clean.png";
const WARP_BG: &str = "/dev/shm/rm_ep2m/bg_warp_clean.png";
const STEM_RICK: &str = "/dev/shm/rm_ep2m/stem_rick_dry.wav";
const STEM_MORTY: &str = "/dev/shm/rm_ep2m/stem_morty_dry.wav";
const MASTER_WAV: &str = "/dev/shm/rm_ep2m/ep_stem_master.wav";
const GT_JSON: &str = "/dev/shm/rm_ep2m/ground_truth_timeline_v2.json";
const OUT_MP4: &str =
    "/working_dir/c_8b75f4e0bbb530f5/artifacts/file_generation/ttl=63d/output/rick_morty_final_tv_synced.mp4";

struct Img { px: Vec<u8> }

fn load_bg(path: &str) -> Img {
    let im = load_image_rgba(path).unwrap_or_else(|e| panic!("load {path}: {e}"));
    Img { px: im.pixels.clone() }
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

fn map_rick_lip(vis: Viseme, blink: f32, t: f32) -> usize {
    if blink > 0.72 { return 8; }
    match vis {
        Viseme::Closed => 0,
        Viseme::Narrow => 2,
        Viseme::TeethF => 6,
        Viseme::RoundO => 4,
        Viseme::MidOpen => if (t * 4.5).sin() > 0.25 { 4 } else { 1 },
        Viseme::WideOpen => if (t * 3.1).cos() > 0.2 { 7 } else { 3 },
    }
}

fn map_morty_lip(vis: Viseme, blink: f32, panic: bool, tired: bool) -> usize {
    if blink > 0.72 { return 8; }
    if tired { return match vis { Viseme::Closed => 15, _ => 13 }; }
    if panic { return match vis { Viseme::Closed => 4, Viseme::Narrow | Viseme::TeethF => 6, Viseme::RoundO => 4, _ => 7 }; }
    match vis {
        Viseme::Closed => 0,
        Viseme::Narrow => 2,
        Viseme::TeethF => 6,
        Viseme::RoundO => 4,
        Viseme::MidOpen => 3,
        Viseme::WideOpen => 7,
    }
}

fn beat(clip_id: &str, start_sec: f32, end_sec: f32, sf: usize, ef: usize, hold: u32, mode: CelPlaybackMode) -> CelExposureBeat {
    CelExposureBeat {
        clip_id: clip_id.into(), start_sec, end_sec, hold_frames: hold, mode,
        speed: 1.0, reverse: false, flip_x: false, frame_offset: 0, start_frame: Some(sf), end_frame: Some(ef),
    }
}

fn apply_camera(src: &[u8], dst: &mut [u8], cx_v: f32, cy_v: f32, zoom: f32, sx: f32, sy: f32) {
    let s = W as f32 / VW;
    let cx = cx_v * s; let cy = cy_v * s;
    let inv_z = 1.0 / zoom.max(1.0);
    let hw = W as f32 * 0.5; let hh = H as f32 * 0.5;
    for y in 0..H {
        let fy = (cy + (y as f32 - hh + sy) * inv_z).clamp(0.0, (H - 2) as f32);
        let y0 = fy as u32; let ty = fy - y0 as f32;
        for x in 0..W {
            let fx = (cx + (x as f32 - hw + sx) * inv_z).clamp(0.0, (W - 2) as f32);
            let x0 = fx as u32; let tx = fx - x0 as f32;
            let i00 = ((y0 * W + x0) * 4) as usize;
            let i10 = i00 + 4; let i01 = i00 + (W * 4) as usize; let i11 = i01 + 4;
            let w00 = (1.0 - tx) * (1.0 - ty); let w10 = tx * (1.0 - ty);
            let w01 = (1.0 - tx) * ty; let w11 = tx * ty;
            let di = ((y * W + x) * 4) as usize;
            dst[di] = (src[i00] as f32 * w00 + src[i10] as f32 * w10 + src[i01] as f32 * w01 + src[i11] as f32 * w11) as u8;
            dst[di + 1] = (src[i00 + 1] as f32 * w00 + src[i10 + 1] as f32 * w10 + src[i01 + 1] as f32 * w01 + src[i11 + 1] as f32 * w11) as u8;
            dst[di + 2] = (src[i00 + 2] as f32 * w00 + src[i10 + 2] as f32 * w10 + src[i01 + 2] as f32 * w01 + src[i11 + 2] as f32 * w11) as u8;
            dst[di + 3] = 255;
        }
    }
}

fn render_warp_tunnel(src: &[u8], dst: &mut [u8], u: f32) {
    let hw = W as f32 * 0.5; let hh = H as f32 * 0.5;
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
    let gt: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(GT_JSON).expect("read gt")).expect("parse gt");
    let total_dur = gt["total_dur"].as_f64().unwrap() as f32;
    let n_frames = gt["n_frames"].as_u64().unwrap() as u32;
    let tear1 = gt["tear1_t"].as_f64().unwrap() as f32;
    let dive1 = gt["dive1_t"].as_f64().unwrap() as f32;
    let warp1 = gt["warp1_t"].as_f64().unwrap() as f32;
    let tear2 = gt["tear2_t"].as_f64().unwrap() as f32;
    let dive2 = gt["dive2_t"].as_f64().unwrap() as f32;
    let warp2 = gt["warp2_t"].as_f64().unwrap() as f32;
    let ln = |k: &str| -> (f32, f32) {
        (gt["lines"][k]["start"].as_f64().unwrap() as f32, gt["lines"][k]["end"].as_f64().unwrap() as f32)
    };
    let r1 = ln("r1"); let m1 = ln("m1"); let r2 = ln("r2"); let m2 = ln("m2");
    let r3a = ln("r3a"); let r3b = ln("r3b"); let m3 = ln("m3"); let r4 = ln("r4"); let m4 = ln("m4"); let r5 = ln("r5");

    let mut manifest = CelLibraryManifest::load_json(Path::new(&format!("{CELS_DIR}/rm_308_manifest.json"))).expect("load manifest");
    assert!(manifest.validate_files().is_empty());
    if let Some(e) = manifest.sequences.iter_mut().find(|e| e.id == "rick") {
        e.sockets.push(CelSocket::new("muzzle", 0.85, 0.36).with_frame(8, 0.922, 0.393).with_frame(9, 0.848, 0.332).with_frame(10, 0.926, 0.356).with_frame(11, 0.818, 0.477));
    }

    let (sr_r, pcm_r) = read_wav_pcm16(STEM_RICK);
    let (sr_m, pcm_m) = read_wav_pcm16(STEM_MORTY);
    let vis_rick = analyze_wav_visemes(&pcm_r, sr_r, FPS);
    let vis_morty = analyze_wav_visemes(&pcm_m, sr_m, FPS);

    let bg_garage = load_bg(GARAGE_BG);
    let bg_alien = load_bg(ALIEN_BG);
    let bg_warp = load_bg(WARP_BG);
    let mut bg_garage_dof = bg_garage.px.clone(); apply_box_dof_blur(&mut bg_garage_dof, W, H, 10);
    let mut bg_alien_dof = bg_alien.px.clone(); apply_box_dof_blur(&mut bg_alien_dof, W, H, 10);
    let (ag_u8, _) = sample_bg_ambient_rgb(&bg_garage.px, W, H);
    let (aa_u8, _) = sample_bg_ambient_rgb(&bg_alien.px, W, H);
    let amb_g = [ag_u8[0] as f32 / 255.0, ag_u8[1] as f32 / 255.0, ag_u8[2] as f32 / 255.0];
    let amb_a = [aa_u8[0] as f32 / 255.0, aa_u8[1] as f32 / 255.0, aa_u8[2] as f32 / 255.0];

    let mut seqs: BTreeMap<String, Vec<AlignedCel>> = BTreeMap::new();
    for id in ["rick", "morty", "rick_talk", "morty_talk", "rick_speak_b", "morty_speak_b", "rick_alt_act", "morty_alt_act", "rick_run_walk", "morty_run_walk", "rick_lipsync", "morty_lipsync", "portal_bloom", "portal_vortex", "alien_shroom"] {
        seqs.insert(id.into(), load_sequence(&manifest, id));
    }

    let portal_beats = vec![
        beat("portal_bloom", tear1 + 0.10, tear1 + 0.78, 0, 15, 1, CelPlaybackMode::Once),
        beat("portal_vortex", tear1 + 0.78, warp1, 0, 15, 2, CelPlaybackMode::Loop),
        beat("portal_bloom", tear2 + 0.10, tear2 + 0.78, 0, 15, 1, CelPlaybackMode::Once),
        beat("portal_vortex", tear2 + 0.78, total_dur + 1.0, 0, 15, 2, CelPlaybackMode::Loop),
    ];
    let shroom_beats = vec![
        beat("alien_shroom", warp1 + 1.5, m3.0 + 3.0, 0, 1, 2, CelPlaybackMode::Loop),
        beat("alien_shroom", m3.0 + 3.0, m3.0 + 7.5, 2, 7, 2, CelPlaybackMode::Once),
        beat("alien_shroom", m3.0 + 7.5, warp2, 8, 15, 2, CelPlaybackMode::Loop),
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

    let mut last_r_lip = 0usize;
    let mut last_m_lip = 0usize;

    for f in 0..n_frames {
        let t = f as f32 / FPS as f32;
        let (vr, er) = vis_rick.get(f as usize).copied().unwrap_or((Viseme::Closed, 0.0));
        let (vm, em) = vis_morty.get(f as usize).copied().unwrap_or((Viseme::Closed, 0.0));
        let in_alien = t >= warp1 + 1.5 && t < warp2;
        let in_crisis = t >= m3.0 + 3.0 && t < warp2;

        if f % 2 == 0 {
            last_r_lip = map_rick_lip(vr, eval_blink(t, 137), t);
            last_m_lip = map_morty_lip(vm, eval_blink(t, 42), in_crisis, t >= m4.0);
        }

        let mut final_buf = vec![0u8; (W * H * 4) as usize];

        // 1. Clean zero-overlap psychedelic warp tunnels!
        if (warp1..(warp1 + 1.5)).contains(&t) || (warp2..(warp2 + 1.5)).contains(&t) {
            let u = if t < warp2 { (t - warp1) / 1.5 } else { (t - warp2) / 1.5 };
            render_warp_tunnel(&bg_warp.px, &mut final_buf, u);
            let fl = ((1.0 - (u * 2.0).min(1.0)) + ((u - 0.5).max(0.0) * 2.0)).clamp(0.0, 0.7) * 0.55;
            for px in final_buf.chunks_exact_mut(4) {
                px[0] = (px[0] as f32 + (225.0 - px[0] as f32) * fl) as u8;
                px[1] = (px[1] as f32 + (255.0 - px[1] as f32) * fl) as u8;
                px[2] = (px[2] as f32 + (195.0 - px[2] as f32) * fl) as u8;
            }
            apply_cinema_grade(&mut final_buf, W, H, 0.16, 0.12, 1.0, f);
            stdin.write_all(&final_buf).expect("write warp");
            continue;
        }

        // 2. TRUE TV CLOSE-UP RATIO (~30%, NOT 65%!): crisp punchline & reaction close-ups ONLY!
        let cu_mode: Option<(&str, usize, bool)> =
            if t >= r1.0 + 1.5 && t < r1.0 + 4.3 { Some(("rick_lipsync", last_r_lip, false)) }
            else if t >= m1.0 + 1.2 && t < m1.0 + 4.2 { Some(("morty_lipsync", last_m_lip, false)) }
            else if t >= m2.0 + 1.6 && t < m2.0 + 5.0 { Some(("morty_lipsync", last_m_lip, false)) }
            else if t >= m3.0 + 7.0 && t < m3.0 + 11.2 { Some(("morty_lipsync", last_m_lip, true)) }
            else if t >= r4.0 + 0.5 && t < r4.0 + 3.0 { Some(("rick_lipsync", last_r_lip, true)) }
            else if t >= m4.0 + 2.5 && t < m4.0 + 6.0 { Some(("morty_lipsync", last_m_lip, false)) }
            else if t >= r5.0 + 0.1 && t < r5.1 - 0.1 { Some(("rick_lipsync", last_r_lip, false)) }
            else { None };

        if let Some((cid, idx, is_al)) = cu_mode {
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
            let shake = if in_crisis && is_al { 4.0 } else { 0.0 };
            let pp = PuppetDeformParams {
                foot_x: (if cid.starts_with("rick") { 680.0 } else { 600.0 }) + (t * 0.6).sin() * 12.0 + (f as f32 * 4.3).sin() * shake,
                foot_y: 742.0 + (f as f32 * 5.7).cos() * shake,
                scale: 1.40,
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
            apply_cinema_grade(&mut final_buf, W, H, 0.12, 0.15, 1.2, f);
            stdin.write_all(&final_buf).expect("write cu");
            continue;
        }

        // 3. Rich Dynamic Wide / Medium / Action Shots (~70% of runtime!)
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
            cb.draw_quad_oscilloscope([326.0 * s, 556.0 * s], [418.0 * s, 532.0 * s], if (tear1..tear1+2.0).contains(&t) { 14.0 * s } else { 7.5 * s }, 0.72, t * 10.5, 1.5, [102, 255, 138, 220], 14);
        }

        let portal_active = (tear1 + 0.10..warp1).contains(&t) || t >= tear2 + 0.10;
        let fire1 = (tear1..(tear1 + 0.85)).contains(&t);
        let fire2 = (tear2..(tear2 + 0.85)).contains(&t);
        let d1 = (dive1..warp1).contains(&t);
        let d2 = (dive2..warp2).contains(&t);
        let dive_u = if d1 { (t - dive1) / (warp1 - dive1) } else if d2 { (t - dive2) / (warp2 - dive2) } else { 0.0 };
        let amb = if in_alien { amb_a } else { amb_g };

        if in_alien {
            if let Some(sh_res) = manifest.evaluate_timesheet(&shroom_beats, t, FPS) {
                let sh_cel = &seqs["alien_shroom"][sh_res.frame_index];
                let sp = PuppetDeformParams {
                    foot_x: 1735.0 * s, foot_y: 815.0 * s, scale: 0.80 * s,
                    ambient_rgb: amb, ambient_strength: 0.34,
                    rim_rgb: [255, 96, 122], rim_strength: if in_crisis { 0.28 } else { 0.0 },
                    shadow_opacity: 0.36, scene_luma_scale: 0.92, ink_tint_rgb: [58, 36, 48], light_wrap_strength: 0.20,
                    ..Default::default()
                };
                render_deformed_cel_puppet(&mut buf, W, H, &sh_cel.rgba, sh_cel.width, sh_cel.height, &sp, None);
            }
        }

        // Story-driven Morty acting (zero frozen alien dirt poses!)
        let m_cel = if d1 || d2 {
            let idx = (8 + (dive_u * 7.9) as usize).min(15);
            &seqs["morty_run_walk"][idx]
        } else if fire1 || fire2 {
            let t0 = if fire1 { tear1 } else { tear2 };
            &seqs["morty"][(8 + (((t - t0) / 0.20) as usize).min(3)).min(11)]
        } else if t < m1.0 { &seqs["morty_talk"][0] }
        else if t < r2.0 { &seqs["morty_talk"][2] }
        else if t < tear1 { &seqs["morty"][6] }
        else if t < r3a.0 { &seqs["morty_talk"][6] }
        else if t < warp1 { &seqs["morty_alt_act"][16] }
        else if t < m3.0 + 3.0 { &seqs["morty_talk"][10] }
        else if t < r4.0 { &seqs["morty_alt_act"][6] }
        else if t < tear2 { &seqs["morty"][6] }
        else if t < r5.0 { &seqs["morty_talk"][14] }
        else { &seqs["morty_talk"][15] };

        // Story-driven Rick acting (showcases talk, speak_b, alt_act, real dive, real 8-frame walk!)
        let r_cel = if d1 || d2 {
            let idx = (8 + (dive_u * 7.9) as usize).min(15);
            &seqs["rick_run_walk"][idx]
        } else if fire1 || fire2 {
            let t0 = if fire1 { tear1 } else { tear2 };
            &seqs["rick"][(8 + (((t - t0) / 0.25) as usize).min(2)).min(10)]
        } else if t >= r5.1 - 0.1 {
            &seqs["rick_run_walk"][((f / 2) as usize) % 8]
        } else if t < m1.0 { &seqs["rick_talk"][2] }
        else if t < r2.0 { &seqs["rick_talk"][4] }
        else if t < tear1 { &seqs["rick"][7] }
        else if t < m2.0 { &seqs["rick_talk"][9] }
        else if t < r3a.0 { &seqs["rick_talk"][11] }
        else if t < warp1 { &seqs["rick_speak_b"][8] }
        else if t < m3.0 { &seqs["rick_talk"][9] }
        else if t < m3.0 + 3.0 { &seqs["rick_alt_act"][5] }
        else if t < r4.0 { &seqs["rick_alt_act"][12] }
        else if t < tear2 { &seqs["rick"][7] }
        else if t < r5.0 { &seqs["rick_alt_act"][21] }
        else { &seqs["rick_talk"][14] };

        let m_x = if d1 || d2 { 620.0 + (1545.0 - 620.0) * dive_u } else { 620.0 };
        let m_fy = if d1 || d2 { 940.0 - (940.0 - 710.0) * dive_u } else { 994.0 };
        let m_sc = if d1 || d2 { 1.02 * (1.0 - 0.72 * dive_u * dive_u) } else { 1.02 };

        let r_x = if d1 || d2 { 1020.0 + (1545.0 - 1020.0) * dive_u }
            else if t >= r5.1 - 0.1 { 1020.0 + ((t - (r5.1 - 0.1)) / 2.2).clamp(0.0, 1.0) * 340.0 }
            else { 1020.0 };
        let r_fy = if d1 || d2 { 945.0 - (945.0 - 710.0) * dive_u } else { 998.0 };
        let r_sc = if d1 || d2 { 1.24 * (1.0 - 0.72 * dive_u * dive_u) } else { 1.24 };

        let mp = PuppetDeformParams {
            foot_x: m_x * s, foot_y: m_fy * s, scale: m_sc * s,
            squash_y: em * 0.015, head_tilt: em * (t * 6.0).sin() * 0.025,
            ambient_rgb: amb, ambient_strength: 0.22,
            rim_rgb: if in_crisis { [255, 88, 120] } else { [96, 255, 118] }, rim_dir_x: 1.0,
            rim_strength: if portal_active { 0.34 } else { 0.06 }, shadow_opacity: if d1 || d2 || fire1 || fire2 { 0.0 } else { 0.52 },
            scene_luma_scale: 0.95, ink_tint_rgb: [28, 26, 22], light_wrap_strength: 0.14,
            ..Default::default()
        };
        render_deformed_cel_puppet(&mut buf, W, H, &m_cel.rgba, m_cel.width, m_cel.height, &mp, None);

        let rp = PuppetDeformParams {
            foot_x: r_x * s, foot_y: r_fy * s, scale: r_sc * s,
            squash_y: er * 0.018, head_tilt: er * (t * 6.5).sin() * 0.028,
            ambient_rgb: amb, ambient_strength: 0.22,
            rim_rgb: if in_crisis { [255, 88, 120] } else { [96, 255, 118] }, rim_dir_x: 1.0,
            rim_strength: if portal_active { 0.38 } else { 0.06 }, shadow_opacity: if d1 || d2 { 0.0 } else { 0.54 },
            scene_luma_scale: 0.95, ink_tint_rgb: [28, 26, 22], light_wrap_strength: 0.14,
            ..Default::default()
        };
        render_deformed_cel_puppet(&mut buf, W, H, &r_cel.rgba, r_cel.width, r_cel.height, &rp, None);

        if fire1 || fire2 {
            let t0 = if fire1 { tear1 } else { tear2 };
            let bu = ((t - t0) / 0.10).clamp(0.0, 1.0);
            let [gx, gy] = manifest.get("rick").and_then(|e| e.resolve_socket("muzzle", 9, r_cel.width, r_cel.height, r_x * s, 998.0 * s, 1.24 * s, false)).unwrap_or([1188.0 * s, 594.0 * s]);
            let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
            cb.draw_energy_beam([gx, gy], [gx + (1545.0 * s - gx) * bu, gy + (689.5 * s - gy) * bu], 4.0, [86, 255, 118], [225, 255, 175], 1.0, t, 7.0, 12);
        }

        if portal_active {
            if let Some(p_res) = manifest.evaluate_timesheet(&portal_beats, t, FPS) {
                let p_cel = &seqs[&p_res.clip_id][p_res.frame_index];
                let bb_h = alpha_bbox(&p_cel.rgba, p_cel.width, p_cel.height, 32).map(|(_, y0, _, y1)| (y1 - y0 + 1) as f32).unwrap_or(446.0);
                let base_sc = if p_res.clip_id == "portal_vortex" { (446.0 * 1.24) / bb_h.max(1.0) } else { 1.24 };
                let p_sc = base_sc * s * (1.0 + (t * 6.0).sin() * 0.012);
                let pp = PuppetDeformParams {
                    foot_x: 1545.0 * s, foot_y: 689.5 * s + 0.5 * bb_h * p_sc, scale: p_sc,
                    shadow_opacity: 0.0, scene_luma_scale: 1.0, ambient_strength: 0.0, rim_strength: 0.0, light_wrap_strength: 0.0,
                    ..Default::default()
                };
                render_deformed_cel_puppet(&mut buf, W, H, &p_cel.rgba, p_cel.width, p_cel.height, &pp, None);
            }
        }

        let zoom = if fire1 || fire2 { 1.24 } else if d1 || d2 { 1.18 } else { 1.03 };
        let cx = if fire1 || fire2 || d1 || d2 { 1180.0 } else { 960.0 };
        let shake = if fire1 || fire2 { 11.0 } else if in_crisis { 4.2 } else { 0.25 };
        apply_camera(&buf, &mut final_buf, cx, 575.0, zoom, (f as f32 * 4.7).sin() * shake, (f as f32 * 5.9).cos() * shake);

        let fade_k = if t < 0.5 { (t / 0.5).clamp(0.0, 1.0) } else if t >= total_dur - 2.0 { ((total_dur - t) / 2.0).clamp(0.0, 1.0) } else { 1.0 };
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
    println!("[FINAL TV SYNCED DONE] {OUT_MP4} ({W}x{H}, {n_frames} frames, {total_dur:.2}s @ {FPS}fps, Rick 1.5x, ZERO overlap, ~30% CU!)");
}
