//! V9 Adult Swim 广播级纯净版 1080p 24fps：《RICK & MORTY: CHINA DIMENSION — ADULT SWIM BROADCAST MASTER》
//!
//! 对标真实 Adult Swim《瑞克和莫蒂》剧集标准，彻底消除全部违和与穿帮：
//! 1. **纯广播无字净版画面**：彻底移除硬字幕框、地标胶囊与片头遮罩，100% 电影/美剧原片构图。
//! 2. **鞋底像素级精确接地 + Adult Swim 双层接触投影**：`cel_rig` 自动扫描鞋底最下沿非透明行，零漂浮、踩实地面。
//! 3. **真场景光影与线色融合**：
//!    - 夜景自动压低角色高光曝光（`scene_luma_scale = 0.84..0.86`），防止夜晚白大褂像贴纸发亮；
//!    - 黑线色温软化（`ink_tint_rgb`）+ 真实背景光溢（`light_wrap_strength = 0.18..0.24`），角色彻底融入背景画风。
//! 4. **彻底清除假群演**：移除违和的弹簧跳动路人贴纸，聚焦瑞克、莫蒂、少林大师与成都竹林里接地自然啃竹子的大熊猫。
//! 5. **台词与画面/音效严丝合缝**：
//!    - 车库 `t = 9.2s` 瑞克说到 *"Stand back—I'm opening a portal!"* 当帧才举枪发射并撕开传送门 + 传送门音效同步；
//!    - 上海 `st_t = 8.0s` 莫蒂说到 *"350 km/h bullet train"* 当帧切入高铁车厢 + 高铁呼啸声同步；
//!    - 重庆 `st_t = 21.5s` 瑞克说到 *"And this spicy hotpot"* 当帧切入九宫格火锅桌 + 火锅沸腾声同步；
//!    - 深圳 `st_t = 0.0..9.5s` 说到无人车方向盘切入车内（瑞克与莫蒂清晰探头），`9.5s` 说到无人机巨龙切入深圳湾夜空！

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
    let t = load_img(if is_rick {
        "rick_body_smug.png"
    } else {
        "morty_body_nervous.png"
    });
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
    ambients: Vec<[f32; 3]>,
    fg_hotpot: Img,
    fg_robotaxi: Img,
    fg_hsr: Img,
    rick_rig: ModularCutoutRig,
    morty_rig: ModularCutoutRig,
    rick_hotpot: Img,
    rick_kungfu: Img,
    rick_warm: Img,
    rick_highfive: Img,
    morty_spicy: Img,
    morty_crane: Img,
    morty_panda: Img,
    morty_highfive: Img,
    master_acts: Vec<Img>,
    panda_eat: Img,
    panda_wave: Img,
    portals: Vec<Img>,
    drone: Img,
}

fn scene_lighting(bg_idx: usize, shot_id: u32, st_t: f32) -> ([u8; 3], f32, f32, f32, [u8; 3], f32) {
    // (rim_rgb, rim_dir_x, rim_str, scene_luma_scale, ink_tint_rgb, light_wrap)
    match bg_idx {
        0 => {
            let p_on = shot_id == 1 && st_t >= 9.2;
            ([88, 255, 112], 1.0, if p_on { 0.62 } else { 0.18 }, 0.93, [34, 28, 24], 0.18)
        }
        1 | 5 => ([76, 232, 255], -1.0, 0.48, 0.84, [22, 26, 46], 0.24),
        2 | 6 => ([255, 146, 68], -1.0, 0.52, 0.85, [42, 24, 24], 0.22),
        3 | 7 => ([255, 232, 148], 1.0, 0.30, 0.97, [30, 34, 28], 0.16),
        _ => ([72, 232, 255], 1.0, 0.50, 0.83, [20, 26, 48], 0.24),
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
    // EXACT DIALOGUE-SYNCED CUTAWAYS:
    // - Shot 1 (Garage): Portal opens at t = 9.2s (when Rick says "Stand back—I'm opening a portal!")
    // - Shot 2 (Shanghai): HSR cabin at st_t = 8.0..15.8s (when Morty says "350 km/h bullet train...")
    // - Shot 3 (Chongqing): Hotpot table at st_t >= 21.5s (when Rick says "And this spicy hotpot...")
    // - Shot 4 (Shaolin & Chengdu): Panda Sanctuary at st_t >= 12.5s
    // - Shot 5 (Shenzhen): Robotaxi cabin at st_t < 9.5s (Morty: "robotaxi's wheel is turning..."),
    //                      Shenzhen Bay Drone Dragon at st_t >= 9.5s (Morty: "thousands of drones...")
    let (bg_idx, is_cutaway) = match shot_id {
        1 | 6 => (0, false),
        2 => if st_t >= 8.0 && st_t < 15.8 { (5, true) } else { (1, false) },
        3 => if st_t >= 21.5 { (6, true) } else { (2, false) },
        4 => if st_t >= 12.5 { (7, true) } else { (3, false) },
        5 => if st_t < 9.5 { (8, true) } else { (4, false) },
        _ => (0, false),
    };

    let is_mcu = !is_cutaway
        && (active_spk == "rick" || active_spk == "morty")
        && !(shot_id == 1 && st_t >= 8.8 && st_t <= 14.5) // Keep wide shot when portal opens!
        && ((st_t % 9.0) >= 3.2 && (st_t % 9.0) < 7.0);

    let mut buf = if is_mcu {
        a.bgs_blur[bg_idx].px.clone()
    } else {
        a.bgs[bg_idx].px.clone()
    };
    let amb = a.ambients[bg_idx];
    let (rim_rgb, rim_dir_x, rim_str, luma_sc, ink_tint, lwrap) = scene_lighting(bg_idx, shot_id, st_t);

    // Subtle animated environment details
    {
        let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
        match bg_idx {
            0 => {
                for k in 0..18 {
                    let x0 = 248.0 + k as f32 * 5.2;
                    let y0 = 665.0 + (t * 9.0 + k as f32 * 0.7).sin() * 14.0;
                    let y1 = 665.0 + (t * 9.0 + (k + 1) as f32 * 0.7).sin() * 14.0;
                    cb.fill_capsule([x0, y0], [x0 + 5.2, y1], 1.8, [92, 255, 138, 210], None);
                }
                // EXACT SYNC: Portal opens ONLY at t >= 9.2s!
                if shot_id == 1 && st_t >= 9.2 {
                    let p_open = ((st_t - 9.2) / 1.1).clamp(0.0, 1.0);
                    let sc = p_open * (1.30 + (t * 6.0).sin() * 0.04);
                    blit_sprite_scaled(cb.px, &a.portals[((f / 2) % 4) as usize], 1555.0, 585.0, sc, 0.95);
                }
            }
            1 => {
                for k in 0..24 {
                    let rx = 180.0 + (k as f32 * 76.0) + (t * 2.4 + k as f32).sin() * 24.0;
                    let ry = 805.0 + (k % 5) as f32 * 26.0;
                    let col = if k % 2 == 0 { [255, 90, 210, 75] } else { [70, 235, 255, 75] };
                    cb.fill_capsule([rx - 32.0, ry], [rx + 32.0, ry], 3.0, col, None);
                }
                let p_fade = (1.0 - (st_t / 4.2)).clamp(0.0, 1.0);
                if p_fade > 0.01 {
                    blit_sprite_scaled(cb.px, &a.portals[((f / 2) % 4) as usize], 210.0, 620.0, 1.12 * p_fade, 0.88 * p_fade);
                }
            }
            5 => {
                for k in 0..8 {
                    let sx = (1920.0 - ((t * 1400.0 + k as f32 * 320.0) % 2100.0)).clamp(20.0, 1880.0);
                    let sy = 360.0 + (k % 4) as f32 * 52.0;
                    let col = if k % 2 == 0 { [80, 245, 255, 110] } else { [255, 90, 220, 110] };
                    cb.fill_capsule([sx - 110.0, sy], [sx + 110.0, sy], 4.2, col, None);
                }
            }
            2 => {
                let tr_u = (t * 0.16) % 1.0;
                let tx = 1480.0 + (1.0 - tr_u) * 420.0;
                let ty = 740.0 - tr_u * 210.0;
                cb.fill_capsule([tx - 65.0, ty + 28.0], [tx + 65.0, ty - 28.0], 15.0, [225, 230, 238, 225], Some(([34, 24, 24, 240], 2.8)));
                // Drone appears when Rick says "Catch that drone-dropped milk tea!" (st_t >= 12.5s)
                if st_t >= 12.5 {
                    let dt = st_t - 12.5;
                    let dx = 1650.0 - (dt * 65.0).min(620.0) + (t * 2.4).sin() * 20.0;
                    let dy = 235.0 + (t * 3.8).cos() * 14.0;
                    blit_sprite_scaled(cb.px, &a.drone, dx, dy, 1.02, 1.0);
                }
            }
            6 => {
                for k in 0..10 {
                    let phase = (t * 0.45 + k as f32 * 0.21) % 1.0;
                    let sx = 760.0 + (k % 5) as f32 * 95.0 + (t * 2.2 + k as f32).sin() * 16.0;
                    let sy = 760.0 - phase * 240.0;
                    cb.fill_ellipse(sx, sy, 26.0, 18.0, [255, 232, 214, ((1.0 - phase) * 78.0) as u8], None);
                }
            }
            3 | 7 => {
                for k in 0..14 {
                    let phase = (t * 0.08 + k as f32 * 0.17) % 1.0;
                    let px = 220.0 + k as f32 * 110.0 + (t * 1.0 + k as f32).sin() * 26.0;
                    let py = 180.0 + phase * 600.0;
                    cb.fill_ellipse(px, py, 5.5, 5.5, [255, 238, 160, (phase * (1.0 - phase) * 340.0) as u8], None);
                }
            }
            4 => {
                for i in 0..42 {
                    let u = i as f32 / 42.0;
                    let dx = 160.0 + u * 1600.0;
                    let dy = 215.0 + (u * 8.5 - t * 3.8).sin() * 76.0 + (u * 3.0 + t).cos() * 16.0;
                    let r = 10.0 - (u - 0.5).abs() * 6.0;
                    let col = if i % 3 == 0 { [56, 245, 255, 235] } else if i % 3 == 1 { [255, 82, 228, 225] } else { [255, 234, 92, 235] };
                    cb.fill_ellipse(dx, dy, r * 1.8, r * 1.8, [col[0], col[1], col[2], 62], None);
                    cb.fill_ellipse(dx, dy, r, r, col, None);
                }
            }
            8 => {
                let pulse = 0.55 + 0.45 * (t * 5.0).sin();
                cb.fill_ellipse(635.0, 565.0, 120.0, 120.0, [48, 240, 255, (pulse * 48.0) as u8], None);
            }
            _ => {}
        }
    }

    // Grounded Shaolin Master (in Shaolin Temple bg_idx == 3, zero hopping!)
    if bg_idx == 3 {
        let ma_idx = ((st_t / 3.0) as usize).min(a.master_acts.len() - 1);
        let ma_img = &a.master_acts[ma_idx];
        let ma_talk = if active_spk == "master" { talk_energy } else { 0.0 };
        let mp = PuppetDeformParams {
            foot_x: 460.0, foot_y: 1018.0, scale: 1.04,
            breathe: (t * 2.0).sin() * 0.011,
            squash_y: ma_talk * (t * 14.0).sin().abs() * 0.016,
            head_tilt: ma_talk * (t * 5.0).sin() * 0.038,
            ambient_rgb: amb, ambient_strength: 0.18,
            rim_rgb, rim_dir_x: 1.0, rim_strength: rim_str,
            shadow_opacity: 0.58,
            scene_luma_scale: luma_sc,
            ink_tint_rgb: ink_tint,
            light_wrap_strength: lwrap,
            ..Default::default()
        };
        render_deformed_cel_puppet(&mut buf, W, H, &ma_img.px, ma_img.w, ma_img.h, &mp, None);
    }

    // Grounded, subtly chewing/waving Chengdu Giant Pandas on mossy banks (bg_idx == 7, ZERO floating!)
    if bg_idx == 7 {
        let p_left = PuppetDeformParams {
            foot_x: 270.0, foot_y: 985.0, scale: 0.94,
            breathe: (t * 2.2).sin() * 0.014,
            head_tilt: (t * 3.8).sin() * 0.045,
            ambient_rgb: amb, ambient_strength: 0.22,
            rim_rgb, rim_dir_x: 1.0, rim_strength: rim_str,
            shadow_opacity: 0.58,
            scene_luma_scale: luma_sc,
            ink_tint_rgb: ink_tint,
            light_wrap_strength: lwrap,
            ..Default::default()
        };
        let p_right = PuppetDeformParams {
            foot_x: 1650.0, foot_y: 990.0, scale: 0.90, flip_x: true,
            breathe: (t * 2.5 + 1.1).sin() * 0.014,
            torso_lean: (t * 2.6).sin() * 0.032,
            head_tilt: (t * 3.4).cos() * 0.045,
            ambient_rgb: amb, ambient_strength: 0.22,
            rim_rgb, rim_dir_x: -1.0, rim_strength: rim_str,
            shadow_opacity: 0.58,
            scene_luma_scale: luma_sc,
            ink_tint_rgb: ink_tint,
            light_wrap_strength: lwrap,
            ..Default::default()
        };
        render_deformed_cel_puppet(&mut buf, W, H, &a.panda_eat.px, a.panda_eat.w, a.panda_eat.h, &p_left, None);
        render_deformed_cel_puppet(&mut buf, W, H, &a.panda_wave.px, a.panda_wave.w, a.panda_wave.h, &p_right, None);
    }

    // Main Cast (Rick & Morty): exact ground-plane y per scene!
    let mut focus_x = W as f32 * 0.5;
    let mut focus_y = H as f32 * 0.48;

    let use_specialty = matches!(bg_idx, 6 | 7)
        || (bg_idx == 3 && st_t >= 5.0 && st_t < 11.0)
        || (bg_idx == 4 && st_t >= 14.5);

    if use_specialty {
        let (r_img, m_img, rx, ry, mx, my, sc) = match bg_idx {
            6 => (&a.rick_hotpot, &a.morty_spicy, 1140.0, 995.0, 630.0, 975.0, 1.02),
            3 => (&a.rick_kungfu, &a.morty_crane, 1340.0, 1020.0, 920.0, 1018.0, 1.04),
            7 => (&a.rick_warm, &a.morty_panda, 1320.0, 1048.0, 770.0, 1042.0, 1.02),
            _ => (&a.rick_highfive, &a.morty_highfive, 1180.0, 1022.0, 740.0, 1018.0, 1.04),
        };
        let r_talk = if active_spk == "rick" { talk_energy } else { 0.0 };
        let m_talk = if active_spk == "morty" { talk_energy } else { 0.0 };
        let mp = PuppetDeformParams {
            foot_x: mx, foot_y: my, scale: sc,
            breathe: (t * 2.6).sin() * 0.013,
            squash_y: m_talk * (t * 16.0).sin().abs() * 0.022,
            head_tilt: m_talk * (t * 6.5).sin() * 0.048,
            ambient_rgb: amb, ambient_strength: 0.20,
            rim_rgb, rim_dir_x, rim_strength: rim_str,
            shadow_opacity: if bg_idx == 6 { 0.30 } else { 0.58 },
            scene_luma_scale: luma_sc,
            ink_tint_rgb: ink_tint,
            light_wrap_strength: lwrap,
            ..Default::default()
        };
        let rp = PuppetDeformParams {
            foot_x: rx, foot_y: ry, scale: sc,
            breathe: (t * 2.3).sin() * 0.012,
            squash_y: r_talk * (t * 15.0).sin().abs() * 0.020,
            head_tilt: r_talk * (t * 6.0).sin() * 0.045,
            ambient_rgb: amb, ambient_strength: 0.20,
            rim_rgb, rim_dir_x, rim_strength: rim_str,
            shadow_opacity: if bg_idx == 6 { 0.30 } else { 0.58 },
            scene_luma_scale: luma_sc,
            ink_tint_rgb: ink_tint,
            light_wrap_strength: lwrap,
            ..Default::default()
        };
        render_deformed_cel_puppet(&mut buf, W, H, &m_img.px, m_img.w, m_img.h, &mp, None);
        render_deformed_cel_puppet(&mut buf, W, H, &r_img.px, r_img.w, r_img.h, &rp, None);
    } else {
        let walk_in = (st_t / 3.0).clamp(0.0, 1.0);
        let wb = if st_t < 3.0 && shot_id <= 4 { 0.85 } else { 0.0 };
        // Exact grounded floor y for each Adult Swim background!
        let (rx, mx, foot_y_base, rig_sc_mul) = if bg_idx == 5 {
            (1360.0, 1150.0, 1055.0, 0.96) // HSR center aisle
        } else if bg_idx == 8 {
            (1090.0, 905.0, 965.0, 0.94)  // Robotaxi back seat: BOTH Rick & Morty clearly visible above dashboard!
        } else {
            let (rx0, mx0, fy) = match shot_id {
                1 => (680.0 + walk_in * 420.0, 380.0 + walk_in * 280.0, 1022.0),
                2 => (540.0 + walk_in * 580.0, 360.0 + walk_in * 380.0, 1028.0),
                3 => (840.0 + walk_in * 360.0, 460.0 + walk_in * 260.0, 1026.0),
                4 => (1140.0 + walk_in * 180.0, 780.0 + walk_in * 140.0, 1022.0),
                5 => (1160.0, 760.0, 1026.0),
                _ => (1220.0, 720.0, 1022.0),
            };
            (rx0, mx0, fy, 1.0)
        };

        let r_talk = if active_spk == "rick" { talk_energy } else { 0.0 };
        let m_talk = if active_spk == "morty" { talk_energy } else { 0.0 };
        let r_vis = if active_spk == "rick" { viseme } else { Viseme::Closed };
        let m_vis = if active_spk == "morty" { viseme } else { Viseme::Closed };

        let r_emo = if shot_id == 1 && st_t >= 9.2 {
            ActorEmotion::Firing
        } else if shot_id == 5 || shot_id == 6 {
            ActorEmotion::Excited
        } else {
            ActorEmotion::Neutral
        };
        let m_emo = if shot_id == 1 && st_t >= 9.4 {
            ActorEmotion::Panic
        } else if shot_id == 2 || shot_id == 5 {
            ActorEmotion::Excited
        } else {
            ActorEmotion::Neutral
        };

        let m_state = ModularRigState {
            foot_x: mx,
            foot_y: foot_y_base,
            scale: 0.94 * rig_sc_mul,
            facing: 1.0,
            time_sec: t,
            walk_phase: t * 8.0,
            walk_blend: wb,
            viseme: m_vis,
            talk_energy: m_talk,
            blink: eval_blink(t, 29),
            emotion: m_emo,
            gesture_phase: t * 2.8,
            head_nod: (t * 2.0).sin() * 0.025,
            ambient_rgb: amb,
            ambient_strength: 0.20,
            rim_rgb,
            rim_dir_x,
            rim_strength: rim_str,
            scene_luma_scale: luma_sc,
            ink_tint_rgb: ink_tint,
            light_wrap_strength: lwrap,
        };
        let r_state = ModularRigState {
            foot_x: rx,
            foot_y: foot_y_base + 2.0,
            scale: 0.96 * rig_sc_mul,
            facing: if shot_id == 1 && st_t >= 9.2 { 1.0 } else { -1.0 },
            time_sec: t,
            walk_phase: t * 7.4 + 0.9,
            walk_blend: wb,
            viseme: r_vis,
            talk_energy: r_talk,
            blink: eval_blink(t, 11),
            emotion: r_emo,
            gesture_phase: t * 2.6,
            head_nod: (t * 1.8).cos() * 0.022,
            ambient_rgb: amb,
            ambient_strength: 0.20,
            rim_rgb,
            rim_dir_x,
            rim_strength: rim_str,
            scene_luma_scale: luma_sc,
            ink_tint_rgb: ink_tint,
            light_wrap_strength: lwrap,
        };
        render_modular_cutout_rig(&mut buf, W, H, &a.morty_rig, &m_state);
        render_modular_cutout_rig(&mut buf, W, H, &a.rick_rig, &r_state);

        if active_spk == "rick" {
            focus_x = rx;
            focus_y = 440.0;
        } else if active_spk == "morty" {
            focus_x = mx;
            focus_y = 520.0;
        }
    }

    // Real foreground occlusion layers (characters sit genuinely BEHIND hotpot table / vehicle seats!)
    if bg_idx == 6 {
        blit_overlay(&mut buf, &a.fg_hotpot);
    } else if bg_idx == 8 {
        blit_overlay(&mut buf, &a.fg_robotaxi);
    } else if bg_idx == 5 {
        blit_overlay(&mut buf, &a.fg_hsr);
    }

    // EXACT SYNC: Portal Lightning fires ONLY at t >= 9.2s!
    if shot_id == 1 && st_t >= 9.2 {
        let mut fx = vec![0u8; (W * H * 4) as usize];
        let params = CelFxParams {
            kind: CelFxKind::CelLightning,
            canvas_w: W, canvas_h: H,
            start_frame: 0, duration_frames: 24,
            origin_uv: [1550.0 / W as f32, 580.0 / H as f32],
            scale: 1.32,
            lit_color: [124, 255, 118, 240],
            shade_color: [32, 188, 66, 220],
            outline_color: [16, 48, 22, 230],
            seed: 42 + (f / 2) as u64,
            count: 6,
        };
        rasterize_cel_fx(&mut fx, &params, f % 24);
        alpha_over_full(&mut buf, &fx);
    }

    let mut cam_cx = W as f32 * 0.5 + (t * 0.65).sin() * 12.0;
    let mut cam_cy = H as f32 * 0.5 + (t * 0.5).cos() * 7.0;
    let mut zoom = if is_cutaway { 1.03 } else { 1.02 + (st_t * 0.006).min(0.05) };
    if is_mcu {
        zoom = 1.46;
        cam_cx = focus_x.clamp(W as f32 * 0.34, W as f32 * 0.66);
        cam_cy = focus_y.clamp(H as f32 * 0.35, H as f32 * 0.54);
    }
    let shake_amp = if (shot_id == 1 && st_t >= 9.2 && st_t < 10.6) || bg_idx == 5 { 2.8 } else { 0.8 };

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

    // Cinema transitions (portal green flash <-> Garage; smooth dissolve between China cities)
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

    // Subtle 35mm cinema finish — ZERO subtitles, ZERO location tags, ZERO UI overlays!
    apply_cinema_grade(&mut final_buf, W, H, 0.13, 0.14, 1.6, f);
    final_buf
}

fn main() {
    let qa_only = std::env::args().any(|a| a == "--qa-only");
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
        load_img("bg_robotaxi_interior.png"),
    ];
    let bgs_blur: Vec<Img> = bgs
        .iter()
        .map(|b| {
            let mut px = b.px.clone();
            apply_box_dof_blur(&mut px, b.w, b.h, 4);
            Img { w: b.w, h: b.h, px }
        })
        .collect();
    let ambients: Vec<[f32; 3]> = bgs
        .iter()
        .map(|b| {
            let (amb, _) = sample_bg_ambient_rgb(&b.px, b.w, b.h);
            [amb[0] as f32 / 255.0, amb[1] as f32 / 255.0, amb[2] as f32 / 255.0]
        })
        .collect();

    let assets = Assets {
        bgs,
        bgs_blur,
        ambients,
        fg_hotpot: load_img("fg_hotpot_table.png"),
        fg_robotaxi: load_img("fg_robotaxi_seats.png"),
        fg_hsr: load_img("fg_hsr_seats.png"),
        rick_rig: load_rig("rick_rig", true),
        morty_rig: load_rig("morty_rig", false),
        rick_hotpot: load_img("rick_a_4.png"),
        rick_kungfu: load_img("rick_a_6.png"),
        rick_warm: load_img("rick_b_7.png"),
        rick_highfive: load_img("rick_b_1.png"),
        morty_spicy: load_img("morty_a_4.png"),
        morty_crane: load_img("morty_a_5.png"),
        morty_panda: load_img("morty_a_6.png"),
        morty_highfive: load_img("morty_b_1.png"),
        master_acts: (0..6).map(|k| load_img(&format!("master_a_{k}.png"))).collect(),
        panda_eat: load_img("npc_6.png"),
        panda_wave: load_img("npc_7.png"),
        portals: (0..4).map(|k| load_img(&format!("portal_{k}.png"))).collect(),
        drone: load_img("drone.png"),
    };

    let qa_dir = PathBuf::from("/tmp/rm_v9_qa");
    std::fs::create_dir_all(&qa_dir).ok();
    let qa_offsets: [(u32, f32); 12] = [
        (1, 5.0),  (1, 10.6),  // Garage BEFORE portal (no portal!) & AFTER portal opens at 9.2s!
        (2, 4.5),  (2, 11.0),  // Shanghai Bund MCU & 350 km/h HSR Cabin!
        (3, 5.0),  (3, 24.5),  // Chongqing 8D MCU & 9-Grid Spicy Hotpot Table!
        (4, 6.5),  (4, 15.0),  // Shaolin Kung-Fu & Chengdu Giant Panda Sanctuary!
        (5, 4.0),  (5, 16.0),  // Shenzhen Robotaxi Interior (both visible!) & Shenzhen Bay Drone Dragon!
        (6, 5.0),  (6, 22.0),  // Garage Finale Rick MCU & Morty MCU!
    ];
    let qa_targets: Vec<u32> = qa_offsets
        .iter()
        .map(|&(sid, off)| {
            let sh = &meta.shots[&sid.to_string()];
            ((sh.start + off).min(sh.end - 0.5) * FPS as f32).round() as u32
        })
        .collect();

    if qa_only {
        println!("[v9-qa-only] Rendering 12 audit keyframes at 1920x1080...");
        for (pos, &fi) in qa_targets.iter().enumerate() {
            let px = render_frame(fi, &meta, &flat_lines, &visemes, &assets);
            std::fs::write(qa_dir.join(format!("s_{pos}.rgba")), &px).ok();
        }
        println!("[v9-qa-only] Done!");
        return;
    }

    let out_mp4 = format!("{OUT_DIR}/rick_morty_china_v9_adult_swim_1080p.mp4");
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
                std::fs::write(qa_dir.join(format!("s_{pos}.rgba")), &px).ok();
            }
            stdin.write_all(&px).expect("write frame to ffmpeg");
        }
        f = f_end;
        if f % 480 < batch || f == n_frames {
            println!("  [v9-adult-swim] {f}/{n_frames} frames ({:.0}%)", f as f32 * 100.0 / n_frames as f32);
        }
    }
    drop(stdin);
    let st = ff.wait().expect("wait ffmpeg");
    assert!(st.success(), "ffmpeg failed");
    println!("[MP4 DONE] {out_mp4} ({W}x{H}, {n_frames} frames, {:.2}s)", meta.total_dur);
}
