//! V4 广播级 1080p 赛璐珞全动态成片：《RICK & MORTY: CHINA DIMENSION — 1080p STUDIO MASTER》
//! 使用 `yanshi-animation` 引擎原生能力：
//! - `render_deformed_cel_puppet`：高清广播级原画分层骨骼网格变形（步态跨步剪切、躯干呼吸/前倾、头部独立点头、衣摆跟随）
//! - `FaceRigOverlay` + `eval_blink` + `analyze_wav_visemes`：24 kHz 英文配音 6 口型实时唇形同步 + 自然眨眼
//! - `sample_bg_ambient_rgb` + 定向彩色边缘光（传送门荧光绿 / 魔都霓虹青粉 / 山城灯笼暖橙 / 少林柔金 / 深圳无人机青）
//! - `apply_box_dof_blur`：中近景（MCU）背景景深虚化 + 6 大场景全动态环境层（轻轨、高铁流光、水波倒影、无人机巨龙、美团奶茶无人机、车库示波器）
//! - `sakuga::rasterize_cel_fx`（电弧/火星/烟雾）+ EBU R128 广播响度封装！

use serde::Deserialize;
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use yanshi_animation::{
    analyze_wav_visemes, apply_box_dof_blur, eval_blink, load_image_rgba, rasterize_cel_fx,
    render_deformed_cel_puppet, sample_bg_ambient_rgb, CelDrawBuf, CelFxKind, CelFxParams,
    FaceRigOverlay, PuppetDeformParams, Viseme,
};

const W: u32 = 1920;
const H: u32 = 1080;
const FPS: u32 = 24;
const ASSET_DIR: &str = "/tmp/rm_v4_1080p_assets";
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

fn blit_sprite_scaled(
    dst: &mut [u8],
    src: &Img,
    cx: f32,
    cy: f32,
    scale: f32,
    alpha_mul: f32,
) {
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
    rick_idle: Img,
    rick_fire: Img,
    rick_walk: Img,
    rick_spicy: Img,
    morty_nervous: Img,
    morty_stream: Img,
    morty_panic: Img,
    morty_happy: Img,
    master_idle: Img,
    portals: Vec<Img>,
    drone: Img,
    title: Img,
    locs: Vec<Img>,
    subs: Vec<Img>,
}

fn draw_env_animation(buf: &mut [u8], shot_id: u32, t: f32, st_t: f32, f: u32, a: &Assets) {
    let mut cb = CelDrawBuf {
        w: W,
        h: H,
        px: buf,
    };
    match shot_id {
        1 => {
            // 车库：脉冲示波器绿色波形 + 冒泡绿色药水瓶 + 传送门漩涡
            let wave_y0 = 665.0;
            for k in 0..18 {
                let x0 = 248.0 + k as f32 * 5.2;
                let x1 = x0 + 5.2;
                let y0 = wave_y0 + (t * 9.0 + k as f32 * 0.7).sin() * 14.0;
                let y1 = wave_y0 + (t * 9.0 + (k + 1) as f32 * 0.7).sin() * 14.0;
                cb.fill_capsule([x0, y0], [x1, y1], 1.8, [92, 255, 138, 220], None);
            }
            for b in 0..6 {
                let phase = (t * 0.8 + b as f32 * 0.37) % 1.0;
                let bx = 135.0 + (b as f32 * 13.0) + (t * 3.0 + b as f32).sin() * 6.0;
                let by = 770.0 - phase * 110.0;
                cb.fill_ellipse(bx, by, 5.0, 5.0, [130, 255, 150, ((1.0 - phase) * 190.0) as u8], None);
            }
            // 传送门展开
            let p_open = ((st_t - 2.2) / 1.4).clamp(0.0, 1.0);
            if p_open > 0.01 {
                let sc = p_open * (1.28 + (t * 6.0).sin() * 0.05);
                blit_sprite_scaled(cb.px, &a.portals[((f / 2) % 4) as usize], 1515.0, 560.0, sc, 0.95);
            }
        }
        2 => {
            // 上海外滩：黄浦江霓虹水波微光 + 350 km/h 复兴号高铁流光掠过大桥 + 收拢传送门
            for k in 0..24 {
                let rx = 180.0 + (k as f32 * 76.0) + (t * 2.4 + k as f32).sin() * 24.0;
                let ry = 805.0 + (k % 5) as f32 * 26.0;
                let col = if k % 2 == 0 { [255, 90, 210, 88] } else { [70, 235, 255, 88] };
                cb.fill_capsule([rx - 32.0, ry], [rx + 32.0, ry], 3.2, col, None);
            }
            // 350 km/h 高铁金色流光沿大桥疾驰！
            let hsr_u = ((t * 0.42) % 1.4) - 0.2;
            if hsr_u > 0.0 && hsr_u < 1.0 {
                let hx = 1920.0 * hsr_u;
                let hy = 655.0 - hsr_u * 26.0;
                cb.fill_capsule([hx - 210.0, hy + 4.0], [hx + 90.0, hy], 7.0, [255, 245, 200, 220], None);
                cb.fill_capsule([hx - 280.0, hy + 5.0], [hx + 40.0, hy + 1.0], 12.0, [110, 225, 255, 95], None);
            }
            let p_fade = (1.0 - (st_t / 6.5)).clamp(0.0, 1.0);
            if p_fade > 0.01 {
                blit_sprite_scaled(cb.px, &a.portals[((f / 2) % 4) as usize], 240.0, 585.0, 1.15 * p_fade, 0.9 * p_fade);
            }
        }
        3 => {
            // 重庆洪崖洞：李子坝穿楼轻轨滑行 + 漂浮暖金灯笼光斑 + 美团奶茶无人机空投 + 火锅热气
            let tr_u = (t * 0.14) % 1.0;
            let tx = 1480.0 + (1.0 - tr_u) * 420.0;
            let ty = 740.0 - tr_u * 210.0;
            cb.fill_capsule([tx - 65.0, ty + 28.0], [tx + 65.0, ty - 28.0], 16.0, [235, 240, 248, 235], Some(([22, 24, 28, 255], 3.0)));
            cb.fill_capsule([tx - 48.0, ty + 21.0], [tx + 48.0, ty - 21.0], 6.0, [255, 224, 118, 240], None);
            // 暖色漂浮灯笼光斑
            for k in 0..14 {
                let phase = (t * 0.12 + k as f32 * 0.19) % 1.0;
                let lx = 120.0 + (k as f32 * 135.0) + (t * 1.3 + k as f32).sin() * 28.0;
                let ly = 820.0 - phase * 620.0;
                cb.fill_ellipse(lx, ly, 9.0, 9.0, [255, 178, 72, ((1.0 - phase) * 105.0) as u8], None);
            }
            // 美团无人机空投奶茶
            let dx = 1540.0 - (st_t * 38.0).min(560.0) + (t * 2.6).sin() * 26.0;
            let dy = 240.0 + (t * 4.2).cos() * 18.0;
            blit_sprite_scaled(cb.px, &a.drone, dx, dy, 1.05, 1.0);
        }
        4 => {
            // 嵩山少林与成都熊猫：飘动金色佛光尘粒 + 前景微风摇曳竹叶剪影
            for k in 0..18 {
                let phase = (t * 0.08 + k as f32 * 0.17) % 1.0;
                let px = 220.0 + k as f32 * 95.0 + (t * 1.1 + k as f32).sin() * 32.0;
                let py = 180.0 + phase * 640.0;
                cb.fill_ellipse(px, py, 6.0, 6.0, [255, 236, 152, (phase * (1.0 - phase) * 420.0) as u8], None);
            }
            // 右上角前景摇曳竹叶（多平面视差感！）
            let sway = (t * 2.1).sin() * 26.0;
            for leaf in 0..4 {
                let bx = 1780.0 + leaf as f32 * 35.0;
                let by = 40.0 + leaf as f32 * 55.0;
                cb.fill_capsule([bx, by], [bx - 160.0 + sway, by + 65.0 + sway * 0.3], 14.0, [34, 92, 44, 175], Some(([18, 42, 22, 180], 2.0)));
            }
        }
        5 => {
            // 深圳湾夜空：3D 盘旋赛博无人机巨龙灯阵 + 无人驾驶汽车流光 + 海湾倒影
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
            // 海湾霓虹水波
            for k in 0..18 {
                let rx = 200.0 + k as f32 * 96.0 + (t * 2.6 + k as f32).sin() * 20.0;
                let ry = 835.0 + (k % 4) as f32 * 24.0;
                cb.fill_capsule([rx - 28.0, ry], [rx + 28.0, ry], 3.0, [68, 228, 255, 82], None);
            }
        }
        _ => {
            // 返程车库：脉冲示波器绿线
            for k in 0..18 {
                let x0 = 248.0 + k as f32 * 5.2;
                let y0 = 665.0 + (t * 7.5 + k as f32 * 0.6).sin() * 10.0;
                let y1 = 665.0 + (t * 7.5 + (k + 1) as f32 * 0.6).sin() * 10.0;
                cb.fill_capsule([x0, y0], [x0 + 5.2, y1], 1.8, [92, 255, 138, 210], None);
            }
        }
    }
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
    let (vis, talking_energy) = visemes.get(f as usize).copied().unwrap_or((Viseme::Closed, 0.0));

    let bg_idx = match shot_id {
        1 | 6 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        _ => 4,
    };
    let mut buf = a.bgs[bg_idx].px.clone();
    let amb = a.ambients[bg_idx];

    // 1. 中近景（MCU）背景景深虚化 + 场景动态环境层！
    let is_mcu = active_spk != "" && (st_t > 6.0 && (st_t % 9.0) < 3.8);
    if is_mcu {
        apply_box_dof_blur(&mut buf, W, H, 3);
    }
    draw_env_animation(&mut buf, shot_id, t, st_t, f, a);

    // 2. 确定每场戏的定向彩色边缘光（模拟真实广播级合成光影）
    let (rim_rgb, rim_dir_x, rim_str) = match shot_id {
        1 => ([88, 255, 112], 1.0, if st_t > 2.2 { 0.65 } else { 0.25 }),
        2 => ([78, 238, 255], -1.0, 0.52),
        3 => ([255, 148, 62], -1.0, 0.58),
        4 => ([255, 228, 138], 1.0, 0.36),
        5 => ([72, 235, 255], 1.0, 0.55),
        _ => ([182, 255, 198], 1.0, 0.28),
    };

    // 3. 角色走位 + 姿势切换 + 真实分层骨骼变形 + 眨眼 + 6口型同步！
    let (r_x, r_y, m_x, m_y, r_walk, m_walk, r_pose, m_pose) = match shot_id {
        1 => {
            let walk_in = (st_t / 2.2).clamp(0.0, 1.0);
            let rx = 860.0 + walk_in * 180.0;
            let mx = 420.0 + walk_in * 120.0;
            let rp = if st_t > 2.4 { 1 } else if walk_in < 0.95 { 2 } else { 0 };
            let mp = if st_t > 2.6 && st_t < 7.0 { 2 } else { 0 };
            (rx, 975.0, mx, 970.0, if walk_in < 0.95 { 1.0 } else { 0.0 }, if walk_in < 0.95 { 0.8 } else { 0.0 }, rp, mp)
        }
        2 => {
            let walk_p = (st_t / 5.5).clamp(0.0, 1.0);
            let rx = 520.0 + walk_p * 520.0;
            let mx = 340.0 + walk_p * 360.0;
            let rp = if walk_p < 0.85 { 2 } else { 0 };
            let mp = if st_t > 2.5 { 1 } else { 0 };
            (rx, 980.0, mx, 975.0, if walk_p < 0.85 { 1.0 } else { 0.0 }, if walk_p < 0.85 { 1.0 } else { 0.0 }, rp, mp)
        }
        3 => {
            let spicy = st_t > 6.5;
            let rx = 1220.0 + (t * 0.9).sin() * 24.0;
            let mx = 620.0 + (t * 1.1).cos() * 20.0;
            (rx, 980.0, mx, 975.0, 0.25, 0.25, if spicy { 3 } else { 2 }, if spicy { 2 } else { 1 })
        }
        4 => {
            let rx = 1290.0 + (t * 0.7).sin() * 18.0;
            let mx = 910.0 + (t * 0.9).cos() * 14.0;
            (rx, 975.0, mx, 972.0, 0.15, 0.15, 0, if active_spk == "morty" { 3 } else { 0 })
        }
        5 => {
            let walk_p = (st_t / 6.0).clamp(0.0, 1.0);
            let rx = 1040.0 + walk_p * 240.0;
            let mx = 620.0 + walk_p * 220.0;
            (rx, 980.0, mx, 975.0, if walk_p < 0.85 { 0.9 } else { 0.0 }, if walk_p < 0.85 { 1.0 } else { 0.0 }, if walk_p < 0.85 { 2 } else { 0 }, 1)
        }
        _ => {
            (1260.0, 975.0, 740.0, 972.0, 0.0, 0.0, if active_spk == "rick" { 2 } else { 0 }, if active_spk == "morty" { 3 } else { 0 })
        }
    };

    // 少林大师（第 4 幕登场）
    if shot_id == 4 {
        let m_talk = if active_spk == "master" { talking_energy } else { 0.0 };
        let mp = PuppetDeformParams {
            foot_x: 470.0,
            foot_y: 970.0,
            scale: 1.02,
            flip_x: false,
            breathe: (t * 2.2).sin() * 0.012,
            squash_y: m_talk * (t * 14.0).sin().abs() * 0.016,
            torso_lean: (t * 1.4).sin() * 0.018,
            head_tilt: m_talk * (t * 5.2).sin() * 0.045,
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
        let m_face = FaceRigOverlay {
            eye_l: [0.43, 0.165, 0.024],
            eye_r: [0.57, 0.165, 0.024],
            blink: eval_blink(t, 73),
            skin_rgb: [236, 198, 168],
            mouth: if active_spk == "master" {
                Some(([0.50, 0.235, 0.036], vis, false))
            } else {
                None
            },
        };
        render_deformed_cel_puppet(
            &mut buf, W, H,
            &a.master_idle.px, a.master_idle.w, a.master_idle.h,
            &mp, Some(&m_face),
        );
    }

    // 莫蒂（4 大广播原画姿势动态切换 + 分层网格变形 + 眨眼 + 6口型）
    let morty_img = match m_pose {
        1 => &a.morty_stream,
        2 => &a.morty_panic,
        3 => &a.morty_happy,
        _ => &a.morty_nervous,
    };
    let morty_talk = if active_spk == "morty" { talking_energy } else { 0.0 };
    let morty_p = PuppetDeformParams {
        foot_x: m_x,
        foot_y: m_y,
        scale: 1.05,
        flip_x: false,
        breathe: (t * 2.8 + 0.7).sin() * 0.014,
        squash_y: morty_talk * (t * 18.0).sin().abs() * 0.026,
        torso_lean: if m_pose == 2 { -0.05 + (t * 11.0).sin() * 0.03 } else { m_walk * 0.04 + morty_talk * (t * 6.0).sin() * 0.025 },
        head_tilt: morty_talk * (t * 7.5).sin() * 0.065 + (t * 1.9).sin() * 0.02,
        walk_phase: t * 8.2,
        walk_blend: m_walk,
        ambient_rgb: amb,
        ambient_strength: 0.16,
        rim_rgb,
        rim_dir_x,
        rim_strength: rim_str,
        flush_strength: 0.0,
        shadow_opacity: 0.45,
    };
    let morty_face = if m_pose == 0 {
        Some(FaceRigOverlay {
            eye_l: [0.43, 0.185, 0.028],
            eye_r: [0.58, 0.185, 0.028],
            blink: eval_blink(t, 29),
            skin_rgb: [246, 214, 188],
            mouth: if active_spk == "morty" {
                Some(([0.48, 0.255, 0.038], vis, false))
            } else {
                None
            },
        })
    } else {
        None
    };
    render_deformed_cel_puppet(
        &mut buf, W, H,
        &morty_img.px, morty_img.w, morty_img.h,
        &morty_p, morty_face.as_ref(),
    );

    // 瑞克（4 大广播原画姿势动态切换 + 分层网格变形 + 眨眼 + 6口型 + 吃辣泛红）
    let rick_img = match r_pose {
        1 => &a.rick_fire,
        2 => &a.rick_walk,
        3 => &a.rick_spicy,
        _ => &a.rick_idle,
    };
    let rick_talk = if active_spk == "rick" { talking_energy } else { 0.0 };
    let rick_p = PuppetDeformParams {
        foot_x: r_x,
        foot_y: r_y,
        scale: 1.06,
        flip_x: false,
        breathe: (t * 2.4).sin() * 0.013,
        squash_y: rick_talk * (t * 16.0).sin().abs() * 0.022,
        torso_lean: if r_pose == 1 { 0.05 } else if r_pose == 3 { -0.04 + (t * 12.0).sin() * 0.025 } else { r_walk * 0.04 + rick_talk * (t * 5.5).sin() * 0.022 },
        head_tilt: rick_talk * (t * 6.8).sin() * 0.055 + (t * 1.6).cos() * 0.018,
        walk_phase: t * 7.6 + 0.8,
        walk_blend: r_walk,
        ambient_rgb: amb,
        ambient_strength: 0.16,
        rim_rgb,
        rim_dir_x,
        rim_strength: rim_str,
        flush_strength: if r_pose == 3 { 0.45 + (t * 7.0).sin().abs() * 0.35 } else { 0.0 },
        shadow_opacity: 0.46,
    };
    let rick_face = if r_pose == 0 {
        Some(FaceRigOverlay {
            eye_l: [0.34, 0.165, 0.020],
            eye_r: [0.44, 0.165, 0.020],
            blink: eval_blink(t, 11),
            skin_rgb: [232, 214, 198],
            mouth: if active_spk == "rick" {
                Some(([0.39, 0.232, 0.034], vis, true))
            } else {
                None
            },
        })
    } else {
        None
    };
    render_deformed_cel_puppet(
        &mut buf, W, H,
        &rick_img.px, rick_img.w, rick_img.h,
        &rick_p, rick_face.as_ref(),
    );

    // 4. `yanshi-animation` `sakuga::rasterize_cel_fx` 赛璐珞特效（传送门闪电 / 吃辣蒸汽）
    if shot_id == 1 && st_t > 2.3 {
        let mut fx = vec![0u8; (W * H * 4) as usize];
        let params = CelFxParams {
            kind: CelFxKind::CelLightning,
            canvas_w: W,
            canvas_h: H,
            start_frame: 0,
            duration_frames: 24,
            origin_uv: [1510.0 / W as f32, 550.0 / H as f32],
            scale: 1.35,
            lit_color: [124, 255, 118, 240],
            shade_color: [32, 188, 66, 220],
            outline_color: [16, 48, 22, 230],
            seed: 42 + (f / 2) as u64,
            count: 6,
        };
        rasterize_cel_fx(&mut fx, &params, f % 24);
        alpha_over_full(&mut buf, &fx);
    } else if shot_id == 3 && st_t > 6.5 {
        let mut fx = vec![0u8; (W * H * 4) as usize];
        let params = CelFxParams {
            kind: CelFxKind::CelSmoke,
            canvas_w: W,
            canvas_h: H,
            start_frame: 0,
            duration_frames: 24,
            origin_uv: [r_x / W as f32, (255.0 - ((t * 40.0) % 45.0)) / H as f32],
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

    // 5. 摄影机运镜（中近景推镜 MCU + 手持呼吸微晃 + 发射震动）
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
    let shake_amp = if (shot_id == 1 && st_t > 2.3 && st_t < 3.4) || (shot_id == 3 && st_t > 6.5 && st_t < 8.5) {
        7.5
    } else {
        1.2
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

    // 6. 1080p 广播级地标卡、片头卡与英文双语风格字幕叠加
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
    println!(
        "[v4-1080p] Analyzed {} frames of 6-viseme Preston Blair lip-sync from {} Hz WAV!",
        visemes.len(),
        sr
    );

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

    let assets = Assets {
        bgs,
        ambients,
        rick_idle: load_img("rick_idle.png"),
        rick_fire: load_img("rick_fire.png"),
        rick_walk: load_img("rick_walk.png"),
        rick_spicy: load_img("rick_spicy.png"),
        morty_nervous: load_img("morty_nervous.png"),
        morty_stream: load_img("morty_stream.png"),
        morty_panic: load_img("morty_panic.png"),
        morty_happy: load_img("morty_happy.png"),
        master_idle: load_img("master_idle.png"),
        portals: (0..4).map(|k| load_img(&format!("portal_{k}.png"))).collect(),
        drone: load_img("drone.png"),
        title: load_img("title_rm.png"),
        locs: (1..=6).map(|k| load_img(&format!("loc_{k}.png"))).collect(),
        subs: (0..flat_lines.len())
            .map(|k| load_img(&format!("sub_{k}.png")))
            .collect(),
    };

    let qa_dir = PathBuf::from("/tmp/rm_v4_1080p_qa");
    std::fs::create_dir_all(&qa_dir).ok();
    let qa_targets: Vec<u32> = (1..=6u32)
        .map(|sid| {
            let sh = &meta.shots[&sid.to_string()];
            let mid = if sid == 1 {
                sh.start + 3.4
            } else if sid == 3 {
                sh.start + 8.2
            } else {
                (sh.start + sh.end) * 0.5
            };
            (mid * FPS as f32).round() as u32
        })
        .collect();

    let out_mp4 = format!("{OUT_DIR}/rick_morty_china_v4_broadcast_1080p.mp4");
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
            println!("  [v4-1080p] {f}/{n_frames} frames ({:.0}%)", f as f32 * 100.0 / n_frames as f32);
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
