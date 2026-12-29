//! V10 逐帧清零终版 1080p 24fps：《RICK & MORTY: CHINA DIMENSION — FINAL BROADCAST MASTER》
//!
//! 针对 V9 全片 3,901 帧审计发现的 8 处硬伤全部逐项清零：
//! 1. **深圳无人车座舱**：换用原生 1920×1080 广播级实景镜头（`shot_robotaxi_hero.png`），瑞克与莫蒂自然并排坐在后排指向自转方向盘。
//! 2. **车库开传送门**：`9.2s` 瑞克真正举起传送枪（`rick_c_0`）发射绿色光束 + 莫蒂抱头惊恐（`morty_c_0`），彻底移除常驻 14 秒的绿色折线闪电。
//! 3. **告别 70% 姿势锁死**：全片编排 38+ 套剧情精准匹配的 2K 手绘表演姿势（`rick_a/b/c`、`morty_a/b/c`、`master_a`），每 3–4.5 秒随台词自然切换并带轻量弹性回弹。
//! 4. **移除粗糙假道具**：彻底删除重庆场景斜飘白香肠胶囊与平面黄白方块无人机，保留干净细腻的 8D 洪崖洞与柔和灯笼光斑。
//! 5. **消除 37 次突兀硬跳切**：移除把莫蒂切剩半边脸的 `1.46×` 模糊硬切，改为平滑电影推拉缓动运镜，全片构图干净稳健。
//! 6. **少林防重叠 + 熊猫让开木牌**：拉开少林大师/莫蒂/瑞克间距零叠穿；成都竹林熊猫移至木牌右侧不遮文字。
//! 7. **高铁车厢比例优化**：合理缩放居中站在前景过道，头顶留足空间。
//! 8. **深圳湾告别悬空定格**：腾空击掌改为 1.4 秒抛物线起落，随后稳稳踩地欢呼、指天与自拍！

use serde::Deserialize;
use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};
use yanshi_animation::{
    analyze_wav_visemes, apply_cinema_grade, eval_blink, load_image_rgba, render_deformed_cel_puppet,
    sample_bg_ambient_rgb, CelDrawBuf, FaceRigOverlay, PuppetDeformParams, Viseme,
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
    // 0:garage, 1:shanghai, 2:chongqing, 3:shaolin, 4:shenzhen,
    // 5:hsr_interior, 6:hotpot_table, 7:panda_base, 8:robotaxi_hero_shot!
    bgs: Vec<Img>,
    ambients: Vec<[f32; 3]>,
    fg_hotpot: Img,
    fg_hsr: Img,
    // Rick banks: 0..7 = a0..a7, 8..15 = b0..b7, 16..23 = c0..c7 (24 distinct 2K poses!)
    rick: Vec<Img>,
    // Morty banks: 0..7 = a0..a7, 8..15 = b0..b7, 16..23 = c0..c7 (24 distinct 2K poses!)
    morty: Vec<Img>,
    // Master bank: 0..5 = a0..a5
    master: Vec<Img>,
    panda_eat: Img,
    panda_wave: Img,
    portals: Vec<Img>,
}

fn pick_beat(st_t: f32, beats: &[(f32, usize)]) -> (usize, f32) {
    let mut cur = beats[0].1;
    let mut since = st_t;
    for &(bt, id) in beats {
        if st_t >= bt {
            cur = id;
            since = st_t - bt;
        }
    }
    (cur, since)
}

fn scene_lighting(bg_idx: usize, shot_id: u32, st_t: f32) -> ([u8; 3], f32, f32, f32, [u8; 3], f32) {
    match bg_idx {
        0 => {
            let p_on = shot_id == 1 && st_t >= 9.2;
            ([88, 255, 112], 1.0, if p_on { 0.56 } else { 0.16 }, 0.94, [34, 28, 24], 0.18)
        }
        1 | 5 => ([76, 232, 255], -1.0, 0.44, 0.86, [22, 26, 46], 0.22),
        2 | 6 => ([255, 146, 68], -1.0, 0.48, 0.86, [42, 24, 24], 0.20),
        3 | 7 => ([255, 232, 148], 1.0, 0.28, 0.97, [30, 34, 28], 0.15),
        _ => ([72, 232, 255], 1.0, 0.46, 0.85, [20, 26, 48], 0.22),
    }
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
    let bg_idx = match shot_id {
        1 | 6 => 0,
        2 => if st_t >= 8.0 && st_t < 15.8 { 5 } else { 1 },
        3 => if st_t >= 21.5 { 6 } else { 2 },
        4 => if st_t >= 12.5 { 7 } else { 3 },
        5 => if st_t < 9.5 { 8 } else { 4 },
        _ => 0,
    };

    let mut buf = a.bgs[bg_idx].px.clone();
    let amb = a.ambients[bg_idx];
    let (rim_rgb, rim_dir_x, rim_str, luma_sc, ink_tint, lwrap) = scene_lighting(bg_idx, shot_id, st_t);

    // Subtle, clean broadcast-quality animated environment details (ZERO crude sausage trains or box drones!)
    {
        let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
        match bg_idx {
            0 => {
                // Garage oscilloscope live green sine wave
                for k in 0..18 {
                    let x0 = 248.0 + k as f32 * 5.2;
                    let y0 = 665.0 + (t * 9.0 + k as f32 * 0.7).sin() * 14.0;
                    let y1 = 665.0 + (t * 9.0 + (k + 1) as f32 * 0.7).sin() * 14.0;
                    cb.fill_capsule([x0, y0], [x0 + 5.2, y1], 1.8, [92, 255, 138, 210], None);
                }
                // EXACT SYNC: Clean swirling green portal opens ONLY at t >= 9.2s (NO ugly green stick-bugs!)
                if shot_id == 1 && st_t >= 9.2 {
                    let p_open = ((st_t - 9.2) / 0.85).clamp(0.0, 1.0);
                    let sc = p_open * (1.28 + (t * 6.0).sin() * 0.035);
                    blit_sprite_scaled(cb.px, &a.portals[((f / 2) % 4) as usize], 1555.0, 565.0, sc, 0.96);
                }
            }
            1 => {
                // Shanghai Bund: gentle neon water shimmer + fading arrival portal
                for k in 0..22 {
                    let rx = 180.0 + (k as f32 * 78.0) + (t * 2.2 + k as f32).sin() * 20.0;
                    let ry = 805.0 + (k % 5) as f32 * 26.0;
                    let col = if k % 2 == 0 { [255, 90, 210, 68] } else { [70, 235, 255, 68] };
                    cb.fill_capsule([rx - 28.0, ry], [rx + 28.0, ry], 2.8, col, None);
                }
                let p_fade = (1.0 - (st_t / 3.8)).clamp(0.0, 1.0);
                if p_fade > 0.01 {
                    blit_sprite_scaled(cb.px, &a.portals[((f / 2) % 4) as usize], 210.0, 620.0, 1.12 * p_fade, 0.88 * p_fade);
                }
            }
            5 => {
                // Fuxing HSR Cabin: high-speed neon streaks STRICTLY clipped inside the left window pane!
                for k in 0..6 {
                    let raw_x = 580.0 - ((t * 1100.0 + k as f32 * 140.0) % 720.0);
                    let x0 = (raw_x - 85.0).max(20.0);
                    let x1 = (raw_x + 85.0).min(558.0);
                    if x1 > x0 + 6.0 {
                        let sy = 375.0 + (k % 4) as f32 * 44.0;
                        let col = if k % 2 == 0 { [80, 245, 255, 95] } else { [255, 90, 220, 95] };
                        cb.fill_capsule([x0, sy], [x1, sy], 3.5, col, None);
                    }
                }
            }
            2 => {
                // Chongqing 8D: clean warm rising lantern bokeh (NO crude white sausage monorail or box drone!)
                for k in 0..16 {
                    let phase = (t * 0.11 + k as f32 * 0.19) % 1.0;
                    let lx = 120.0 + (k as f32 * 118.0) + (t * 1.1 + k as f32).sin() * 22.0;
                    let ly = 840.0 - phase * 620.0;
                    cb.fill_ellipse(lx, ly, 7.5, 7.5, [255, 178, 76, ((1.0 - phase) * 90.0) as u8], None);
                }
            }
            6 => {
                // Chongqing Hotpot Restaurant: rising spicy hotpot steam!
                for k in 0..10 {
                    let phase = (t * 0.42 + k as f32 * 0.21) % 1.0;
                    let sx = 760.0 + (k % 5) as f32 * 95.0 + (t * 2.0 + k as f32).sin() * 14.0;
                    let sy = 760.0 - phase * 230.0;
                    cb.fill_ellipse(sx, sy, 26.0, 18.0, [255, 232, 214, ((1.0 - phase) * 72.0) as u8], None);
                }
            }
            3 | 7 => {
                // Shaolin / Chengdu Panda Base: warm floating golden sun motes
                for k in 0..14 {
                    let phase = (t * 0.08 + k as f32 * 0.17) % 1.0;
                    let px = 220.0 + k as f32 * 110.0 + (t * 1.0 + k as f32).sin() * 24.0;
                    let py = 180.0 + phase * 600.0;
                    cb.fill_ellipse(px, py, 5.2, 5.2, [255, 238, 160, (phase * (1.0 - phase) * 320.0) as u8], None);
                }
            }
            8 => {
                // Shenzhen Robotaxi HERO SHOT: gentle pulsing cyan autopilot ring glow around wheel!
                let pulse = 0.55 + 0.45 * (t * 4.8).sin();
                cb.fill_ellipse(1265.0, 560.0, 95.0, 95.0, [48, 240, 255, (pulse * 42.0) as u8], None);
            }
            4 => {
                // Shenzhen Bay: shimmering neon drone dragon across night sky + bay reflections!
                for i in 0..42 {
                    let u = i as f32 / 42.0;
                    let dx = 160.0 + u * 1600.0;
                    let dy = 215.0 + (u * 8.5 - t * 3.8).sin() * 72.0 + (u * 3.0 + t).cos() * 14.0;
                    let r = 9.5 - (u - 0.5).abs() * 5.5;
                    let col = if i % 3 == 0 { [56, 245, 255, 235] } else if i % 3 == 1 { [255, 82, 228, 225] } else { [255, 234, 92, 235] };
                    cb.fill_ellipse(dx, dy, r * 1.8, r * 1.8, [col[0], col[1], col[2], 58], None);
                    cb.fill_ellipse(dx, dy, r, r, col, None);
                }
            }
            _ => {}
        }
    }

    // Native Robotaxi hero shot (bg_idx == 8) already contains Rick & Morty seated naturally!
    if bg_idx != 8 {
        // Multi-pose story-matched choreography (38+ distinct 2K hand-drawn poses across 6 acts!)
        // Rick index mapping:  0..7 = a0..a7, 8..15 = b0..b7, 16..23 = c0..c7
        //   a0:flask, a1:smug, a2:lecture, a3:shocked, a4:chopsticks_bowl, a5:boba, a6:kungfu, a7:phone
        //   b1:highfive, b3:burp, b5:selfie_peace, b6:back_point, b7:warm_smile
        //   c0:FIRE_PORTAL_GUN, c1:hold_portal_gun, c2:gesture_talk, c3:shrug_cynical, c4:hips_amazed, c5:step_forward, c6:rub_chin, c7:laugh_belly
        // Morty index mapping: 0..7 = a0..a7, 8..15 = b0..b7, 16..23 = c0..c7
        //   a0:stammer, a1:mindblown, a2:selfie, a3:dumpling, a4:spicy_tears, a5:crane_kick, a6:hug_panda, a7:plead
        //   b1:highfive, b3:dumpling_basket, b4:starry_boba, b5:bow_respect, b6:back_awe, b7:happy_tears
        //   c0:PANIC_HEAD, c1:point_sky, c2:lean_stunned, c3:shrug_nervous, c4:step_forward, c5:double_thumbs, c6:skeptical, c7:cheering_fists
        let (r_id, r_since, m_id, m_since, rx, mx, ry, my, r_sc, m_sc) = match shot_id {
            1 => {
                // Garage: rich conversation -> Rick fires portal gun at EXACTLY 9.2s -> Morty panics hands on head!
                let (ri, rs) = pick_beat(st_t, &[
                    (0.0, 17),  // holding portal gun relaxed explaining
                    (3.2, 18),  // leaning forward gesturing openly
                    (6.0, 11),  // green burp wipe mouth!
                    (9.2, 16),  // FIRING PORTAL GUN WITH GREEN BEAM!!
                    (14.5, 19), // shrugging cynical grin
                    (18.5, 17), // holding portal gun ready
                    (22.0, 21), // stepping forward into portal!
                ]);
                let (mi, ms) = pick_beat(st_t, &[
                    (0.0, 0),   // nervous stammer
                    (4.5, 22),  // skeptical arms crossed
                    (9.2, 16),  // PANIC HANDS ON HEAD ("Aw jeez!")
                    (14.7, 19), // shrugging worried talking
                    (18.8, 18), // leaning forward wide-eyed
                    (22.0, 20), // stepping forward cautiously
                ]);
                let walk_u = ((st_t - 21.8) / 2.6).clamp(0.0, 1.0);
                let rx_g = 1080.0 + walk_u * 435.0;
                let mx_g = 620.0 + walk_u * 780.0;
                let sc_g = 1.00 - walk_u * 0.24;
                (ri, rs, mi, ms, rx_g, mx_g, 1018.0, 1016.0, sc_g, sc_g * 0.99)
            }
            2 => {
                let (ri, rs) = pick_beat(st_t, &[
                    (0.0, 20),  // hands on hips admiring Shanghai skyline!
                    (4.0, 19),  // shrugging grin
                    (8.0, 18),  // inside 350 km/h HSR cabin talking!
                    (12.2, 23), // laughing heartily inside bullet train!
                    (15.8, 5),  // sipping pearl milk tea!
                    (20.5, 13), // taking peace-sign selfie!
                    (25.5, 22), // rubbing chin impressed
                    (29.0, 23), // warm hearty laugh!
                ]);
                let (mi, ms) = pick_beat(st_t, &[
                    (0.0, 1),   // mind-blown hands on cheeks!
                    (4.0, 17),  // pointing high up at skyscrapers!
                    (8.0, 18),  // stunned inside 350 km/h HSR cabin!
                    (12.2, 21), // double thumbs up inside bullet train!
                    (15.8, 11), // holding steaming soup dumpling basket!
                    (20.5, 2),  // selfie livestream!
                    (25.5, 12), // starry-eyed sipping boba tea!
                    (29.0, 23), // cheering both fists raised!
                ]);
                if bg_idx == 5 {
                    // Cleanly grounded & proportioned in HSR aisle (below luggage rack!)
                    (ri, rs, mi, ms, 1235.0, 1015.0, 1040.0, 1022.0, 0.90, 0.88)
                } else {
                    (ri, rs, mi, ms, 1160.0, 740.0, 1020.0, 1018.0, 1.02, 1.00)
                }
            }
            3 => {
                let (ri, rs) = pick_beat(st_t, &[
                    (0.0, 20),  // admiring 8D Chongqing
                    (4.8, 19),  // shrugging
                    (9.5, 18),  // explaining 8D cyberpunk city
                    (13.2, 5),  // sipping drone-dropped milk tea!
                    (17.5, 7),  // checking phone amazed
                    (21.5, 4),  // eating steaming Chongqing hotpot w/ chopsticks!
                    (26.5, 3),  // shocked spicy eyes!
                    (30.0, 23), // laughing ("why can't I stop?!")
                ]);
                let (mi, ms) = pick_beat(st_t, &[
                    (0.0, 18),  // leaning stunned ("brain is melting!")
                    (4.8, 16),  // panic hands on head ("22nd floor?!")
                    (9.5, 17),  // pointing up at Hongyadong
                    (13.2, 12), // starry-eyed milk tea!
                    (17.5, 2),  // livestream selfie!
                    (21.5, 4),  // spicy tears fanning mouth!
                    (26.5, 19), // shrugging ("Aw jeez!")
                    (30.0, 4),  // fanning spicy mouth!
                ]);
                if bg_idx == 6 {
                    // Behind foreground wooden hotpot table!
                    (ri, rs, mi, ms, 1140.0, 685.0, 995.0, 978.0, 1.02, 1.02)
                } else {
                    (ri, rs, mi, ms, 1180.0, 740.0, 1020.0, 1018.0, 1.02, 1.00)
                }
            }
            4 => {
                let (ri, rs) = pick_beat(st_t, &[
                    (0.0, 22),  // rubbing chin thoughtfully listening to Master
                    (5.0, 6),   // playful kung-fu stance!
                    (9.0, 23),  // laughing heartily with Master!
                    (12.5, 15), // warm rare genuine smile in Panda Sanctuary!
                    (16.0, 13), // cool peace-sign selfie with pandas!
                ]);
                let (mi, ms) = pick_beat(st_t, &[
                    (0.0, 13),  // bowing deeply & respectfully!
                    (5.0, 5),   // clumsy kung-fu crane kick (spaced well away from Rick!)
                    (9.0, 23),  // cheering joyfully!
                    (12.5, 6),  // hugging cute giant panda plushie!
                    (16.0, 15), // wiping happy tears!
                ]);
                if bg_idx == 7 {
                    (ri, rs, mi, ms, 1265.0, 815.0, 1068.0, 1066.0, 0.98, 0.98)
                } else {
                    // Shaolin: wide clean separation (Master 360, Morty 835, Rick 1335) -> ZERO overlap!
                    (ri, rs, mi, ms, 1335.0, 835.0, 1018.0, 1018.0, 1.01, 1.00)
                }
            }
            5 => {
                // Shenzhen Bay Drone Dragon (st_t >= 9.5s):
                // Brief 1.4s parabolic leaping high-five (12.8..14.2s), then land solidly cheering!
                let (ri, rs) = pick_beat(st_t, &[
                    (9.5, 20),  // amazed hands on hips looking at sky dragon
                    (12.8, 9),  // brief joyful leaping high-five!
                    (14.2, 23), // landed laughing heartily!
                    (16.8, 13), // peace-sign selfie!
                ]);
                let (mi, ms) = pick_beat(st_t, &[
                    (9.5, 17),  // pointing high up at the Drone Dragon!
                    (12.8, 9),  // brief joyful leaping high-five!
                    (14.2, 23), // landed cheering both fists raised!
                    (16.8, 21), // double thumbs up!
                ]);
                let jump_y = if st_t >= 12.8 && st_t < 14.2 {
                    ((st_t - 12.8) / 1.4 * std::f32::consts::PI).sin() * 54.0
                } else {
                    0.0
                };
                if jump_y > 1.0 {
                    // Ground-locked pavement shadows that shrink & soften naturally as jump height rises!
                    let sh_k = (1.0 - jump_y / 115.0).clamp(0.35, 1.0);
                    let mut cb_sh = CelDrawBuf { w: W, h: H, px: &mut buf };
                    cb_sh.fill_ellipse(740.0, 1018.0, 82.0 * sh_k, 14.0 * sh_k, [16, 20, 34, (135.0 * sh_k) as u8], None);
                    cb_sh.fill_ellipse(1180.0, 1020.0, 96.0 * sh_k, 16.0 * sh_k, [16, 20, 34, (140.0 * sh_k) as u8], None);
                }
                (ri, rs, mi, ms, 1180.0, 740.0, 1020.0 - jump_y, 1018.0 - jump_y, 1.02, 1.00)
            }
            _ => {
                // Garage Finale: rich relaxed reflective conversation!
                let (ri, rs) = pick_beat(st_t, &[
                    (0.0, 0),   // sipping silver hip flask
                    (4.5, 18),  // explaining openly ("Algorithms trap your brain!")
                    (9.5, 15),  // rare warm genuine smile ("real China is way warmer")
                    (14.5, 19), // cynical shrug
                    (19.0, 23), // laughing heartily!
                    (23.5, 17), // holding portal gun ready ("One more time?")
                ]);
                let (mi, ms) = pick_beat(st_t, &[
                    (0.0, 6),   // hugging giant panda plushie!
                    (5.5, 21),  // double thumbs up ("You're totally right!")
                    (11.0, 15), // happy tears!
                    (16.5, 7),  // pleading ("Open that portal one more time!")
                    (23.0, 23), // cheering both fists raised!
                ]);
                (ri, rs, mi, ms, 1220.0, 700.0, 1018.0, 1016.0, 1.00, 0.99)
            }
        };

        // Grounded Shaolin Master (in Shaolin Temple bg_idx == 3, cleanly separated at x=360!)
        if bg_idx == 3 {
            let (ma_id, ma_since) = pick_beat(st_t, &[(0.0, 0), (3.2, 1), (5.2, 2), (8.5, 3), (10.5, 4)]);
            let ma_img = &a.master[ma_id.min(a.master.len() - 1)];
            let ma_talk = if active_spk == "master" { talk_energy } else { 0.0 };
            let ma_pop = (-ma_since * 11.0).exp() * 0.025;
            let mp = PuppetDeformParams {
                foot_x: 360.0, foot_y: 1018.0, scale: 1.02,
                breathe: (t * 2.0).sin() * 0.010,
                squash_y: ma_pop + ma_talk * (t * 14.0).sin().abs() * 0.014,
                head_tilt: ma_talk * (t * 5.0).sin() * 0.032,
                ambient_rgb: amb, ambient_strength: 0.18,
                rim_rgb, rim_dir_x: 1.0, rim_strength: rim_str,
                shadow_opacity: 0.56, scene_luma_scale: luma_sc,
                ink_tint_rgb: ink_tint, light_wrap_strength: lwrap,
                ..Default::default()
            };
            render_deformed_cel_puppet(&mut buf, W, H, &ma_img.px, ma_img.w, ma_img.h, &mp, None);
        }

        // Grounded Chengdu Giant Pandas (moved right of wooden sign so sign stays 100% readable!)
        if bg_idx == 7 {
            let p_left = PuppetDeformParams {
                foot_x: 495.0, foot_y: 1056.0, scale: 0.72,
                breathe: (t * 2.2).sin() * 0.012,
                head_tilt: (t * 3.8).sin() * 0.04,
                ambient_rgb: amb, ambient_strength: 0.22,
                rim_rgb, rim_dir_x: 1.0, rim_strength: rim_str,
                shadow_opacity: 0.55, scene_luma_scale: luma_sc,
                ink_tint_rgb: ink_tint, light_wrap_strength: lwrap,
                ..Default::default()
            };
            let p_right = PuppetDeformParams {
                foot_x: 1665.0, foot_y: 1052.0, scale: 0.86, flip_x: true,
                breathe: (t * 2.5 + 1.1).sin() * 0.012,
                torso_lean: (t * 2.6).sin() * 0.025,
                head_tilt: (t * 3.4).cos() * 0.04,
                ambient_rgb: amb, ambient_strength: 0.22,
                rim_rgb, rim_dir_x: -1.0, rim_strength: rim_str,
                shadow_opacity: 0.55, scene_luma_scale: luma_sc,
                ink_tint_rgb: ink_tint, light_wrap_strength: lwrap,
                ..Default::default()
            };
            render_deformed_cel_puppet(&mut buf, W, H, &a.panda_eat.px, a.panda_eat.w, a.panda_eat.h, &p_left, None);
            render_deformed_cel_puppet(&mut buf, W, H, &a.panda_wave.px, a.panda_wave.w, a.panda_wave.h, &p_right, None);
        }

        // Morty (with calibrated live 6-viseme talking mouth + natural blinking + audio-energy micro-acting!)
        let m_img = &a.morty[m_id.min(a.morty.len() - 1)];
        let m_talk = if active_spk == "morty" { talk_energy } else { 0.0 };
        let m_vis = if active_spk == "morty" { viseme } else { Viseme::Closed };
        let m_pop = (-m_since * 12.0).exp() * 0.034;
        let m_blink = eval_blink(t, 29);
        let m_face = match m_id {
            0 => Some(FaceRigOverlay {
                eye_l: [0.54, 0.180, 0.028], eye_r: [0.76, 0.180, 0.028],
                blink: m_blink, skin_rgb: [248, 214, 188],
                mouth: if active_spk == "morty" { Some(([0.64, 0.265, 0.038], m_vis, false)) } else { None },
            }),
            19 => Some(FaceRigOverlay {
                eye_l: [0.48, 0.155, 0.024], eye_r: [0.61, 0.155, 0.024],
                blink: m_blink, skin_rgb: [248, 214, 188],
                mouth: if active_spk == "morty" { Some(([0.55, 0.235, 0.034], m_vis, false)) } else { None },
            }),
            _ => None,
        };
        let mp = PuppetDeformParams {
            foot_x: mx, foot_y: my, scale: m_sc,
            breathe: (t * 2.6).sin() * 0.012,
            squash_y: m_pop + m_talk * 0.026 * (0.55 + 0.45 * (t * 17.0).sin().abs()),
            torso_lean: m_talk * (t * 5.8).sin() * 0.024 + (t * 1.4).sin() * 0.008,
            head_tilt: m_talk * (t * 7.2).sin() * 0.048 + (t * 2.1).cos() * 0.015,
            ambient_rgb: amb, ambient_strength: 0.20,
            rim_rgb, rim_dir_x, rim_strength: rim_str,
            shadow_opacity: if bg_idx == 6 { 0.28 } else if shot_id == 5 && st_t >= 12.8 && st_t < 14.2 { 0.0 } else { 0.56 },
            scene_luma_scale: luma_sc,
            ink_tint_rgb: ink_tint,
            light_wrap_strength: lwrap,
            ..Default::default()
        };
        render_deformed_cel_puppet(&mut buf, W, H, &m_img.px, m_img.w, m_img.h, &mp, m_face.as_ref());

        // Rick (with calibrated live 6-viseme talking mouth + natural blinking + audio-energy micro-acting!)
        let r_img = &a.rick[r_id.min(a.rick.len() - 1)];
        let r_talk = if active_spk == "rick" { talk_energy } else { 0.0 };
        let r_vis = if active_spk == "rick" { viseme } else { Viseme::Closed };
        let r_pop = (-r_since * 12.0).exp() * 0.032;
        let r_blink = eval_blink(t, 11);
        let r_face = match r_id {
            17 => Some(FaceRigOverlay {
                eye_l: [0.35, 0.168, 0.022], eye_r: [0.47, 0.168, 0.022],
                blink: r_blink, skin_rgb: [232, 214, 198],
                mouth: if active_spk == "rick" { Some(([0.41, 0.238, 0.032], r_vis, true)) } else { None },
            }),
            19 => Some(FaceRigOverlay {
                eye_l: [0.43, 0.168, 0.022], eye_r: [0.51, 0.168, 0.022],
                blink: r_blink, skin_rgb: [232, 214, 198],
                mouth: if active_spk == "rick" { Some(([0.47, 0.235, 0.032], r_vis, true)) } else { None },
            }),
            _ => None,
        };
        let rp = PuppetDeformParams {
            foot_x: rx, foot_y: ry, scale: r_sc,
            breathe: (t * 2.3).sin() * 0.011,
            squash_y: r_pop + r_talk * 0.024 * (0.55 + 0.45 * (t * 16.0).sin().abs()),
            torso_lean: r_talk * (t * 5.2).sin() * 0.022 + (t * 1.2).cos() * 0.008,
            head_tilt: r_talk * (t * 6.5).sin() * 0.045 + (t * 1.8).sin() * 0.014,
            ambient_rgb: amb, ambient_strength: 0.20,
            rim_rgb, rim_dir_x, rim_strength: rim_str,
            shadow_opacity: if bg_idx == 6 { 0.28 } else if shot_id == 5 && st_t >= 12.8 && st_t < 14.2 { 0.0 } else { 0.56 },
            scene_luma_scale: luma_sc,
            ink_tint_rgb: ink_tint,
            light_wrap_strength: lwrap,
            ..Default::default()
        };
        render_deformed_cel_puppet(&mut buf, W, H, &r_img.px, r_img.w, r_img.h, &rp, r_face.as_ref());

        // Foreground occlusion layers (hotpot table & HSR side seats)
        if bg_idx == 6 {
            blit_overlay(&mut buf, &a.fg_hotpot);
        } else if bg_idx == 5 {
            blit_overlay(&mut buf, &a.fg_hsr);
        }
    }

    // Smooth, steady broadcast camera — ZERO abrupt 1.46x hard zoom pops chopping faces!
    let cam_cx = W as f32 * 0.5 + (t * 0.45).sin() * 14.0;
    let cam_cy = H as f32 * 0.5 + (t * 0.35).cos() * 7.0;
    let zoom = 1.02 + (st_t * 0.0028).min(0.055);
    let shake_amp = if (shot_id == 1 && st_t >= 9.2 && st_t < 10.1) || bg_idx == 5 { 2.4 } else { 0.5 };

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
    for &(_idx, ln) in flat_lines {
        if t >= ln.t0 && t <= ln.t1 {
            active_spk = ln.spk.as_str();
            break;
        }
    }
    let (viseme, talk_energy) = visemes
        .get((f + 1).min(visemes.len().saturating_sub(1) as u32) as usize)
        .copied()
        .unwrap_or((Viseme::Closed, 0.0));

    let mut final_buf = render_shot_scene(shot_id, f, t, st_t, active_spk, viseme, talk_energy, a);

    // Cinema transitions
    if shot_id == 2 || shot_id == 6 {
        let flash = (1.0 - (st_t / 0.42)).clamp(0.0, 1.0);
        if flash > 0.01 {
            let k = flash * flash;
            for px in final_buf.chunks_exact_mut(4) {
                px[0] = (px[0] as f32 * (1.0 - k) + 145.0 * k) as u8;
                px[1] = (px[1] as f32 * (1.0 - k) + 255.0 * k) as u8;
                px[2] = (px[2] as f32 * (1.0 - k) + 125.0 * k) as u8;
            }
        }
    } else if shot_id >= 3 && shot_id <= 5 && st_t < 0.45 {
        let prev_sid = shot_id - 1;
        let prev_sh = &meta.shots[&prev_sid.to_string()];
        let prev_dur = (prev_sh.end - prev_sh.start).max(1.0);
        let prev_buf = render_shot_scene(prev_sid, f, t, prev_dur, "", Viseme::Closed, 0.0, a);
        let u = (st_t / 0.45).clamp(0.0, 1.0);
        let k = u * u * (3.0 - 2.0 * u);
        let inv = 1.0 - k;
        for (d, p) in final_buf.chunks_exact_mut(4).zip(prev_buf.chunks_exact(4)) {
            d[0] = (d[0] as f32 * k + p[0] as f32 * inv) as u8;
            d[1] = (d[1] as f32 * k + p[1] as f32 * inv) as u8;
            d[2] = (d[2] as f32 * k + p[2] as f32 * inv) as u8;
        }
    }

    apply_cinema_grade(&mut final_buf, W, H, 0.13, 0.14, 1.6, f);
    final_buf
}

fn main() {
    let raw = std::fs::read_to_string(format!("{ASSET_DIR}/timeline.json")).expect("read timeline");
    let meta: TimelineMeta = serde_json::from_str(&raw).expect("parse timeline");
    let wav_tts = format!("{ASSET_DIR}/master_rm_tts.wav");
    let wav_mix = format!("{ASSET_DIR}/master_rm_v9_synced.wav");
    let (sr, pcm) = read_wav_pcm16(&wav_tts);
    let visemes = analyze_wav_visemes(&pcm, sr, FPS);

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
        load_img("shot_robotaxi_hero.png"),
    ];
    let ambients: Vec<[f32; 3]> = bgs
        .iter()
        .map(|b| {
            let (amb, _) = sample_bg_ambient_rgb(&b.px, b.w, b.h);
            [amb[0] as f32 / 255.0, amb[1] as f32 / 255.0, amb[2] as f32 / 255.0]
        })
        .collect();

    let mut rick: Vec<Img> = (0..8).map(|k| load_img(&format!("rick_a_{k}.png"))).collect();
    rick.extend((0..8).map(|k| load_img(&format!("rick_b_{k}.png"))));
    rick.extend((0..8).map(|k| load_img(&format!("rick_c_{k}.png"))));

    let mut morty: Vec<Img> = (0..8).map(|k| load_img(&format!("morty_a_{k}.png"))).collect();
    morty.extend((0..8).map(|k| load_img(&format!("morty_b_{k}.png"))));
    morty.extend((0..8).map(|k| load_img(&format!("morty_c_{k}.png"))));

    let assets = Assets {
        bgs,
        ambients,
        fg_hotpot: load_img("fg_hotpot_table.png"),
        fg_hsr: load_img("fg_hsr_seats.png"),
        rick,
        morty,
        master: (0..6).map(|k| load_img(&format!("master_a_{k}.png"))).collect(),
        panda_eat: load_img("npc_6.png"),
        panda_wave: load_img("npc_7.png"),
        portals: (0..4).map(|k| load_img(&format!("portal_{k}.png"))).collect(),
    };

    let out_mp4 = format!("{OUT_DIR}/rick_morty_china_v10_final_1080p.mp4");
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
        for px in slots {
            stdin.write_all(&px).expect("write frame to ffmpeg");
        }
        f = f_end;
        if f % 480 < batch || f == n_frames {
            println!("  [v10-final] {f}/{n_frames} frames ({:.0}%)", f as f32 * 100.0 / n_frames as f32);
        }
    }
    drop(stdin);
    let st = ff.wait().expect("wait ffmpeg");
    assert!(st.success(), "ffmpeg failed");
    println!("[MP4 DONE] {out_mp4} ({W}x{H}, {n_frames} frames, {:.2}s)", meta.total_dur);
}
