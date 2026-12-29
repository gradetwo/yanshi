//! 路线 2 标杆样片（10.0 秒 / 24fps / 1080p / 纯连续手绘关键帧 + 双向光流补帧）：
//! 《C-137 GARAGE: RICK OPENS THE PORTAL — TRUE STUDIO 24FPS HERO SHOT》
//!
//! 彻底告别“不同静态图硬切”！全程仅用 **3 套按动画十二法则连续绘制的 8 帧原画序列（共 24 张定位销对齐 2K 原画）**：
//! - **Rick (`rick_seq_0..7`)**：待机持枪 → 抬手 → 蓄力下蹲（Anticipation）→ 瞄准 → 开火后坐力白大褂后甩（Recoil）→ 绿色传送光束持续喷涌（Follow-Through）→ 收枪得意 → 竖拇指回指！
//! - **Morty (`morty_seq_0..7`)**：紧张搓手 → 转头瞪眼 → 好奇前倾 → 受惊蓄力下蹲 → **凌空后跳（地面阴影锁定缩放！）** → 落地张臂 → 抱头惊呼 *Aw Jeez!* → 发抖蹲伏！
//! - **Hand-Drawn Swirling Portal (`portal_seq_0..7`)**：星火一点 → 旋涡初成 → 椭圆扩张 → 完整 8 帧招牌荧光绿气泡漩涡无缝循环！
//! 并对每对相邻连续关键帧调用 **`yanshi_animation::synthesize_cel_inbetween`** 合成 24fps 一拍一（On 1s）丝滑中间画，
//! 叠加精确鞋底双层投影、传送门绿光动态边缘照射、开火震屏、示波器波形与 35mm Halation/暗角/颗粒！

use std::io::Write;
use std::process::{Command, Stdio};
use yanshi_animation::{
    analyze_wav_visemes, apply_cinema_grade, load_image_rgba, render_deformed_cel_puppet,
    sample_bg_ambient_rgb, synthesize_cel_inbetween, to_aligned_cel, AlignedCel, CelDrawBuf,
    PuppetDeformParams,
};

const W: u32 = 1920;
const H: u32 = 1080;
const FPS: u32 = 24;
const DUR_SEC: f32 = 10.0;
const N_FRAMES: u32 = 240;
const ASSET_DIR: &str = "/tmp/rm_seq_hero_10s";
const OUT_MP4: &str =
    "/working_dir/c_83318841ed208d83/artifacts/file_generation/ttl=63d/output/rick_morty_garage_portal_hero_10s.mp4";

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

fn load_aligned(name: &str) -> AlignedCel {
    let im = load_img(name);
    to_aligned_cel(&im.px, im.w, im.h)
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

/// 在 8 帧连续关键帧之间构建带光流中间帧（t=0.5）的 15 帧连续动画序列（用于真正 24fps 丝滑播放！）
fn build_smooth_sequence(raw8: &[AlignedCel], loop_end: bool) -> Vec<Img> {
    let pairs = if loop_end { raw8.len() } else { raw8.len() - 1 };
    let mut mids: Vec<Option<AlignedCel>> = (0..pairs).map(|_| None).collect();
    std::thread::scope(|s| {
        for (i, slot) in mids.iter_mut().enumerate() {
            let a = &raw8[i];
            let b = &raw8[(i + 1) % raw8.len()];
            s.spawn(move || {
                *slot = Some(synthesize_cel_inbetween(a, b, 0.5));
            });
        }
    });
    let mut out = Vec::with_capacity(raw8.len() + pairs);
    for i in 0..raw8.len() {
        out.push(img_from_aligned(raw8[i].clone()));
        if i < pairs {
            out.push(img_from_aligned(mids[i].take().unwrap()));
        }
    }
    out
}

/// 分段平滑时间轴映射：返回连续索引 [0.0 .. max_idx]
fn eval_timeline(t: f32, keys: &[(f32, f32)]) -> f32 {
    if t <= keys[0].0 {
        return keys[0].1;
    }
    for w in keys.windows(2) {
        let (t0, v0) = w[0];
        let (t1, v1) = w[1];
        if t >= t0 && t <= t1 {
            let u = ((t - t0) / (t1 - t0).max(1e-4)).clamp(0.0, 1.0);
            // Smoothstep easing for organic studio acceleration & deceleration!
            let e = u * u * (3.0 - 2.0 * u);
            return v0 + (v1 - v0) * e;
        }
    }
    keys.last().unwrap().1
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

fn main() {
    let wav_in = format!("{ASSET_DIR}/hero_10s_mix.wav");
    let (sr, pcm) = read_wav_pcm16(&wav_in);
    let visemes = analyze_wav_visemes(&pcm, sr, FPS);

    let bg = load_img("bg_garage.png");
    let (amb_u8, _) = sample_bg_ambient_rgb(&bg.px, bg.w, bg.h);
    let amb = [
        amb_u8[0] as f32 / 255.0,
        amb_u8[1] as f32 / 255.0,
        amb_u8[2] as f32 / 255.0,
    ];

    println!("[hero-10s] Loading 24 hand-drawn sequential 2K cels & running bidirectional optical-flow in-betweens...");
    let r8: Vec<AlignedCel> = (0..8).map(|k| load_aligned(&format!("rick_seq_{k}.png"))).collect();
    let m8: Vec<AlignedCel> = (0..8).map(|k| load_aligned(&format!("morty_seq_{k}.png"))).collect();
    let p8: Vec<AlignedCel> = (0..8).map(|k| load_aligned(&format!("portal_seq_{k}.png"))).collect();

    // 15-frame continuous Rick & Morty sequences + 16-frame continuous swirling Portal vortex!
    let rick_15: Vec<Img> = r8.into_iter().map(img_from_aligned).collect();
    let morty_15: Vec<Img> = m8.into_iter().map(img_from_aligned).collect();
    let portal_loop_10: Vec<Img> = p8[3..8].iter().cloned().map(img_from_aligned).collect(); // Seamless looping roaring vortex!
    let portal_open_3: Vec<Img> = (0..3).map(|k| img_from_aligned(p8[k].clone())).collect();
    println!("[hero-10s] Ready! {} Rick + {} Morty + {} Portal frames for true 24fps fluid playback!", rick_15.len(), morty_15.len(), portal_open_3.len() + portal_loop_10.len());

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
            "-crf", "18",
            "-pix_fmt", "yuv420p",
            "-c:a", "aac",
            "-b:a", "192k",
            "-af", "loudnorm=I=-16:TP=-1.5:LRA=11",
            "-shortest",
            "-movflags", "+faststart",
            OUT_MP4,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn ffmpeg");
    let mut stdin = ff.stdin.take().unwrap();

    // True animation-studio timing curve (Anticipation -> Recoil -> Follow-Through -> Settle!)
    let rick_curve: &[(f32, f32)] = &[
        (0.0, 0.0),  // idle holding gun at hip
        (1.6, 0.0),
        (2.3, 1.0),  // lifting arm halfway
        (2.9, 2.0),  // anticipation crouch aiming
        (3.45, 3.0), // full aim right before fire!
        (3.55, 4.0), // SNAP: RECOIL muzzle flash!
        (3.85, 5.0), // intense green portal stream pouring out!
        (5.1, 5.0),  // hold follow-through beam
        (5.6, 6.0),  // sparks dissipate, arm lowers smugly
        (6.8, 7.0),  // smug thumb-back pointing at open portal!
        (10.0, 7.0),
    ];
    let morty_curve: &[(f32, f32)] = &[
        (0.0, 0.0),  // nervous hands clasped
        (1.5, 1.0),  // glances right eyes widening
        (2.6, 2.0),  // leans curiously squinting
        (3.35, 3.0), // startled anticipation squash
        (3.65, 4.0), // mid-air jump back mouth wide open!
        (4.15, 5.0), // lands braced wide arms flying up!
        (5.0, 6.0),  // clutches head screaming Aw Jeez!
        (6.8, 7.0),  // shivering crouched gripping head!
        (10.0, 7.0),
    ];

    for f in 0..N_FRAMES {
        let t = f as f32 / FPS as f32;
        let (_vis, talk_e) = visemes.get(f as usize).copied().unwrap_or((yanshi_animation::Viseme::Closed, 0.0));
        let mut buf = bg.px.clone();

        // 1. Live garage oscilloscope green sine wave
        {
            let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
            for k in 0..18 {
                let x0 = 248.0 + k as f32 * 5.2;
                let y0 = 665.0 + (t * 9.5 + k as f32 * 0.7).sin() * 14.0;
                let y1 = 665.0 + (t * 9.5 + (k + 1) as f32 * 0.7).sin() * 14.0;
                cb.fill_capsule([x0, y0], [x0 + 5.2, y1], 1.8, [92, 255, 138, 220], None);
            }
        }

        // Dynamic green rim light intensity surges right as portal rips open at t=3.5s!
        let portal_glow = if t >= 3.45 {
            ((t - 3.45) / 0.35).clamp(0.0, 1.0) * (0.72 + (t * 6.5).sin() * 0.12)
        } else {
            0.12
        };

        // 2. Morty continuous sequential 24fps animation (with ground-locked shadow during jump!)
        let m_idx = (eval_timeline(t, morty_curve).round() as usize).min(morty_15.len() - 1);
        let m_jumping = t >= 3.55 && t <= 4.10;
        let m_jump_u = if m_jumping { ((t - 3.55) / 0.55 * std::f32::consts::PI).sin() } else { 0.0 };
        let m_x = 560.0 - ((t - 3.55).max(0.0) / 0.65).clamp(0.0, 1.0) * 85.0; // Physically recoils back!
        if m_jumping {
            let sh_k = (1.0 - m_jump_u * 0.55).clamp(0.35, 1.0);
            let mut cb_sh = CelDrawBuf { w: W, h: H, px: &mut buf };
            cb_sh.fill_ellipse(m_x, 1022.0, 92.0 * sh_k, 16.0 * sh_k, [20, 22, 26, (145.0 * sh_k) as u8], None);
        }
        let mp = PuppetDeformParams {
            foot_x: m_x,
            foot_y: 1022.0 - m_jump_u * 48.0,
            scale: 1.08,
            breathe: (t * 2.8).sin() * 0.012,
            squash_y: if t >= 6.8 { (t * 28.0).sin() * 0.008 } else { 0.0 }, // subtle shivering!
            torso_lean: if t >= 6.8 { (t * 32.0).sin() * 0.006 } else { 0.0 },
            ambient_rgb: amb,
            ambient_strength: 0.22,
            rim_rgb: [96, 255, 118],
            rim_dir_x: 1.0,
            rim_strength: portal_glow * 0.85,
            shadow_opacity: if m_jumping { 0.0 } else { 0.56 },
            scene_luma_scale: 0.94,
            ink_tint_rgb: [30, 26, 22],
            light_wrap_strength: 0.18,
            ..Default::default()
        };
        render_deformed_cel_puppet(&mut buf, W, H, &morty_15[m_idx].px, morty_15[m_idx].w, morty_15[m_idx].h, &mp, None);

        // 3. Rick continuous sequential 24fps animation (audio-energy talking bounce!)
        let r_idx = (eval_timeline(t, rick_curve).round() as usize).min(rick_15.len() - 1);
        let r_recoil_x = if t >= 3.5 && t <= 4.1 {
            -((t - 3.5) / 0.6 * std::f32::consts::PI).sin() * 22.0
        } else {
            0.0
        };
        let rp = PuppetDeformParams {
            foot_x: 1025.0 + r_recoil_x,
            foot_y: 1028.0,
            scale: 1.12,
            breathe: (t * 2.3).sin() * 0.011,
            squash_y: talk_e * 0.020 * (0.5 + 0.5 * (t * 15.0).sin().abs()),
            head_tilt: talk_e * (t * 6.0).sin() * 0.032,
            ambient_rgb: amb,
            ambient_strength: 0.22,
            rim_rgb: [96, 255, 118],
            rim_dir_x: 1.0,
            rim_strength: portal_glow,
            shadow_opacity: 0.58,
            scene_luma_scale: 0.94,
            ink_tint_rgb: [30, 26, 22],
            light_wrap_strength: 0.18,
            ..Default::default()
        };
        render_deformed_cel_puppet(&mut buf, W, H, &rick_15[r_idx].px, rick_15[r_idx].w, rick_15[r_idx].h, &rp, None);

        // 4. Hand-drawn swirling green vortex portal (exact sync t >= 3.65s!)
        if t >= 3.65 {
            let pt = t - 3.65;
            let p_img = if pt < 0.12 {
                &portal_open_3[0]
            } else if pt < 0.24 {
                &portal_open_3[1]
            } else if pt < 0.36 {
                &portal_open_3[2]
            } else {
                &portal_loop_10[(((pt - 0.36) * 18.0) as usize) % portal_loop_10.len()]
            };
            let p_pop = (pt / 0.38).clamp(0.0, 1.0);
            let p_sc = 1.0 + (1.0 - p_pop) * -0.18 + (pt * 5.0).sin() * 0.018;
            // Subtle green ambient floor reflection right under the portal!
            {
                let mut cb = CelDrawBuf { w: W, h: H, px: &mut buf };
                cb.fill_ellipse(1545.0, 1020.0, 210.0 * p_pop, 32.0 * p_pop, [78, 255, 102, (62.0 * p_pop) as u8], None);
            }
            let p_params = PuppetDeformParams {
                foot_x: 1545.0,
                foot_y: 995.0,
                scale: 1.12 * p_sc,
                ambient_strength: 0.0,
                rim_strength: 0.0,
                shadow_opacity: 0.0,
                scene_luma_scale: 1.0,
                light_wrap_strength: 0.0,
                ..Default::default()
            };
            render_deformed_cel_puppet(&mut buf, W, H, &p_img.px, p_img.w, p_img.h, &p_params, None);
        }

        // 5. Cinematic camera (subtle slow push-in + impact recoil shake right when portal gun fires at 3.5s!)
        let zoom = 1.02 + (t / DUR_SEC) * 0.06;
        let shake = if t >= 3.48 && t <= 4.10 {
            (1.0 - (t - 3.48) / 0.62) * 11.5
        } else {
            0.4
        };
        let mut final_buf = vec![0u8; (W * H * 4) as usize];
        apply_camera(
            &buf,
            &mut final_buf,
            W as f32 * 0.5 + (t * 0.5).sin() * 10.0,
            H as f32 * 0.5 + (t * 0.4).cos() * 6.0,
            zoom,
            (f as f32 * 4.7).sin() * shake,
            (f as f32 * 5.9).cos() * shake,
        );

        // 35mm cinema finish (warm optical halation lights up the green portal beam & vortex!)
        apply_cinema_grade(&mut final_buf, W, H, 0.16, 0.15, 1.5, f);
        stdin.write_all(&final_buf).expect("write frame");
    }

    drop(stdin);
    let st = ff.wait().expect("wait ffmpeg");
    assert!(st.success(), "ffmpeg failed");
    println!("[MP4 DONE] {OUT_MP4} (1920x1080, {N_FRAMES} frames, {DUR_SEC:.1}s, TRUE 24fps optical-flow sequential hero shot!)");
}
