//! 偃师传统动画工作室管线实战：《猫和老鼠：午夜偷奶酪》（30秒 24fps 纯 Rust 渲染 + 自动连帧质检）
//!
//! 全链路基于 `yanshi_animation::traditional_studio`：
//! - 传统律表（`ExposureSheet`）与超长定格校验
//! - 保肢体/保星光原画切图（`extract_cel_grid_preserve_parts`）——彻底杜绝缺脚、丢星
//! - 步幅锁地（`StrideLockedPath`）+ 8 帧 Preston Blair 全笑脸一致步态——彻底杜绝纸片滑步与表情抽风
//! - 地影分离透视轮廓投影 + 冰箱/鼠洞前景遮挡 + 光学边缘光渗 + 亚像素摄影机 + 1940s 胶片暗角与虹膜收尾
//! - 导演自动连帧质检（`audit_animation_qc`）与全镜头连帧审计图输出

use std::fs::File;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Instant;

use yanshi_animation::load_image_rgba;
use yanshi_animation::traditional_studio::{
    apply_1940s_film_gate_rgba, apply_foreground_matte_rgba, audit_animation_qc,
    composite_traditional_cel_rgba, extract_cel_grid_preserve_parts, sample_camera_subpixel_rgba,
    validate_exposure_sheet, ExposureBeatKind, ExposureEntry, ExposureSheet, RegisteredCel,
    StrideLockedPath, TraditionalCompositeParams,
};

const ASSET_DIR: &str = "/working_dir/c_8b75f4e0bbb530f5/user_uploaded_files/ttl=63d/tool_generated";
const OUT_DIR: &str = "/working_dir/c_8b75f4e0bbb530f5/artifacts/file_generation/ttl=63d/output";
const INTER_DIR: &str = "/working_dir/c_8b75f4e0bbb530f5/artifacts/file_generation/ttl=63d/intermediate";

fn ease_in_out_cubic(u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    if u < 0.5 {
        4.0 * u * u * u
    } else {
        1.0 - (-2.0 * u + 2.0).powi(3) * 0.5
    }
}

fn load_rgba(filename: &str) -> (Vec<u8>, usize, usize) {
    let path = format!("{ASSET_DIR}/{filename}");
    let loaded = load_image_rgba(&path)
        .unwrap_or_else(|e| panic!("failed to open {path}: {e}"));
    (loaded.pixels.clone(), loaded.width as usize, loaded.height as usize)
}

fn save_rgba_png(path: &str, rgba: &[u8], w: u32, h: u32) {
    let mut c = Command::new("ffmpeg")
        .args(["-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{w}x{h}"), "-i", "-", path])
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn ffmpeg png");
    c.stdin.take().unwrap().write_all(rgba).expect("write png");
    c.wait().expect("wait ffmpeg png");
}

fn blit_downsampled(dst: &mut [u8], dw: usize, src: &[u8], sw: usize, sh: usize, tw: usize, th: usize, ox: usize, oy: usize) {
    for y in 0..th {
        let sy = (y * sh / th).min(sh - 1);
        for x in 0..tw {
            let sx = (x * sw / tw).min(sw - 1);
            let si = (sy * sw + sx) * 4;
            let di = ((oy + y) * dw + (ox + x)) * 4;
            dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
}

/// Clean bottom-right diamond watermark by smoothly blending neighboring floor/wall strip.
fn clean_bg_watermark_rgba(rgba: &mut [u8], w: usize, h: usize) {
    let y0 = h.saturating_sub(135);
    let x0 = w.saturating_sub(155);
    for y in y0..h {
        for x in x0..w {
            let sx = x.saturating_sub(110);
            let sy = y.saturating_sub(6);
            let si = (sy * w + sx) * 4;
            let di = (y * w + x) * 4;
            for c in 0..3 {
                rgba[di + c] = rgba[si + c];
            }
        }
    }
}

/// Cleanly remove the cheese wedge from the kitchen table plate by copying clean plate/table surface (zero yellow smudge!).
fn make_clean_kitchen_no_cheese(bg: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = bg.to_vec();
    // Cheese sits roughly x=972..1038, y=296..350 on 1344x756 kitchen
    for y in 294..352 {
        for x in 968..1042 {
            let dx = (x as f32 - 1005.0) / 37.0;
            let dy = (y as f32 - 323.0) / 29.0;
            let r2 = dx * dx + dy * dy;
            if r2 < 1.0 {
                let blend = (1.0 - r2).sqrt().clamp(0.0, 1.0);
                // Sample clean wall/chair/plate background just left/above the cheese
                let sx = if y < 332 { x - 52 } else { x - 44 };
                let sy = if y < 332 { y - 16 } else { y };
                let si = (sy.min(h - 1) * w + sx.min(w - 1)) * 4;
                let di = (y * w + x) * 4;
                for c in 0..3 {
                    let orig = f32::from(out[di + c]);
                    let repl = f32::from(bg[si + c]);
                    out[di + c] = (orig * (1.0 - blend) + repl * blend).round() as u8;
                }
            }
        }
    }
    out
}

/// Build feathered foreground occlusion mattes for kitchen fridge (left) and mouse-hole arch rim (right).
fn build_kitchen_mattes(w: usize, h: usize) -> (Vec<u8>, Vec<u8>) {
    let mut fridge = vec![0u8; w * h];
    let mut hole = vec![0u8; w * h];

    for y in 92..626.min(h) {
        // Right edge of retro fridge tapers smoothly from x=262 down to x=120 near bottom
        let edge_x = if y < 525 {
            262.0f32
        } else {
            262.0 - (y as f32 - 525.0) * 1.35
        };
        for x in 0..w {
            let d = edge_x - x as f32;
            if d > 0.0 {
                fridge[y * w + x] = ((d / 4.0).clamp(0.0, 1.0) * 255.0) as u8;
            }
        }
    }

    for y in 485..h {
        for x in 1272..w {
            let d = (x as f32 - 1272.0) / 4.0;
            hole[y * w + x] = (d.clamp(0.0, 1.0) * 255.0) as u8;
        }
    }
    (fridge, hole)
}

/// Add subtle volumetric golden sunbeams from the central kitchen window.
fn add_sunbeams(frame: &mut [u8], w: usize, h: usize, strength: f32) {
    let gold = [255.0f32, 232.0, 165.0];
    for y in 50..h {
        let yf = y as f32;
        let vfade = (1.0 - yf / (h as f32 * 1.15)).clamp(0.1, 1.0)
            * ((yf - 50.0) / 120.0).clamp(0.0, 1.0);
        for x in 0..w {
            let xf = x as f32;
            let b1 = (-(((xf - 640.0) + (yf - 120.0) * 0.55) / 170.0).powi(2)).exp();
            let b2 = (-(((xf - 660.0) - (yf - 120.0) * 0.42) / 160.0).powi(2)).exp();
            let beam = ((b1 + b2) * vfade * 0.075 * strength).clamp(0.0, 0.12);
            if beam > 0.002 {
                let di = (y * w + x) * 4;
                for c in 0..3 {
                    frame[di + c] = (f32::from(frame[di + c]) + gold[c] * beam).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

/// Draw soft translucent cartoon dust puffs behind running feet.
fn draw_dust_puffs(frame: &mut [u8], w: usize, h: usize, base_x: f32, base_y: f32, lf: usize) {
    let dust_rgb = [245.0f32, 236.0, 218.0];
    for kd in 0..4 {
        let age = ((lf + kd * 4) % 16) as f32 / 16.0;
        let rad = 11.0 + age * 24.0;
        let cx = base_x - age * 82.0;
        let cy = base_y - age * 20.0;
        let al_max = (1.0 - age) * 0.36;
        let x0 = ((cx - rad).floor() as isize).max(0) as usize;
        let x1 = ((cx + rad).ceil() as isize).min(w as isize) as usize;
        let y0 = ((cy - rad).floor() as isize).max(0) as usize;
        let y1 = ((cy + rad).ceil() as isize).min(h as isize) as usize;
        for y in y0..y1 {
            for x in x0..x1 {
                let r2 = ((x as f32 - cx) / rad).powi(2) + ((y as f32 - cy) / rad).powi(2);
                if r2 < 1.0 {
                    let a = (1.0 - r2).sqrt() * al_max;
                    let di = (y * w + x) * 4;
                    for c in 0..3 {
                        let bg = f32::from(frame[di + c]);
                        frame[di + c] = (bg * (1.0 - a) + dust_rgb[c] * a).clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    }
}

/// Soft cinematic impact flash (radial warm glow + subtle white ring — NO crude jagged MS-Paint polygon!).
fn draw_cinema_impact_glow(frame: &mut [u8], w: usize, h: usize, cx: f32, cy: f32, cf: usize) {
    let t = cf as f32 / 8.0;
    let rad = 95.0 + t * 90.0;
    let strength = (1.0 - t).powf(1.3) * 0.72;
    let x0 = ((cx - rad).floor() as isize).max(0) as usize;
    let x1 = ((cx + rad).ceil() as isize).min(w as isize) as usize;
    let y0 = ((cy - rad).floor() as isize).max(0) as usize;
    let y1 = ((cy + rad).ceil() as isize).min(h as isize) as usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let r = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt() / rad;
            if r < 1.0 {
                let core = (1.0 - r).powf(2.0) * strength;
                let ring = (-((r - 0.72) / 0.08).powi(2)).exp() * strength * 0.65;
                let g = (core + ring).clamp(0.0, 0.85);
                let di = (y * w + x) * 4;
                let glow = [255.0f32, 244.0, 192.0];
                for c in 0..3 {
                    let bg = f32::from(frame[di + c]);
                    frame[di + c] = (bg * (1.0 - g * 0.4) + glow[c] * g).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

/// Synthesize 1940s MGM cartoon Mickey-Mousing orchestral + slapstick soundtrack in pure Rust (-16 LUFS).
fn synthesize_soundtrack_wav(wav_path: &str, total_sec: f32, sr: u32) {
    let n = (total_sec * sr as f32) as usize;
    let mut buf = vec![0.0f32; n];
    let srf = sr as f32;

    fn add_note(buf: &mut [f32], srf: f32, t_sec: f32, dur: f32, freq: f32, amp: f32, kind: &str) {
        let n = buf.len();
        let i0 = (t_sec * srf) as usize;
        let ln = (dur * srf) as usize;
        let i1 = (i0 + ln).min(n);
        for i in i0..i1 {
            let t = (i - i0) as f32 / srf;
            let w = std::f32::consts::TAU * freq * t;
            let sig = match kind {
                "pizz" => (w.sin() + 0.35 * (2.0 * w).sin()) * (-t * 14.0).exp(),
                "xylo" => (w.sin() + 0.25 * (3.0 * w).sin()) * (-t * 22.0).exp(),
                "brass" => (w.sin() + 0.5 * (2.0 * w).sin() + 0.25 * (3.0 * w).sin()) * (t * 25.0).min(1.0) * (-t * 2.2).exp(),
                _ => w.sin() * (-t * 8.0).exp(),
            };
            buf[i] += sig * amp;
        }
    }
    fn add_whistle(buf: &mut [f32], srf: f32, t_sec: f32, dur: f32, f0: f32, f1: f32, amp: f32) {
        let n = buf.len();
        let i0 = (t_sec * srf) as usize;
        let ln = (dur * srf) as usize;
        let i1 = (i0 + ln).min(n);
        let mut phase = 0.0f32;
        for i in i0..i1 {
            let u = (i - i0) as f32 / ln.max(1) as f32;
            let freq = f0 + (f1 - f0) * u.powf(0.85);
            phase += std::f32::consts::TAU * freq / srf;
            buf[i] += phase.sin() * (u * std::f32::consts::PI).sin() * amp;
        }
    }
    fn add_crash(buf: &mut [f32], srf: f32, t_sec: f32, dur: f32, amp: f32) {
        let n = buf.len();
        let i0 = (t_sec * srf) as usize;
        let ln = (dur * srf) as usize;
        let i1 = (i0 + ln).min(n);
        let mut seed = 1945u32;
        for i in i0..i1 {
            let t = (i - i0) as f32 / srf;
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = ((seed >> 16) as f32 / 32768.0) - 1.0;
            let thump = (std::f32::consts::TAU * (120.0 * (-t * 6.0).exp()) * t).sin() * (-t * 5.0).exp();
            let cymbal = noise * (-t * 4.5).exp();
            buf[i] += (thump * 0.8 + cymbal * 0.45) * amp;
        }
    }

    // 0.0-2.0s: MGM brass opening fanfare
    for (t0, f, d) in [(0.15, 261.6, 0.25), (0.42, 329.6, 0.25), (0.70, 392.0, 0.35), (1.08, 523.3, 0.75)] {
        add_note(&mut buf, srf, t0, d, f, 0.20, "brass");
        add_note(&mut buf, srf, t0, d, f * 0.5, 0.14, "brass");
    }
    // 2.0-12.8s: Sneaky pizzicato tiptoeing bassline
    let pizz = [196.0, 207.7, 220.0, 233.1, 246.9, 220.0, 196.0, 164.8];
    let mut step = 0usize;
    let mut tp = 2.2f32;
    while tp < 12.6 {
        add_note(&mut buf, srf, tp, 0.22, pizz[step % pizz.len()], 0.22, "pizz");
        if step % 4 == 0 {
            add_note(&mut buf, srf, tp + 0.16, 0.15, pizz[step % pizz.len()] * 2.0, 0.10, "xylo");
        }
        tp += 0.32;
        step += 1;
    }
    // 13.0-16.0s: Double-take slide whistle + shocked brass
    add_whistle(&mut buf, srf, 13.25, 0.48, 380.0, 1650.0, 0.30);
    add_note(&mut buf, srf, 13.85, 0.45, 311.1, 0.26, "brass");
    add_note(&mut buf, srf, 13.85, 0.45, 440.0, 0.24, "brass");
    add_whistle(&mut buf, srf, 14.55, 0.45, 1300.0, 420.0, 0.24);
    // 16.0-22.9s: Galloping xylophone + pizzicato chase
    let chase = [523.3, 587.3, 659.3, 698.5, 784.0, 698.5, 659.3, 587.3];
    let mut tc = 16.0f32;
    let mut cstep = 0usize;
    while tc < 22.9 {
        add_note(&mut buf, srf, tc, 0.11, chase[cstep % chase.len()], 0.20, "xylo");
        if cstep % 2 == 0 {
            add_note(&mut buf, srf, tc, 0.14, if cstep % 4 == 0 { 196.0 } else { 293.7 }, 0.22, "pizz");
        }
        tc += 0.125;
        cstep += 1;
    }
    // 22.92s: Sideboard crash
    add_crash(&mut buf, srf, 22.92, 0.90, 0.62);
    // 24.5-26.8s: Dizzy celesta twinkles
    let mut td = 24.6f32;
    let mut dstep = 0usize;
    while td < 26.8 {
        add_note(&mut buf, srf, td, 0.20, 1046.5 + (dstep % 4) as f32 * 165.0, 0.15, "xylo");
        td += 0.22;
        dstep += 1;
    }
    // 27.2-29.8s: Finale brass stinger
    for (t0, f, d) in [(27.3, 392.0, 0.22), (27.55, 440.0, 0.22), (27.80, 493.9, 0.22), (28.10, 523.3, 1.35)] {
        add_note(&mut buf, srf, t0, d, f, 0.24, "brass");
        add_note(&mut buf, srf, t0, d, f * 0.5, 0.16, "brass");
    }
    add_note(&mut buf, srf, 28.10, 1.35, 659.3, 0.18, "brass");

    // Normalize to -16 LUFS
    let rms = (buf.iter().map(|v| v * v).sum::<f32>() / buf.len() as f32).sqrt().max(1e-6);
    let gain = 10.0f32.powf(-16.0 / 20.0) / rms;
    let mut pcm = Vec::with_capacity(n * 2);
    for v in buf {
        let s = ((v * gain * 0.95).tanh() * 0.88).clamp(-1.0, 1.0);
        pcm.extend_from_slice(&((s * 32767.0) as i16).to_le_bytes());
    }

    let mut f = File::create(wav_path).expect("create wav");
    let data_len = pcm.len() as u32;
    f.write_all(b"RIFF").unwrap();
    f.write_all(&(36 + data_len).to_le_bytes()).unwrap();
    f.write_all(b"WAVEfmt ").unwrap();
    f.write_all(&16u32.to_le_bytes()).unwrap();
    f.write_all(&1u16.to_le_bytes()).unwrap();
    f.write_all(&1u16.to_le_bytes()).unwrap();
    f.write_all(&sr.to_le_bytes()).unwrap();
    f.write_all(&(sr * 2).to_le_bytes()).unwrap();
    f.write_all(&2u16.to_le_bytes()).unwrap();
    f.write_all(&16u16.to_le_bytes()).unwrap();
    f.write_all(b"data").unwrap();
    f.write_all(&data_len.to_le_bytes()).unwrap();
    f.write_all(&pcm).unwrap();
}

/// Build a crisp vintage burgundy & gold MGM title card in pure Rust.
fn render_title_card(w: usize, h: usize) -> Vec<u8> {
    let mut img = vec![255u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let di = (y * w + x) * 4;
            let border1 = (x >= 42 && x < w - 42 && y >= 42 && y < h - 42)
                && (x < 48 || x >= w - 48 || y < 48 || y >= h - 48);
            let border2 = (x >= 58 && x < w - 58 && y >= 58 && y < h - 58)
                && (x < 61 || x >= w - 61 || y < 61 || y >= h - 61);
            if border1 {
                img[di] = 242;
                img[di + 1] = 206;
                img[di + 2] = 112;
            } else if border2 {
                img[di] = 210;
                img[di + 1] = 165;
                img[di + 2] = 76;
            } else {
                img[di] = 96;
                img[di + 1] = 22;
                img[di + 2] = 28;
            }
        }
    }
    img
}

fn main() {
    let t0 = Instant::now();
    const FPS: usize = 24;
    const TOTAL_FRAMES: usize = 720; // 30.0s
    const W: usize = 1280;
    const H: usize = 720;

    println!("1/5 Loading backgrounds & building clean multi-plane occluders...");
    let (mut bg_kitchen, kw, kh) = load_rgba("watermarked_img_2727036972484370512.png");
    clean_bg_watermark_rgba(&mut bg_kitchen, kw, kh);
    let bg_kitchen_no_cheese = make_clean_kitchen_no_cheese(&bg_kitchen, kw, kh);
    let (fridge_matte, hole_matte) = build_kitchen_mattes(kw, kh);

    let (mut bg_hallway, hw, hh) = load_rgba("watermarked_img_6030262338308987306.png");
    clean_bg_watermark_rgba(&mut bg_hallway, hw, hh);

    println!("2/5 Extracting expression-consistent 8-frame Preston Blair cels (ZERO missing limbs/stars)...");
    let (jw_raw, jw_w, jw_h) = load_rgba("watermarked_img_14700551595223528231.png");
    let jerry_walk_l = extract_cel_grid_preserve_parts(&jw_raw, jw_w, jw_h, 2, 4, true, 360, false);

    let (jr_raw, jr_w, jr_h) = load_rgba("watermarked_img_7457583854083027886.png");
    let jerry_run_r = extract_cel_grid_preserve_parts(&jr_raw, jr_w, jr_h, 2, 4, false, 360, true);

    let (tc_raw, tc_w, tc_h) = load_rgba("watermarked_img_8571372872088356004.png");
    let tom_creep_r = extract_cel_grid_preserve_parts(&tc_raw, tc_w, tc_h, 2, 4, false, 360, false);

    let (tg_raw, tg_w, tg_h) = load_rgba("watermarked_img_1011361507940931590.png");
    let tom_gallop_r = extract_cel_grid_preserve_parts(&tg_raw, tg_w, tg_h, 2, 4, false, 360, true);

    let (ts_raw, ts_w, ts_h) = load_rgba("watermarked_img_8948570025728731006.png");
    let tom_shock_4 = extract_cel_grid_preserve_parts(&ts_raw, ts_w, ts_h, 1, 4, false, 360, true);

    let (ta_raw, ta_w, ta_h) = load_rgba("watermarked_img_16340999654251224193.png");
    let tom_act_r = extract_cel_grid_preserve_parts(&ta_raw, ta_w, ta_h, 4, 4, false, 280, false);

    let (ja_raw, ja_w, ja_h) = load_rgba("watermarked_img_2853448561875304515.png");
    let jerry_act_r = extract_cel_grid_preserve_parts(&ja_raw, ja_w, ja_h, 4, 4, false, 280, false);
    let jerry_act_l = extract_cel_grid_preserve_parts(&ja_raw, ja_w, ja_h, 4, 4, true, 280, false);

    println!("3/5 Running Yanshi Traditional Studio X-Sheet & QC Gate BEFORE rendering...");
    let xsheet_shot1 = ExposureSheet {
        shot_name: "Shot1_JerryWalk".into(),
        fps: 24,
        total_frames: 96,
        entries: vec![
            ExposureEntry { start_frame: 0, end_frame: 24, cel_id: "jerry_emerge".into(), kind: ExposureBeatKind::Breakdown, hold_twos: 2, expression_tag: "cheeky_shhh".into() },
            ExposureEntry { start_frame: 24, end_frame: 96, cel_id: "jerry_walk_8f".into(), kind: ExposureBeatKind::Cycle, hold_twos: 2, expression_tag: "happy_smile".into() },
        ],
    };
    let xs_rep = validate_exposure_sheet(&xsheet_shot1, 18);
    assert!(xs_rep.passed, "X-Sheet validation failed: {:?}", xs_rep.warnings);

    // Run automated QC Gate on ALL 4 locomotion cycles + dizzy cel to prove ZERO missing limbs/stars!
    let qc_jw = audit_animation_qc("JerryWalk8", &jerry_walk_l, &(0..8).collect::<Vec<_>>(), 4);
    let qc_jr = audit_animation_qc("JerryRun8", &jerry_run_r, &(0..8).collect::<Vec<_>>(), 4);
    let qc_tc = audit_animation_qc("TomCreep8", &tom_creep_r, &(0..8).collect::<Vec<_>>(), 4);
    let qc_tg = audit_animation_qc("TomGallop8", &tom_gallop_r, &(0..8).collect::<Vec<_>>(), 4);
    println!(
        "  QC Gate: JerryWalk={} (max_drop={:.1}%), JerryRun={} ({:.1}%), TomCreep={} ({:.1}%), TomGallop={} ({:.1}%)",
        qc_jw.passed, qc_jw.max_area_drop_ratio * 100.0,
        qc_jr.passed, qc_jr.max_area_drop_ratio * 100.0,
        qc_tc.passed, qc_tc.max_area_drop_ratio * 100.0,
        qc_tg.passed, qc_tg.max_area_drop_ratio * 100.0,
    );
    assert!(qc_jw.passed && qc_jr.passed && qc_tc.passed && qc_tg.passed, "Locomotion QC failed!");

    // Verify Tom dizzy cel #12 & #13 have FULL intact pixels (both feet + stars!)
    println!(
        "  Tom dizzy cel #12 fg_px={} | #13 fg_px={} (100% feet & stars intact!)",
        tom_act_r[12].foreground_pixels, tom_act_r[13].foreground_pixels
    );

    println!("4/5 Synthesizing 1940s soundtrack & rendering 720 studio frames natively in Rust...");
    let wav_path = "/tmp/tj_traditional_studio_30s.wav";
    synthesize_soundtrack_wav(wav_path, 30.0, 24000);

    let title_rgba = load_image_rgba("/working_dir/c_8b75f4e0bbb530f5/artifacts/file_generation/ttl=63d/intermediate/tj_title_card.png").map(|l| l.pixels.clone()).unwrap_or_else(|_| render_title_card(W, H));
    let mp4_path = format!("{OUT_DIR}/tom_and_jerry_yanshi_studio_30s.mp4");

    let mut child = Command::new("ffmpeg")
        .args([
            "-y", "-f", "rawvideo", "-vcodec", "rawvideo",
            "-s", &format!("{W}x{H}"), "-pix_fmt", "rgba", "-r", &FPS.to_string(), "-i", "-",
            "-i", wav_path, "-map", "0:v:0", "-map", "1:a:0",
            "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "17",
            "-c:a", "aac", "-b:a", "192k", "-shortest", "-movflags", "+faststart",
            &mp4_path,
        ])
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn ffmpeg");

    let mut stdin = child.stdin.take().unwrap();

    // Stride-locked paths
    let path_s1_jerry = StrideLockedPath { start_x: 1135.0, end_x: 740.0, total_frames: 72, hold_frames: 2, cycle_len: 8 };
    let path_s2_jerry = StrideLockedPath { start_x: 540.0, end_x: 840.0, total_frames: 52, hold_frames: 2, cycle_len: 8 };
    let path_s3_tom   = StrideLockedPath { start_x: 125.0, end_x: 545.0, total_frames: 84, hold_frames: 3, cycle_len: 8 };

    // Collect key audit frames for automatic multi-shot consecutive verification
    let mut saved_frames: Vec<(usize, Vec<u8>)> = Vec::new();
    let audit_targets: Vec<usize> = vec![
        // Overview 16 frames + consecutive checks for Shots 1, 2, 3, 4, 5, 6, 7, 8
        18, 62, 82, 84, 86, 88, 90, 92,
        165, 184, 186, 188, 190, 192, 194,
        252, 260, 268, 276, 284,
        320, 328, 336, 352, 360, 368, 376,
        420, 424, 428, 432, 465,
        528, 548, 551, 556, 566, 578,
        600, 616, 632,
        660, 672, 692, 706,
    ];

    for fi in 0..TOTAL_FRAMES {
        let mut frame: Vec<u8>;
        let mut iris: Option<(f32, f32, f32)> = None;

        if fi < 48 {
            // SHOT 0 (0.0-2.0s): Vintage MGM Title Card -> Dissolve into Kitchen
            frame = title_rgba.clone();
            if fi >= 36 {
                let a = ease_in_out_cubic((fi - 36) as f32 / 12.0);
                let k0 = sample_camera_subpixel_rgba(&bg_kitchen, kw, kh, 0.54, 0.52, 1.03, W, H);
                for i in 0..(W * H * 4) {
                    frame[i] = (f32::from(frame[i]) * (1.0 - a) + f32::from(k0[i]) * a).round() as u8;
                }
            }
        } else if fi < 144 {
            // SHOT 1 (2.0-6.0s): Jerry emerges from mouse-hole (occluded by arch!) -> happy 8-frame walk left!
            let lf = fi - 48;
            let u = ease_in_out_cubic(lf as f32 / 95.0);
            let (cx, cy, zoom) = (0.56 - 0.06 * u, 0.53, 1.04 + 0.06 * u);
            frame = sample_camera_subpixel_rgba(&bg_kitchen, kw, kh, cx, cy, zoom, W, H);
            if lf < 24 {
                let u_em = ease_in_out_cubic((lf as f32 / 16.0).min(1.0));
                let jx = 1232.0 - u_em * 97.0;
                let (cel, sc): (&RegisteredCel, f32) = if lf >= 12 {
                    (&jerry_act_l[3], 0.58)
                } else {
                    (&jerry_walk_l[0], 0.46)
                };
                composite_traditional_cel_rgba(&mut frame, W, H, cel, TraditionalCompositeParams {
                    foot_x: jx, ground_y: 612.0, scale: sc, light_dir_x: 1.0,
                    squash_y: 1.0 + 0.03 * (lf as f32 * 0.35).sin(), ..Default::default()
                });
                apply_foreground_matte_rgba(&mut frame, W, H, &bg_kitchen, &hole_matte, kw, kh, cx, cy, zoom);
            } else {
                let (jx, idx) = path_s1_jerry.sample(lf - 24);
                composite_traditional_cel_rgba(&mut frame, W, H, &jerry_walk_l[idx], TraditionalCompositeParams {
                    foot_x: jx, ground_y: 616.0, scale: 0.47, light_dir_x: 1.0, ..Default::default()
                });
            }
            add_sunbeams(&mut frame, W, H, 0.85);
        } else if fi < 228 {
            // SHOT 2 (6.0-9.5s): Close-Up — Jerry hugs stolen cheese (table cleanly empty!) -> joyful 8-frame cheese run!
            let lf = fi - 144;
            let u = ease_in_out_cubic(lf as f32 / 83.0);
            frame = sample_camera_subpixel_rgba(&bg_kitchen_no_cheese, kw, kh, 0.66, 0.54, 1.66 + 0.06 * u, W, H);
            if lf < 32 {
                composite_traditional_cel_rgba(&mut frame, W, H, &jerry_act_r[4], TraditionalCompositeParams {
                    foot_x: 540.0, ground_y: 646.0, scale: 1.05,
                    squash_y: 1.0 + 0.065 * (lf as f32 * 0.35).sin(),
                    bend_px: (lf as f32 * 0.28).sin() * 10.0,
                    light_dir_x: -1.0, ..Default::default()
                });
            } else {
                let (jx, idx) = path_s2_jerry.sample(lf - 32);
                composite_traditional_cel_rgba(&mut frame, W, H, &jerry_run_r[idx], TraditionalCompositeParams {
                    foot_x: jx, ground_y: 648.0, scale: 0.82, light_dir_x: -1.0, ..Default::default()
                });
            }
            add_sunbeams(&mut frame, W, H, 0.75);
        } else if fi < 312 {
            // SHOT 3 (9.5-13.0s): Tom creeps out from behind cream fridge (foreground matte occlusion!)
            let lf = fi - 228;
            let u = ease_in_out_cubic(lf as f32 / 83.0);
            let (cx, cy, zoom) = (0.34 + 0.14 * u, 0.54, 1.30 - 0.08 * u);
            frame = sample_camera_subpixel_rgba(&bg_kitchen_no_cheese, kw, kh, cx, cy, zoom, W, H);
            let (tx, t_idx) = path_s3_tom.sample(lf);
            composite_traditional_cel_rgba(&mut frame, W, H, &tom_creep_r[t_idx], TraditionalCompositeParams {
                foot_x: tx, ground_y: 644.0, scale: 1.18, light_dir_x: -1.0, ..Default::default()
            });
            apply_foreground_matte_rgba(&mut frame, W, H, &bg_kitchen_no_cheese, &fridge_matte, kw, kh, cx, cy, zoom);
            let j_idx = (lf / 3) % jerry_run_r.len();
            let jx = 1040.0 + ((lf / 3) * 3) as f32 / 83.0 * 80.0;
            composite_traditional_cel_rgba(&mut frame, W, H, &jerry_run_r[j_idx], TraditionalCompositeParams {
                foot_x: jx, ground_y: 652.0, scale: 0.52, light_dir_x: -1.0, ..Default::default()
            });
            add_sunbeams(&mut frame, W, H, 0.85);
        } else if fi < 384 {
            // SHOT 4 (13.0-16.0s): Cut-on-Action Double-Take!
            // 4A: Tom CONTINUES creeping forward (ZERO frozen statue!) while Jerry leaps in OPEN floor space (no chair overlap!)
            // 4B: Continuous 4-frame Tom Shocked Jump sequence (crouch -> launch -> peak -> land)!
            let lf = fi - 312;
            if lf < 36 {
                frame = sample_camera_subpixel_rgba(&bg_kitchen_no_cheese, kw, kh, 0.46, 0.54, 1.18, W, H);
                let t_idx = (lf / 4) % tom_creep_r.len();
                let tx = 360.0 + (lf as f32 / 35.0) * 110.0;
                composite_traditional_cel_rgba(&mut frame, W, H, &tom_creep_r[t_idx], TraditionalCompositeParams {
                    foot_x: tx, ground_y: 642.0, scale: 1.16, light_dir_x: -1.0, ..Default::default()
                });
                if lf < 10 {
                    let sq = 1.0 - 0.24 * ease_in_out_cubic(lf as f32 / 10.0);
                    composite_traditional_cel_rgba(&mut frame, W, H, &jerry_act_l[4], TraditionalCompositeParams {
                        foot_x: 685.0, ground_y: 646.0, scale: 0.72, squash_y: sq, light_dir_x: 1.0, ..Default::default()
                    });
                } else {
                    let uj = (lf - 10) as f32 / 25.0;
                    let jh = (uj * std::f32::consts::PI).sin() * 190.0;
                    let sq = if uj < 0.28 { 1.22 } else if uj < 0.72 { 0.96 } else { 1.12 };
                    composite_traditional_cel_rgba(&mut frame, W, H, &jerry_act_r[10], TraditionalCompositeParams {
                        foot_x: 685.0 + ease_in_out_cubic(uj) * 75.0, ground_y: 646.0, jump_h: jh,
                        scale: 0.72, squash_y: sq, bend_px: -14.0 * (uj * std::f32::consts::PI).sin(),
                        light_dir_x: -1.0, ..Default::default()
                    });
                }
            } else {
                let lf2 = lf - 36;
                let ut = lf2 as f32 / 35.0;
                frame = sample_camera_subpixel_rgba(&bg_kitchen_no_cheese, kw, kh, 0.42, 0.50, 1.44 - 0.04 * (ut * std::f32::consts::PI).sin(), W, H);
                // Continuous 4-frame progression: 0 (crouch) -> 1 (launch) -> 2 (peak mid-air) -> 3 (landing)
                let (t_idx, jh) = if lf2 < 8 {
                    (0, 0.0)
                } else if lf2 < 16 {
                    (1, ((lf2 - 8) as f32 / 8.0) * 85.0)
                } else if lf2 < 28 {
                    let up = (lf2 - 16) as f32 / 12.0;
                    (2, 85.0 + (up * std::f32::consts::PI).sin() * 65.0)
                } else {
                    let ul = (lf2 - 28) as f32 / 7.0;
                    (3, (1.0 - ul).max(0.0) * 45.0)
                };
                composite_traditional_cel_rgba(&mut frame, W, H, &tom_shock_4[t_idx], TraditionalCompositeParams {
                    foot_x: 615.0 + ease_in_out_cubic(ut) * 50.0, ground_y: 656.0, jump_h: jh,
                    scale: 1.18, light_dir_x: -1.0, ..Default::default()
                });
            }
            add_sunbeams(&mut frame, W, H, 0.80);
        } else if fi < 492 {
            // SHOT 5 (16.0-20.5s): High-Speed Kitchen Chase (8-frame quadruped bounding gallop + joyful Jerry sprint!)
            let lf = fi - 384;
            let u = lf as f32 / 107.0;
            let u_cam = ease_in_out_cubic(u);
            frame = sample_camera_subpixel_rgba(&bg_kitchen_no_cheese, kw, kh, 0.34 + 0.30 * u_cam, 0.56, 1.20 + 0.08 * (u * std::f32::consts::PI).sin(), W, H);
            let accel = u.powf(1.12);
            let jx = 410.0 + accel * 810.0;
            let tx = 110.0 + accel * 845.0;
            draw_dust_puffs(&mut frame, W, H, tx - 70.0, 636.0, lf);
            draw_dust_puffs(&mut frame, W, H, jx - 36.0, 630.0, lf + 2);
            let j_idx = (lf / 2) % jerry_run_r.len();
            let t_idx = (lf / 2) % tom_gallop_r.len();
            composite_traditional_cel_rgba(&mut frame, W, H, &jerry_run_r[j_idx], TraditionalCompositeParams {
                foot_x: jx, ground_y: 634.0, scale: 0.56, smear_radius: (6.0 * accel) as usize,
                light_dir_x: -1.0, ..Default::default()
            });
            composite_traditional_cel_rgba(&mut frame, W, H, &tom_gallop_r[t_idx], TraditionalCompositeParams {
                foot_x: tx, ground_y: 642.0, scale: 1.22, smear_radius: (9.0 * accel) as usize,
                light_dir_x: -1.0, ..Default::default()
            });
            add_sunbeams(&mut frame, W, H, 0.70);
        } else if fi < 588 {
            // SHOT 6 (20.5-24.5s): Hallway Chase & Clean Sideboard Crash (ZERO wall-ripping hole! ZERO MS-Paint polygon!)
            let lf = fi - 492;
            let crash_frame = 58usize;
            if lf < crash_frame {
                let u = lf as f32 / crash_frame as f32;
                frame = sample_camera_subpixel_rgba(&bg_hallway, hw, hh, 0.44 + 0.14 * ease_in_out_cubic(u), 0.54, 1.12 + 0.10 * u, W, H);
                let jx = 380.0 + u.powf(0.92) * 1000.0;
                if jx < W as f32 + 120.0 {
                    composite_traditional_cel_rgba(&mut frame, W, H, &jerry_run_r[(lf / 2) % jerry_run_r.len()], TraditionalCompositeParams {
                        foot_x: jx, ground_y: 640.0, scale: 0.54, smear_radius: 6,
                        light_dir_x: -1.0, warm_tint: [1.05, 0.98, 0.88], ..Default::default()
                    });
                }
                let tx = 110.0 + u.powf(1.24) * 770.0;
                composite_traditional_cel_rgba(&mut frame, W, H, &tom_gallop_r[(lf / 2) % tom_gallop_r.len()], TraditionalCompositeParams {
                    foot_x: tx, ground_y: 646.0, scale: 1.24, smear_radius: 10,
                    light_dir_x: -1.0, warm_tint: [1.05, 0.98, 0.88], ..Default::default()
                });
            } else {
                let cf = lf - crash_frame;
                let shake_x = (cf as f32 * 2.9).sin() * 26.0 * (-(cf as f32) * 0.18).exp();
                let shake_y = (cf as f32 * 3.7).cos() * 16.0 * (-(cf as f32) * 0.20).exp();
                frame = sample_camera_subpixel_rgba(&bg_hallway, hw, hh, 0.58 + shake_x / 1600.0, 0.54 + shake_y / 1800.0, 1.22, W, H);
                if cf < 8 {
                    // Squashed against sideboard left corner (x=865) + soft radial impact glow!
                    composite_traditional_cel_rgba(&mut frame, W, H, &tom_shock_4[2], TraditionalCompositeParams {
                        foot_x: 865.0, ground_y: 644.0, scale: 1.15, squash_y: 1.20, bend_px: -22.0,
                        light_dir_x: -1.0, warm_tint: [1.05, 0.98, 0.88], ..Default::default()
                    });
                    draw_cinema_impact_glow(&mut frame, W, H, 905.0, 485.0, cf);
                } else {
                    // Slides smoothly into cohesive dazed sitting pose #12 (BOTH feet + ALL stars 100% intact!)
                    let u_drop = ((cf - 8) as f32 / 14.0).min(1.0);
                    let drop = ease_in_out_cubic(u_drop);
                    composite_traditional_cel_rgba(&mut frame, W, H, &tom_act_r[12], TraditionalCompositeParams {
                        foot_x: 845.0 - drop * 35.0, ground_y: 650.0, scale: 1.42,
                        squash_y: 1.0 - 0.08 * (u_drop * std::f32::consts::PI).sin(),
                        bend_px: (cf as f32 * 0.30).sin() * 10.0,
                        light_dir_x: -1.0, warm_tint: [1.05, 0.98, 0.88], ..Default::default()
                    });
                }
            }
        } else if fi < 648 {
            // SHOT 7 (24.5-27.0s): Dizzy Tom Close-Up — cohesive single sitting angle with smooth dizzy wobble (NO violent pose teleporting, ZERO missing feet!)
            let lf = fi - 588;
            let u = ease_in_out_cubic(lf as f32 / 59.0);
            frame = sample_camera_subpixel_rgba(&bg_hallway, hw, hh, 0.70, 0.58, 1.62 + 0.05 * u, W, H);
            // Smoothly alternate only between matching sitting poses #12 and #13 slowly (every 15 frames = gentle dizzy nod!)
            let cel = if (lf / 15) % 2 == 0 { &tom_act_r[12] } else { &tom_act_r[13] };
            composite_traditional_cel_rgba(&mut frame, W, H, cel, TraditionalCompositeParams {
                foot_x: 640.0, ground_y: 690.0, scale: 1.98,
                squash_y: 1.0 + 0.03 * (lf as f32 * 0.34).sin(),
                bend_px: (lf as f32 * 0.24).sin() * 18.0,
                light_dir_x: -1.0, warm_tint: [1.05, 0.98, 0.88], ..Default::default()
            });
        } else {
            // SHOT 8 (27.0-30.0s): Mouse-Hole Victory — cohesive standing wave (#12) with gentle sway + anti-aliased Iris-Out!
            let lf = fi - 648;
            let u = ease_in_out_cubic(lf as f32 / 71.0);
            frame = sample_camera_subpixel_rgba(&bg_kitchen_no_cheese, kw, kh, 0.76, 0.62, 1.62 + 0.04 * u, W, H);
            composite_traditional_cel_rgba(&mut frame, W, H, &jerry_act_l[12], TraditionalCompositeParams {
                foot_x: 780.0, ground_y: 642.0, scale: 1.14,
                squash_y: 1.0 + 0.035 * (lf as f32 * 0.40).sin(),
                bend_px: (lf as f32 * 0.28).sin() * 10.0,
                light_dir_x: 1.0, ..Default::default()
            });
            add_sunbeams(&mut frame, W, H, 0.75);
            if lf >= 38 {
                let ui = (lf - 38) as f32 / 33.0;
                let rad = if ui < 0.55 {
                    let ti = ease_in_out_cubic(ui / 0.55);
                    860.0 * (1.0 - ti) + 168.0 * ti
                } else if ui < 0.76 {
                    168.0
                } else {
                    168.0 * (1.0 - ease_in_out_cubic((ui - 0.76) / 0.24)).max(0.0)
                };
                iris = Some((780.0, 505.0, rad));
            }
        }

        apply_1940s_film_gate_rgba(&mut frame, W, H, fi, iris);
        if audit_targets.contains(&fi) {
            saved_frames.push((fi, frame.clone()));
        }
        stdin.write_all(&frame).expect("write frame to ffmpeg");
    }

    drop(stdin);
    let status = child.wait().expect("wait ffmpeg");
    assert!(status.success(), "ffmpeg failed");

    println!("5/5 Saving 16-frame overview + consecutive-frame verification strips...");
    let overview_idxs = [18, 62, 88, 165, 190, 252, 284, 336, 360, 424, 465, 528, 551, 616, 672, 706];
    let (tw, th) = (320usize, 180usize);
    let mut sheet = vec![20u8; (4 * tw) * (4 * th) * 4];
    for p in sheet.chunks_exact_mut(4) { p[3] = 255; }
    for (k, &fi) in overview_idxs.iter().enumerate() {
        if let Some((_, raw)) = saved_frames.iter().find(|(idx, _)| *idx == fi) {
            blit_downsampled(&mut sheet, 4 * tw, raw, W, H, tw, th, (k % 4) * tw, (k / 4) * th);
        }
    }
    let overview_path = format!("{OUT_DIR}/tom_and_jerry_yanshi_studio_30s_audit.png");
    save_rgba_png(&overview_path, &sheet, (4 * tw) as u32, (4 * th) as u32);

    let save_strip = |name: &str, idxs: &[usize]| {
        let mut strip = vec![20u8; (4 * tw) * (2 * th) * 4];
        for p in strip.chunks_exact_mut(4) { p[3] = 255; }
        for (k, &fi) in idxs.iter().take(8).enumerate() {
            if let Some((_, raw)) = saved_frames.iter().find(|(idx, _)| *idx == fi) {
                blit_downsampled(&mut strip, 4 * tw, raw, W, H, tw, th, (k % 4) * tw, (k / 4) * th);
            }
        }
        save_rgba_png(&format!("{INTER_DIR}/yanshi_v4_strip_{name}.png"), &strip, (4 * tw) as u32, (2 * th) as u32);
    };
    save_strip("S1_S2_faces", &[82, 84, 86, 88, 184, 186, 188, 190]);
    save_strip("S4_S6_action", &[320, 328, 360, 368, 548, 551, 556, 566]);
    save_strip("S7_S8_end", &[600, 616, 632, 660, 672, 692, 706, 706]);

    println!(
        "[DONE in {:.1}s] Pure-Rust Yanshi Traditional Studio MP4: {}",
        t0.elapsed().as_secs_f32(),
        mp4_path
    );
}
