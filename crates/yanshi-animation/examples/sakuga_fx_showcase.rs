//! Sakuga 作画技法综合实测（对应 Sakugabooru 高频标签体系）：
//! 1. 现场对 `/tmp/ref_videos/ref1.mp4` 运行 `analyze_timing_from_video`，输出真实的一拍一 / 一拍二 / 定格律表占比与峰值冲击帧；
//! 2. 渲染 4.0s (960x540 @ 24fps) 动作短卡 `sakuga_fx_showcase.mp4`，同屏验证：
//!    - `LayerEffects::smear`（速度驱动多重拉扯残影 `SmearFrame`）；
//!    - `TrackKind::ImpactFrame`（2 帧极简黑白放射线 + 反色冲击帧）；
//!    - `TrackKind::CelFx` 全家桶：`CelSmoke`（二阶硬边描边烟团）+ `YutaponCubes`（中村丰方块碎石）+ `CelLightning`（一拍二锐角分支闪电）+ `CelSparks`（针状方向火花）。

use std::path::PathBuf;

use yanshi_animation::{
    analyze_timing_from_video, encode_base64, export_animation_with_audio, AnimationEngine, AnimationProject,
    AudioClip, Camera2D, CelFxKind, CelFxParams, Easing, ExportFormat, ExportOptions,
    ImpactFrameParams, ImpactFrameStyle, LayerEffects, PaperLockMode, PostProcess, SmearConfig,
    Track, TrackKind, Transform2D,
};

fn main() {
    // 1. 若本地存在 ref1.mp4，现场提取真实 Sakuga 律表节奏分析报告
    let ref1 = PathBuf::from("/tmp/ref_videos/ref1.mp4");
    if ref1.exists() {
        match analyze_timing_from_video(&ref1, 24, 13.0, 60, 0.014) {
            Ok(sheet) => {
                println!(
                    "[Sakuga 律表实测 ref1.mp4 @ 13s] 分析 {} 帧 -> 画格段数={}, 一拍一={:.1}%, 一拍二={:.1}%, 一拍三={:.1}%, 定格={:.1}%, 峰值冲击帧={:?}",
                    sheet.total_frames,
                    sheet.spans.len(),
                    sheet.on_ones_ratio * 100.0,
                    sheet.on_twos_ratio * 100.0,
                    sheet.on_threes_ratio * 100.0,
                    sheet.hold_ratio * 100.0,
                    sheet.impact_frames
                );
            }
            Err(e) => eprintln!("[Sakuga 律表跳过] {e}"),
        }
    }

    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).expect("create output dir");
    let sfx_path = "/tmp/sakuga_impact_sfx.wav";
    generate_impact_action_audio(sfx_path, 4.0);

    let w = 960u32;
    let h = 540u32;
    let fps = 24u32;
    let total_frames = 96u32;

    let mut proj = AnimationProject {
        title: "Sakuga FX Showcase".into(),
        width: w,
        height: h,
        fps,
        total_frames,
        background_rgba: [18, 16, 28, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: Camera2D::centered(w, h),
        tracks: Vec::new(),
        markers: Vec::new(),
        transitions: Vec::new(),
        post_process: PostProcess::default(),
        post_process_keyframes: Vec::new(),
        variables: Default::default(),
    };

    // 相机冲击震动：在帧 26 击中瞬间急推放大 + 轻微震颤
    proj.camera.zoom.set_keyframe(0.0, 1.0, Easing::EaseInOutQuad);
    proj.camera.zoom.set_keyframe(24.0, 1.04, Easing::EaseInCubic);
    proj.camera.zoom.set_keyframe(26.0, 1.15, Easing::EaseOutCubic);
    proj.camera.zoom.set_keyframe(36.0, 1.02, Easing::EaseOutQuad);
    proj.camera.zoom.set_keyframe(56.0, 1.12, Easing::EaseOutCubic);
    proj.camera.zoom.set_keyframe(72.0, 1.0, Easing::EaseOutQuad);

    // 1. 黄昏天台剪影背景
    let bg_rgba = paint_twilight_rooftop_bg(w, h);
    proj.upsert_track(Track {
        id: "bg_rooftop".into(),
        name: "Twilight Rooftop".into(),
        z_index: 0,
        content: TrackKind::BitmapRgba {
            width: w,
            height: h,
            rgba_b64: encode_base64(&bg_rgba),
            file_path: None,
            source_layer_id: None,
        },
        ..Track::default()
    });

    // 2. 高速突进赛璐璐剑士（挂载 LayerEffects::smear 自动触发速度拉扯残影！）
    let (sw, sh, striker_rgba) = paint_cel_striker_sprite(260, 260);
    let mut striker = Track {
        id: "cel_striker".into(),
        name: "Cel Striker with Smear".into(),
        z_index: 10,
        content: TrackKind::BitmapRgba {
            width: sw,
            height: sh,
            rgba_b64: encode_base64(&striker_rgba),
            file_path: None,
            source_layer_id: None,
        },
        effects: LayerEffects {
            smear: Some(SmearConfig {
                velocity_threshold_px: 8.0,
                stretch_factor: 1.55,
                echo_count: 6,
                tint_rgba: Some([88, 224, 255, 255]),
                opacity: 0.72,
            }),
            ..LayerEffects::default()
        },
        ..Track::default()
    };
    // 预备蓄力（0..12）→ 高速突进拉出 Smear 残影（12..26）→ 击中定格（26..48）→ 二段回斩（48..56）
    striker.transform.set_keyframe(0.0, Transform2D { tx: 60.0, ty: 215.0, ..Transform2D::default() }, Easing::EaseInQuad);
    striker.transform.set_keyframe(12.0, Transform2D { tx: 42.0, ty: 222.0, ..Transform2D::default() }, Easing::EaseInCubic);
    striker.transform.set_keyframe(26.0, Transform2D { tx: 420.0, ty: 190.0, ..Transform2D::default() }, Easing::EaseOutCubic);
    striker.transform.set_keyframe(48.0, Transform2D { tx: 438.0, ty: 194.0, ..Transform2D::default() }, Easing::EaseInCubic);
    striker.transform.set_keyframe(56.0, Transform2D { tx: 620.0, ty: 176.0, ..Transform2D::default() }, Easing::EaseOutCubic);
    striker.transform.set_keyframe(95.0, Transform2D { tx: 632.0, ty: 184.0, ..Transform2D::default() }, Easing::Linear);
    proj.upsert_track(striker);

    // 3. 赛璐璐二阶硬边烟尘（帧 28 爆发）
    proj.upsert_track(Track {
        id: "cel_smoke".into(),
        name: "CelSmoke Burst".into(),
        z_index: 15,
        content: TrackKind::CelFx {
            params: CelFxParams {
                canvas_w: w,
                canvas_h: h,
                kind: CelFxKind::CelSmoke,
                start_frame: 28,
                duration_frames: 48,
                origin_uv: [0.58, 0.62],
                lit_color: [255, 246, 234, 255],
                shade_color: [164, 146, 182, 255],
                outline_color: [32, 20, 38, 255],
                count: 22,
                scale: 1.25,
                seed: 101,
            },
        },
        ..Track::default()
    });

    // 4. 中村丰风格旋转方块碎石（YutaponCubes，帧 28 炸裂飞溅）
    proj.upsert_track(Track {
        id: "yutapon_cubes".into(),
        name: "Yutapon Cubes Debris".into(),
        z_index: 18,
        content: TrackKind::CelFx {
            params: CelFxParams {
                canvas_w: w,
                canvas_h: h,
                kind: CelFxKind::YutaponCubes,
                start_frame: 28,
                duration_frames: 52,
                origin_uv: [0.58, 0.60],
                lit_color: [228, 212, 198, 255],
                shade_color: [96, 84, 114, 255],
                outline_color: [24, 16, 30, 255],
                count: 20,
                scale: 1.2,
                seed: 202,
            },
        },
        ..Track::default()
    });

    // 5. 一拍二锐角分支闪电（CelLightning，帧 28..64 持续电弧跳变）
    proj.upsert_track(Track {
        id: "cel_lightning".into(),
        name: "CelLightning Arcs".into(),
        z_index: 20,
        content: TrackKind::CelFx {
            params: CelFxParams {
                canvas_w: w,
                canvas_h: h,
                kind: CelFxKind::CelLightning,
                start_frame: 28,
                duration_frames: 36,
                origin_uv: [0.58, 0.56],
                lit_color: [255, 255, 255, 255],
                shade_color: [86, 224, 255, 255],
                outline_color: [22, 48, 96, 255],
                count: 9,
                scale: 1.25,
                seed: 303,
            },
        },
        ..Track::default()
    });

    // 6. 方向性针状火花飞溅（CelSparks）
    proj.upsert_track(Track {
        id: "cel_sparks".into(),
        name: "CelSparks".into(),
        z_index: 22,
        content: TrackKind::CelFx {
            params: CelFxParams {
                canvas_w: w,
                canvas_h: h,
                kind: CelFxKind::CelSparks,
                start_frame: 28,
                duration_frames: 32,
                origin_uv: [0.58, 0.58],
                lit_color: [255, 232, 126, 255],
                shade_color: [255, 146, 62, 255],
                outline_color: [68, 24, 16, 255],
                count: 34,
                scale: 1.35,
                seed: 404,
            },
        },
        ..Track::default()
    });

    // 7. 顶层 Sakuga 冲击帧（帧 26-27 黑白放射线交替；帧 56-57 红黑强对比爆发）
    proj.upsert_track(Track {
        id: "impact_bw".into(),
        name: "ImpactFrame B&W".into(),
        z_index: 50,
        content: TrackKind::ImpactFrame {
            params: ImpactFrameParams {
                canvas_w: w,
                canvas_h: h,
                trigger_frames: vec![26],
                duration_frames: 2,
                center_uv: [0.58, 0.56],
                style: ImpactFrameStyle::BlackWhiteRadial,
                ray_count: 52,
                opacity: 0.96,
                seed: 777,
            },
        },
        ..Track::default()
    });
    proj.upsert_track(Track {
        id: "impact_crimson".into(),
        name: "ImpactFrame Crimson".into(),
        z_index: 51,
        content: TrackKind::ImpactFrame {
            params: ImpactFrameParams {
                canvas_w: w,
                canvas_h: h,
                trigger_frames: vec![56],
                duration_frames: 2,
                center_uv: [0.74, 0.52],
                style: ImpactFrameStyle::CrimsonBurst,
                ray_count: 44,
                opacity: 0.96,
                seed: 888,
            },
        },
        ..Track::default()
    });

    let mp4_path = out_dir.join("sakuga_fx_showcase.mp4");
    let audio = vec![AudioClip {
        path: sfx_path.to_string(),
        start_sec: 0.0,
        trim_in_sec: 0.0,
        duration_sec: Some(4.0),
        volume: 0.88,
        fade_in_sec: 0.05,
        fade_out_sec: 0.3,
        loop_audio: false,
    }];
    let mut engine = AnimationEngine::new(proj);
    let report = export_animation_with_audio(
        &mut engine,
        &mp4_path,
        ExportOptions {
            format: ExportFormat::Mp4H264,
            crf: 18,
            ..Default::default()
        },
        &audio,
    )
    .expect("export sakuga fx showcase");

    println!(
        "渲染完成: {} ({} 帧, {}x{} @ {}fps)",
        mp4_path.display(), report.frames_rendered, report.output_width, report.output_height, report.fps
    );
}

fn paint_twilight_rooftop_bg(w: u32, h: u32) -> Vec<u8> {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let v = y as f32 / h as f32;
        for x in 0..w {
            let u = x as f32 / w as f32;
            let (mut r, mut g, mut b) = if v < 0.72 {
                let t = v / 0.72;
                (44.0 + t * 142.0, 34.0 + t * 62.0, 78.0 + (1.0 - t) * 44.0)
            } else {
                // 天台混凝土平面
                let t = (v - 0.72) / 0.28;
                (46.0 - t * 18.0, 40.0 - t * 14.0, 58.0 - t * 16.0)
            };
            // 远景城市剪影
            let city_h = 0.54 + ((u * 19.0).floor().sin() * 0.09).abs();
            if v > city_h && v < 0.72 {
                r = 32.0;
                g = 26.0;
                b = 46.0;
            }
            // 天台铁网线
            if (v - 0.72).abs() < 0.008 {
                r = 22.0;
                g = 18.0;
                b = 32.0;
            }
            let idx = ((y * w + x) * 4) as usize;
            buf[idx] = r.clamp(0.0, 255.0) as u8;
            buf[idx + 1] = g.clamp(0.0, 255.0) as u8;
            buf[idx + 2] = b.clamp(0.0, 255.0) as u8;
            buf[idx + 3] = 255;
        }
    }
    buf
}

/// 绘制高速突进姿态的赛璐璐风格化剑士剪影+双阶明暗+青色光刃（便于清晰展示 SmearFrame 拉扯残影）。
fn paint_cel_striker_sprite(w: u32, h: u32) -> (u32, u32, Vec<u8>) {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    let put = |buf: &mut [u8], x: u32, y: u32, c: [u8; 4]| {
        let idx = ((y * w + x) * 4) as usize;
        buf[idx..idx + 4].copy_from_slice(&c);
    };
    for y in 0..h {
        let ny = (y as f32 / h as f32 - 0.5) * 2.0;
        for x in 0..w {
            let nx = (x as f32 / w as f32 - 0.5) * 2.0;
            // 头部
            let head = (nx - 0.14).powi(2) / 0.045 + (ny + 0.36).powi(2) / 0.055;
            // 前倾披风+躯干
            let cape = ((nx + 0.18 + ny * 0.32).abs() < 0.30 - ny * 0.14) && ny > -0.22 && ny < 0.55;
            // 前刺发光能量光刃
            let blade = (ny + 0.04 - (nx - 0.1) * 0.12).abs() < (0.065 * (1.0 - ((nx - 0.15) / 0.85).clamp(0.0, 1.0)))
                && nx > 0.05
                && nx < 0.96;

            if blade {
                let core = (ny + 0.04 - (nx - 0.1) * 0.12).abs() < 0.022;
                put(&mut buf, x, y, if core { [255, 255, 255, 255] } else { [76, 224, 255, 255] });
            } else if head < 1.0 {
                let col = if head > 0.78 {
                    [26, 20, 34, 255]
                } else if nx > 0.16 {
                    [255, 226, 208, 255]
                } else {
                    [58, 72, 128, 255]
                };
                put(&mut buf, x, y, col);
            } else if cape {
                let col = if ny < 0.02 {
                    [224, 58, 76, 255] // 飞扬红围巾
                } else if nx > -0.05 {
                    [54, 64, 104, 255]
                } else {
                    [30, 34, 58, 255]
                };
                put(&mut buf, x, y, col);
            }
        }
    }
    (w, h, buf)
}

fn generate_impact_action_audio(path: &str, dur_sec: f32) {
    let sr = 44100u32;
    let samples = (sr as f32 * dur_sec) as usize;
    let mut pcm = Vec::with_capacity(samples * 4);
    for i in 0..samples {
        let t = i as f32 / sr as f32;
        let mut s = (t * std::f32::consts::TAU * 110.0).sin() * 0.08;
        // 在帧 26 (1.083s) 和帧 56 (2.333s) 精准叠加低频重击爆炸音！
        for &hit_t in &[26.0 / 24.0, 56.0 / 24.0] {
            if t >= hit_t {
                let dt = t - hit_t;
                let boom = (-dt * 7.5).exp() * (dt * std::f32::consts::TAU * (92.0 * (-dt * 4.0).exp() + 36.0)).sin();
                let crack = (-dt * 38.0).exp() * ((i.wrapping_mul(1103515245) as f32 / u32::MAX as f32) * 2.0 - 1.0);
                s += boom * 0.58 + crack * 0.32;
            }
        }
        let v = (s.clamp(-0.95, 0.95) * 32767.0) as i16;
        pcm.extend_from_slice(&v.to_le_bytes());
        pcm.extend_from_slice(&v.to_le_bytes());
    }
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&sr.to_le_bytes());
    wav.extend_from_slice(&(sr * 4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(&pcm);
    std::fs::write(path, wav).expect("write sfx wav");
}
