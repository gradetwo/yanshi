//! V7 真·美剧动画片级 1080p 24fps 完整版：
//! 《RICK & MORTY: CHINA DIMENSION — 71-CEL / 9-LOCATION / LIVE-NPC / 24FPS CINEMA MASTER》
//!
//! 全面补齐真实动画片五大核心要素：
//! 1. **9 大广播级 1080p 场景与内景切镜（Cutaways）**：
//!    车库实验室 / 上海外滩 / **复兴号 350 km/h 高铁车厢内景** / 重庆洪崖洞 / **重庆九宫格麻辣火锅店内景** /
//!    嵩山少林寺 / **成都大熊猫繁育基地竹林** / **深圳无人驾驶 Robotaxi 座舱内景** / 深圳湾无人机巨龙夜空
//! 2. **71 套 2K 手绘精抠原画 + 双向金字塔光流补帧（~250 张独立 24fps 赛璐珞帧）**：
//!    - Rick: 16 帧真 24fps 走路循环 + **20 套精细表演姿势**（含坐高铁/无人车、击掌跳跃、慌张狂奔、招牌绿气打嗝、火锅夹菜、比耶自拍、3/4背影指前方、罕见温柔微笑等）
//!    - Morty: 16 帧真 24fps 走路循环 + **20 套精细表演姿势**（含坐车惊呆、欢呼击掌、追跑、捧小笼包蒸笼、星星眼喝奶茶、恭敬鞠躬、3/4背影仰望、感动擦泪等）
//!    - Shaolin Master: 7 套少林功夫与禅意姿势
//!    - **8 位活生生的中国群演与熊猫配角（NPC）**：上海笑眯眯小笼包大叔、挥手直播中国粉丝、重庆火锅大厨、递奶茶阿姨、深圳科技小哥、少林飞踢小武僧、啃竹子大熊猫、挥爪小熊猫！
//! 3. **电影级 24fps 制作管线**：`synthesize_cel_inbetween` 光流补帧 + `render_deformed_cel_puppet` 呼吸/律动/定向彩色边缘光 +
//!    `apply_box_dof_blur` 景深虚化 + `apply_cinema_grade` 35mm Halation/暗角/胶片颗粒 + 传送门闪白/电影叠化转场 + EBU R128 英文配音！

use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use yanshi_animation::{
    analyze_wav_visemes, apply_box_dof_blur, apply_cinema_grade, load_image_rgba,
    rasterize_cel_fx, render_deformed_cel_puppet, sample_bg_ambient_rgb, synthesize_cel_inbetween,
    to_aligned_cel, AlignedCel, CelDrawBuf, CelFxKind, CelFxParams, PuppetDeformParams, Viseme,
};

const W: u32 = 1920;
const H: u32 = 1080;
const FPS: u32 = 24;
const ASSET_DIR: &str = "/tmp/rm_v7_master_assets";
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

fn img_from_aligned(c: AlignedCel) -> Img {
    Img {
        w: c.width,
        h: c.height,
        px: c.rgba,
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
    // 9 Broadcast 1080p Locations & Cutaways:
    // 0:garage, 1:shanghai, 2:chongqing, 3:shaolin, 4:shenzhen,
    // 5:hsr_interior, 6:hotpot_table, 7:panda_base, 8:robotaxi_interior
    bgs: Vec<Img>,
    ambients: Vec<[f32; 3]>,
    rick_walks_16: Vec<Img>,
    morty_walks_16: Vec<Img>,
    // 20 Rick acting poses:
    // 0..7: a0..a7 (flask, smug, lecture, shocked, chopsticks, boba, kungfu, phone)
    // 8..11: idle_gun, fire_gun, shrug_walk, spicy_fan
    // 12..19: b0..b7 (seated_car, highfive, run_panic, burp_green, hotpot_table_dip, selfie_peace, back_point, warm_smile)
    rick_acts: Vec<Img>,
    // 20 Morty acting poses:
    // 0..7: a0..a7 (stammer, mindblown, selfie, eat_dumpling, spicy_tears, crane_kick, hug_panda, plead)
    // 8..11: nervous, point_stream, panic_head, thumbs_up
    // 12..19: b0..b7 (seated_car, highfive, run_chase, dumpling_basket, starry_boba, bow_respect, back_awe, happy_tears)
    morty_acts: Vec<Img>,
    // 7 Shaolin Master poses (0..6)
    master_acts: Vec<Img>,
    // 8 Chinese Supporting Cast NPCs & Live Pandas:
    // 0:shanghai_uncle, 1:street_fan, 2:hotpot_chef, 3:boba_auntie,
    // 4:shenzhen_tech, 5:shaolin_apprentice, 6:munching_panda, 7:waving_baby_panda
    npcs: Vec<Img>,
    rick_trans: HashMap<(usize, usize), [Img; 2]>,
    morty_trans: HashMap<(usize, usize), [Img; 2]>,
    master_trans: HashMap<(usize, usize), [Img; 2]>,
    portals: Vec<Img>,
    drone: Img,
    title: Img,
    locs: Vec<Img>,
    subs: Vec<Img>,
}

fn pick_beat_with_prev(st_t: f32, beats: &[(f32, usize)]) -> (usize, usize, f32) {
    let mut prev = beats[0].1;
    let mut cur = beats[0].1;
    let mut since = st_t;
    for &(bt, id) in beats {
        if st_t >= bt {
            prev = cur;
            cur = id;
            since = st_t - bt;
        }
    }
    (prev, cur, since)
}

fn rick_beats(shot_id: u32) -> &'static [(f32, usize)] {
    match shot_id {
        1 => &[(2.5, 15), (4.2, 0), (5.5, 2), (6.4, 9), (9.8, 1), (12.8, 2), (16.0, 10), (19.0, 14)],
        2 => &[(3.5, 10), (6.5, 5), (9.5, 17), (12.0, 12), (16.5, 13), (19.5, 7), (23.0, 1), (26.0, 15)],
        3 => &[(2.6, 10), (5.5, 14), (8.2, 16), (11.8, 4), (15.5, 11), (19.0, 5), (22.5, 3), (26.0, 11)],
        4 => &[(2.8, 1), (6.0, 6), (9.5, 3), (13.0, 19), (16.5, 17), (20.5, 19), (24.0, 1)],
        5 => &[(0.0, 12), (7.0, 12), (10.5, 18), (14.0, 7), (17.5, 13), (21.0, 19)],
        _ => &[(0.0, 15), (2.8, 0), (5.8, 2), (9.5, 19), (13.5, 10), (16.5, 8)],
    }
}

fn morty_beats(shot_id: u32) -> &'static [(f32, usize)] {
    match shot_id {
        1 => &[(2.5, 0), (4.8, 7), (6.5, 10), (10.2, 8), (13.2, 7), (16.5, 1), (19.0, 14)],
        2 => &[(3.5, 1), (6.2, 15), (9.2, 2), (12.0, 12), (16.5, 13), (19.5, 3), (23.0, 16), (26.0, 11)],
        3 => &[(2.6, 1), (5.5, 14), (8.2, 10), (11.8, 4), (15.5, 16), (19.0, 2), (22.5, 4), (26.0, 7)],
        4 => &[(2.8, 17), (6.0, 5), (9.5, 1), (13.0, 6), (16.5, 19), (20.5, 2), (24.0, 6)],
        5 => &[(0.0, 12), (7.0, 12), (10.5, 18), (14.0, 9), (17.5, 13), (21.0, 11)],
        _ => &[(0.0, 6), (3.5, 19), (7.2, 7), (11.5, 0), (15.5, 7)],
    }
}

fn master_beats() -> &'static [(f32, usize)] {
    &[(0.0, 0), (3.2, 1), (6.2, 2), (9.5, 3), (12.0, 4)]
}

fn build_16f_walk(raw8: &[AlignedCel]) -> Vec<Img> {
    let mut mids: Vec<Option<AlignedCel>> = vec![None; 8];
    std::thread::scope(|s| {
        for (i, slot) in mids.iter_mut().enumerate() {
            let a = &raw8[i];
            let b = &raw8[(i + 1) % 8];
            s.spawn(move || {
                *slot = Some(synthesize_cel_inbetween(a, b, 0.5));
            });
        }
    });
    let mut out = Vec::with_capacity(16);
    for i in 0..8 {
        out.push(img_from_aligned(raw8[i].clone()));
        out.push(img_from_aligned(mids[i].take().unwrap()));
    }
    out
}

fn build_transition_bank(acts: &[AlignedCel], pairs: &[(usize, usize)]) -> HashMap<(usize, usize), [Img; 2]> {
    let uniq: Vec<(usize, usize)> = pairs
        .iter()
        .copied()
        .filter(|&(a, b)| a != b && a < acts.len() && b < acts.len())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let mut results: Vec<Option<[Img; 2]>> = (0..uniq.len()).map(|_| None).collect();
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(8);
    let chunk = (uniq.len() + threads - 1) / threads.max(1);
    std::thread::scope(|s| {
        for (ti, sl) in results.chunks_mut(chunk.max(1)).enumerate() {
            let base = ti * chunk.max(1);
            let uniq_ref = &uniq;
            s.spawn(move || {
                for (off, slot) in sl.iter_mut().enumerate() {
                    let (a, b) = uniq_ref[base + off];
                    let m1 = img_from_aligned(synthesize_cel_inbetween(&acts[a], &acts[b], 0.33));
                    let m2 = img_from_aligned(synthesize_cel_inbetween(&acts[a], &acts[b], 0.67));
                    *slot = Some([m1, m2]);
                }
            });
        }
    });
    let mut map = HashMap::new();
    for (pair, res) in uniq.into_iter().zip(results.into_iter()) {
        if let Some(imgs) = res {
            map.insert(pair, imgs);
        }
    }
    map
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
    amb: [f32; 3],
    rim_rgb: [u8; 3],
    rim_dir: f32,
    rim_str: f32,
) {
    let p = PuppetDeformParams {
        foot_x: x,
        foot_y: y,
        scale: sc,
        flip_x: flip,
        breathe: (t * 2.5 + seed).sin() * 0.015,
        squash_y: (t * 5.0 + seed).sin().abs() * 0.014,
        torso_lean: (t * 1.8 + seed).sin() * 0.024,
        head_tilt: (t * 3.2 + seed).cos() * 0.035,
        walk_phase: 0.0,
        walk_blend: 0.0,
        ambient_rgb: amb,
        ambient_strength: 0.18,
        rim_rgb,
        rim_dir_x: rim_dir,
        rim_strength: rim_str * 0.85,
        flush_strength: 0.0,
        shadow_opacity: 0.42,
    };
    render_deformed_cel_puppet(buf, W, H, &npc.px, npc.w, npc.h, &p, None);
}

fn select_pose_with_inbetween<'a>(
    prev_id: usize,
    cur_id: usize,
    since_sec: f32,
    acts: &'a [Img],
    trans: &'a HashMap<(usize, usize), [Img; 2]>,
) -> &'a Img {
    let since_f = (since_sec * FPS as f32).floor() as i32;
    if prev_id != cur_id && since_f >= 0 && since_f < 2 {
        if let Some(pair) = trans.get(&(prev_id, cur_id)) {
            return &pair[since_f as usize];
        }
    }
    &acts[cur_id.min(acts.len() - 1)]
}

fn render_shot_scene(
    shot_id: u32,
    f: u32,
    t: f32,
    st_t: f32,
    shot_dur: f32,
    active_spk: &str,
    talking_energy: f32,
    a: &Assets,
) -> Vec<u8> {
    // 9-Location Multi-Cutaway Director Routing (3-5s TV editorial rhythm!)
    let (bg_idx, is_cutaway) = match shot_id {
        1 | 6 => (0, false),
        2 => if st_t >= 12.0 && st_t < 19.5 { (5, true) } else { (1, false) }, // Shanghai Bund <-> 350 KM/H HSR Cabin!
        3 => if st_t >= 8.2 && st_t < 19.0 { (6, true) } else { (2, false) },  // Chongqing 8D <-> 9-Grid Hotpot Table!
        4 => if st_t >= 13.0 { (7, true) } else { (3, false) },                // Shaolin Temple <-> Chengdu Panda Sanctuary!
        5 => if st_t < 10.5 { (8, true) } else { (4, false) },                 // Shenzhen Robotaxi Cabin <-> Shenzhen Bay Drone Dragon!
        _ => (0, false),
    };

    let mut buf = a.bgs[bg_idx].px.clone();
    let amb = a.ambients[bg_idx];

    let is_mcu = !is_cutaway && active_spk != "" && (st_t > 6.5 && (st_t % 9.5) < 3.4);
    if is_mcu {
        apply_box_dof_blur(&mut buf, W, H, 3);
    }

    // Dynamic Environmental Animation per Location!
    {
        let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
        match bg_idx {
            0 => {
                // Garage oscilloscope + beaker bubbles + portal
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
                // Shanghai Bund: neon river reflections + 350 km/h HSR streak + closing portal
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
                // Fuxing HSR Cabin: high-speed neon streaks flashing outside windows!
                for k in 0..8 {
                    let sx = ((1920.0 - ((t * 1400.0 + k as f32 * 320.0) % 2100.0)) as f32).clamp(20.0, 1880.0);
                    let sy = 360.0 + (k % 4) as f32 * 52.0;
                    let col = if k % 2 == 0 { [80, 245, 255, 130] } else { [255, 90, 220, 130] };
                    cb.fill_capsule([sx - 110.0, sy], [sx + 110.0, sy], 4.5, col, None);
                }
            }
            2 => {
                // Chongqing 8D: Liziba monorail + lantern bokeh + Meituan delivery drone
                let tr_u = (t * 0.16) % 1.0;
                let tx = 1480.0 + (1.0 - tr_u) * 420.0;
                let ty = 740.0 - tr_u * 210.0;
                cb.fill_capsule([tx - 65.0, ty + 28.0], [tx + 65.0, ty - 28.0], 16.0, [235, 240, 248, 235], Some(([22, 24, 28, 255], 3.0)));
                let dx = 1580.0 - (st_t * 42.0).min(620.0) + (t * 2.6).sin() * 26.0;
                let dy = 235.0 + (t * 4.2).cos() * 18.0;
                blit_sprite_scaled(cb.px, &a.drone, dx, dy, 1.08, 1.0);
            }
            6 => {
                // Chongqing Hotpot Restaurant: rising spicy red steam & lantern bokeh!
                for k in 0..10 {
                    let phase = (t * 0.45 + k as f32 * 0.21) % 1.0;
                    let sx = 760.0 + (k % 5) as f32 * 95.0 + (t * 2.5 + k as f32).sin() * 18.0;
                    let sy = 760.0 - phase * 260.0;
                    cb.fill_ellipse(sx, sy, 28.0, 20.0, [255, 232, 214, ((1.0 - phase) * 85.0) as u8], None);
                }
            }
            3 | 7 => {
                // Shaolin / Chengdu Panda Base: golden sunbeams + swaying bamboo fronds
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
                // Shenzhen Bay: 3D Drone Dragon + shimmering bay reflections
                for i in 0..42 {
                    let u = i as f32 / 42.0;
                    let dx = 160.0 + u * 1600.0;
                    let dy = 215.0 + (u * 8.5 - t * 3.8).sin() * 78.0 + (u * 3.0 + t).cos() * 18.0;
                    let r = 10.5 - (u - 0.5).abs() * 6.5;
                    let col = if i % 3 == 0 { [56, 245, 255, 235] } else if i % 3 == 1 { [255, 82, 228, 225] } else { [255, 234, 92, 235] };
                    cb.fill_ellipse(dx, dy, r * 1.8, r * 1.8, [col[0], col[1], col[2], 65], None);
                    cb.fill_ellipse(dx, dy, r, r, col, None);
                }
                for k in 0..18 {
                    let rx = 200.0 + k as f32 * 96.0 + (t * 2.6 + k as f32).sin() * 20.0;
                    let ry = 835.0 + (k % 4) as f32 * 24.0;
                    cb.fill_capsule([rx - 28.0, ry], [rx + 28.0, ry], 3.0, [68, 228, 255, 82], None);
                }
            }
            8 => {
                // Robotaxi Interior: pulsing cyan autopilot ring glow around self-turning wheel!
                let pulse = 0.55 + 0.45 * (t * 5.0).sin();
                cb.fill_ellipse(635.0, 565.0, 125.0, 125.0, [48, 240, 255, (pulse * 52.0) as u8], None);
            }
            _ => {}
        }
    }

    let (rim_rgb, rim_dir_x, rim_str) = match bg_idx {
        0 => ([88, 255, 112], 1.0, if shot_id == 1 && st_t > 6.0 { 0.68 } else { 0.26 }),
        1 | 5 => ([78, 238, 255], -1.0, 0.50),
        2 | 6 => ([255, 148, 62], -1.0, 0.56),
        3 | 7 => ([255, 228, 138], 1.0, 0.36),
        _ => ([72, 235, 255], 1.0, 0.54),
    };

    // LIVE CHINESE SUPPORTING CAST & PANDAS (Populates every city with authentic warmth!)
    match bg_idx {
        1 => {
            // Shanghai Bund: smiling dumpling uncle + excited street fan + laughing boba auntie!
            draw_npc(&mut buf, &a.npcs[0], 265.0, 960.0, 0.88, false, t, 0.4, amb, rim_rgb, 1.0, rim_str);
            draw_npc(&mut buf, &a.npcs[1], 1620.0, 955.0, 0.86, true, t, 1.7, amb, rim_rgb, -1.0, rim_str);
            draw_npc(&mut buf, &a.npcs[3], 1435.0, 945.0, 0.84, true, t, 3.1, amb, rim_rgb, -1.0, rim_str);
        }
        2 => {
            // Chongqing 8D: excited fan waving & filming!
            draw_npc(&mut buf, &a.npcs[1], 240.0, 965.0, 0.86, false, t, 2.2, amb, rim_rgb, 1.0, rim_str);
        }
        6 => {
            // Chongqing Hotpot Restaurant: cheerful hotpot chef raising ladle!
            draw_npc(&mut buf, &a.npcs[2], 1610.0, 975.0, 0.96, true, t, 1.1, amb, rim_rgb, -1.0, rim_str);
        }
        3 => {
            // Shaolin Courtyard: young Shaolin apprentice doing flying kung-fu kick!
            draw_npc(&mut buf, &a.npcs[5], 1630.0, 960.0, 0.88, true, t, 0.8, amb, rim_rgb, -1.0, rim_str);
        }
        7 => {
            // Chengdu Panda Base: adorable munching giant panda + waving baby panda right in the bamboo!
            draw_npc(&mut buf, &a.npcs[6], 335.0, 985.0, 1.15, false, t, 0.5, amb, rim_rgb, 1.0, rim_str);
            draw_npc(&mut buf, &a.npcs[7], 1590.0, 985.0, 1.08, true, t, 2.4, amb, rim_rgb, -1.0, rim_str);
        }
        4 => {
            // Shenzhen Bay: cool Shenzhen tech guy + excited fan waving!
            draw_npc(&mut buf, &a.npcs[4], 255.0, 960.0, 0.88, false, t, 1.3, amb, rim_rgb, 1.0, rim_str);
            draw_npc(&mut buf, &a.npcs[1], 1665.0, 958.0, 0.85, true, t, 3.6, amb, rim_rgb, -1.0, rim_str);
        }
        _ => {}
    }

    // 16-frame TRUE 24fps walk cycle indices!
    let walk_idx_r = (f % 16) as usize;
    let walk_idx_m = ((f + 5) % 16) as usize;

    let (r_x, r_y, m_x, m_y, r_sc, m_sc, r_is_walk, r_prev, r_cur, r_since, m_is_walk, m_prev, m_cur, m_since) = match shot_id {
        1 => {
            let walk_in = (st_t / 2.5).clamp(0.0, 1.0);
            let walk_out = ((st_t - (shot_dur - 2.6)) / 2.6).clamp(0.0, 1.0);
            let rx = 560.0 + walk_in * 500.0 + walk_out * 380.0;
            let mx = 220.0 + walk_in * 350.0 + walk_out * 420.0;
            let w = st_t < 2.5 || st_t > shot_dur - 2.6;
            let (rp, rc, rs) = pick_beat_with_prev(st_t, rick_beats(1));
            let (mp, mc, ms) = pick_beat_with_prev(st_t, morty_beats(1));
            (rx, 975.0, mx, 970.0, 1.06, 1.05, w, rp, rc, rs, w, mp, mc, ms)
        }
        2 => {
            let (rp, rc, rs) = pick_beat_with_prev(st_t, rick_beats(2));
            let (mp, mc, ms) = pick_beat_with_prev(st_t, morty_beats(2));
            if bg_idx == 5 {
                // Inside 350 km/h HSR cabin!
                (1280.0, 995.0, 680.0, 985.0, 1.12, 1.12, false, rp, rc, rs, false, mp, mc, ms)
            } else {
                let w1 = (st_t / 3.5).clamp(0.0, 1.0);
                let rx = 440.0 + w1 * 640.0;
                let mx = 300.0 + w1 * 380.0;
                let w = st_t < 3.5;
                (rx, 980.0, mx, 975.0, 1.05, 1.04, w, rp, rc, rs, w, mp, mc, ms)
            }
        }
        3 => {
            let (rp, rc, rs) = pick_beat_with_prev(st_t, rick_beats(3));
            let (mp, mc, ms) = pick_beat_with_prev(st_t, morty_beats(3));
            if bg_idx == 6 {
                // Inside Chongqing Hotpot restaurant!
                (1180.0, 985.0, 520.0, 980.0, 1.08, 1.06, false, rp, rc, rs, false, mp, mc, ms)
            } else {
                let w1 = (st_t / 2.6).clamp(0.0, 1.0);
                let rx = 860.0 + w1 * 360.0;
                let mx = 420.0 + w1 * 260.0;
                let w = st_t < 2.6;
                (rx, 980.0, mx, 975.0, 1.05, 1.04, w, rp, rc, rs, w, mp, mc, ms)
            }
        }
        4 => {
            let (rp, rc, rs) = pick_beat_with_prev(st_t, rick_beats(4));
            let (mp, mc, ms) = pick_beat_with_prev(st_t, morty_beats(4));
            if bg_idx == 7 {
                // Inside Chengdu Giant Panda Sanctuary!
                (1230.0, 985.0, 770.0, 980.0, 1.06, 1.06, false, rp, rc, rs, false, mp, mc, ms)
            } else {
                let w1 = (st_t / 2.8).clamp(0.0, 1.0);
                let rx = 1040.0 + w1 * 260.0;
                let mx = 700.0 + w1 * 220.0;
                let w = st_t < 2.8;
                (rx, 975.0, mx, 972.0, 1.05, 1.04, w, rp, rc, rs, w, mp, mc, ms)
            }
        }
        5 => {
            let (rp, rc, rs) = pick_beat_with_prev(st_t, rick_beats(5));
            let (mp, mc, ms) = pick_beat_with_prev(st_t, morty_beats(5));
            if bg_idx == 8 {
                // Inside Shenzhen Driverless Robotaxi Cabin (seated in back looking forward!)
                (1360.0, 1020.0, 560.0, 1015.0, 1.15, 1.15, false, rp, rc, rs, false, mp, mc, ms)
            } else {
                let w_bay = ((st_t - 10.5) / 3.5).clamp(0.0, 1.0);
                let rx = 980.0 + w_bay * 260.0;
                let mx = 620.0 + w_bay * 200.0;
                let w = st_t >= 10.5 && st_t < 13.5;
                (rx, 980.0, mx, 975.0, 1.05, 1.04, w, rp, rc, rs, w, mp, mc, ms)
            }
        }
        _ => {
            let (rp, rc, rs) = pick_beat_with_prev(st_t, rick_beats(6));
            let (mp, mc, ms) = pick_beat_with_prev(st_t, morty_beats(6));
            (1290.0, 975.0, 720.0, 972.0, 1.06, 1.05, false, rp, rc, rs, false, mp, mc, ms)
        }
    };

    // Shaolin Master (in Shaolin Temple bg_idx == 3)
    if bg_idx == 3 {
        let (ma_prev, ma_cur, ma_since) = pick_beat_with_prev(st_t, master_beats());
        let ma_img = select_pose_with_inbetween(ma_prev, ma_cur, ma_since, &a.master_acts, &a.master_trans);
        let ma_pop = (-ma_since * 10.0).exp() * 0.04;
        let ma_talk = if active_spk == "master" { talking_energy } else { 0.0 };
        let mp = PuppetDeformParams {
            foot_x: 420.0,
            foot_y: 970.0,
            scale: 1.03,
            flip_x: false,
            breathe: (t * 2.2).sin() * 0.012,
            squash_y: ma_pop + ma_talk * (t * 14.0).sin().abs() * 0.018,
            torso_lean: (t * 1.4).sin() * 0.018,
            head_tilt: ma_talk * (t * 5.2).sin() * 0.045,
            walk_phase: 0.0,
            walk_blend: 0.0,
            ambient_rgb: amb,
            ambient_strength: 0.16,
            rim_rgb,
            rim_dir_x: 1.0,
            rim_strength: rim_str,
            flush_strength: 0.0,
            shadow_opacity: 0.44,
        };
        render_deformed_cel_puppet(&mut buf, W, H, &ma_img.px, ma_img.w, ma_img.h, &mp, None);
    }

    // Morty
    let morty_img = if m_is_walk {
        &a.morty_walks_16[walk_idx_m]
    } else {
        select_pose_with_inbetween(m_prev, m_cur, m_since, &a.morty_acts, &a.morty_trans)
    };
    let m_pop = if m_is_walk { 0.0 } else { (-m_since * 11.0).exp() * 0.048 };
    let morty_talk = if active_spk == "morty" { talking_energy } else { 0.0 };
    let morty_p = PuppetDeformParams {
        foot_x: m_x,
        foot_y: m_y,
        scale: m_sc,
        flip_x: false,
        breathe: (t * 2.8 + 0.7).sin() * 0.014,
        squash_y: m_pop + morty_talk * (t * 18.0).sin().abs() * 0.026,
        torso_lean: if m_is_walk { 0.025 } else { morty_talk * (t * 6.0).sin() * 0.024 },
        head_tilt: morty_talk * (t * 7.5).sin() * 0.056 + (t * 1.9).sin() * 0.018,
        walk_phase: 0.0,
        walk_blend: 0.0,
        ambient_rgb: amb,
        ambient_strength: 0.16,
        rim_rgb,
        rim_dir_x,
        rim_strength: rim_str,
        flush_strength: if !m_is_walk && m_cur == 4 { 0.35 + (t * 7.0).sin().abs() * 0.25 } else { 0.0 },
        shadow_opacity: if bg_idx == 8 || bg_idx == 5 { 0.25 } else { 0.45 },
    };
    render_deformed_cel_puppet(&mut buf, W, H, &morty_img.px, morty_img.w, morty_img.h, &morty_p, None);

    // Rick
    let rick_img = if r_is_walk {
        &a.rick_walks_16[walk_idx_r]
    } else {
        select_pose_with_inbetween(r_prev, r_cur, r_since, &a.rick_acts, &a.rick_trans)
    };
    let r_pop = if r_is_walk { 0.0 } else { (-r_since * 11.0).exp() * 0.045 };
    let rick_talk = if active_spk == "rick" { talking_energy } else { 0.0 };
    let rick_p = PuppetDeformParams {
        foot_x: r_x,
        foot_y: r_y,
        scale: r_sc,
        flip_x: false,
        breathe: (t * 2.4).sin() * 0.013,
        squash_y: r_pop + rick_talk * (t * 16.0).sin().abs() * 0.024,
        torso_lean: if r_is_walk { 0.025 } else { rick_talk * (t * 5.5).sin() * 0.022 },
        head_tilt: rick_talk * (t * 6.8).sin() * 0.050 + (t * 1.6).cos() * 0.016,
        walk_phase: 0.0,
        walk_blend: 0.0,
        ambient_rgb: amb,
        ambient_strength: 0.16,
        rim_rgb,
        rim_dir_x,
        rim_strength: rim_str,
        flush_strength: if !r_is_walk && (r_cur == 4 || r_cur == 11) { 0.35 + (t * 7.0).sin().abs() * 0.25 } else { 0.0 },
        shadow_opacity: if bg_idx == 8 || bg_idx == 5 { 0.25 } else { 0.46 },
    };
    render_deformed_cel_puppet(&mut buf, W, H, &rick_img.px, rick_img.w, rick_img.h, &rick_p, None);

    // Cel VFX (Portal Lightning / Spicy Smoke)
    if shot_id == 1 && st_t > 6.1 {
        let mut fx = vec![0u8; (W * H * 4) as usize];
        let params = CelFxParams {
            kind: CelFxKind::CelLightning,
            canvas_w: W,
            canvas_h: H,
            start_frame: 0,
            duration_frames: 24,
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
    } else if shot_id == 3 && !r_is_walk && (r_cur == 4 || r_cur == 11 || r_cur == 16) {
        let mut fx = vec![0u8; (W * H * 4) as usize];
        let params = CelFxParams {
            kind: CelFxKind::CelSmoke,
            canvas_w: W,
            canvas_h: H,
            start_frame: 0,
            duration_frames: 24,
            origin_uv: [r_x / W as f32, (250.0 - ((t * 40.0) % 45.0)) / H as f32],
            scale: 0.72,
            lit_color: [255, 250, 244, 215],
            shade_color: [214, 206, 202, 185],
            outline_color: [44, 38, 36, 175],
            seed: 99,
            count: 5,
        };
        rasterize_cel_fx(&mut fx, &params, f % 24);
        alpha_over_full(&mut buf, &fx);
    }

    let mut cam_cx = W as f32 * 0.5 + (t * 0.65).sin() * 14.0;
    let mut cam_cy = H as f32 * 0.5 + (t * 0.5).cos() * 8.0;
    let mut zoom = if is_cutaway { 1.04 } else { 1.03 + (st_t * 0.008).min(0.06) };
    if is_mcu {
        zoom = 1.18;
        if active_spk == "rick" {
            cam_cx = (r_x * 0.72 + W as f32 * 0.28).clamp(W as f32 * 0.42, W as f32 * 0.58);
            cam_cy = H as f32 * 0.47;
        } else if active_spk == "morty" {
            cam_cx = (m_x * 0.72 + W as f32 * 0.28).clamp(W as f32 * 0.42, W as f32 * 0.58);
            cam_cy = H as f32 * 0.49;
        }
    }
    let shake_amp = if (shot_id == 1 && st_t > 6.1 && st_t < 7.4) || (bg_idx == 5) {
        3.2
    } else {
        1.0
    };

    let mut final_buf = vec![0u8; (W * H * 4) as usize];
    apply_camera(
        &buf,
        &mut final_buf,
        cam_cx,
        cam_cy,
        zoom,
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
    let shot_dur = (sh.end - sh.start).max(1.0);

    let mut active_spk = "";
    let mut active_sub: Option<usize> = None;
    for &(idx, ln) in flat_lines {
        if t >= ln.t0 && t <= ln.t1 {
            active_spk = ln.spk.as_str();
            active_sub = Some(idx);
            break;
        }
    }
    let (_vis, talking_energy) = visemes.get(f as usize).copied().unwrap_or((Viseme::Closed, 0.0));

    let mut final_buf = render_shot_scene(shot_id, f, t, st_t, shot_dur, active_spk, talking_energy, a);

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
        let prev_buf = render_shot_scene(prev_sid, f, t, prev_dur, prev_dur, "", 0.0, a);
        let u = (st_t / 0.50).clamp(0.0, 1.0);
        let k = u * u * (3.0 - 2.0 * u);
        let inv = 1.0 - k;
        for (d, p) in final_buf.chunks_exact_mut(4).zip(prev_buf.chunks_exact(4)) {
            d[0] = (d[0] as f32 * k + p[0] as f32 * inv) as u8;
            d[1] = (d[1] as f32 * k + p[1] as f32 * inv) as u8;
            d[2] = (d[2] as f32 * k + p[2] as f32 * inv) as u8;
        }
    }

    apply_cinema_grade(&mut final_buf, W, H, 0.15, 0.16, 2.0, f);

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
    let wav_in = format!("{ASSET_DIR}/master_rm_tts.wav");
    let (sr, pcm) = read_wav_pcm16(&wav_in);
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
        load_img("bg_robotaxi_interior.png"),
    ];
    let ambients: Vec<[f32; 3]> = bgs
        .iter()
        .map(|b| {
            let (amb, _) = sample_bg_ambient_rgb(&b.px, b.w, b.h);
            [
                amb[0] as f32 / 255.0,
                amb[1] as f32 / 255.0,
                amb[2] as f32 / 255.0,
            ]
        })
        .collect();

    let load_aligned = |name: &str| {
        let im = load_img(name);
        to_aligned_cel(&im.px, im.w, im.h)
    };

    println!("[v7-full-tv-1080p] Loading 71 hand-drawn 2K cels + 9 broadcast locations & synthesizing 24fps optical-flow in-betweens...");
    let r_w8: Vec<AlignedCel> = (0..8).map(|k| load_aligned(&format!("rick_w_{k}.png"))).collect();
    let m_w8: Vec<AlignedCel> = (0..8).map(|k| load_aligned(&format!("morty_w_{k}.png"))).collect();
    let rick_walks_16 = build_16f_walk(&r_w8);
    let morty_walks_16 = build_16f_walk(&m_w8);

    let mut r_acts_al: Vec<AlignedCel> = (0..8).map(|k| load_aligned(&format!("rick_a_{k}.png"))).collect();
    r_acts_al.extend([
        load_aligned("rick_idle.png"),
        load_aligned("rick_fire.png"),
        load_aligned("rick_walk.png"),
        load_aligned("rick_spicy.png"),
    ]);
    r_acts_al.extend((0..8).map(|k| load_aligned(&format!("rick_b_{k}.png"))));

    let mut m_acts_al: Vec<AlignedCel> = (0..8).map(|k| load_aligned(&format!("morty_a_{k}.png"))).collect();
    m_acts_al.extend([
        load_aligned("morty_nervous.png"),
        load_aligned("morty_stream.png"),
        load_aligned("morty_panic.png"),
        load_aligned("morty_happy.png"),
    ]);
    m_acts_al.extend((0..8).map(|k| load_aligned(&format!("morty_b_{k}.png"))));

    let mut ma_acts_al: Vec<AlignedCel> = (0..6).map(|k| load_aligned(&format!("master_a_{k}.png"))).collect();
    ma_acts_al.push(load_aligned("master_idle.png"));

    let mut r_pairs = Vec::new();
    let mut m_pairs = Vec::new();
    for sid in 1..=6u32 {
        let rb = rick_beats(sid);
        for w in rb.windows(2) { r_pairs.push((w[0].1, w[1].1)); }
        let mb = morty_beats(sid);
        for w in mb.windows(2) { m_pairs.push((w[0].1, w[1].1)); }
    }
    let ma_pairs: Vec<(usize, usize)> = master_beats().windows(2).map(|w| (w[0].1, w[1].1)).collect();

    let rick_trans = build_transition_bank(&r_acts_al, &r_pairs);
    let morty_trans = build_transition_bank(&m_acts_al, &m_pairs);
    let master_trans = build_transition_bank(&ma_acts_al, &ma_pairs);
    println!(
        "[v7-full-tv-1080p] Ready! 9 locations + 71 cels + {} Rick / {} Morty / {} Master optical-flow transitions!",
        rick_trans.len(),
        morty_trans.len(),
        master_trans.len()
    );

    let assets = Assets {
        bgs,
        ambients,
        rick_walks_16,
        morty_walks_16,
        rick_acts: r_acts_al.into_iter().map(img_from_aligned).collect(),
        morty_acts: m_acts_al.into_iter().map(img_from_aligned).collect(),
        master_acts: ma_acts_al.into_iter().map(img_from_aligned).collect(),
        npcs: (0..8).map(|k| load_img(&format!("npc_{k}.png"))).collect(),
        rick_trans,
        morty_trans,
        master_trans,
        portals: (0..4).map(|k| load_img(&format!("portal_{k}.png"))).collect(),
        drone: load_img("drone.png"),
        title: load_img("title_rm.png"),
        locs: (1..=6).map(|k| load_img(&format!("loc_{k}.png"))).collect(),
        subs: (0..flat_lines.len())
            .map(|k| load_img(&format!("sub_{k}.png")))
            .collect(),
    };

    // Capture 12 diverse QA frames showcasing ALL 9 locations + Live NPCs + New Poses!
    let qa_dir = PathBuf::from("/tmp/rm_v7_tv_qa");
    std::fs::create_dir_all(&qa_dir).ok();
    let qa_offsets: [(u32, f32); 12] = [
        (1, 3.0),  (1, 7.2),   // Garage burp & portal fire
        (2, 7.2),  (2, 13.5),  // Shanghai Bund w/ NPCs & 350 KM/H HSR Interior Cutaway!
        (3, 6.2),  (3, 10.5),  // Chongqing 8D Panic Run & 9-Grid Hotpot Table w/ Chef Cutaway!
        (4, 7.2),  (4, 15.0),  // Shaolin Martial Arts w/ Apprentice & Chengdu Panda Sanctuary w/ Live Pandas!
        (5, 3.5),  (5, 18.2),  // Shenzhen Robotaxi Interior Cutaway & Shenzhen Bay Drone Dragon w/ High-Five & NPCs!
        (6, 1.2),  (6, 10.5),  // Garage Finale Burp/Panda & Warm Smile/Plead!
    ];
    let qa_targets: Vec<u32> = qa_offsets
        .iter()
        .map(|&(sid, off)| {
            let sh = &meta.shots[&sid.to_string()];
            ((sh.start + off).min(sh.end - 0.5) * FPS as f32).round() as u32
        })
        .collect();

    let out_mp4 = format!("{OUT_DIR}/rick_morty_china_v7_full_tv_1080p.mp4");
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
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(8);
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
            println!(
                "  [v7-full-tv-1080p] {f}/{n_frames} frames ({:.0}%)",
                f as f32 * 100.0 / n_frames as f32
            );
        }
    }
    drop(stdin);
    let st = ff.wait().expect("wait ffmpeg");
    assert!(st.success(), "ffmpeg failed");
    println!(
        "[MP4 DONE] {out_mp4} ({W}x{H}, {n_frames} frames, {:.2}s)",
        meta.total_dur
    );
}
