//! V8 真·Toon Boom 部件级活体木偶 + 4轨电影声景 1080p 24fps 成片：
//! 《RICK & MORTY: CHINA DIMENSION — LIVING RIG & CINEMA AUDIO 1080p》
//!
//! 彻底告别“纸片人”：
//! 1. **Toon Boom 级 `ModularCutoutRig`（活体部件骨骼木偶）**：
//!    - 7 套像素锁死锚点 2K 手绘头部替换层（闭口 / 窄齿 E-I / 半张 A / 大张喊叫 / 圆口 O / 闭眼自然眨眼 / 得意笑），
//!      由 24 kHz 英文原声 WAV 逐帧驱动 + 提前 1 帧唇形预判，彻底实现**每一音节精准对口型 + 每 3 秒自然眨眼**！
//!    - 头部独立点头歪头、2K 手绘躯干自然呼吸前倾、2-Bone IK 后臂（躯干后遮挡）+ 前臂（躯干前手势/举传送枪）+ 双腿迈步**全部并发独立运动**！
//! 2. **真美剧多机位正反打（Shot-Reverse-Shot MCU）+ 9 大场景切镜 + 8 位活生生的中国群演与熊猫**：
//!    对话时自动切入带背景景深虚化（`apply_box_dof_blur`）的活体木偶中近景特写，行动高潮切入高铁车厢/重庆火锅店/少林4人功夫/成都大熊猫/深圳无人车座舱！
//! 3. **4 轨电影级声音设计（`master_rm_cinema_mix.wav`）**：
//!    英文三声线对白（侧链闪避 -6 dB）+ 分场景环境底噪（车库电流/外滩风声与高铁呼啸/火锅沸腾/少林钟声/深圳无人车电音）+ 脚步与传送门拟音 + 赛博五声配乐 + EBU R128 广播响度！

use serde::Deserialize;
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use yanshi_animation::{
    analyze_wav_visemes, apply_box_dof_blur, apply_cinema_grade, eval_blink, load_image_rgba,
    rasterize_cel_fx, render_deformed_cel_puppet, render_modular_cutout_rig,
    sample_bg_ambient_rgb, ActorEmotion, CelDrawBuf, CelFxKind, CelFxParams, ModularCutoutRig,
    ModularRigState, PuppetDeformParams, Viseme,
};

const W: u32 = 1920;
const H: u32 = 1080;
const FPS: u32 = 24;
const ASSET_DIR: &str = "/tmp/rm_v8_living_assets";
const OUT_DIR: &str = "/working_dir/c_83318841ed208d83/artifacts/file_generation/ttl=63d/output";

#[derive(Deserialize)]
struct LineEntry {
    t0: f32,
    t1: f32,
    spk: String,
}
#[derive(Deserialize)]
struct ShotInfo {
    start: f32,
    end: f32,
    lines: Vec<LineEntry>,
}
#[derive(Deserialize)]
struct TimelineMeta {
    total_dur: f32,
    n_frames: u32,
    shots: HashMap<String, ShotInfo>,
}

struct Img {
    w: u32,
    h: u32,
    px: Vec<u8>,
}

fn load_img(name: &str) -> Img {
    let im = load_image_rgba(&format!("{ASSET_DIR}/{name}"))
        .unwrap_or_else(|e| panic!("load {name}: {e}"));
    Img {
        w: im.width,
        h: im.height,
        px: im.pixels.clone(),
    }
}

fn load_rig(prefix: &str, is_rick: bool) -> ModularCutoutRig {
    let heads = (0..7)
        .map(|k| {
            let im = load_img(&format!("{prefix}_head_{k}.png"));
            (im.px, im.w, im.h)
        })
        .collect();
    let t = load_img(if is_rick { "rick_body_smug.png" } else { "morty_body_nervous.png" });
    ModularCutoutRig {
        heads,
        torso: (t.px, t.w, t.h),
        is_rick,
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

fn blit_sprite_scaled(dst: &mut [u8], src: &Img, cx: f32, cy: f32, scale: f32, alpha_mul: f32) {
    if scale <= 0.01 || alpha_mul <= 0.01 {
        return;
    }
    let nw = (src.w as f32 * scale).round() as i32;
    let nh = (src.h as f32 * scale).round() as i32;
    let x0 = (cx - nw as f32 * 0.5).round() as i32;
    let y0 = (cy - nh as f32 * 0.5).round() as i32;
    let dx0 = x0.max(0);
    let dy0 = y0.max(0);
    let dx1 = (x0 + nw).min(W as i32);
    let dy1 = (y0 + nh).min(H as i32);
    let inv_s = 1.0 / scale;
    for y in dy0..dy1 {
        let sy = (((y - y0) as f32) * inv_s).clamp(0.0, (src.h - 1) as f32) as u32;
        for x in dx0..dx1 {
            let sx = (((x - x0) as f32) * inv_s).clamp(0.0, (src.w - 1) as f32) as u32;
            let si = ((sy * src.w + sx) * 4) as usize;
            let a = (src.px[si + 3] as f32 / 255.0) * alpha_mul;
            if a <= 0.005 {
                continue;
            }
            let di = ((y as u32 * W + x as u32) * 4) as usize;
            let inv_a = 1.0 - a;
            dst[di] = (src.px[si] as f32 * a + dst[di] as f32 * inv_a) as u8;
            dst[di + 1] = (src.px[si + 1] as f32 * a + dst[di + 1] as f32 * inv_a) as u8;
            dst[di + 2] = (src.px[si + 2] as f32 * a + dst[di + 2] as f32 * inv_a) as u8;
        }
    }
}

fn blit_overlay(dst: &mut [u8], ov: &Img) {
    let mw = ov.w.min(W);
    let mh = ov.h.min(H);
    for y in 0..mh {
        for x in 0..mw {
            let si = ((y * ov.w + x) * 4) as usize;
            let a = ov.px[si + 3] as f32 / 255.0;
            if a <= 0.005 {
                continue;
            }
            let di = ((y * W + x) * 4) as usize;
            let inv_a = 1.0 - a;
            dst[di] = (ov.px[si] as f32 * a + dst[di] as f32 * inv_a) as u8;
            dst[di + 1] = (ov.px[si + 1] as f32 * a + dst[di + 1] as f32 * inv_a) as u8;
            dst[di + 2] = (ov.px[si + 2] as f32 * a + dst[di + 2] as f32 * inv_a) as u8;
        }
    }
}

fn alpha_over_full(dst: &mut [u8], src: &[u8]) {
    for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        let a = s[3] as f32 / 255.0;
        if a <= 0.004 {
            continue;
        }
        let inv = 1.0 - a;
        d[0] = (s[0] as f32 * a + d[0] as f32 * inv) as u8;
        d[1] = (s[1] as f32 * a + d[1] as f32 * inv) as u8;
        d[2] = (s[2] as f32 * a + d[2] as f32 * inv) as u8;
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

struct Assets {
    bgs: Vec<Img>,
    bgs_blur: Vec<Img>,
    fg_hotpot: Img,
    fg_robotaxi: Img,
    fg_hsr: Img,
    ambients: Vec<[f32; 3]>,
    rick_rig: ModularCutoutRig,
    morty_rig: ModularCutoutRig,
    // Specialty cutaway action cels:
    rick_hotpot: Img,
    rick_kungfu: Img,
    rick_seated: Img,
    rick_highfive: Img,
    morty_dumpling: Img,
    morty_crane: Img,
    morty_panda: Img,
    morty_highfive: Img,
    master_acts: Vec<Img>,
    npcs: Vec<Img>,
    portals: Vec<Img>,
    drone: Img,
    title: Img,
    locs: Vec<Img>,
    subs: Vec<Img>,
}

fn draw_npc(
    buf: &mut [u8],
    npc: &Img,
    x: f32,
    y: f32,
    sc: f32,
    flip: bool,
    t: f32,
    seed: f32,
    hop_px: f32,
    sway_amp: f32,
    amb: [f32; 3],
    rim_rgb: [u8; 3],
    rim_dir: f32,
    rim_str: f32,
) {
    let hop = (t * 4.2 + seed).sin().abs() * hop_px;
    let p = PuppetDeformParams {
        foot_x: x + (t * 1.4 + seed).sin() * (sway_amp * 140.0),
        foot_y: y - hop,
        scale: sc,
        flip_x: flip,
        breathe: (t * 3.0 + seed).sin() * 0.016,
        squash_y: (t * 6.0 + seed).sin().abs() * (sway_amp * 0.28),
        torso_lean: (t * 2.6 + seed).sin() * sway_amp,
        head_tilt: (t * 4.4 + seed).cos() * (sway_amp * 1.15),
        walk_phase: t * 5.0 + seed,
        walk_blend: if hop_px > 4.0 { 0.45 } else { 0.12 },
        ambient_rgb: amb,
        ambient_strength: 0.22,
        rim_rgb,
        rim_dir_x: rim_dir,
        rim_strength: rim_str * 0.85,
        flush_strength: 0.0,
        ..Default::default()
        shadow_opacity: 0.42,
    };
    render_deformed_cel_puppet(buf, W, H, &npc.px, npc.w, npc.h, &p, None);
}

fn render_shot_scene(
    shot_id: u32,
    f: u32,
    t: f32,
    st_t: f32,
    active_spk: &str,
    viseme: Viseme,
    talk_energy: f32,
    a: &Assets,
) -> Vec<u8> {
    let (bg_idx, is_cutaway) = match shot_id {
        1 | 6 => (0, false),
        2 => if st_t >= 12.0 && st_t < 19.5 { (5, true) } else { (1, false) },
        3 => if st_t >= 8.2 && st_t < 19.0 { (6, true) } else { (2, false) },
        4 => if st_t >= 13.0 { (7, true) } else { (3, false) },
        5 => if st_t < 10.5 { (8, true) } else { (4, false) },
        _ => (0, false),
    };

    let is_mcu = !is_cutaway && (active_spk == "rick" || active_spk == "morty") && ((st_t % 8.5) >= 3.2 && (st_t % 8.5) < 7.2);
    let mut buf = if is_mcu { a.bgs_blur[bg_idx].px.clone() } else { a.bgs[bg_idx].px.clone() };
    let amb = a.ambients[bg_idx];

    // Dynamic environmental animation per location
    {
        let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
        match bg_idx {
            0 => {
                for k in 0..18 {
                    let x0 = 248.0 + k as f32 * 5.2;
                    let y0 = 665.0 + (t * 9.0 + k as f32 * 0.7).sin() * 14.0;
                    let y1 = 665.0 + (t * 9.0 + (k + 1) as f32 * 0.7).sin() * 14.0;
                    cb.fill_capsule([x0, y0], [x0 + 5.2, y1], 1.8, [92, 255, 138, 220], None);
                }
                if shot_id == 1 {
                    let p_open = ((st_t - 6.0) / 1.4).clamp(0.0, 1.0);
                    if p_open > 0.01 {
                        let sc = p_open * (1.30 + (t * 6.0).sin() * 0.05);
                        blit_sprite_scaled(cb.px, &a.portals[((f / 2) % 4) as usize], 1555.0, 565.0, sc, 0.96);
                    }
                }
            }
            1 => {
                for k in 0..24 {
                    let rx = 180.0 + (k as f32 * 76.0) + (t * 2.4 + k as f32).sin() * 24.0;
                    let ry = 805.0 + (k % 5) as f32 * 26.0;
                    let col = if k % 2 == 0 { [255, 90, 210, 88] } else { [70, 235, 255, 88] };
                    cb.fill_capsule([rx - 32.0, ry], [rx + 32.0, ry], 3.2, col, None);
                }
                let hsr_u = ((t * 0.45) % 1.3) - 0.15;
                if hsr_u > 0.0 && hsr_u < 1.0 {
                    let hx = 1920.0 * hsr_u;
                    let hy = 655.0 - hsr_u * 26.0;
                    cb.fill_capsule([hx - 210.0, hy + 4.0], [hx + 90.0, hy], 7.0, [255, 245, 200, 220], None);
                }
                let p_fade = (1.0 - (st_t / 5.5)).clamp(0.0, 1.0);
                if p_fade > 0.01 {
                    blit_sprite_scaled(cb.px, &a.portals[((f / 2) % 4) as usize], 210.0, 585.0, 1.15 * p_fade, 0.9 * p_fade);
                }
            }
            5 => {
                for k in 0..8 {
                    let sx = (1920.0 - ((t * 1400.0 + k as f32 * 320.0) % 2100.0)).clamp(20.0, 1880.0);
                    let sy = 360.0 + (k % 4) as f32 * 52.0;
                    let col = if k % 2 == 0 { [80, 245, 255, 130] } else { [255, 90, 220, 130] };
                    cb.fill_capsule([sx - 110.0, sy], [sx + 110.0, sy], 4.5, col, None);
                }
            }
            2 => {
                let tr_u = (t * 0.16) % 1.0;
                let tx = 1480.0 + (1.0 - tr_u) * 420.0;
                let ty = 740.0 - tr_u * 210.0;
                cb.fill_capsule([tx - 65.0, ty + 28.0], [tx + 65.0, ty - 28.0], 16.0, [235, 240, 248, 235], Some(([22, 24, 28, 255], 3.0)));
                let dx = 1580.0 - (st_t * 42.0).min(620.0) + (t * 2.6).sin() * 26.0;
                let dy = 235.0 + (t * 4.2).cos() * 18.0;
                blit_sprite_scaled(cb.px, &a.drone, dx, dy, 1.08, 1.0);
            }
            6 => {
                for k in 0..10 {
                    let phase = (t * 0.45 + k as f32 * 0.21) % 1.0;
                    let sx = 760.0 + (k % 5) as f32 * 95.0 + (t * 2.5 + k as f32).sin() * 18.0;
                    let sy = 760.0 - phase * 260.0;
                    cb.fill_ellipse(sx, sy, 28.0, 20.0, [255, 232, 214, ((1.0 - phase) * 85.0) as u8], None);
                }
            }
            3 | 7 => {
                for k in 0..16 {
                    let phase = (t * 0.09 + k as f32 * 0.17) % 1.0;
                    let px = 220.0 + k as f32 * 100.0 + (t * 1.1 + k as f32).sin() * 30.0;
                    let py = 180.0 + phase * 620.0;
                    cb.fill_ellipse(px, py, 6.0, 6.0, [255, 236, 152, (phase * (1.0 - phase) * 400.0) as u8], None);
                }
                let sway = (t * 2.1).sin() * 26.0;
                for leaf in 0..4 {
                    let bx = 1780.0 + leaf as f32 * 35.0;
                    let by = 40.0 + leaf as f32 * 55.0;
                    cb.fill_capsule([bx, by], [bx - 160.0 + sway, by + 65.0 + sway * 0.3], 14.0, [34, 92, 44, 170], Some(([18, 42, 22, 180], 2.0)));
                }
            }
            4 => {
                for i in 0..42 {
                    let u = i as f32 / 42.0;
                    let dx = 160.0 + u * 1600.0;
                    let dy = 215.0 + (u * 8.5 - t * 3.8).sin() * 78.0 + (u * 3.0 + t).cos() * 18.0;
                    let r = 10.5 - (u - 0.5).abs() * 6.5;
                    let col = if i % 3 == 0 { [56, 245, 255, 235] } else if i % 3 == 1 { [255, 82, 228, 225] } else { [255, 234, 92, 235] };
                    cb.fill_ellipse(dx, dy, r * 1.8, r * 1.8, [col[0], col[1], col[2], 65], None);
                    cb.fill_ellipse(dx, dy, r, r, col, None);
                }
            }
            8 => {
                let pulse = 0.55 + 0.45 * (t * 5.0).sin();
                cb.fill_ellipse(635.0, 565.0, 125.0, 125.0, [48, 240, 255, (pulse * 52.0) as u8], None);
            }
            _ => {}
        }
    }

    let (rim_rgb, rim_dir_x, rim_str) = match bg_idx {
        0 => ([88, 255, 112], 1.0, if shot_id == 1 && st_t > 6.0 { 0.68 } else { 0.28 }),
        1 | 5 => ([78, 238, 255], -1.0, 0.52),
        2 | 6 => ([255, 148, 62], -1.0, 0.58),
        3 | 7 => ([255, 228, 138], 1.0, 0.38),
        _ => ([72, 235, 255], 1.0, 0.56),
    };

    // Live Chinese NPCs & Pandas (only drawn in sharp establishing/cutaway shots, NEVER pasted sharply on blurred MCU BG!)
    if !is_mcu {
        match bg_idx {
            1 => {
                // Shanghai Bund: uncle swaying offering dumplings, fan bouncing & waving, auntie swaying w/ boba!
                draw_npc(&mut buf, &a.npcs[0], 250.0, 960.0, 0.84, false, t, 0.4, 3.0, 0.032, amb, rim_rgb, 1.0, rim_str);
                draw_npc(&mut buf, &a.npcs[1], 1640.0, 955.0, 0.82, true, t, 1.7, 22.0, 0.055, amb, rim_rgb, -1.0, rim_str);
                draw_npc(&mut buf, &a.npcs[3], 1455.0, 945.0, 0.80, true, t, 3.1, 6.0, 0.035, amb, rim_rgb, -1.0, rim_str);
            }
            2 => draw_npc(&mut buf, &a.npcs[1], 240.0, 965.0, 0.82, false, t, 2.2, 20.0, 0.052, amb, rim_rgb, 1.0, rim_str),
            6 => draw_npc(&mut buf, &a.npcs[2], 1680.0, 995.0, 0.90, true, t, 1.1, 10.0, 0.045, amb, rim_rgb, -1.0, rim_str),
            3 => draw_npc(&mut buf, &a.npcs[5], 1630.0, 960.0, 0.86, true, t, 0.8, 42.0, 0.065, amb, rim_rgb, -1.0, rim_str),
            7 => {
                // Chengdu Panda Sanctuary: munching panda actively chewing on left bank, baby panda rocking/waving on right bank!
                draw_npc(&mut buf, &a.npcs[6], 255.0, 970.0, 0.96, false, t, 0.5, 4.0, 0.050, amb, rim_rgb, 1.0, rim_str);
                draw_npc(&mut buf, &a.npcs[7], 1665.0, 975.0, 0.92, true, t, 2.4, 14.0, 0.075, amb, rim_rgb, -1.0, rim_str);
            }
            4 => {
                draw_npc(&mut buf, &a.npcs[4], 255.0, 960.0, 0.84, false, t, 1.3, 12.0, 0.042, amb, rim_rgb, 1.0, rim_str);
                draw_npc(&mut buf, &a.npcs[1], 1665.0, 958.0, 0.82, true, t, 3.6, 24.0, 0.058, amb, rim_rgb, -1.0, rim_str);
            }
            _ => {}
        }
    }

    // Shaolin Master in Courtyard (bg_idx == 3)
    if bg_idx == 3 {
        let ma_idx = ((st_t / 3.0) as usize).min(a.master_acts.len() - 1);
        let ma_img = &a.master_acts[ma_idx];
        let ma_talk = if active_spk == "master" { talk_energy } else { 0.0 };
        let mp = PuppetDeformParams {
            foot_x: 420.0, foot_y: 970.0, scale: 1.03,
            breathe: (t * 2.2).sin() * 0.014,
            squash_y: ma_talk * (t * 14.0).sin().abs() * 0.02,
            head_tilt: ma_talk * (t * 5.2).sin() * 0.045,
            ambient_rgb: amb, ambient_strength: 0.16,
            rim_rgb, rim_dir_x: 1.0, rim_strength: rim_str,
            ..Default::default()
            ..Default::default()
        };
        render_deformed_cel_puppet(&mut buf, W, H, &ma_img.px, ma_img.w, ma_img.h, &mp, None);
    }

    // CORE V8 UPGRADE: Use TRUE Toon Boom `render_modular_cutout_rig` (live 6-viseme mouth + blink + 2-Bone IK arms/legs)
    // for ALL main talking/walking/acting scenes, and specialty 2K cutaway cels ONLY for seated/hotpot/kungfu/highfive!
    let mut focus_x = W as f32 * 0.5;
    let mut focus_y = H as f32 * 0.48;

    let use_specialty_cutaway = matches!(bg_idx, 6 | 7)
        || (bg_idx == 3 && st_t >= 5.5 && st_t < 11.5)
        || (bg_idx == 4 && st_t >= 17.5);

    if use_specialty_cutaway {
        let (r_img, m_img, rx, ry, mx, my, sc) = match bg_idx {
            6 => (&a.rick_hotpot, &a.morty_dumpling, 1140.0, 995.0, 620.0, 975.0, 1.02),
            3 => (&a.rick_kungfu, &a.morty_crane, 1260.0, 975.0, 880.0, 972.0, 1.05),
            7 => (&a.rick_seated, &a.morty_panda, 1340.0, 1045.0, 760.0, 1040.0, 1.02),
            _ => (&a.rick_highfive, &a.morty_highfive, 1180.0, 980.0, 760.0, 975.0, 1.05),
        };
        let r_talk = if active_spk == "rick" { talk_energy } else { 0.0 };
        let m_talk = if active_spk == "morty" { talk_energy } else { 0.0 };
        let mp = PuppetDeformParams {
            foot_x: mx, foot_y: my, scale: sc,
            breathe: (t * 2.8).sin() * 0.015,
            squash_y: m_talk * (t * 17.0).sin().abs() * 0.026,
            head_tilt: m_talk * (t * 7.0).sin() * 0.055,
            ambient_rgb: amb, ambient_strength: 0.16,
            rim_rgb, rim_dir_x, rim_strength: rim_str,
            ..Default::default()
            shadow_opacity: if bg_idx == 5 || bg_idx == 8 { 0.22 } else { 0.44 },
            ..Default::default()
        };
        let rp = PuppetDeformParams {
            foot_x: rx, foot_y: ry, scale: sc,
            breathe: (t * 2.4).sin() * 0.014,
            squash_y: r_talk * (t * 16.0).sin().abs() * 0.024,
            head_tilt: r_talk * (t * 6.5).sin() * 0.05,
            ambient_rgb: amb, ambient_strength: 0.16,
            rim_rgb, rim_dir_x, rim_strength: rim_str,
            ..Default::default()
            shadow_opacity: if bg_idx == 5 || bg_idx == 8 { 0.22 } else { 0.45 },
            ..Default::default()
        };
        render_deformed_cel_puppet(&mut buf, W, H, &m_img.px, m_img.w, m_img.h, &mp, None);
        render_deformed_cel_puppet(&mut buf, W, H, &r_img.px, r_img.w, r_img.h, &rp, None);
    } else {
        // TRUE LIVING TOON BOOM MODULAR CUTOUT RIGS!!
        let walk_in = (st_t / 3.2).clamp(0.0, 1.0);
        let wb = if st_t < 3.2 && shot_id <= 5 { 1.0 } else { 0.0 };
        let (rx, mx, foot_y_base, rig_sc_mul) = if bg_idx == 5 {
            (1360.0, 1160.0, 1055.0, 0.96) // Standing cleanly in 350 km/h HSR center aisle!
        } else if bg_idx == 8 {
            (1120.0, 810.0, 1055.0, 0.98)  // Seated in Robotaxi back seat leaning between front headrests!
        } else {
            let (rx0, mx0) = match shot_id {
                1 => (620.0 + walk_in * 440.0, 320.0 + walk_in * 300.0),
                2 => (480.0 + walk_in * 580.0, 320.0 + walk_in * 360.0),
                3 => (820.0 + walk_in * 360.0, 420.0 + walk_in * 240.0),
                4 => (1080.0 + walk_in * 200.0, 740.0 + walk_in * 140.0),
                5 => (980.0 + ((st_t - 10.5).max(0.0) / 3.5).clamp(0.0, 1.0) * 260.0, 620.0 + ((st_t - 10.5).max(0.0) / 3.5).clamp(0.0, 1.0) * 200.0),
                _ => (1240.0, 700.0),
            };
            (rx0, mx0, 976.0, 1.0)
        };
        let r_talk = if active_spk == "rick" { talk_energy } else { 0.0 };
        let m_talk = if active_spk == "morty" { talk_energy } else { 0.0 };
        let r_vis = if active_spk == "rick" { viseme } else { Viseme::Closed };
        let m_vis = if active_spk == "morty" { viseme } else { Viseme::Closed };

        let r_emo = if shot_id == 1 && st_t > 6.0 {
            ActorEmotion::Firing
        } else if shot_id == 3 && st_t > 5.0 {
            ActorEmotion::Spicy
        } else if shot_id == 5 || shot_id == 6 {
            ActorEmotion::Excited
        } else {
            ActorEmotion::Neutral
        };
        let m_emo = if (shot_id == 1 && st_t > 6.2) || (shot_id == 3 && st_t > 4.5) {
            ActorEmotion::Panic
        } else if shot_id == 2 || shot_id == 5 {
            ActorEmotion::Excited
        } else {
            ActorEmotion::Neutral
        };

        let m_state = ModularRigState {
            foot_x: mx,
            foot_y: foot_y_base,
            scale: 0.92 * rig_sc_mul,
            facing: 1.0,
            time_sec: t,
            walk_phase: t * 8.2,
            walk_blend: wb,
            viseme: m_vis,
            talk_energy: m_talk,
            blink: eval_blink(t, 29),
            emotion: m_emo,
            gesture_phase: t * 3.1,
            head_nod: (t * 2.2).sin() * 0.03,
            ambient_rgb: amb,
            ambient_strength: 0.16,
            rim_rgb,
            rim_dir_x,
            rim_strength: rim_str,
            ..Default::default()
        };
        let r_state = ModularRigState {
            foot_x: rx,
            foot_y: foot_y_base + 3.0,
            scale: 0.94 * rig_sc_mul,
            facing: if shot_id == 1 && st_t > 6.0 { 1.0 } else { -1.0 },
            time_sec: t,
            walk_phase: t * 7.6 + 0.9,
            walk_blend: wb,
            viseme: r_vis,
            talk_energy: r_talk,
            blink: eval_blink(t, 11),
            emotion: r_emo,
            gesture_phase: t * 2.8,
            head_nod: (t * 1.9).cos() * 0.025,
            ambient_rgb: amb,
            ambient_strength: 0.16,
            rim_rgb,
            rim_dir_x,
            rim_strength: rim_str,
            ..Default::default()
        };
        render_modular_cutout_rig(&mut buf, W, H, &a.morty_rig, &m_state);
        render_modular_cutout_rig(&mut buf, W, H, &a.rick_rig, &r_state);

        if active_spk == "rick" {
            focus_x = rx;
            focus_y = 430.0;
        } else if active_spk == "morty" {
            focus_x = mx;
            focus_y = 510.0;
        }
    }

    // Real foreground occlusion layers so characters genuinely sit BEHIND tables & vehicle seats!
    if bg_idx == 6 {
        blit_overlay(&mut buf, &a.fg_hotpot);
    } else if bg_idx == 8 {
        blit_overlay(&mut buf, &a.fg_robotaxi);
    } else if bg_idx == 5 {
        blit_overlay(&mut buf, &a.fg_hsr);
    }

    // Cel VFX (Portal Lightning)
    if shot_id == 1 && st_t > 6.1 {
        let mut fx = vec![0u8; (W * H * 4) as usize];
        let params = CelFxParams {
            kind: CelFxKind::CelLightning,
            canvas_w: W, canvas_h: H,
            start_frame: 0, duration_frames: 24,
            origin_uv: [1550.0 / W as f32, 560.0 / H as f32],
            scale: 1.35,
            lit_color: [124, 255, 118, 240],
            shade_color: [32, 188, 66, 220],
            outline_color: [16, 48, 22, 230],
            seed: 42 + (f / 2) as u64,
            count: 6,
        };
        rasterize_cel_fx(&mut fx, &params, f % 24);
        alpha_over_full(&mut buf, &fx);
    }

    let mut cam_cx = W as f32 * 0.5 + (t * 0.65).sin() * 14.0;
    let mut cam_cy = H as f32 * 0.5 + (t * 0.5).cos() * 8.0;
    let mut zoom = if is_cutaway { 1.04 } else { 1.03 + (st_t * 0.008).min(0.05) };
    if is_mcu {
        // Real TV Shot-Reverse-Shot Close-Up on the living lip-syncing head!
        zoom = 1.48;
        cam_cx = focus_x.clamp(W as f32 * 0.34, W as f32 * 0.66);
        cam_cy = focus_y.clamp(H as f32 * 0.35, H as f32 * 0.55);
    }
    let shake_amp = if (shot_id == 1 && st_t > 6.1 && st_t < 7.4) || bg_idx == 5 { 3.2 } else { 1.0 };

    let mut final_buf = vec![0u8; (W * H * 4) as usize];
    apply_camera(
        &buf, &mut final_buf,
        cam_cx, cam_cy, zoom,
        (f as f32 * 3.1).sin() * shake_amp,
        (f as f32 * 4.3).cos() * shake_amp,
    );
    final_buf
}

fn render_frame(
    f: u32,
    meta: &TimelineMeta,
    flat_lines: &[(usize, &LineEntry)],
    visemes: &[(Viseme, f32)],
    a: &Assets,
) -> Vec<u8> {
    let t = f as f32 / FPS as f32;
    let mut shot_id = 6u32;
    for sid in 1..=6u32 {
        if let Some(sh) = meta.shots.get(&sid.to_string()) {
            if t >= sh.start && t < sh.end {
                shot_id = sid;
                break;
            }
        }
    }
    let sh = &meta.shots[&shot_id.to_string()];
    let st_t = (t - sh.start).max(0.0);

    let mut active_spk = "";
    let mut active_sub: Option<usize> = None;
    for &(idx, ln) in flat_lines {
        if t >= ln.t0 && t <= ln.t1 {
            active_spk = ln.spk.as_str();
            active_sub = Some(idx);
            break;
        }
    }
    // 1-frame Lip-Sync Anticipation (classic Toon Boom/Disney rule: mouth leads sound by 1 frame!)
    let (viseme, talk_energy) = visemes
        .get((f + 1).min(visemes.len().saturating_sub(1) as u32) as usize)
        .copied()
        .unwrap_or((Viseme::Closed, 0.0));

    let mut final_buf = render_shot_scene(shot_id, f, t, st_t, active_spk, viseme, talk_energy, a);

    // Cinema transitions
    if shot_id == 2 || shot_id == 6 {
        let flash = (1.0 - (st_t / 0.45)).clamp(0.0, 1.0);
        if flash > 0.01 {
            let k = flash * flash;
            for px in final_buf.chunks_exact_mut(4) {
                px[0] = (px[0] as f32 * (1.0 - k) + 145.0 * k) as u8;
                px[1] = (px[1] as f32 * (1.0 - k) + 255.0 * k) as u8;
                px[2] = (px[2] as f32 * (1.0 - k) + 125.0 * k) as u8;
            }
        }
    } else if shot_id >= 3 && shot_id <= 5 && st_t < 0.50 {
        let prev_sid = shot_id - 1;
        let prev_sh = &meta.shots[&prev_sid.to_string()];
        let prev_dur = (prev_sh.end - prev_sh.start).max(1.0);
        let prev_buf = render_shot_scene(prev_sid, f, t, prev_dur, "", Viseme::Closed, 0.0, a);
        let u = (st_t / 0.50).clamp(0.0, 1.0);
        let k = u * u * (3.0 - 2.0 * u);
        let inv = 1.0 - k;
        for (d, p) in final_buf.chunks_exact_mut(4).zip(prev_buf.chunks_exact(4)) {
            d[0] = (d[0] as f32 * k + p[0] as f32 * inv) as u8;
            d[1] = (d[1] as f32 * k + p[1] as f32 * inv) as u8;
            d[2] = (d[2] as f32 * k + p[2] as f32 * inv) as u8;
        }
    }

    apply_cinema_grade(&mut final_buf, W, H, 0.14, 0.16, 1.8, f);

    blit_overlay(&mut final_buf, &a.locs[(shot_id - 1) as usize]);
    if t < 2.2 {
        blit_overlay(&mut final_buf, &a.title);
    }
    if let Some(sub_i) = active_sub {
        blit_overlay(&mut final_buf, &a.subs[sub_i]);
    }
    final_buf
}

fn main() {
    let raw = std::fs::read_to_string(format!("{ASSET_DIR}/timeline.json")).expect("read timeline");
    let meta: TimelineMeta = serde_json::from_str(&raw).expect("parse timeline");
    let wav_tts = format!("{ASSET_DIR}/master_rm_tts.wav");
    let wav_mix = format!("{ASSET_DIR}/master_rm_cinema_mix.wav");
    let (sr, pcm) = read_wav_pcm16(&wav_tts);
    let visemes = analyze_wav_visemes(&pcm, sr, FPS);
    println!("[v8-living-rig] Analyzed {} frames of 6-viseme lip-sync + loaded 4-track cinema audio!", visemes.len());

    let mut flat_lines: Vec<(usize, &LineEntry)> = Vec::new();
    let mut idx = 0usize;
    for sid in 1..=6u32 {
        if let Some(sh) = meta.shots.get(&sid.to_string()) {
            for ln in &sh.lines {
                flat_lines.push((idx, ln));
                idx += 1;
            }
        }
    }

    let bgs = vec![
        load_img("bg_garage.png"),
        load_img("bg_shanghai.png"),
        load_img("bg_chongqing.png"),
        load_img("bg_shaolin.png"),
        load_img("bg_shenzhen.png"),
        load_img("bg_hsr_interior.png"),
        load_img("bg_hotpot_table.png"),
        load_img("bg_panda_base.png"),
        load_img("bg_robotaxi_interior.png"),
    ];
    let ambients: Vec<[f32; 3]> = bgs
        .iter()
        .map(|b| {
            let (amb, _) = sample_bg_ambient_rgb(&b.px, b.w, b.h);
            [amb[0] as f32 / 255.0, amb[1] as f32 / 255.0, amb[2] as f32 / 255.0]
        })
        .collect();

    let bgs_blur: Vec<Img> = bgs.iter().map(|b| {
        let mut px = b.px.clone();
        apply_box_dof_blur(&mut px, b.w, b.h, 4);
        Img { w: b.w, h: b.h, px }
    }).collect();
    let assets = Assets {
        bgs,
        bgs_blur,
        fg_hotpot: load_img("fg_hotpot_table.png"),
        fg_robotaxi: load_img("fg_robotaxi_seats.png"),
        fg_hsr: load_img("fg_hsr_seats.png"),
        ambients,
        rick_rig: load_rig("rick_rig", true),
        morty_rig: load_rig("morty_rig", false),
        rick_hotpot: load_img("rick_a_4.png"),
        rick_kungfu: load_img("rick_a_6.png"),
        rick_seated: load_img("rick_b_7.png"),
        rick_highfive: load_img("rick_b_1.png"),
        morty_dumpling: load_img("morty_a_4.png"),
        morty_crane: load_img("morty_a_5.png"),
        morty_panda: load_img("morty_a_6.png"),
        morty_highfive: load_img("morty_b_1.png"),
        master_acts: (0..6).map(|k| load_img(&format!("master_a_{k}.png"))).collect(),
        npcs: (0..8).map(|k| load_img(&format!("npc_{k}.png"))).collect(),
        portals: (0..4).map(|k| load_img(&format!("portal_{k}.png"))).collect(),
        drone: load_img("drone.png"),
        title: load_img("title_rm.png"),
        locs: (1..=6).map(|k| load_img(&format!("loc_{k}.png"))).collect(),
        subs: (0..flat_lines.len()).map(|k| load_img(&format!("sub_{k}.png"))).collect(),
    };

    let qa_dir = PathBuf::from("/tmp/rm_v8_living_qa");
    std::fs::create_dir_all(&qa_dir).ok();
    let qa_offsets: [(u32, f32); 12] = [
        (1, 3.8), (1, 7.2),   // Garage Living-Rig Rick MCU talking & Portal Fire!
        (2, 4.6), (2, 13.5),  // Shanghai Living-Rig MCU w/ NPCs & 350 km/h HSR Cabin!
        (3, 4.5), (3, 10.5),  // Chongqing Living-Rig MCU & 9-Grid Hotpot Table w/ Chef!
        (4, 7.2), (4, 15.0),  // Shaolin 4-Person Kung-Fu & Chengdu Panda Sanctuary!
        (5, 3.5), (5, 18.2),  // Shenzhen Robotaxi Cabin & Shenzhen Bay High-Five + Drone Dragon!
        (6, 4.2), (6, 12.5),  // Garage Finale Living-Rig Rick MCU & Morty MCU!
    ];
    let qa_targets: Vec<u32> = qa_offsets
        .iter()
        .map(|&(sid, off)| {
            let sh = &meta.shots[&sid.to_string()];
            ((sh.start + off).min(sh.end - 0.5) * FPS as f32).round() as u32
        })
        .collect();

    let out_mp4 = format!("{OUT_DIR}/rick_morty_china_v8_living_rig_1080p.mp4");
    let mut ff = Command::new("ffmpeg")
        .args([
            "-y",
            "-f", "rawvideo",
            "-pix_fmt", "rgba",
            "-s", &format!("{W}x{H}"),
            "-r", &FPS.to_string(),
            "-i", "pipe:0",
            "-i", &wav_mix,
            "-c:v", "libx264",
            "-preset", "superfast",
            "-crf", "20",
            "-pix_fmt", "yuv420p",
            "-c:a", "aac",
            "-b:a", "192k",
            "-af", "loudnorm=I=-16:TP=-1.5:LRA=11",
            "-shortest",
            "-movflags", "+faststart",
            &out_mp4,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn ffmpeg");
    let mut stdin = ff.stdin.take().unwrap();

    let n_frames = meta.n_frames;
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(8);
    let batch = (threads * 2) as u32;
    let mut f = 0u32;
    while f < n_frames {
        let f_end = (f + batch).min(n_frames);
        let count = (f_end - f) as usize;
        let mut slots: Vec<Vec<u8>> = vec![Vec::new(); count];
        std::thread::scope(|s| {
            let chunk = (count + threads - 1) / threads;
            let meta_ref = &meta;
            let lines_ref = &flat_lines;
            let vis_ref = &visemes;
            let assets_ref = &assets;
            for (ti, sl) in slots.chunks_mut(chunk.max(1)).enumerate() {
                let base_fi = f + (ti * chunk.max(1)) as u32;
                s.spawn(move || {
                    for (off, dst_slot) in sl.iter_mut().enumerate() {
                        let fi = base_fi + off as u32;
                        *dst_slot = render_frame(fi, meta_ref, lines_ref, vis_ref, assets_ref);
                    }
                });
            }
        });
        for (off, px) in slots.into_iter().enumerate() {
            let fi = f + off as u32;
            if let Some(pos) = qa_targets.iter().position(|&q| q == fi) {
                let p = qa_dir.join(format!("s_{pos}.rgba"));
                std::fs::write(&p, &px).ok();
            }
            stdin.write_all(&px).expect("write frame to ffmpeg");
        }
        f = f_end;
        if f % 480 < batch || f == n_frames {
            println!("  [v8-living-rig] {f}/{n_frames} frames ({:.0}%)", f as f32 * 100.0 / n_frames as f32);
        }
    }
    drop(stdin);
    let st = ff.wait().expect("wait ffmpeg");
    assert!(st.success(), "ffmpeg failed");
    println!("[MP4 DONE] {out_mp4} ({W}x{H}, {n_frames} frames, {:.2}s)", meta.total_dur);
}
