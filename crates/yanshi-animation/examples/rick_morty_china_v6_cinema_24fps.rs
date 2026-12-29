//! V6 纯逐帧电影级 24fps 1080p 成片：《RICK & MORTY: CHINA DIMENSION — CINEMA 24FPS MASTER》
//!
//! 真正拉满 `yanshi-animation` 电影级逐帧赛璐珞管线：
//! - 47 套 2K 精抠原画 + **`synthesize_cel_inbetween`（双向金字塔前向平流光流补帧）**：
//!   - 瑞克 & 莫蒂 8 帧手绘走路循环 -> 自动合成 **16 帧真 24fps 一拍一（On 1s）丝滑步态**！
//!   - 全片 6 幕所有表演换姿点（瑞克/莫蒂/少林大师）-> 并行预合成 **t=0.33 / t=0.67 双向光流过渡中间帧**，彻底消除硬切感！
//! - 电影级视觉润色（`apply_cinema_grade`）：35mm 光学高光晕染（Halation）+ 影院柔和暗角 + 有机胶片颗粒
//! - 场景转场：车库↔中国采用 **荧光绿传送门闪白转场**，中国各大城市间采用 **12 帧（0.5s）电影叠化转场**
//! - 中近景 MCU `apply_box_dof_blur` 景深虚化 + 6 大场景全动态环境层 + EBU R128 英文广播级配音！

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
const ASSET_DIR: &str = "/tmp/rm_v5_studio_assets";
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
    bgs: Vec<Img>,
    ambients: Vec<[f32; 3]>,
    // 16-frame TRUE 24fps optical-flow synthesized walk cycles!
    rick_walks_16: Vec<Img>,
    morty_walks_16: Vec<Img>,
    rick_acts: Vec<Img>,
    morty_acts: Vec<Img>,
    master_acts: Vec<Img>,
    // Pre-synthesized optical-flow acting transition in-betweens: (prev_id, next_id) -> [t=0.33, t=0.67]
    rick_trans: HashMap<(usize, usize), [Img; 2]>,
    morty_trans: HashMap<(usize, usize), [Img; 2]>,
    master_trans: HashMap<(usize, usize), [Img; 2]>,
    portals: Vec<Img>,
    drone: Img,
    title: Img,
    locs: Vec<Img>,
    subs: Vec<Img>,
}

/// 返回 (prev_pose_id, cur_pose_id, since_sec)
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
        1 => &[(2.8, 0), (4.5, 2), (6.2, 9), (9.5, 1), (12.2, 2), (15.0, 10), (18.0, 0)],
        2 => &[(4.2, 10), (7.2, 7), (10.8, 5), (14.5, 2), (18.5, 1), (22.5, 5), (26.0, 0)],
        3 => &[(3.0, 10), (6.2, 4), (10.5, 11), (14.5, 3), (18.0, 5), (22.5, 4), (26.5, 11)],
        4 => &[(3.2, 1), (7.0, 6), (11.5, 3), (15.5, 1), (20.0, 7), (24.0, 2)],
        5 => &[(4.5, 7), (8.5, 3), (12.5, 2), (17.0, 1), (21.0, 10)],
        _ => &[(0.0, 0), (3.0, 2), (7.0, 10), (11.5, 1), (16.0, 8)],
    }
}

fn morty_beats(shot_id: u32) -> &'static [(f32, usize)] {
    match shot_id {
        1 => &[(2.8, 0), (5.0, 7), (6.4, 10), (10.0, 8), (13.0, 7), (16.2, 1)],
        2 => &[(4.2, 1), (7.0, 2), (10.5, 9), (14.0, 3), (18.0, 2), (22.0, 11), (25.5, 3)],
        3 => &[(3.0, 1), (6.5, 10), (10.0, 2), (14.0, 4), (18.5, 7), (22.5, 4), (26.0, 1)],
        4 => &[(3.2, 0), (6.8, 5), (11.2, 1), (15.0, 6), (20.0, 2), (24.0, 6)],
        5 => &[(4.5, 9), (8.2, 1), (12.0, 2), (16.5, 11), (20.5, 9)],
        _ => &[(0.0, 6), (3.8, 11), (7.5, 7), (12.5, 0), (16.5, 7)],
    }
}

fn master_beats() -> &'static [(f32, usize)] {
    &[(0.0, 0), (3.5, 1), (7.5, 2), (11.5, 3), (15.5, 4), (20.0, 5)]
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

fn draw_env_animation(buf: &mut [u8], shot_id: u32, t: f32, st_t: f32, f: u32, a: &Assets) {
    let mut cb = CelDrawBuf { w: W, h: H, px: buf };
    match shot_id {
        1 => {
            for k in 0..18 {
                let x0 = 248.0 + k as f32 * 5.2;
                let y0 = 665.0 + (t * 9.0 + k as f32 * 0.7).sin() * 14.0;
                let y1 = 665.0 + (t * 9.0 + (k + 1) as f32 * 0.7).sin() * 14.0;
                cb.fill_capsule([x0, y0], [x0 + 5.2, y1], 1.8, [92, 255, 138, 220], None);
            }
            for b in 0..6 {
                let phase = (t * 0.8 + b as f32 * 0.37) % 1.0;
                let bx = 135.0 + (b as f32 * 13.0) + (t * 3.0 + b as f32).sin() * 6.0;
                let by = 770.0 - phase * 110.0;
                cb.fill_ellipse(bx, by, 5.0, 5.0, [130, 255, 150, ((1.0 - phase) * 190.0) as u8], None);
            }
            let p_open = ((st_t - 6.0) / 1.4).clamp(0.0, 1.0);
            if p_open > 0.01 {
                let sc = p_open * (1.30 + (t * 6.0).sin() * 0.05);
                blit_sprite_scaled(cb.px, &a.portals[((f / 2) % 4) as usize], 1555.0, 565.0, sc, 0.96);
            }
        }
        2 => {
            for k in 0..24 {
                let rx = 180.0 + (k as f32 * 76.0) + (t * 2.4 + k as f32).sin() * 24.0;
                let ry = 805.0 + (k % 5) as f32 * 26.0;
                let col = if k % 2 == 0 { [255, 90, 210, 88] } else { [70, 235, 255, 88] };
                cb.fill_capsule([rx - 32.0, ry], [rx + 32.0, ry], 3.2, col, None);
            }
            let hsr_u = ((t * 0.42) % 1.4) - 0.2;
            if hsr_u > 0.0 && hsr_u < 1.0 {
                let hx = 1920.0 * hsr_u;
                let hy = 655.0 - hsr_u * 26.0;
                cb.fill_capsule([hx - 210.0, hy + 4.0], [hx + 90.0, hy], 7.0, [255, 245, 200, 220], None);
                cb.fill_capsule([hx - 280.0, hy + 5.0], [hx + 40.0, hy + 1.0], 12.0, [110, 225, 255, 95], None);
            }
            let p_fade = (1.0 - (st_t / 6.0)).clamp(0.0, 1.0);
            if p_fade > 0.01 {
                blit_sprite_scaled(cb.px, &a.portals[((f / 2) % 4) as usize], 220.0, 585.0, 1.15 * p_fade, 0.9 * p_fade);
            }
        }
        3 => {
            let tr_u = (t * 0.14) % 1.0;
            let tx = 1480.0 + (1.0 - tr_u) * 420.0;
            let ty = 740.0 - tr_u * 210.0;
            cb.fill_capsule([tx - 65.0, ty + 28.0], [tx + 65.0, ty - 28.0], 16.0, [235, 240, 248, 235], Some(([22, 24, 28, 255], 3.0)));
            cb.fill_capsule([tx - 48.0, ty + 21.0], [tx + 48.0, ty - 21.0], 6.0, [255, 224, 118, 240], None);
            for k in 0..14 {
                let phase = (t * 0.12 + k as f32 * 0.19) % 1.0;
                let lx = 120.0 + (k as f32 * 135.0) + (t * 1.3 + k as f32).sin() * 28.0;
                let ly = 820.0 - phase * 620.0;
                cb.fill_ellipse(lx, ly, 9.0, 9.0, [255, 178, 72, ((1.0 - phase) * 105.0) as u8], None);
            }
            let dx = 1580.0 - (st_t * 36.0).min(620.0) + (t * 2.6).sin() * 26.0;
            let dy = 235.0 + (t * 4.2).cos() * 18.0;
            blit_sprite_scaled(cb.px, &a.drone, dx, dy, 1.08, 1.0);
        }
        4 => {
            for k in 0..18 {
                let phase = (t * 0.08 + k as f32 * 0.17) % 1.0;
                let px = 220.0 + k as f32 * 95.0 + (t * 1.1 + k as f32).sin() * 32.0;
                let py = 180.0 + phase * 640.0;
                cb.fill_ellipse(px, py, 6.0, 6.0, [255, 236, 152, (phase * (1.0 - phase) * 420.0) as u8], None);
            }
            let sway = (t * 2.1).sin() * 26.0;
            for leaf in 0..4 {
                let bx = 1780.0 + leaf as f32 * 35.0;
                let by = 40.0 + leaf as f32 * 55.0;
                cb.fill_capsule([bx, by], [bx - 160.0 + sway, by + 65.0 + sway * 0.3], 14.0, [34, 92, 44, 175], Some(([18, 42, 22, 180], 2.0)));
            }
        }
        5 => {
            for i in 0..42 {
                let u = i as f32 / 42.0;
                let dx = 160.0 + u * 1600.0;
                let dy = 215.0 + (u * 8.5 - t * 3.8).sin() * 78.0 + (u * 3.0 + t).cos() * 18.0;
                let r = 10.5 - (u - 0.5).abs() * 6.5;
                let col = if i % 3 == 0 {
                    [56, 245, 255, 235]
                } else if i % 3 == 1 {
                    [255, 82, 228, 225]
                } else {
                    [255, 234, 92, 235]
                };
                cb.fill_ellipse(dx, dy, r * 1.8, r * 1.8, [col[0], col[1], col[2], 65], None);
                cb.fill_ellipse(dx, dy, r, r, col, None);
            }
            for k in 0..18 {
                let rx = 200.0 + k as f32 * 96.0 + (t * 2.6 + k as f32).sin() * 20.0;
                let ry = 835.0 + (k % 4) as f32 * 24.0;
                cb.fill_capsule([rx - 28.0, ry], [rx + 28.0, ry], 3.0, [68, 228, 255, 82], None);
            }
        }
        _ => {
            for k in 0..18 {
                let x0 = 248.0 + k as f32 * 5.2;
                let y0 = 665.0 + (t * 7.5 + k as f32 * 0.6).sin() * 10.0;
                let y1 = 665.0 + (t * 7.5 + (k + 1) as f32 * 0.6).sin() * 10.0;
                cb.fill_capsule([x0, y0], [x0 + 5.2, y1], 1.8, [92, 255, 138, 210], None);
            }
        }
    }
}

fn select_pose_with_inbetween<'a>(
    prev_id: usize,
    cur_id: usize,
    since_sec: f32,
    acts: &'a [Img],
    trans: &'a HashMap<(usize, usize), [Img; 2]>,
) -> &'a Img {
    // 24fps 真光流过渡帧：换姿前 2 帧播放 t=0.33 与 t=0.67 合成中间帧！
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
    let bg_idx = match shot_id {
        1 | 6 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        _ => 4,
    };
    let mut buf = a.bgs[bg_idx].px.clone();
    let amb = a.ambients[bg_idx];

    let is_mcu = active_spk != "" && (st_t > 7.0 && (st_t % 10.5) < 3.6);
    if is_mcu {
        apply_box_dof_blur(&mut buf, W, H, 3);
    }
    draw_env_animation(&mut buf, shot_id, t, st_t, f, a);

    let (rim_rgb, rim_dir_x, rim_str) = match shot_id {
        1 => ([88, 255, 112], 1.0, if st_t > 6.0 { 0.68 } else { 0.26 }),
        2 => ([78, 238, 255], -1.0, 0.52),
        3 => ([255, 148, 62], -1.0, 0.58),
        4 => ([255, 228, 138], 1.0, 0.38),
        5 => ([72, 235, 255], 1.0, 0.56),
        _ => ([182, 255, 198], 1.0, 0.28),
    };

    // 16-frame TRUE 24fps (On 1s!) optical-flow walk cycle index!
    let walk_idx_r = (f % 16) as usize;
    let walk_idx_m = ((f + 5) % 16) as usize;

    let (r_x, r_y, m_x, m_y, r_is_walk, r_prev, r_cur, r_since, m_is_walk, m_prev, m_cur, m_since) = match shot_id {
        1 => {
            let walk_in = (st_t / 2.8).clamp(0.0, 1.0);
            let walk_out = ((st_t - (shot_dur - 3.0)) / 3.0).clamp(0.0, 1.0);
            let rx = 560.0 + walk_in * 490.0 + walk_out * 380.0;
            let mx = 220.0 + walk_in * 340.0 + walk_out * 420.0;
            let w = st_t < 2.8 || st_t > shot_dur - 3.0;
            let (rp, rc, rs) = pick_beat_with_prev(st_t, rick_beats(1));
            let (mp, mc, ms) = pick_beat_with_prev(st_t, morty_beats(1));
            (rx, 975.0, mx, 970.0, w, rp, rc, rs, w, mp, mc, ms)
        }
        2 => {
            let w1 = (st_t / 4.2).clamp(0.0, 1.0);
            let rx = 380.0 + w1 * 760.0;
            let mx = 220.0 + w1 * 480.0;
            let w = st_t < 4.2;
            let (rp, rc, rs) = pick_beat_with_prev(st_t, rick_beats(2));
            let (mp, mc, ms) = pick_beat_with_prev(st_t, morty_beats(2));
            (rx, 980.0, mx, 975.0, w, rp, rc, rs, w, mp, mc, ms)
        }
        3 => {
            let w1 = (st_t / 3.0).clamp(0.0, 1.0);
            let rx = 860.0 + w1 * 380.0;
            let mx = 360.0 + w1 * 320.0;
            let w = st_t < 3.0;
            let (rp, rc, rs) = pick_beat_with_prev(st_t, rick_beats(3));
            let (mp, mc, ms) = pick_beat_with_prev(st_t, morty_beats(3));
            (rx, 980.0, mx, 975.0, w, rp, rc, rs, w, mp, mc, ms)
        }
        4 => {
            let w1 = (st_t / 3.2).clamp(0.0, 1.0);
            let rx = 1040.0 + w1 * 300.0;
            let mx = 680.0 + w1 * 260.0;
            let w = st_t < 3.2;
            let (rp, rc, rs) = pick_beat_with_prev(st_t, rick_beats(4));
            let (mp, mc, ms) = pick_beat_with_prev(st_t, morty_beats(4));
            (rx, 975.0, mx, 972.0, w, rp, rc, rs, w, mp, mc, ms)
        }
        5 => {
            let w1 = (st_t / 4.5).clamp(0.0, 1.0);
            let rx = 740.0 + w1 * 560.0;
            let mx = 360.0 + w1 * 480.0;
            let w = st_t < 4.5;
            let (rp, rc, rs) = pick_beat_with_prev(st_t, rick_beats(5));
            let (mp, mc, ms) = pick_beat_with_prev(st_t, morty_beats(5));
            (rx, 980.0, mx, 975.0, w, rp, rc, rs, w, mp, mc, ms)
        }
        _ => {
            let (rp, rc, rs) = pick_beat_with_prev(st_t, rick_beats(6));
            let (mp, mc, ms) = pick_beat_with_prev(st_t, morty_beats(6));
            (1290.0, 975.0, 720.0, 972.0, false, rp, rc, rs, false, mp, mc, ms)
        }
    };

    if shot_id == 4 {
        let (ma_prev, ma_cur, ma_since) = pick_beat_with_prev(st_t, master_beats());
        let ma_img = select_pose_with_inbetween(ma_prev, ma_cur, ma_since, &a.master_acts, &a.master_trans);
        let ma_pop = (-ma_since * 10.0).exp() * 0.04;
        let ma_talk = if active_spk == "master" { talking_energy } else { 0.0 };
        let mp = PuppetDeformParams {
            foot_x: 455.0,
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
        scale: 1.05,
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
        shadow_opacity: 0.45,
    };
    render_deformed_cel_puppet(&mut buf, W, H, &morty_img.px, morty_img.w, morty_img.h, &morty_p, None);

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
        scale: 1.06,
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
        shadow_opacity: 0.46,
    };
    render_deformed_cel_puppet(&mut buf, W, H, &rick_img.px, rick_img.w, rick_img.h, &rick_p, None);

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
    } else if shot_id == 3 && !r_is_walk && (r_cur == 4 || r_cur == 11) {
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
    let mut zoom = 1.03 + (st_t * 0.008).min(0.06);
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
    let shake_amp = if (shot_id == 1 && st_t > 6.1 && st_t < 7.4) || (shot_id == 3 && st_t > 10.5 && st_t < 12.2) {
        7.0
    } else {
        1.1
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

    // 电影级场景转场：
    // - 车库↔中国（shot 2 & shot 6 开头 0.45s）：荧光绿传送门闪白转场！
    // - 中国城市之间（shot 3/4/5 开头 0.50s）：平滑电影叠化（Cross-Dissolve）！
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

    // 电影级 35mm 赛璐珞后期润色（高光 Halation + 柔和影院暗角 + 极细有机胶片颗粒）
    apply_cinema_grade(&mut final_buf, W, H, 0.16, 0.18, 2.2, f);

    // 字幕与地标卡叠加在电影调色之上，保持 100% 锐利清晰！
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

    println!("[v6-cinema-24fps] Synthesizing 16-frame 24fps optical-flow walk cycles & acting in-betweens via `synthesize_cel_inbetween`...");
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
    let mut m_acts_al: Vec<AlignedCel> = (0..8).map(|k| load_aligned(&format!("morty_a_{k}.png"))).collect();
    m_acts_al.extend([
        load_aligned("morty_nervous.png"),
        load_aligned("morty_stream.png"),
        load_aligned("morty_panic.png"),
        load_aligned("morty_happy.png"),
    ]);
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
        "[v6-cinema-24fps] Optical-flow synthesis DONE! 16f Rick walk + 16f Morty walk + {} Rick / {} Morty / {} Master acting transitions!",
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

    let qa_dir = PathBuf::from("/tmp/rm_v6_cinema_qa");
    std::fs::create_dir_all(&qa_dir).ok();
    let qa_offsets: [(u32, f32); 12] = [
        (1, 3.6), (1, 7.2),
        (2, 2.2), (2, 15.0),
        (3, 7.5), (3, 15.2),
        (4, 8.2), (4, 16.5),
        (5, 2.5), (5, 9.2),
        (6, 1.5), (6, 8.5),
    ];
    let qa_targets: Vec<u32> = qa_offsets
        .iter()
        .map(|&(sid, off)| {
            let sh = &meta.shots[&sid.to_string()];
            ((sh.start + off).min(sh.end - 0.5) * FPS as f32).round() as u32
        })
        .collect();

    let out_mp4 = format!("{OUT_DIR}/rick_morty_china_v6_cinema_24fps.mp4");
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
                "  [v6-cinema-24fps] {f}/{n_frames} frames ({:.0}%)",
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
