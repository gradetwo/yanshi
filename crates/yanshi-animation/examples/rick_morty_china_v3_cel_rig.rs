//! V3 真·层级骨骼赛璐珞动画成片：《RICK & MORTY: CHINA DIMENSION — FULL RIGGED EDITION》
//! 基于刚刚补齐的 `yanshi_animation::cel_rig` 引擎原语（2-Bone IK 步态/手势 + 6 口型声波唇形同步 +
//! 自然眨眼 + 瞳孔扫视 + 衣摆惯性跟随 + `sample_bg_ambient_rgb` 环境色温融合）
//! + `yanshi-animation` (`419f60f`) `CelLightning`/`CelSparks`/`CelSmoke` + EBU R128 广播响度！

use serde::Deserialize;
use std::collections::HashMap;
use std::f32::consts::{PI, TAU};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use yanshi_animation::{
    analyze_wav_visemes, eval_blink, load_image_rgba, rasterize_cel_fx, render_cel_actor,
    sample_bg_ambient_rgb, ActorEmotion, CelActorState, CelArchetype, CelDrawBuf, CelFxKind,
    CelFxParams, Viseme,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const ASSET_DIR: &str = "/tmp/rm_cel_assets";
const OUT_DIR: &str = "/working_dir/c_83318841ed208d83/artifacts/file_generation/ttl=63d/output";

#[derive(Deserialize)]
struct LineEntry { t0: f32, t1: f32, spk: String }
#[derive(Deserialize)]
struct ShotInfo { start: f32, end: f32, lines: Vec<LineEntry> }
#[derive(Deserialize)]
struct TimelineMeta { total_dur: f32, n_frames: u32, shots: HashMap<String, ShotInfo> }

struct Img { w: u32, h: u32, px: Vec<u8> }
fn load_img(name: &str) -> Img {
    let im = load_image_rgba(&format!("{ASSET_DIR}/{name}")).unwrap_or_else(|e| panic!("load {name}: {e}"));
    Img { w: im.width, h: im.height, px: im.pixels.clone() }
}

fn read_wav_pcm16(path: &str) -> (u32, Vec<i16>) {
    let bytes = std::fs::read(path).expect("read wav");
    let sr = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    // Locate "data" chunk cleanly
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

#[inline] fn lerp(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }
#[inline] fn clamp01(t: f32) -> f32 { t.clamp(0.0, 1.0) }
#[inline] fn smooth(t: f32) -> f32 { let u = clamp01(t); u * u * (3.0 - 2.0 * u) }
#[inline] fn rem_to_u(rem: f32, dur: f32) -> f32 { if rem < dur { 1.0 - rem / dur } else { 0.0 } }

fn composite_cel_fx(dst: &mut [u8], params: &CelFxParams, frame: u32) {
    let mut fx_buf = vec![0u8; (W * H * 4) as usize];
    rasterize_cel_fx(&mut fx_buf, params, frame);
    for i in (0..dst.len()).step_by(4) {
        let sa = fx_buf[i + 3] as f32 / 255.0;
        if sa > 0.004 {
            let inv = 1.0 - sa;
            dst[i] = (fx_buf[i] as f32 * sa + dst[i] as f32 * inv).clamp(0.0, 255.0) as u8;
            dst[i + 1] = (fx_buf[i + 1] as f32 * sa + dst[i + 1] as f32 * inv).clamp(0.0, 255.0) as u8;
            dst[i + 2] = (fx_buf[i + 2] as f32 * sa + dst[i + 2] as f32 * inv).clamp(0.0, 255.0) as u8;
            dst[i + 3] = 255;
        }
    }
}

fn blit_scaled(dst: &mut [u8], src: &Img, cx: f32, by: f32, sx: f32, sy: f32) {
    if sx < 0.03 || sy < 0.03 { return; }
    let dw = (src.w as f32 * sx).round() as i32;
    let dh = (src.h as f32 * sy).round() as i32;
    if dw <= 1 || dh <= 1 { return; }
    let ox = cx.round() as i32 - dw / 2;
    let oy = by.round() as i32 - dh;
    let inv_sx = src.w as f32 / dw as f32;
    let inv_sy = src.h as f32 / dh as f32;
    for y in 0..dh {
        let ty = oy + y;
        if ty < 0 || ty >= H as i32 { continue; }
        let sy_i = ((y as f32 * inv_sy) as u32).min(src.h - 1);
        let rd = (ty as u32 * W * 4) as usize;
        let rs = (sy_i * src.w * 4) as usize;
        for x in 0..dw {
            let tx = ox + x;
            if tx < 0 || tx >= W as i32 { continue; }
            let sx_i = ((x as f32 * inv_sx) as u32).min(src.w - 1);
            let si = rs + (sx_i * 4) as usize;
            let sa = src.px[si + 3] as f32 / 255.0;
            if sa > 0.004 {
                let di = rd + (tx as u32 * 4) as usize;
                let inv = 1.0 - sa;
                dst[di] = (src.px[si] as f32 * sa + dst[di] as f32 * inv).clamp(0.0, 255.0) as u8;
                dst[di + 1] = (src.px[si + 1] as f32 * sa + dst[di + 1] as f32 * inv).clamp(0.0, 255.0) as u8;
                dst[di + 2] = (src.px[si + 2] as f32 * sa + dst[di + 2] as f32 * inv).clamp(0.0, 255.0) as u8;
                dst[di + 3] = 255;
            }
        }
    }
}

fn blit_overlay(dst: &mut [u8], src: &Img) {
    for i in (0..dst.len()).step_by(4) {
        let sa = src.px[i + 3] as f32 / 255.0;
        if sa > 0.004 {
            let inv = 1.0 - sa;
            dst[i] = (src.px[i] as f32 * sa + dst[i] as f32 * inv).clamp(0.0, 255.0) as u8;
            dst[i + 1] = (src.px[i + 1] as f32 * sa + dst[i + 1] as f32 * inv).clamp(0.0, 255.0) as u8;
            dst[i + 2] = (src.px[i + 2] as f32 * sa + dst[i + 2] as f32 * inv).clamp(0.0, 255.0) as u8;
            dst[i + 3] = 255;
        }
    }
}

fn draw_glow_dot(dst: &mut [u8], cx: f32, cy: f32, r: f32, col: [u8; 3], intensity: f32) {
    let ri = r.ceil() as i32;
    let x0 = (cx as i32 - ri).max(0);
    let x1 = (cx as i32 + ri).min(W as i32 - 1);
    let y0 = (cy as i32 - ri).max(0);
    let y1 = (cy as i32 + ri).min(H as i32 - 1);
    let r2 = r * r;
    for y in y0..=y1 {
        let dy = y as f32 - cy;
        let row = (y as u32 * W * 4) as usize;
        for x in x0..=x1 {
            let dx = x as f32 - cx;
            let d2 = dx * dx + dy * dy;
            if d2 < r2 {
                let a = (1.0 - d2 / r2).powf(1.5) * intensity;
                let di = row + (x as u32 * 4) as usize;
                dst[di] = (dst[di] as f32 + col[0] as f32 * a).min(255.0) as u8;
                dst[di + 1] = (dst[di + 1] as f32 + col[1] as f32 * a).min(255.0) as u8;
                dst[di + 2] = (dst[di + 2] as f32 + col[2] as f32 * a).min(255.0) as u8;
            }
        }
    }
}

fn draw_light_streak(dst: &mut [u8], x0: f32, y0: f32, x1: f32, y1: f32, r: f32, col: [u8; 3], intensity: f32) {
    for i in 0..=16 {
        let u = i as f32 / 16.0;
        let fade = (u * PI).sin().max(0.2);
        draw_glow_dot(dst, lerp(x0, x1, u), lerp(y0, y1, u), r * (0.5 + 0.5 * fade), col, intensity * fade);
    }
}

fn apply_camera(src: &[u8], dst: &mut [u8], cx: f32, cy: f32, zoom: f32, sx_sh: f32, sy_sh: f32) {
    if (zoom - 1.0).abs() < 0.002 && sx_sh.abs() < 0.2 && sy_sh.abs() < 0.2 {
        dst.copy_from_slice(src);
        return;
    }
    let hw = W as f32 * 0.5;
    let hh = H as f32 * 0.5;
    let inv_z = 1.0 / zoom;
    for y in 0..H {
        let sy = (((y as f32 - hh - sy_sh) * inv_z + cy).clamp(0.0, (H - 1) as f32)) as u32;
        let rs = (sy * W * 4) as usize;
        let rd = (y * W * 4) as usize;
        for x in 0..W {
            let sx = (((x as f32 - hw - sx_sh) * inv_z + cx).clamp(0.0, (W - 1) as f32)) as u32;
            let si = rs + (sx * 4) as usize;
            let di = rd + (x * 4) as usize;
            dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
}

struct Assets {
    bgs: Vec<Img>,
    ambients: Vec<[f32; 3]>,
    portals: Vec<Img>,
    drone: Img,
    title: Img,
    subs: Vec<Img>,
    locs: Vec<Img>,
}

fn render_frame(f: u32, meta: &TimelineMeta, flat_lines: &[(usize, &LineEntry)], visemes: &[(Viseme, f32)], a: &Assets) -> Vec<u8> {
    let t = f as f32 / FPS as f32;
    let mut shot_id = 6u32;
    let mut sh_start = 0.0f32;
    let mut sh_end = meta.total_dur;
    for sid in 1..=6u32 {
        if let Some(info) = meta.shots.get(&sid.to_string()) {
            if t >= info.start && t < info.end {
                shot_id = sid; sh_start = info.start; sh_end = info.end; break;
            }
        }
    }
    let tl = t - sh_start;
    let rem = sh_end - t;

    let mut active_sub: Option<usize> = None;
    let mut spk = "";
    for (idx, ln) in flat_lines {
        if t >= ln.t0 && t <= ln.t1 { active_sub = Some(*idx); spk = ln.spk.as_str(); break; }
    }
    let (live_viseme, live_energy) = *visemes.get(f as usize).unwrap_or(&(Viseme::Closed, 0.0));
    let bg_idx = match shot_id { 1 | 6 => 0, 2 => 1, 3 => 2, 4 => 3, _ => 4 };
    let amb = a.ambients[bg_idx];
    let mut buf = a.bgs[bg_idx].px.clone();
    let portal_f = ((f / 2) % 4) as usize;

    // Subtle handheld fBm-style organic camera float so NO shot ever feels frozen!
    let drift_x = (t * 0.7).sin() * 4.5 + (t * 1.9).cos() * 2.0;
    let drift_y = (t * 0.9 + 1.2).cos() * 3.5;
    let mut cam_cx = W as f32 * 0.5 + drift_x;
    let mut cam_cy = H as f32 * 0.5 + drift_y;
    let mut zoom = 1.02f32;
    let mut shake_amp = 0.0f32;

    // Simultaneous alive background VFX!
    match shot_id {
        1 | 6 => {
            draw_glow_dot(&mut buf, 805.0, 118.0, 95.0, [255, 242, 178], 0.22 + (t * 17.0).sin() * 0.04);
            for k in 0..6 {
                let by = 485.0 - ((t * 48.0 + k as f32 * 26.0) % 130.0);
                let bx = 95.0 + (t * 3.0 + k as f32 * 1.4).sin() * 18.0 + (k % 2) as f32 * 24.0;
                draw_glow_dot(&mut buf, bx, by, 7.0, [116, 250, 96], 0.65);
            }
        }
        2 => {
            let hsr_u = (tl * 0.55) % 1.0;
            let hx = lerp(-180.0, 860.0, hsr_u);
            let hy = lerp(290.0, 422.0, hsr_u);
            draw_light_streak(&mut buf, hx - 140.0, hy - 22.0, hx + 60.0, hy + 10.0, 14.0, [146, 244, 255], 0.85);
            draw_light_streak(&mut buf, hx - 90.0, hy - 14.0, hx + 45.0, hy + 7.0, 6.0, [255, 255, 255], 0.95);
            for k in 0..14 {
                let wx = 420.0 + (k as f32) * 58.0 + (t * 2.5 + k as f32).sin() * 14.0;
                let wy = 470.0 + ((k * 37) % 120) as f32;
                let col = if k % 3 == 0 { [248, 104, 188] } else if k % 3 == 1 { [98, 232, 252] } else { [255, 224, 118] };
                draw_glow_dot(&mut buf, wx, wy, 14.0, col, 0.28 + 0.14 * (t * 5.0 + k as f32).sin());
            }
        }
        3 => {
            let mu = (tl * 0.32) % 1.0;
            let mx = lerp(1180.0, 960.0, mu);
            let my = lerp(585.0, 408.0, mu);
            draw_light_streak(&mut buf, mx + 95.0, my + 75.0, mx, my, 18.0, [118, 246, 178], 0.80);
            draw_glow_dot(&mut buf, mx, my, 24.0, [255, 252, 214], 0.85);
            if tl > 12.0 {
                let du = clamp01((tl - 12.0) / 3.2);
                blit_scaled(&mut buf, &a.drone, lerp(1160.0, 680.0, smooth(du)), lerp(110.0, 315.0, smooth(du)) + (t * 9.0).sin() * 7.0, 0.95, 0.95);
            }
        }
        4 => {
            for k in 0..12 {
                let lx = 1280.0 - ((t * (55.0 + (k % 3) as f32 * 18.0) + k as f32 * 112.0) % 1360.0);
                let ly = 80.0 + ((t * 32.0 + k as f32 * 73.0) % 560.0) + (t * 4.0 + k as f32).sin() * 14.0;
                draw_glow_dot(&mut buf, lx, ly, 6.5, [142, 218, 96], 0.72);
            }
        }
        _ => {
            for k in 0..28 {
                let u = k as f32 / 27.0;
                let dx = 180.0 + u * 920.0;
                let dy = 148.0 + (u * TAU * 1.4 - tl * 2.8).sin() * 48.0;
                let col = if k > 23 { [255, 224, 96] } else if k % 2 == 0 { [88, 240, 255] } else { [248, 108, 184] };
                draw_glow_dot(&mut buf, dx, dy, if k > 24 { 11.0 } else { 7.5 }, col, 0.92);
            }
            let cu = (tl * 0.28) % 1.0;
            draw_light_streak(&mut buf, lerp(125.0, 485.0, cu), lerp(652.0, 477.0, cu), lerp(225.0, 585.0, cu), lerp(618.0, 443.0, cu), 22.0, [102, 240, 255], 0.65);
        }
    }

    // === TRUE ARTICULATED `yanshi_animation::cel_rig` CHARACTER ACTING! ===
    let mut portal_scale = 0.0f32;
    let mut portal_xy = (1040.0f32, 645.0f32);

    let (rx, mx, r_walk, m_walk, r_em, m_em, r_sc, m_sc) = match shot_id {
        1 => {
            let fire_start = 5.4;
            let ex = clamp01(rem_to_u(rem, 1.6));
            if t >= fire_start {
                portal_scale = smooth((t - fire_start) / 0.45) * 1.05;
                if t < fire_start + 0.65 { shake_amp = 14.0 * (1.0 - (t - fire_start) / 0.65); }
            }
            let re = if t >= fire_start && t < 11.2 { ActorEmotion::Firing } else { ActorEmotion::Neutral };
            let me = if spk == "morty" && t > 15.5 { ActorEmotion::Panic } else { ActorEmotion::Neutral };
            if t > 3.0 && t < 5.2 { zoom = 1.24; cam_cx = 640.0; cam_cy = 345.0; }
            else if spk == "morty" && ex < 0.05 { zoom = 1.38; cam_cx = 400.0; cam_cy = 435.0; }
            (lerp(640.0, 1030.0, smooth(ex)), lerp(370.0, 995.0, smooth(ex)),
             if ex > 0.02 { 1.0 } else { 0.0 }, if ex > 0.02 { 1.0 } else { 0.0 },
             re, me, (1.0 - smooth((ex - 0.65) / 0.35)) * 1.04, (1.0 - smooth((ex - 0.72) / 0.28)) * 1.04)
        }
        2 => {
            let ent = clamp01(tl / 1.9);
            let ext = clamp01(rem_to_u(rem, 1.4));
            if tl < 2.2 { portal_scale = (1.0 - smooth((tl - 1.6) / 0.6)).max(0.0); portal_xy = (155.0, 660.0); }
            else if ext > 0.01 { portal_scale = smooth(ext * 2.0); portal_xy = (1090.0, 660.0); }
            let w = if ent < 0.98 || ext > 0.02 { 1.0 } else { 0.0 };
            let rx = if ext > 0.01 { lerp(690.0, 1080.0, smooth(ext)) } else { lerp(175.0, 690.0, smooth(ent)) };
            let mx = if ext > 0.01 { lerp(415.0, 1050.0, smooth(ext)) } else { lerp(135.0, 415.0, smooth(ent)) };
            if w < 0.1 && spk == "morty" && tl > 3.5 { zoom = 1.32; cam_cx = 450.0; cam_cy = 410.0; }
            else if w < 0.1 && spk == "rick" { zoom = 1.34; cam_cx = 690.0; cam_cy = 370.0; }
            (rx, mx, w, w, ActorEmotion::Happy, ActorEmotion::Excited,
             (if ent < 0.4 { smooth(ent / 0.4) } else { 1.0 - smooth((ext - 0.65) / 0.35) }) * 1.04,
             (if ent < 0.5 { smooth(ent / 0.5) } else { 1.0 - smooth((ext - 0.70) / 0.30) }) * 1.04)
        }
        3 => {
            let ent = clamp01(tl / 1.6);
            let ext = clamp01(rem_to_u(rem, 1.4));
            if tl < 2.0 { portal_scale = (1.0 - smooth((tl - 1.4) / 0.6)).max(0.0); portal_xy = (155.0, 660.0); }
            else if ext > 0.01 { portal_scale = smooth(ext * 2.0); portal_xy = (1090.0, 660.0); }
            let w = if ent < 0.98 || ext > 0.02 { 1.0 } else { 0.0 };
            let spicy = spk == "rick" && tl > 21.0;
            if spk == "morty" && tl > 2.5 { zoom = 1.36; cam_cx = 430.0; cam_cy = 420.0; shake_amp = 4.0; }
            else if spicy { zoom = 1.42; cam_cx = 700.0; cam_cy = 355.0; shake_amp = 8.5; }
            (if ext > 0.01 { lerp(700.0, 1080.0, smooth(ext)) } else { lerp(175.0, 700.0, smooth(ent)) },
             if ext > 0.01 { lerp(415.0, 1050.0, smooth(ext)) } else { lerp(135.0, 415.0, smooth(ent)) },
             w, w, if spicy { ActorEmotion::Spicy } else { ActorEmotion::Excited }, ActorEmotion::Panic,
             (if ent < 0.4 { smooth(ent / 0.4) } else { 1.0 - smooth((ext - 0.65) / 0.35) }) * 1.04,
             (if ent < 0.5 { smooth(ent / 0.5) } else { 1.0 - smooth((ext - 0.70) / 0.30) }) * 1.04)
        }
        4 => {
            let ent = clamp01(tl / 1.6);
            let ext = clamp01(rem_to_u(rem, 1.4));
            if tl < 2.0 { portal_scale = (1.0 - smooth((tl - 1.4) / 0.6)).max(0.0); portal_xy = (1110.0, 650.0); }
            else if ext > 0.01 { portal_scale = smooth(ext * 2.0); portal_xy = (1110.0, 650.0); }
            let w = if ent < 0.98 || ext > 0.02 { 1.0 } else { 0.0 };
            if w < 0.1 {
                let du = clamp01((tl - 2.0) / 12.0);
                zoom = lerp(1.02, 1.24, smooth(du)); cam_cx = lerp(640.0, 490.0, smooth(du)); cam_cy = lerp(360.0, 410.0, smooth(du));
            }
            (if ext > 0.01 { lerp(780.0, 1100.0, smooth(ext)) } else { lerp(1080.0, 780.0, smooth(ent)) },
             if ext > 0.01 { lerp(560.0, 1080.0, smooth(ext)) } else { lerp(1050.0, 560.0, smooth(ent)) },
             w, w, ActorEmotion::Neutral, ActorEmotion::Happy, 1.02, 1.02)
        }
        5 => {
            let ent = clamp01(tl / 1.6);
            let ext = clamp01(rem_to_u(rem, 1.4));
            if tl < 2.0 { portal_scale = (1.0 - smooth((tl - 1.4) / 0.6)).max(0.0); portal_xy = (155.0, 660.0); }
            else if ext > 0.01 { portal_scale = smooth(ext * 2.0); portal_xy = (1090.0, 660.0); }
            let w = if ent < 0.98 || ext > 0.02 { 1.0 } else { 0.0 };
            if w < 0.1 && tl > 4.0 && tl < 11.0 { zoom = 1.24; cam_cx = 560.0; cam_cy = 330.0; }
            (if ext > 0.01 { lerp(730.0, 1080.0, smooth(ext)) } else { lerp(190.0, 730.0, smooth(ent)) },
             if ext > 0.01 { lerp(450.0, 1050.0, smooth(ext)) } else { lerp(150.0, 450.0, smooth(ent)) },
             w, w, ActorEmotion::Happy, ActorEmotion::Excited,
             (if ent < 0.4 { smooth(ent / 0.4) } else { 1.0 - smooth((ext - 0.65) / 0.35) }) * 1.04,
             (if ent < 0.5 { smooth(ent / 0.5) } else { 1.0 - smooth((ext - 0.70) / 0.30) }) * 1.04)
        }
        _ => {
            let ent = clamp01(tl / 1.6);
            let final_fire = rem < 2.2;
            if tl < 2.0 { portal_scale = (1.0 - smooth((tl - 1.4) / 0.6)).max(0.0); portal_xy = (1040.0, 645.0); }
            else if final_fire { portal_scale = smooth((2.2 - rem) / 0.45); portal_xy = (1040.0, 645.0); }
            let w = if ent < 0.98 { 1.0 } else { 0.0 };
            if w < 0.1 && spk == "rick" && !final_fire { zoom = 1.32; cam_cx = 650.0; cam_cy = 355.0; }
            else if w < 0.1 && spk == "morty" && !final_fire { zoom = 1.36; cam_cx = 400.0; cam_cy = 425.0; }
            (lerp(1010.0, 650.0, smooth(ent)), lerp(970.0, 380.0, smooth(ent)), w, w,
             if final_fire { ActorEmotion::Firing } else { ActorEmotion::Neutral }, ActorEmotion::Happy, 1.04, 1.04)
        }
    };

    if portal_scale > 0.02 {
        blit_scaled(&mut buf, &a.portals[portal_f], portal_xy.0, portal_xy.1, portal_scale, portal_scale);
    }

    // Render live articulated `yanshi_animation::cel_rig` characters!
    {
        let mut draw = CelDrawBuf::new(W, H, &mut buf);
        if shot_id == 4 {
            let ms = CelActorState {
                foot_x: 310.0, foot_y: 654.0, scale: 1.02, facing: 1.0,
                emotion: ActorEmotion::Neutral,
                viseme: if spk == "master" { live_viseme } else { Viseme::Closed },
                blink: eval_blink(t, 33), gaze: [0.6, 0.0],
                talk_energy: if spk == "master" { live_energy } else { 0.0 },
                gesture_phase: t * 3.0, time_sec: t, ambient_rgb: amb, ambient_strength: 0.20,
                ..Default::default()
            };
            render_cel_actor(&mut draw, CelArchetype::ShaolinMaster, &ms);
        }
        let r_gaze = if spk == "morty" { [-0.7, 0.2] } else if portal_scale > 0.3 { [0.8, 0.0] } else { [-0.2, 0.0] };
        let m_gaze = if shot_id == 5 || shot_id == 2 { [0.5, -0.6] } else if spk == "rick" { [0.7, -0.2] } else { [0.0, 0.0] };

        if r_sc > 0.05 {
            let rs = CelActorState {
                foot_x: rx, foot_y: 660.0, scale: r_sc, facing: if shot_id == 4 && r_walk < 0.1 { -1.0 } else { 1.0 },
                walk_phase: t * 8.5, walk_blend: r_walk, emotion: r_em,
                viseme: if spk == "rick" { live_viseme } else { Viseme::Closed },
                blink: eval_blink(t, 11), gaze: r_gaze,
                talk_energy: if spk == "rick" { live_energy } else { 0.0 },
                gesture_phase: t * 4.2, time_sec: t, ambient_rgb: amb, ambient_strength: 0.22,
            };
            render_cel_actor(&mut draw, CelArchetype::SciFiGrandpa, &rs);
        }
        if m_sc > 0.05 {
            let ms = CelActorState {
                foot_x: mx, foot_y: 668.0, scale: m_sc, facing: if shot_id == 4 && m_walk < 0.1 { -1.0 } else { 1.0 },
                walk_phase: t * 9.5 + 1.2, walk_blend: m_walk, emotion: m_em,
                viseme: if spk == "morty" { live_viseme } else { Viseme::Closed },
                blink: eval_blink(t, 27), gaze: m_gaze,
                talk_energy: if spk == "morty" { live_energy } else { 0.0 },
                gesture_phase: t * 4.8, time_sec: t, ambient_rgb: amb, ambient_strength: 0.22,
            };
            render_cel_actor(&mut draw, CelArchetype::AnxiousTeen, &ms);
        }
    }

    // `yanshi-animation` CelFx!
    if portal_scale > 0.35 && ((shot_id == 1 && t > 5.4 && t < 6.4) || rem < 1.1 || (shot_id > 1 && tl < 0.9)) {
        let fx = CelFxParams {
            canvas_w: W, canvas_h: H, kind: CelFxKind::CelLightning, start_frame: 0, duration_frames: 24,
            origin_uv: [portal_xy.0 / W as f32, (portal_xy.1 - 150.0) / H as f32], scale: 0.72,
            lit_color: [116, 248, 96, 245], shade_color: [34, 152, 48, 220], outline_color: [20, 24, 22, 240],
            seed: 419 + shot_id as u64, count: 10,
        };
        composite_cel_fx(&mut buf, &fx, f % 24);
    }
    if shot_id == 3 && spk == "rick" && tl > 21.0 {
        let fx = CelFxParams {
            canvas_w: W, canvas_h: H, kind: CelFxKind::CelSmoke, start_frame: 0, duration_frames: 24,
            origin_uv: [0.55, 0.32], scale: 0.52,
            lit_color: [252, 244, 240, 215], shade_color: [224, 152, 146, 190], outline_color: [32, 26, 28, 220],
            seed: 808, count: 10,
        };
        composite_cel_fx(&mut buf, &fx, f % 24);
    }

    let mut final_buf = vec![0u8; (W * H * 4) as usize];
    apply_camera(&buf, &mut final_buf, cam_cx, cam_cy, zoom, (f as f32 * 3.1).sin() * shake_amp, (f as f32 * 4.3).cos() * shake_amp);
    blit_overlay(&mut final_buf, &a.locs[(shot_id - 1) as usize]);
    if t < 1.9 { blit_overlay(&mut final_buf, &a.title); }
    if let Some(sub_i) = active_sub { blit_overlay(&mut final_buf, &a.subs[sub_i]); }
    final_buf
}

fn main() {
    let raw = std::fs::read_to_string(format!("{ASSET_DIR}/timeline.json")).expect("read timeline");
    let meta: TimelineMeta = serde_json::from_str(&raw).expect("parse timeline");
    let wav_in = format!("{ASSET_DIR}/master_rm_tts.wav");
    let (sr, pcm) = read_wav_pcm16(&wav_in);
    let visemes = analyze_wav_visemes(&pcm, sr, FPS);
    println!("[cel_rig] Analyzed {} frames of 6-viseme Preston Blair lip-sync from {} Hz WAV!", visemes.len(), sr);

    let mut flat_lines: Vec<(usize, &LineEntry)> = Vec::new();
    let mut idx = 0usize;
    for sid in 1..=6u32 {
        if let Some(sh) = meta.shots.get(&sid.to_string()) {
            for ln in &sh.lines { flat_lines.push((idx, ln)); idx += 1; }
        }
    }

    let bgs = vec![load_img("bg_garage.png"), load_img("bg_shanghai.png"), load_img("bg_chongqing.png"), load_img("bg_shaolin.png"), load_img("bg_shenzhen.png")];
    let ambients: Vec<[f32; 3]> = bgs.iter().map(|b| { let (amb, _) = sample_bg_ambient_rgb(&b.px, b.w as u32, b.h as u32); [amb[0] as f32 / 255.0, amb[1] as f32 / 255.0, amb[2] as f32 / 255.0] }).collect();
    let assets = Assets {
        bgs, ambients,
        portals: (0..4).map(|k| load_img(&format!("portal_{k}.png"))).collect(),
        drone: load_img("drone.png"),
        title: load_img("title_rm.png"),
        subs: (0..flat_lines.len()).map(|i| load_img(&format!("sub_{i}.png"))).collect(),
        locs: (1..=6).map(|i| load_img(&format!("loc_{i}.png"))).collect(),
    };

    let out_mp4 = PathBuf::from(format!("{OUT_DIR}/rick_morty_china_v3_cel_rig.mp4"));
    let mut ff = Command::new("ffmpeg")
        .args([
            "-y", "-f", "rawvideo", "-pix_fmt", "rgba",
            "-s", &format!("{W}x{H}"), "-r", &FPS.to_string(), "-i", "-",
            "-i", &wav_in,
            "-af", "loudnorm=I=-16:TP=-1.5:LRA=11",
            "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "19", "-preset", "medium",
            "-c:a", "aac", "-b:a", "192k", "-shortest", "-movflags", "+faststart",
            out_mp4.to_str().unwrap(),
        ])
        .stdin(Stdio::piped()).stderr(Stdio::null()).spawn().expect("spawn ffmpeg");
    let mut stdin = ff.stdin.take().unwrap();

    let mut qa_targets: Vec<u32> = Vec::new();
    for sid in 1..=6u32 {
        if let Some(sh) = meta.shots.get(&sid.to_string()) {
            let pick_t = match sid {
                1 => sh.start + 6.0, 2 => sh.start + 1.0, 3 => sh.start + 22.5,
                4 => sh.start + 6.5, 5 => sh.start + 7.5, _ => sh.end - 4.5,
            };
            qa_targets.push((pick_t.clamp(sh.start, sh.end - 0.1) * FPS as f32) as u32);
        }
    }
    let mut qa_snaps: Vec<(u32, Vec<u8>)> = Vec::new();

    let mut f0 = 0u32;
    let total_f = meta.n_frames;
    while f0 < total_f {
        let f1 = (f0 + 16).min(total_f);
        let mid = f0 + (f1 - f0) / 2;
        let (left, right) = std::thread::scope(|s| {
            let h1 = s.spawn(|| (f0..mid).map(|f| (f, render_frame(f, &meta, &flat_lines, &visemes, &assets))).collect::<Vec<_>>());
            let h2 = s.spawn(|| (mid..f1).map(|f| (f, render_frame(f, &meta, &flat_lines, &visemes, &assets))).collect::<Vec<_>>());
            (h1.join().unwrap(), h2.join().unwrap())
        });
        for (f, buf) in left.into_iter().chain(right.into_iter()) {
            if qa_targets.contains(&f) { qa_snaps.push((f, buf.clone())); }
            stdin.write_all(&buf).unwrap();
        }
        f0 = f1;
        if f0 % 600 == 0 || f0 == total_f {
            println!("  [v3-cel-rig] {f0}/{total_f} frames ({:.0}%)", f0 as f32 * 100.0 / total_f as f32);
        }
    }

    drop(stdin);
    assert!(ff.wait().unwrap().success());
    println!("[MP4 DONE] {} ({}x{}, {} frames, {:.2}s)", out_mp4.display(), W, H, total_f, meta.total_dur);

    let qa_dir = "/tmp/rm_v3_cel_rig_qa";
    let _ = std::fs::remove_dir_all(qa_dir);
    let _ = std::fs::create_dir_all(qa_dir);
    for (i, (_, rgba)) in qa_snaps.iter().enumerate() {
        let png = yanshi_render::png::encode_png(W, H, rgba).expect("encode");
        std::fs::write(format!("{qa_dir}/s_{i}.png"), png).expect("write");
    }
}
