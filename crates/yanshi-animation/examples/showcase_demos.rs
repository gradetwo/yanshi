use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use yanshi_animation::{
    export_animation, export_shot_sequence, AnimTrack, AnimationEngine, AnimationProject,
    BlendMode, BoneAttachment, BoneAttachmentShape, BoneDef, Camera2D, Easing, ExportFormat,
    ExportOptions, ExposureMode, GlobalSubtitleConfig, GradientKind, GradientStop, Keyframe,
    LayerEffects, LoopMode, MeshWarp, MeshWarpKeyframe, PaperLockMode, ParticleKind,
    PerspectiveQuad, PostProcess, PostProcessKeyframe, Rig2D, ShotClip, ShotSequence, SlotAsset,
    SlotCue, TextAlign, Track, TrackKind, Transform2D, TransitionClip, TransitionKind, VectorShape,
};

const W: u32 = 1280;
const H: u32 = 582;
const FPS: u32 = 24;
const FONT_CJK: &str = "Noto Sans CJK SC";

fn rect_shape(x: f32, y: f32, w: f32, h: f32, fill: [u8; 4], stroke: Option<[u8; 4]>, stroke_width: f32) -> VectorShape {
    VectorShape::Polygon {
        points: vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]],
        fill,
        stroke,
        stroke_width,
    }
}

fn make_project(title: &str, w: u32, h: u32, fps: u32, total_frames: u32, bg: [u8; 4]) -> AnimationProject {
    AnimationProject {
        title: title.to_owned(),
        width: w,
        height: h,
        fps,
        total_frames,
        background_rgba: bg,
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: Camera2D::centered(w, h),
        tracks: Vec::new(),
        markers: Vec::new(),
        post_process: PostProcess::default(),
        post_process_keyframes: Vec::new(),
        transitions: Vec::new(),
        variables: Default::default(),
    }
}

fn make_track(id: &str, z_index: i32, content: TrackKind) -> Track {
    Track {
        id: id.to_owned(),
        name: id.to_owned(),
        parent_id: None,
        z_index,
        depth: 0.0,
        parallax_factor: 1.0,
        screen_space: false,
        blend_mode: BlendMode::SrcOver,
        exposure: ExposureMode::OnOnes,
        transform: AnimTrack::constant(Transform2D::default()),
        visible: true,
        in_frame: None,
        out_frame: None,
        motion_path: None,
        reveal_mask: None,
        effects: LayerEffects::default(),
        oscillate: None,
        matte_track_id: None,
        matte_inverted: false,
        matte_feather_px: 0.0,
        matte_mode: Default::default(),
        time_remap: None,
                    wind_warp: None,
        content,
    }
}

fn save_rgba_png(path: &Path, w: u32, h: u32, rgba: &[u8]) {
    let bytes = yanshi_render::png::encode_png_fast(w, h, rgba).expect("encode png");
    std::fs::write(path, bytes).expect("write png");
}

fn draw_rect(buf: &mut [u8], w: u32, h: u32, x0: i32, y0: i32, x1: i32, y1: i32, c: [u8; 4]) {
    let x0 = x0.max(0).min(w as i32);
    let y0 = y0.max(0).min(h as i32);
    let x1 = x1.max(0).min(w as i32);
    let y1 = y1.max(0).min(h as i32);
    for y in y0..y1 {
        for x in x0..x1 {
            let idx = ((y as u32 * w + x as u32) * 4) as usize;
            buf[idx..idx + 4].copy_from_slice(&c);
        }
    }
}

fn draw_circle(buf: &mut [u8], w: u32, h: u32, cx: f32, cy: f32, r: f32, c: [u8; 4]) {
    let x0 = ((cx - r - 1.0).floor() as i32).max(0);
    let y0 = ((cy - r - 1.0).floor() as i32).max(0);
    let x1 = ((cx + r + 1.0).ceil() as i32).min(w as i32);
    let y1 = ((cy + r + 1.0).ceil() as i32).min(h as i32);
    let r2 = r * r;
    for y in y0..y1 {
        for x in x0..x1 {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            if dx * dx + dy * dy <= r2 {
                let idx = ((y as u32 * w + x as u32) * 4) as usize;
                let sa = c[3] as f32 / 255.0;
                let da = buf[idx + 3] as f32 / 255.0;
                let out_a = sa + da * (1.0 - sa);
                if out_a > 1e-4 {
                    for k in 0..3 {
                        let v = (c[k] as f32 * sa + buf[idx + k] as f32 * da * (1.0 - sa)) / out_a;
                        buf[idx + k] = v.clamp(0.0, 255.0) as u8;
                    }
                    buf[idx + 3] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

/// Generate crisp procedural sprites on disk so all disk-backed paths are 100% self-contained.
fn generate_assets(asset_dir: &Path) {
    std::fs::create_dir_all(asset_dir).unwrap();

    // 1. Golden banknote / talisman sprite (96x48)
    {
        let (sw, sh) = (96u32, 48u32);
        let mut buf = vec![0u8; (sw * sh * 4) as usize];
        draw_rect(&mut buf, sw, sh, 2, 2, 94, 46, [245, 198, 66, 255]);
        draw_rect(&mut buf, sw, sh, 6, 6, 90, 42, [34, 24, 14, 255]);
        draw_rect(&mut buf, sw, sh, 9, 9, 87, 39, [252, 220, 108, 255]);
        draw_circle(&mut buf, sw, sh, 48.0, 24.0, 11.0, [214, 52, 46, 255]);
        draw_circle(&mut buf, sw, sh, 48.0, 24.0, 6.0, [255, 238, 160, 255]);
        save_rgba_png(&asset_dir.join("gold_talisman.png"), sw, sh, &buf);
    }

    // 2. Cyberpunk neon skyline card (720x360) for 2.5D PerspectiveQuad
    {
        let (cw, ch) = (720u32, 360u32);
        let mut buf = vec![0u8; (cw * ch * 4) as usize];
        // Grid horizon floor
        draw_rect(&mut buf, cw, ch, 0, 260, cw as i32, ch as i32, [14, 18, 36, 230]);
        for gx in (0..cw as i32).step_by(36) {
            draw_rect(&mut buf, cw, ch, gx, 260, gx + 2, ch as i32, [0, 210, 255, 110]);
        }
        for gy in (260..ch as i32).step_by(20) {
            draw_rect(&mut buf, cw, ch, 0, gy, cw as i32, gy + 2, [255, 50, 160, 110]);
        }
        // Skyscrapers with lit windows
        let towers = [
            (20, 90, 105, 265, [22, 28, 54, 255], [0, 230, 255, 255]),
            (115, 40, 210, 265, [18, 22, 46, 255], [255, 70, 150, 255]),
            (220, 110, 305, 265, [26, 32, 60, 255], [255, 210, 80, 255]),
            (315, 25, 425, 265, [16, 20, 42, 255], [0, 245, 215, 255]),
            (435, 80, 530, 265, [24, 28, 56, 255], [255, 90, 120, 255]),
            (540, 50, 640, 265, [18, 24, 48, 255], [120, 200, 255, 255]),
            (648, 120, 710, 265, [22, 26, 50, 255], [255, 185, 65, 255]),
        ];
        for (x0, y0, x1, y1, body, neon) in towers {
            draw_rect(&mut buf, cw, ch, x0, y0, x1, y1, body);
            // Neon roof trim
            draw_rect(&mut buf, cw, ch, x0, y0, x1, y0 + 4, neon);
            // Windows
            let mut wy = y0 + 14;
            while wy < y1 - 12 {
                let mut wx = x0 + 10;
                while wx < x1 - 12 {
                    if ((wx * 7 + wy * 13) % 5) != 0 {
                        draw_rect(&mut buf, cw, ch, wx, wy, wx + 8, wy + 5, neon);
                    }
                    wx += 16;
                }
                wy += 14;
            }
        }
        save_rgba_png(&asset_dir.join("neon_skyline.png"), cw, ch, &buf);
    }

    // 3. Rig2D character sprites (jacket torso + glowing katana arm)
    {
        // Torso (120x150)
        let (tw, th) = (120u32, 150u32);
        let mut buf = vec![0u8; (tw * th * 4) as usize];
        draw_rect(&mut buf, tw, th, 20, 12, 100, 142, [24, 28, 42, 255]);
        draw_rect(&mut buf, tw, th, 24, 16, 96, 138, [34, 42, 64, 255]);
        // Crimson collar + center stripe
        draw_rect(&mut buf, tw, th, 44, 12, 76, 140, [225, 48, 68, 255]);
        draw_rect(&mut buf, tw, th, 55, 16, 65, 138, [255, 224, 120, 255]);
        save_rgba_png(&asset_dir.join("hero_torso.png"), tw, th, &buf);

        // Energy blade arm (180x44)
        let (bw, bh) = (180u32, 44u32);
        let mut bbuf = vec![0u8; (bw * bh * 4) as usize];
        // Sleeve/hilt
        draw_rect(&mut bbuf, bw, bh, 4, 10, 56, 34, [26, 32, 48, 255]);
        draw_rect(&mut bbuf, bw, bh, 52, 6, 62, 38, [245, 196, 60, 255]);
        // Cyan plasma blade
        draw_rect(&mut bbuf, bw, bh, 62, 13, 174, 31, [40, 225, 255, 245]);
        draw_rect(&mut bbuf, bw, bh, 62, 18, 178, 26, [235, 252, 255, 255]);
        save_rgba_png(&asset_dir.join("hero_blade.png"), bw, bh, &bbuf);

        // Glowing ember sprite (40x40)
        let (ew, eh) = (40u32, 40u32);
        let mut ebuf = vec![0u8; (ew * eh * 4) as usize];
        draw_circle(&mut ebuf, ew, eh, 20.0, 20.0, 16.0, [255, 110, 30, 140]);
        draw_circle(&mut ebuf, ew, eh, 20.0, 20.0, 9.0, [255, 235, 140, 255]);
        save_rgba_png(&asset_dir.join("ember.png"), ew, eh, &ebuf);
    }

    // 4. Disk BitmapSequence (12 frames of cel explosion / shockwave)
    let seq_dir = asset_dir.join("cel_explosion");
    std::fs::create_dir_all(&seq_dir).unwrap();
    for i in 0..12u32 {
        let (fw, fh) = (480u32, 480u32);
        let mut buf = vec![0u8; (fw * fh * 4) as usize];
        let t = i as f32 / 11.0;
        let r_outer = 40.0 + t * 185.0;
        let r_mid = 25.0 + t * 140.0;
        let r_core = (1.0 - t * 0.55) * 95.0;
        let alpha_out = ((1.0 - t * 0.65) * 235.0) as u8;
        draw_circle(&mut buf, fw, fh, 240.0, 240.0, r_outer, [255, 72, 36, alpha_out]);
        draw_circle(&mut buf, fw, fh, 240.0, 240.0, r_mid, [255, 182, 44, alpha_out]);
        draw_circle(&mut buf, fw, fh, 240.0, 240.0, r_core, [255, 252, 224, 255]);
        // Orbiting cel puffs
        for k in 0..8 {
            let ang = (k as f32) * std::f32::consts::TAU / 8.0 + t * 1.4;
            let dist = 35.0 + t * 165.0;
            let px = 240.0 + ang.cos() * dist;
            let py = 240.0 + ang.sin() * dist;
            let pr = 18.0 + (1.0 - t) * 24.0;
            draw_circle(&mut buf, fw, fh, px, py, pr, [255, 130, 40, alpha_out]);
        }
        save_rgba_png(&seq_dir.join(format!("frame_{:03}.png", i + 1)), fw, fh, &buf);
    }
}

/// Build Demo 1: Anime Domain Expansion VFX Showcase
fn build_demo1(asset_dir: &Path) -> AnimationProject {
    let total = 96u32; // 4.0s @ 24fps
    let mut proj = make_project("Demo1_Anime_Domain_VFX", W, H, FPS, total, [8, 12, 24, 255]);
    proj.camera = Camera2D {
        x: AnimTrack {
            extrapolation: Default::default(),
            default_value: W as f32 * 0.5,
            keyframes: vec![
                Keyframe { frame: 0.0, value: W as f32 * 0.5 - 24.0, easing: Easing::EaseInOutCubic },
                Keyframe { frame: 42.0, value: W as f32 * 0.5, easing: Easing::EaseInOutCubic },
                Keyframe { frame: 95.0, value: W as f32 * 0.5 + 18.0, easing: Easing::EaseInOutCubic },
            ],
        },
        y: AnimTrack::constant(H as f32 * 0.5),
        zoom: AnimTrack {
            extrapolation: Default::default(),
            default_value: 1.0,
            keyframes: vec![
                Keyframe { frame: 0.0, value: 1.0, easing: Easing::EaseInOutCubic },
                Keyframe { frame: 40.0, value: 1.08, easing: Easing::EaseInOutCubic },
                Keyframe { frame: 44.0, value: 1.18, easing: Easing::Spring { stiffness: 260.0, damping: 18.0 } },
                Keyframe { frame: 95.0, value: 1.05, easing: Easing::EaseInOutCubic },
            ],
        },
        rotation_deg: AnimTrack::constant(0.0),
        focus_depth: AnimTrack::constant(0.0),
        dof_strength: AnimTrack::constant(0.0),
    };

    // 1. Deep cyberpunk gradient sky
    proj.tracks.push(make_track(
        "bg_grad",
        1,
        TrackKind::Gradient {
            canvas_w: W,
            canvas_h: H,
            gradient_kind: GradientKind::LinearOklch,
            angle_deg: 115.0,
            center_x: 0.5,
            center_y: 0.5,
            radius: 0.8,
            stops: vec![
                GradientStop { pos: 0.0, color: [10, 14, 34, 255] },
                GradientStop { pos: 0.55, color: [24, 18, 54, 255] },
                GradientStop { pos: 1.0, color: [52, 16, 46, 255] },
            ],
        },
    ));

    // 2. 2.5D Perspective tilted Neon Skyline
    let mut t_city = make_track(
        "neon_city_25d",
        5,
        TrackKind::BitmapRgba {
            width: 0,
            height: 0,
            rgba_b64: String::new(),
            file_path: Some(asset_dir.join("neon_skyline.png").to_string_lossy().into_owned()),
            source_layer_id: None,
        },
    );
    t_city.transform = AnimTrack {
        extrapolation: Default::default(),
        default_value: Transform2D { tx: 280.0, ty: 120.0, sx: 1.25, sy: 1.15, ..Default::default() },
        keyframes: vec![
            Keyframe {
                frame: 0.0,
                value: Transform2D { tx: 260.0, ty: 135.0, sx: 1.22, sy: 1.15, ..Default::default() },
                easing: Easing::EaseInOutCubic,
            },
            Keyframe {
                frame: 95.0,
                value: Transform2D { tx: 300.0, ty: 110.0, sx: 1.32, sy: 1.22, ..Default::default() },
                easing: Easing::EaseInOutCubic,
            },
        ],
    };
    t_city.effects = LayerEffects {
        perspective: Some(PerspectiveQuad {
            pitch_deg: 16.0,
            yaw_deg: -18.0,
            roll_deg: -2.0,
            focal_length: 680.0,
            ..Default::default()
        }),
        ..Default::default()
    };
    proj.tracks.push(t_city);

    // 3. Volumetric Tyndall God Rays
    let mut t_rays = make_track(
        "god_rays",
        10,
        TrackKind::VolumetricRays {
            canvas_w: W,
            canvas_h: H,
            origin_x: 240.0,
            origin_y: -60.0,
            angle_deg: 62.0,
            spread_deg: 56.0,
            ray_count: 14,
            length: 1150.0,
            color: [110, 225, 255, 210],
            intensity: 1.15,
            shimmer_hz: 1.1,
            dust_strength: 0.65,
            seed: 42,
        },
    );
    t_rays.blend_mode = BlendMode::Add;
    proj.tracks.push(t_rays);

    // 4. Anime speedlines (appear at impact frame 38+)
    let mut t_speed = make_track(
        "speed_lines",
        14,
        TrackKind::Particles {
            canvas_w: W,
            canvas_h: H,
            particle_kind: ParticleKind::SpeedLines,
            count: 90,
            color: [255, 255, 255, 210],
            secondary_color: Some([80, 230, 255, 200]),
            min_size: 2.0,
            max_size: 5.0,
            speed_px_per_sec: 900.0,
            drift_x: 0.0,
            drift_y: 0.0,
            region: None,
            seed: 7,
            sprite_path: None,
            sprite_b64: None,
            spin_deg_per_sec: 0.0,
            gravity_y: 0.0,
            turbulence_amp: 0.0,
            turbulence_freq: 0.0,
        },
    );
    t_speed.in_frame = Some(36);
    t_speed.blend_mode = BlendMode::Add;
    proj.tracks.push(t_speed);

    // 5. CustomSprite tumbling golden talisman/banknote particles
    proj.tracks.push(make_track(
        "flying_talismans",
        16,
        TrackKind::Particles {
            canvas_w: W,
            canvas_h: H,
            particle_kind: ParticleKind::CustomSprite,
            count: 28,
            color: [255, 255, 255, 255],
            secondary_color: None,
            min_size: 32.0,
            max_size: 62.0,
            speed_px_per_sec: 160.0,
            drift_x: 95.0,
            drift_y: -45.0,
            region: Some([0.0, 0.0, W as f32, H as f32]),
            seed: 2026,
            sprite_path: Some(asset_dir.join("gold_talisman.png").to_string_lossy().into_owned()),
            sprite_b64: None,
            spin_deg_per_sec: 210.0,
            gravity_y: 0.0,
            turbulence_amp: 0.0,
            turbulence_freq: 0.0,
        },
    ));

    // 6. High-speed anime dash energy orb/blade with cyan afterimage trail
    let mut t_dash = make_track(
        "dash_slash",
        22,
        TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![
                VectorShape::Polygon {
                    points: vec![[0.0, 0.0], [190.0, -34.0], [240.0, 0.0], [180.0, 26.0]],
                    fill: [255, 245, 190, 255],
                    stroke: Some([0, 225, 255, 255]),
                    stroke_width: 4.0,
                },
                VectorShape::Circle {
                    cx: 170.0,
                    cy: -4.0,
                    radius: 24.0,
                    fill: [255, 255, 255, 255],
                    stroke: Some([255, 70, 120, 255]),
                    stroke_width: 5.0,
                },
            ],
        },
    );
    t_dash.transform = AnimTrack {
        extrapolation: Default::default(),
        default_value: Transform2D { tx: -260.0, ty: 290.0, ..Default::default() },
        keyframes: vec![
            Keyframe { frame: 6.0, value: Transform2D { tx: -260.0, ty: 320.0, rot_deg: -12.0, ..Default::default() }, easing: Easing::EaseInQuad },
            Keyframe { frame: 40.0, value: Transform2D { tx: 1080.0, ty: 190.0, rot_deg: -8.0, ..Default::default() }, easing: Easing::EaseOutQuad },
            Keyframe { frame: 62.0, value: Transform2D { tx: 1450.0, ty: 160.0, rot_deg: -6.0, opacity: 0.0, ..Default::default() }, easing: Easing::Linear },
        ],
    };
    t_dash.effects = LayerEffects {
        afterimage_count: 5,
        afterimage_step_frames: 1.5,
        afterimage_tint: Some([40, 225, 255, 255]),
        afterimage_decay: 0.68,
        ..Default::default()
    };
    proj.tracks.push(t_dash);

    // 7. Anime impact callout text: double-outline + OKLCH gradient + skew + perspective
    let mut t_title = make_track(
        "domain_title",
        30,
        TrackKind::Text {
            canvas_w: W,
            canvas_h: H,
            text: "领域展开 · 极速重构".to_owned(),
            x: W as f32 * 0.5,
            y: 235.0,
            font_size: 92.0,
            font_family: Some(FONT_CJK.to_owned()),
            font_path: None,
            color: [255, 255, 255, 255],
            stroke_color: Some([12, 14, 24, 255]),
            stroke_width: 7.0,
            align: TextAlign::Center,
            vertical: false,
            letter_spacing: 6.0,
            line_height: 1.15,
            typewriter: false,
            typewriter_start_frame: 0,
            typewriter_chars_per_sec: 12.0,
            max_width: None,
            stagger_mode: Default::default(),
            stagger_start_frame: 0,
            stagger_delay_frames: 1.0,
            path_points: None,
            fill_gradient: Some(vec![
                GradientStop { pos: 0.0, color: [255, 248, 160, 255] },
                GradientStop { pos: 0.5, color: [255, 168, 46, 255] },
                GradientStop { pos: 1.0, color: [255, 52, 86, 255] },
            ]),
            gradient_angle_deg: 90.0,
            outer_stroke_color: Some([255, 255, 255, 255]),
            outer_stroke_width: 3.5,
            skew_x_deg: -15.0,
        },
    );
    t_title.in_frame = Some(36);
    t_title.transform = AnimTrack {
        extrapolation: Default::default(),
        default_value: Transform2D { sx: 1.6, sy: 1.6, opacity: 0.0, pivot_x: W as f32 * 0.5, pivot_y: 235.0, ..Default::default() },
        keyframes: vec![
            Keyframe {
                frame: 36.0,
                value: Transform2D { sx: 1.8, sy: 1.8, opacity: 0.0, pivot_x: W as f32 * 0.5, pivot_y: 235.0, ..Default::default() },
                easing: Easing::EaseOutQuad,
            },
            Keyframe {
                frame: 44.0,
                value: Transform2D { sx: 1.0, sy: 1.0, opacity: 1.0, pivot_x: W as f32 * 0.5, pivot_y: 235.0, ..Default::default() },
                easing: Easing::Spring { stiffness: 320.0, damping: 16.0 },
            },
            Keyframe {
                frame: 95.0,
                value: Transform2D { sx: 1.04, sy: 1.04, opacity: 1.0, pivot_x: W as f32 * 0.5, pivot_y: 235.0, ..Default::default() },
                easing: Easing::Linear,
            },
        ],
    };
    t_title.effects = LayerEffects {
        perspective: Some(PerspectiveQuad {
            pitch_deg: 6.0,
            yaw_deg: -10.0,
            roll_deg: -2.0,
            focal_length: 900.0,
            ..Default::default()
        }),
        ..Default::default()
    };
    proj.tracks.push(t_title);

    // 8. Bilingual SRT Subtitles
    proj.tracks.push(make_track(
        "subtitles",
        50,
        TrackKind::Subtitle {
            canvas_w: W,
            canvas_h: H,
            srt_path: None,
            srt_content: Some(
                "1\n00:00:00,100 --> 00:00:01,600\n2.5D 透视建筑 + 丁达尔体积光 + 残影拖尾\n2.5D Perspective Skyline + Tyndall Rays + Cyan Afterimage\n\n2\n00:00:01,650 --> 00:00:03,950\n关键帧闪白震屏 · 双描边渐变招式字实时合成\nKeyframed Hit-Stop Flash + Double-Outline Gradient Callout\n"
                    .to_owned(),
            ),
            font_size: 30.0,
            secondary_font_size: 20.0,
            font_family: Some(FONT_CJK.to_owned()),
            font_path: None,
            color: [255, 255, 255, 255],
            secondary_color: [205, 228, 255, 255],
            stroke_color: Some([8, 10, 16, 255]),
            stroke_width: 3.5,
            bg_box_color: Some([6, 10, 20, 145]),
            bottom_margin_px: 20.0,
            line_spacing: 1.22,
        },
    ));

    // 9. Keyframed PostProcess: cool -> hit-stop flash + shake -> crimson awakening
    proj.post_process_keyframes = vec![
        PostProcessKeyframe {
            frame: 0.0,
            value: PostProcess {
                vignette_strength: 0.25,
                contrast: 1.06,
                saturation: 1.12,
                bloom_strength: 0.22,
                tint_rgba: [30, 110, 255, 22],
                ..Default::default()
            },
            easing: Easing::Linear,
        },
        PostProcessKeyframe {
            frame: 38.0,
            value: PostProcess {
                vignette_strength: 0.25,
                contrast: 1.08,
                saturation: 1.15,
                bloom_strength: 0.28,
                tint_rgba: [30, 110, 255, 26],
                ..Default::default()
            },
            easing: Easing::Linear,
        },
        PostProcessKeyframe {
            frame: 42.0,
            value: PostProcess {
                vignette_strength: 0.15,
                contrast: 1.22,
                saturation: 1.25,
                shake_amplitude: 16.0,
                shake_frequency: 28.0,
                exposure_flash: 0.78,
                chromatic_aberration: 4.5,
                bloom_strength: 0.55,
                tint_rgba: [255, 255, 255, 30],
                ..Default::default()
            },
            easing: Easing::EaseOutQuad,
        },
        PostProcessKeyframe {
            frame: 52.0,
            value: PostProcess {
                vignette_strength: 0.32,
                contrast: 1.15,
                saturation: 1.18,
                shake_amplitude: 2.0,
                exposure_flash: 0.0,
                chromatic_aberration: 2.0,
                bloom_strength: 0.30,
                tint_rgba: [235, 35, 65, 42],
                ..Default::default()
            },
            easing: Easing::EaseInOutCubic,
        },
    ];

    proj
}

/// Build Demo 2: 4-Panel Manga Precomp + Rig2D Sprite + MeshWarp + SlotSwitch
fn build_demo2(asset_dir: &Path) -> AnimationProject {
    let total = 96u32;
    let mut proj = make_project("Demo2_Manga_Precomp_Acting", W, H, FPS, total, [244, 240, 232, 255]);

    // 4 independent manga panels using Precomp + clip_rect
    let panel_specs: [([f32; 4], [u8; 4], [u8; 4], &str); 4] = [
        ([28.0, 24.0, 596.0, 242.0], [28, 42, 82, 255], [255, 160, 70, 255], "PANEL 01 · 序幕"),
        ([656.0, 24.0, 596.0, 242.0], [34, 18, 52, 255], [60, 230, 255, 255], "PANEL 02 · 蓄势"),
        ([28.0, 286.0, 596.0, 212.0], [18, 44, 48, 255], [90, 255, 170, 255], "PANEL 03 · 破格"),
        ([656.0, 286.0, 596.0, 212.0], [64, 18, 28, 255], [255, 215, 70, 255], "PANEL 04 · 爆发"),
    ];

    for (idx, (rect, bg_c, accent_c, label)) in panel_specs.iter().enumerate() {
        let mut child = make_project(&format!("panel_{idx}"), W, H, FPS, total, *bg_c);
        // Moving accent shapes inside each panel's own coordinate space
        let mut orb = make_track(
            &format!("p{idx}_orb"),
            2,
            TrackKind::StaticShapes {
                canvas_w: W,
                canvas_h: H,
                shapes: vec![
                    VectorShape::Circle {
                        cx: rect[0] + rect[2] * 0.35,
                        cy: rect[1] + rect[3] * 0.5,
                        radius: 64.0,
                        fill: *accent_c,
                        stroke: Some([255, 255, 255, 220]),
                        stroke_width: 4.0,
                    },
                ],
            },
        );
        let dir = if idx % 2 == 0 { 1.0 } else { -1.0 };
        orb.transform = AnimTrack {
            extrapolation: Default::default(),
            default_value: Transform2D::default(),
            keyframes: vec![
                Keyframe { frame: 0.0, value: Transform2D { tx: -30.0 * dir, ..Default::default() }, easing: Easing::EaseInOutCubic },
                Keyframe { frame: 95.0, value: Transform2D { tx: 140.0 * dir, ..Default::default() }, easing: Easing::EaseInOutCubic },
            ],
        };
        child.tracks.push(orb);

        // Panel speedlines or sparkle particles
        child.tracks.push(make_track(
            &format!("p{idx}_part"),
            4,
            TrackKind::Particles {
                canvas_w: W,
                canvas_h: H,
                particle_kind: if idx % 2 == 1 { ParticleKind::SpeedLines } else { ParticleKind::Sparkle },
                count: 35,
                color: *accent_c,
                secondary_color: Some([255, 255, 255, 220]),
                min_size: 2.0,
                max_size: 6.0,
                speed_px_per_sec: 220.0,
                drift_x: 30.0 * dir,
                drift_y: -20.0,
                region: Some(*rect),
                seed: 100 + idx as u64,
                sprite_path: None,
                sprite_b64: None,
                spin_deg_per_sec: 0.0,
                gravity_y: 0.0,
                turbulence_amp: 0.0,
                turbulence_freq: 0.0,
            },
        ));

        // Static panel header badge
        child.tracks.push(make_track(
            &format!("p{idx}_badge"),
            5,
            TrackKind::StaticShapes {
                canvas_w: W,
                canvas_h: H,
                shapes: vec![rect_shape(rect[0] + 14.0, rect[1] + 12.0, 206.0, 34.0, [12, 14, 20, 215], Some(*accent_c), 2.0)],
            },
        ));

        // Panel corner label
        child.tracks.push(make_track(
            &format!("p{idx}_label"),
            6,
            TrackKind::Text {
                canvas_w: W,
                canvas_h: H,
                text: (*label).to_owned(),
                x: rect[0] + 28.0,
                y: rect[1] + 29.0,
                font_size: 20.0,
                font_family: Some(FONT_CJK.to_owned()),
                font_path: None,
                color: [255, 255, 255, 255],
                stroke_color: None,
                stroke_width: 0.0,
                align: TextAlign::Left,
                vertical: false,
                letter_spacing: 1.0,
                line_height: 1.1,
                typewriter: false,
                typewriter_start_frame: 0,
                typewriter_chars_per_sec: 12.0,
                max_width: None,
                stagger_mode: Default::default(),
                stagger_start_frame: 0,
                stagger_delay_frames: 1.0,
                path_points: None,
                fill_gradient: None,
                gradient_angle_deg: 90.0,
                outer_stroke_color: None,
                outer_stroke_width: 0.0,
                skew_x_deg: 0.0,
            },
        ));

        proj.tracks.push(make_track(
            &format!("precomp_panel_{idx}"),
            5 + idx as i32,
            TrackKind::Precomp {
                canvas_w: W,
                canvas_h: H,
                project: Box::new(child),
                time_offset: (idx as f32) * 4.0,
                time_scale: 1.0,
                clip_rect: Some(*rect),
            },
        ));
    }

    // Crisp manga panel frames
    let mut border_shapes = Vec::new();
    for (rect, _, _, _) in &panel_specs {
        border_shapes.push(rect_shape(rect[0], rect[1], rect[2], rect[3], [0, 0, 0, 0], Some([14, 14, 18, 255]), 6.0));
    }
    proj.tracks.push(make_track(
        "manga_borders",
        15,
        TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: border_shapes,
        },
    ));

    // Flowing crimson scarf with MeshWarp (3x3 keyframed deformation) behind character
    let mut t_cape = make_track(
        "mesh_warp_cape",
        20,
        TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![VectorShape::Polygon {
                points: vec![
                    [585.0, 215.0],
                    [410.0, 255.0],
                    [310.0, 345.0],
                    [455.0, 365.0],
                    [620.0, 275.0],
                ],
                fill: [228, 42, 66, 245],
                stroke: Some([20, 12, 16, 255]),
                stroke_width: 4.5,
            }],
        },
    );
    let mut kf_warp = Vec::new();
    for step in 0..=4 {
        let f = step as f32 * 24.0;
        let phase = step as f32 * 1.6;
        let mut offsets = Vec::with_capacity(16);
        for r in 0..4 {
            for c in 0..4 {
                let wave = ((c as f32 * 1.1 + phase).sin()) * 26.0;
                let lift = ((r as f32 * 0.8 + phase).cos()) * 16.0;
                offsets.push([wave, lift]);
            }
        }
        kf_warp.push(MeshWarpKeyframe {
            frame: f,
            offsets,
            easing: Easing::EaseInOutCubic,
        });
    }
    t_cape.effects = LayerEffects {
        mesh_warp: Some(MeshWarp {
            cols: 3,
            rows: 3,
            keyframes: kf_warp,
        }),
        ..Default::default()
    };
    proj.tracks.push(t_cape);

    // Foreground Rig2D character with BoneAttachmentShape::Sprite breaking out of manga gutters
    let rig = Rig2D {
        bones: vec![
            BoneDef {
                id: "torso".to_owned(),
                parent: None,
                local_x: 640.0,
                local_y: 350.0,
                length: 120.0,
                angle_deg: AnimTrack {
                    extrapolation: Default::default(),
                    default_value: -90.0,
                    keyframes: vec![
                        Keyframe { frame: 0.0, value: -96.0, easing: Easing::EaseInOutCubic },
                        Keyframe { frame: 48.0, value: -82.0, easing: Easing::EaseInOutCubic },
                        Keyframe { frame: 95.0, value: -94.0, easing: Easing::EaseInOutCubic },
                    ],
                },
                spring: None,
                    ..Default::default()
            },
            BoneDef {
                id: "arm_blade".to_owned(),
                parent: Some("torso".to_owned()),
                local_x: 92.0,
                local_y: 12.0,
                length: 140.0,
                angle_deg: AnimTrack {
                    extrapolation: Default::default(),
                    default_value: 25.0,
                    keyframes: vec![
                        Keyframe { frame: 0.0, value: 45.0, easing: Easing::EaseInOutCubic },
                        Keyframe { frame: 32.0, value: -25.0, easing: Easing::EaseInOutCubic },
                        Keyframe { frame: 52.0, value: 68.0, easing: Easing::Spring { stiffness: 280.0, damping: 14.0 } },
                        Keyframe { frame: 95.0, value: 18.0, easing: Easing::EaseInOutCubic },
                    ],
                },
                spring: None,
                    ..Default::default()
            },
        ],
        ik_constraints: Vec::new(),
        fabrik_constraints: Vec::new(),
        foot_locks: Vec::new(),
        pose_library: std::collections::BTreeMap::new(),
        pose_layers: Vec::new(),
        attachments: vec![
            BoneAttachment {
                bone_id: "torso".to_owned(),
                z_order: 1,
            z_order_track: None,
                visual: BoneAttachmentShape::Sprite {
                    file_path: Some(asset_dir.join("hero_torso.png").to_string_lossy().into_owned()),
                    rgba_b64: None,
                    width: 0,
                    height: 0,
                    offset_x: 55.0,
                    offset_y: 0.0,
                    scale_x: 1.35,
                    scale_y: 1.35,
                    anchor_x: 0.5,
                    anchor_y: 0.5,
                    rot_offset_deg: 90.0,
                },
            },
            BoneAttachment {
                bone_id: "arm_blade".to_owned(),
                z_order: 3,
            z_order_track: None,
                visual: BoneAttachmentShape::Sprite {
                    file_path: Some(asset_dir.join("hero_blade.png").to_string_lossy().into_owned()),
                    rgba_b64: None,
                    width: 0,
                    height: 0,
                    offset_x: 78.0,
                    offset_y: 0.0,
                    scale_x: 1.45,
                    scale_y: 1.45,
                    anchor_x: 0.2,
                    anchor_y: 0.5,
                    rot_offset_deg: 0.0,
                },
            },
        ],
    };
    proj.tracks.push(make_track(
        "hero_rig_sprite",
        25,
        TrackKind::Rigged {
            canvas_w: W,
            canvas_h: H,
            rig,
        },
    ));

    // SlotSwitch head/expression acting (calm -> shock -> shout -> smirk)
    let make_face = |eye_r: f32, mouth_h: f32, brow_y: f32, mouth_c: [u8; 4]| -> SlotAsset {
        SlotAsset::Shapes {
            shapes: vec![
                // Hair silhouette
                VectorShape::Circle {
                    cx: 640.0,
                    cy: 170.0,
                    radius: 62.0,
                    fill: [22, 26, 40, 255],
                    stroke: Some([10, 12, 18, 255]),
                    stroke_width: 4.0,
                },
                // Face
                VectorShape::Circle {
                    cx: 640.0,
                    cy: 180.0,
                    radius: 50.0,
                    fill: [255, 224, 198, 255],
                    stroke: Some([20, 16, 18, 255]),
                    stroke_width: 3.5,
                },
                // Eyes
                VectorShape::Circle {
                    cx: 622.0,
                    cy: 175.0,
                    radius: eye_r,
                    fill: [24, 32, 56, 255],
                    stroke: Some([255, 255, 255, 255]),
                    stroke_width: 2.0,
                },
                VectorShape::Circle {
                    cx: 658.0,
                    cy: 175.0,
                    radius: eye_r,
                    fill: [24, 32, 56, 255],
                    stroke: Some([255, 255, 255, 255]),
                    stroke_width: 2.0,
                },
                // Brows
                rect_shape(610.0, brow_y, 24.0, 5.0, [20, 24, 36, 255], None, 0.0),
                rect_shape(646.0, brow_y, 24.0, 5.0, [20, 24, 36, 255], None, 0.0),
                // Mouth
                rect_shape(628.0, 202.0, 24.0, mouth_h, mouth_c, Some([20, 16, 18, 255]), 2.0),
            ],
        }
    };
    let mut slots = BTreeMap::new();
    slots.insert("calm".to_owned(), make_face(7.0, 5.0, 160.0, [190, 90, 90, 255]));
    slots.insert("shock".to_owned(), make_face(11.5, 16.0, 152.0, [180, 42, 60, 255]));
    slots.insert("shout".to_owned(), make_face(9.5, 22.0, 163.0, [220, 40, 62, 255]));
    slots.insert("smirk".to_owned(), make_face(7.5, 7.0, 158.0, [255, 255, 255, 255]));
    proj.tracks.push(make_track(
        "face_slot_switch",
        28,
        TrackKind::SlotSwitch {
            canvas_w: W,
            canvas_h: H,
            slots,
            cues: vec![
                SlotCue { frame: 0.0, slot: "calm".to_owned() },
                SlotCue { frame: 24.0, slot: "shock".to_owned() },
                SlotCue { frame: 48.0, slot: "shout".to_owned() },
                SlotCue { frame: 74.0, slot: "smirk".to_owned() },
            ],
            default_slot: Some("calm".to_owned()),
        },
    ));

    // Bilingual Subtitles
    proj.tracks.push(make_track(
        "subtitles",
        50,
        TrackKind::Subtitle {
            canvas_w: W,
            canvas_h: H,
            srt_path: None,
            srt_content: Some(
                "1\n00:00:00,100 --> 00:00:02,000\n4 格独立 Precomp 预合成 + 骨骼位图贴图破框演出\n4 Independent Precomp Panels + Rig2D Sprite Breaking Gutters\n\n2\n00:00:02,050 --> 00:00:03,950\nMeshWarp 网格披风飘动 + SlotSwitch 表情口型瞬切\nMeshWarp Cape Deformation + SlotSwitch Facial Acting\n"
                    .to_owned(),
            ),
            font_size: 28.0,
            secondary_font_size: 19.0,
            font_family: Some(FONT_CJK.to_owned()),
            font_path: None,
            color: [255, 255, 255, 255],
            secondary_color: [255, 232, 180, 255],
            stroke_color: Some([10, 12, 16, 255]),
            stroke_width: 3.5,
            bg_box_color: Some([14, 16, 22, 165]),
            bottom_margin_px: 14.0,
            line_spacing: 1.2,
        },
    ));

    proj
}

/// Build Demo 3: 3-Shot Hybrid Sequencer (Real VideoClip + Disk BitmapSequence + Volumetric Finale)
fn build_demo3(asset_dir: &Path, ref_video_path: &Path) -> ShotSequence {
    let shot_frames = 36u32; // 1.5s each -> 4.5s total

    // Shot 1: Real external VideoClip from ref.mp4 + 2.5D tilted overlay callout
    let mut s1 = make_project("Shot1_VideoClip_Overlay", W, H, FPS, shot_frames, [0, 0, 0, 255]);
    s1.tracks.push(make_track(
        "ref_video",
        1,
        TrackKind::VideoClip {
            canvas_w: W,
            canvas_h: H,
            path: ref_video_path.to_string_lossy().into_owned(),
            trim_in_sec: if std::env::var("YANSHI_SHOWCASE_REF_VIDEO").is_ok() { 14.0 } else { 0.0 },
            speed: 1.0,
            loop_mode: LoopMode::Loop,
            source_fps: Some(FPS),
            time_remap: None,
        },
    ));
    let mut s1_badge = make_track(
        "s1_hud_badge",
        15,
        TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![rect_shape(42.0, 34.0, 440.0, 64.0, [12, 16, 30, 205], Some([0, 235, 255, 255]), 3.5)],
        },
    );
    s1_badge.effects.perspective = Some(PerspectiveQuad {
        pitch_deg: 4.0,
        yaw_deg: 12.0,
        roll_deg: 0.0,
        focal_length: 900.0,
        ..Default::default()
    });
    s1.tracks.push(s1_badge);
    s1.tracks.push(make_track(
        "s1_label",
        20,
        TrackKind::Text {
            canvas_w: W,
            canvas_h: H,
            text: "SHOT 01 · 外部视频轨实时叠合".to_owned(),
            x: 68.0,
            y: 78.0,
            font_size: 28.0,
            font_family: Some(FONT_CJK.to_owned()),
            font_path: None,
            color: [255, 255, 255, 255],
            stroke_color: Some([0, 0, 0, 255]),
            stroke_width: 2.5,
            align: TextAlign::Left,
            vertical: false,
            letter_spacing: 1.5,
            line_height: 1.15,
            typewriter: false,
            typewriter_start_frame: 0,
            typewriter_chars_per_sec: 12.0,
            max_width: None,
            stagger_mode: Default::default(),
            stagger_start_frame: 0,
            stagger_delay_frames: 1.0,
            path_points: None,
            fill_gradient: Some(vec![
                GradientStop { pos: 0.0, color: [120, 250, 255, 255] },
                GradientStop { pos: 1.0, color: [255, 255, 255, 255] },
            ]),
            gradient_angle_deg: 90.0,
            outer_stroke_color: None,
            outer_stroke_width: 0.0,
            skew_x_deg: -8.0,
        },
    ));

    // Shot 2: Disk BitmapSequence (cel explosion) + CustomSprite embers + emerald grading
    let mut s2 = make_project("Shot2_DiskSequence_Cel", W, H, FPS, shot_frames, [10, 26, 24, 255]);
    s2.camera.zoom = AnimTrack {
        extrapolation: Default::default(),
        default_value: 1.0,
        keyframes: vec![
            Keyframe { frame: 0.0, value: 0.95, easing: Easing::EaseOutQuad },
            Keyframe { frame: 35.0, value: 1.18, easing: Easing::EaseInOutCubic },
        ],
    };
    s2.tracks.push(make_track(
        "s2_bg",
        1,
        TrackKind::Gradient {
            canvas_w: W,
            canvas_h: H,
            gradient_kind: GradientKind::RadialOklch,
            angle_deg: 0.0,
            center_x: 0.5,
            center_y: 0.5,
            radius: 0.75,
            stops: vec![
                GradientStop { pos: 0.0, color: [48, 28, 22, 255] },
                GradientStop { pos: 1.0, color: [8, 18, 20, 255] },
            ],
        },
    ));
    let mut s2_seq = make_track(
        "cel_explosion_seq",
        8,
        TrackKind::BitmapSequence {
            canvas_w: W,
            canvas_h: H,
            frames_dir: Some(asset_dir.join("cel_explosion").to_string_lossy().into_owned()),
            frame_paths: Vec::new(),
            hold: 2,
            loop_mode: LoopMode::Loop,
            start_frame_offset: 0,
            time_remap: None,
        },
    );
    s2_seq.transform = AnimTrack::constant(Transform2D { tx: 0.0, ty: 20.0, ..Default::default() });
    s2_seq.blend_mode = BlendMode::Add;
    s2.tracks.push(s2_seq);
    s2.tracks.push(make_track(
        "s2_embers",
        12,
        TrackKind::Particles {
            canvas_w: W,
            canvas_h: H,
            particle_kind: ParticleKind::CustomSprite,
            count: 34,
            color: [255, 255, 255, 255],
            secondary_color: None,
            min_size: 16.0,
            max_size: 36.0,
            speed_px_per_sec: 190.0,
            drift_x: 35.0,
            drift_y: -120.0,
            region: Some([0.0, 0.0, W as f32, H as f32]),
            seed: 55,
            sprite_path: Some(asset_dir.join("ember.png").to_string_lossy().into_owned()),
            sprite_b64: None,
            spin_deg_per_sec: 120.0,
            gravity_y: 0.0,
            turbulence_amp: 0.0,
            turbulence_freq: 0.0,
        },
    ));
    s2.tracks.push(make_track(
        "s2_label",
        20,
        TrackKind::Text {
            canvas_w: W,
            canvas_h: H,
            text: "SHOT 02 · 磁盘 PNG 序列帧直出".to_owned(),
            x: W as f32 * 0.5,
            y: 92.0,
            font_size: 46.0,
            font_family: Some(FONT_CJK.to_owned()),
            font_path: None,
            color: [255, 245, 220, 255],
            stroke_color: Some([18, 12, 8, 255]),
            stroke_width: 5.0,
            align: TextAlign::Center,
            vertical: false,
            letter_spacing: 3.0,
            line_height: 1.15,
            typewriter: false,
            typewriter_start_frame: 0,
            typewriter_chars_per_sec: 12.0,
            max_width: None,
            stagger_mode: Default::default(),
            stagger_start_frame: 0,
            stagger_delay_frames: 1.0,
            path_points: None,
            fill_gradient: Some(vec![
                GradientStop { pos: 0.0, color: [255, 242, 140, 255] },
                GradientStop { pos: 1.0, color: [255, 110, 48, 255] },
            ]),
            gradient_angle_deg: 90.0,
            outer_stroke_color: Some([255, 255, 255, 220]),
            outer_stroke_width: 2.0,
            skew_x_deg: -10.0,
        },
    ));

    // Shot 3: Volumetric golden finale + cached sequencer punchline
    let mut s3 = make_project("Shot3_Volumetric_Finale", W, H, FPS, shot_frames, [14, 10, 24, 255]);
    let mut s3_rays = make_track(
        "s3_god_rays",
        5,
        TrackKind::VolumetricRays {
            canvas_w: W,
            canvas_h: H,
            origin_x: W as f32 * 0.5,
            origin_y: -40.0,
            angle_deg: 90.0,
            spread_deg: 82.0,
            ray_count: 16,
            length: 850.0,
            color: [255, 212, 115, 220],
            intensity: 1.25,
            shimmer_hz: 1.4,
            dust_strength: 0.7,
            seed: 909,
        },
    );
    s3_rays.blend_mode = BlendMode::Add;
    s3.tracks.push(s3_rays);
    s3.tracks.push(make_track(
        "s3_title",
        20,
        TrackKind::Text {
            canvas_w: W,
            canvas_h: H,
            text: "多镜头串片 · 缓存秒级返工".to_owned(),
            x: W as f32 * 0.5,
            y: 265.0,
            font_size: 76.0,
            font_family: Some(FONT_CJK.to_owned()),
            font_path: None,
            color: [255, 255, 255, 255],
            stroke_color: Some([14, 12, 22, 255]),
            stroke_width: 6.5,
            align: TextAlign::Center,
            vertical: false,
            letter_spacing: 5.0,
            line_height: 1.15,
            typewriter: false,
            typewriter_start_frame: 0,
            typewriter_chars_per_sec: 12.0,
            max_width: None,
            stagger_mode: Default::default(),
            stagger_start_frame: 0,
            stagger_delay_frames: 1.0,
            path_points: None,
            fill_gradient: Some(vec![
                GradientStop { pos: 0.0, color: [255, 250, 190, 255] },
                GradientStop { pos: 1.0, color: [255, 165, 42, 255] },
            ]),
            gradient_angle_deg: 90.0,
            outer_stroke_color: Some([255, 255, 255, 255]),
            outer_stroke_width: 3.0,
            skew_x_deg: -12.0,
        },
    ));
    s3.post_process_keyframes = vec![
        PostProcessKeyframe {
            frame: 0.0,
            value: PostProcess { exposure_flash: 0.65, bloom_strength: 0.45, ..Default::default() },
            easing: Easing::EaseOutQuad,
        },
        PostProcessKeyframe {
            frame: 14.0,
            value: PostProcess { exposure_flash: 0.0, bloom_strength: 0.30, warmth: 0.18, ..Default::default() },
            easing: Easing::Linear,
        },
    ];

    ShotSequence {
        title: "Demo3_MultiShot_Hybrid".to_owned(),
        width: W,
        height: H,
        fps: FPS,
        shots: vec![
            ShotClip {
                id: "shot_01_video".to_owned(),
                name: "VideoClip Overlay".to_owned(),
                project: Some(s1),
                project_path: None,
                cross_transition_out: None,
                trim_in: None,
                trim_out: None,
                speed_scale: 1.0,
                reverse: false,
                transition_out: Some(TransitionClip {
                    start_frame: 0.0,
                    end_frame: 8.0,
                    kind: TransitionKind::BlurSlide,
                    color: [0, 0, 0, 255],
                }),
            },
            ShotClip {
                id: "shot_02_cel".to_owned(),
                name: "BitmapSequence Cel".to_owned(),
                project: Some(s2),
                project_path: None,
                cross_transition_out: None,
                trim_in: None,
                trim_out: None,
                speed_scale: 1.0,
                reverse: false,
                transition_out: Some(TransitionClip {
                    start_frame: 0.0,
                    end_frame: 6.0,
                    kind: TransitionKind::FlashCut,
                    color: [255, 255, 255, 255],
                }),
            },
            ShotClip {
                id: "shot_03_finale".to_owned(),
                name: "Volumetric Finale".to_owned(),
                project: Some(s3),
                project_path: None,
                cross_transition_out: None,
                trim_in: None,
                trim_out: None,
                speed_scale: 1.0,
                reverse: false,
                transition_out: None,
            },
        ],
        audio_tracks: Vec::new(),
        global_subtitle: Some(GlobalSubtitleConfig {
            srt_path: None,
            srt_content: Some(
                "1\n00:00:00,050 --> 00:00:01,450\n镜头 1：直接接入外部 MP4 视频流并叠合 2.5D HUD\nShot 1: Live External MP4 VideoClip + 2.5D HUD Overlay\n\n2\n00:00:01,550 --> 00:00:02,950\n镜头 2：磁盘 PNG 逐帧序列 + 自定义贴图火花粒子\nShot 2: Disk BitmapSequence + CustomSprite Embers\n\n3\n00:00:03,050 --> 00:00:04,450\n镜头 3：全局双语字幕跨镜头贯通，未改镜头全缓存命中\nShot 3: Global Bilingual Subtitles + Shot-Level Cache Hit\n"
                    .to_owned(),
            ),
            font_size: 28.0,
            secondary_font_size: 19.0,
            font_family: Some(FONT_CJK.to_owned()),
            font_path: None,
            color: [255, 255, 255, 255],
            secondary_color: [215, 232, 255, 255],
            stroke_color: [8, 10, 14, 255],
            stroke_width: 3.5,
            bg_box_color: Some([8, 10, 16, 155]),
            bottom_margin_px: 16.0,
        }),
    }
}

fn ensure_ref_video(asset_dir: &Path) -> PathBuf {
    if let Ok(path) = std::env::var("YANSHI_SHOWCASE_REF_VIDEO") {
        let p = PathBuf::from(path);
        if p.is_file() {
            return p;
        }
    }
    let synth = asset_dir.join("synthetic_ref.mp4");
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc2=size={W}x{H}:rate={FPS}:duration=2"),
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-loglevel",
            "error",
            synth.to_str().unwrap(),
        ])
        .status()
        .expect("spawn ffmpeg for synthetic ref clip");
    assert!(status.success(), "failed to generate synthetic ref clip");
    synth
}

fn main() {
    let out_dir = std::env::var("YANSHI_SHOWCASE_OUT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("yanshi_showcase_output"));
    std::fs::create_dir_all(&out_dir).unwrap();
    let asset_dir = std::env::temp_dir().join("yanshi_showcase_assets");
    let _ = std::fs::remove_dir_all(&asset_dir);
    generate_assets(&asset_dir);

    let ref_video = ensure_ref_video(&asset_dir);
    let opts = ExportOptions {
        format: ExportFormat::Mp4H264,
        scale: 1.0,
        crf: 20,
        fast_png: true,
        ..Default::default()
    };

    // Demo 1
    {
        let t0 = Instant::now();
        let proj = build_demo1(&asset_dir);
        let mut engine = AnimationEngine::new(proj);
        let out = out_dir.join("demo1_anime_domain_vfx.mp4");
        let rep = export_animation(&mut engine, &out, opts.clone()).expect("export demo1");
        println!(
            "[Demo 1] {} ({}x{} @ {}fps, {} frames) in {}ms",
            out.display(),
            rep.output_width,
            rep.output_height,
            rep.fps,
            rep.frames_rendered,
            t0.elapsed().as_millis()
        );
    }

    // Demo 2
    {
        let t0 = Instant::now();
        let proj = build_demo2(&asset_dir);
        let mut engine = AnimationEngine::new(proj);
        let out = out_dir.join("demo2_manga_precomp_acting.mp4");
        let rep = export_animation(&mut engine, &out, opts.clone()).expect("export demo2");
        println!(
            "[Demo 2] {} ({}x{} @ {}fps, {} frames) in {}ms",
            out.display(),
            rep.output_width,
            rep.output_height,
            rep.fps,
            rep.frames_rendered,
            t0.elapsed().as_millis()
        );
    }

    // Demo 3 (Cold + Warm Cache Benchmark)
    {
        let seq = build_demo3(&asset_dir, &ref_video);
        let cache_dir = std::env::temp_dir().join("yanshi_showcase_shot_cache");
        let _ = std::fs::remove_dir_all(&cache_dir);
        let out = out_dir.join("demo3_multishot_hybrid.mp4");

        let r1 = export_shot_sequence(&seq, &out, opts.clone(), Some(&cache_dir))
            .expect("export demo3 cold");
        println!(
            "[Demo 3 - Cold] {} ({} frames, rendered={}/{}, cached={}/{}) in {}ms",
            out.display(),
            r1.total_frames,
            r1.rendered_shots,
            r1.total_shots,
            r1.cached_shots,
            r1.total_shots,
            r1.elapsed_ms
        );

        let r2 = export_shot_sequence(&seq, &out, opts, Some(&cache_dir))
            .expect("export demo3 warm");
        println!(
            "[Demo 3 - Warm Cache] {} ({} frames, rendered={}/{}, cached={}/{}) in {}ms",
            out.display(),
            r2.total_frames,
            r2.rendered_shots,
            r2.total_shots,
            r2.cached_shots,
            r2.total_shots,
            r2.elapsed_ms
        );
    }
}
