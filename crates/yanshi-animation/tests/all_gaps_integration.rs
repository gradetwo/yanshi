use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use yanshi_animation::{
    export_shot_sequence, shot_recipes, AnimTrack, AnimationEngine, AnimationProject, BlendMode,
    BoneAttachment, BoneAttachmentShape, BoneDef, Camera2D, CastShadow, Easing, ExportFormat,
    ExportOptions, ExposureMode, GlobalSubtitleConfig, GradientKind, GradientStop, Keyframe,
    LayerEffects, LoopMode, MeshWarp, MeshWarpKeyframe, MorphKeyframe, PaperLockMode,
    ParticleKind, PerspectiveQuad, PostProcess, PostProcessKeyframe, Rig2D, RimLight, ShotClip,
    ShotSequence, SlotAsset, SlotCue, TextAlign, TimelineMarker, Track, TrackColorAdjust,
    TrackKind, Transform2D, TransitionClip, TransitionKind, VectorShape,
};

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

fn make_track(id: &str, z_index: i32, kind: TrackKind) -> Track {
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
        content: kind,
    }
}

fn write_test_png(path: &std::path::Path, w: u32, h: u32, rgba: [u8; 4]) {
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    for px in pixels.chunks_exact_mut(4) {
        px.copy_from_slice(&rgba);
    }
    let bytes = yanshi_render::png::encode_png_fast(w, h, &pixels).expect("encode png");
    std::fs::write(path, bytes).expect("write png");
}

fn non_bg_pixels(rgba: &[u8], bg: [u8; 4]) -> usize {
    rgba.chunks_exact(4)
        .filter(|p| {
            (p[0] as i32 - bg[0] as i32).abs() > 8
                || (p[1] as i32 - bg[1] as i32).abs() > 8
                || (p[2] as i32 - bg[2] as i32).abs() > 8
        })
        .count()
}

#[test]
fn test_all_new_tracks_and_vfx_render_distinct_frames() {
    let tmp = std::env::temp_dir().join("yanshi_all_gaps_test");
    let _ = std::fs::remove_dir_all(&tmp);
    let seq_dir = tmp.join("seq");
    std::fs::create_dir_all(&seq_dir).unwrap();

    // Disk bitmap sequence frames (red -> green -> blue)
    write_test_png(&seq_dir.join("001.png"), 40, 40, [240, 40, 40, 255]);
    write_test_png(&seq_dir.join("002.png"), 40, 40, [40, 230, 60, 255]);
    write_test_png(&seq_dir.join("003.png"), 40, 40, [40, 120, 250, 255]);

    // Sprite PNG for Rig2D::Sprite & CustomSprite particles
    let sprite_path = tmp.join("gold_bill.png");
    write_test_png(&sprite_path, 32, 18, [255, 215, 60, 255]);

    let w = 320u32;
    let h = 180u32;
    let bg = [12, 16, 26, 255];

    // Precomp child project
    let mut child = make_project("panel_child", w, h, 24, 12, [20, 35, 65, 255]);
    child.tracks.push(make_track(
        "c_dot",
        1,
        TrackKind::StaticShapes {
            canvas_w: w,
            canvas_h: h,
            shapes: vec![VectorShape::Circle {
                cx: 80.0,
                cy: 90.0,
                radius: 28.0,
                fill: [255, 190, 40, 255],
                stroke: None,
                stroke_width: 0.0,
            }],
        },
    ));

    let mut proj = make_project("all_gaps", w, h, 24, 12, bg);

    // 1. Precomp with clip_rect
    proj.tracks.push(make_track(
        "precomp",
        1,
        TrackKind::Precomp {
            canvas_w: w,
            canvas_h: h,
            project: Box::new(child),
            time_offset: 0.0,
            time_scale: 1.0,
            clip_rect: Some([10.0, 10.0, 140.0, 140.0]),
        },
    ));

    // 2. BitmapSequence from disk
    let mut t_seq = make_track(
        "bseq",
        2,
        TrackKind::BitmapSequence {
            canvas_w: w,
            canvas_h: h,
            frames_dir: Some(seq_dir.to_string_lossy().into_owned()),
            frame_paths: Vec::new(),
            hold: 2,
            loop_mode: LoopMode::Loop,
            start_frame_offset: 0,
            time_remap: None,
        },
    );
    t_seq.transform = AnimTrack::constant(Transform2D {
        tx: 180.0,
        ty: 20.0,
        ..Default::default()
    });
    proj.tracks.push(t_seq);

    // 3. SlotSwitch
    let mut slots = BTreeMap::new();
    slots.insert(
        "calm".to_owned(),
        SlotAsset::Shapes {
            shapes: vec![VectorShape::Circle {
                cx: 260.0,
                cy: 60.0,
                radius: 18.0,
                fill: [90, 210, 255, 255],
                stroke: None,
                stroke_width: 0.0,
            }],
        },
    );
    slots.insert(
        "shout".to_owned(),
        SlotAsset::Shapes {
            shapes: vec![VectorShape::Circle {
                cx: 260.0,
                cy: 60.0,
                radius: 22.0,
                fill: [255, 70, 90, 255],
                stroke: None,
                stroke_width: 0.0,
            }],
        },
    );
    proj.tracks.push(make_track(
        "slot",
        3,
        TrackKind::SlotSwitch {
            canvas_w: w,
            canvas_h: h,
            slots,
            cues: vec![
                SlotCue {
                    frame: 0.0,
                    slot: "calm".to_owned(),
                },
                SlotCue {
                    frame: 6.0,
                    slot: "shout".to_owned(),
                },
            ],
            default_slot: Some("calm".to_owned()),
        },
    ));

    // 4. VolumetricRays
    let mut t_rays = make_track(
        "rays",
        4,
        TrackKind::VolumetricRays {
            canvas_w: w,
            canvas_h: h,
            origin_x: 160.0,
            origin_y: -10.0,
            angle_deg: 90.0,
            spread_deg: 50.0,
            ray_count: 8,
            length: 220.0,
            color: [160, 220, 255, 190],
            intensity: 1.0,
            shimmer_hz: 1.2,
            dust_strength: 0.5,
            seed: 7,
        },
    );
    t_rays.blend_mode = BlendMode::Add;
    proj.tracks.push(t_rays);

    // 5. Rig2D with BoneAttachmentShape::Sprite + MeshWarp
    let rig = Rig2D {
        bones: vec![BoneDef {
            id: "root".to_owned(),
            parent: None,
            local_x: 160.0,
            local_y: 110.0,
            length: 40.0,
            angle_deg: AnimTrack {
                extrapolation: Default::default(),
                default_value: -90.0,
                keyframes: vec![
                    Keyframe {
                        frame: 0.0,
                        value: -90.0,
                        easing: Easing::Linear,
                    },
                    Keyframe {
                        frame: 11.0,
                        value: -50.0,
                        easing: Easing::Linear,
                    },
                ],
            },
            spring: None,
                    ..Default::default()
        }],
        ik_constraints: Vec::new(),
        fabrik_constraints: Vec::new(),
        foot_locks: Vec::new(),
        pose_library: std::collections::BTreeMap::new(),
        pose_layers: Vec::new(),
        attachments: vec![BoneAttachment {
            bone_id: "root".to_owned(),
            z_order: 1,
            z_order_track: None,
            visual: BoneAttachmentShape::Sprite {
                file_path: Some(sprite_path.to_string_lossy().into_owned()),
                rgba_b64: None,
                width: 0,
                height: 0,
                offset_x: 0.0,
                offset_y: 0.0,
                scale_x: 1.5,
                scale_y: 1.5,
                anchor_x: 0.5,
                anchor_y: 0.5,
                rot_offset_deg: 0.0,
            },
        }],
    };
    let mut t_rig = make_track(
        "rig",
        5,
        TrackKind::Rigged {
            canvas_w: w,
            canvas_h: h,
            rig,
        },
    );
    t_rig.effects = LayerEffects {
        mesh_warp: Some(MeshWarp {
            cols: 2,
            rows: 2,
            keyframes: vec![
                MeshWarpKeyframe {
                    frame: 0.0,
                    offsets: vec![[0.0, 0.0]; 9],
                    easing: Easing::Linear,
                },
                MeshWarpKeyframe {
                    frame: 11.0,
                    offsets: vec![[6.0, -4.0]; 9],
                    easing: Easing::Linear,
                },
            ],
        }),
        ..Default::default()
    };
    proj.tracks.push(t_rig);

    // 6. CustomSprite particles
    proj.tracks.push(make_track(
        "bills",
        6,
        TrackKind::Particles {
            canvas_w: w,
            canvas_h: h,
            particle_kind: ParticleKind::CustomSprite,
            count: 14,
            color: [255, 255, 255, 255],
            secondary_color: Some([255, 220, 120, 255]),
            min_size: 10.0,
            max_size: 20.0,
            speed_px_per_sec: 80.0,
            drift_x: 12.0,
            drift_y: 40.0,
            region: Some([0.0, 0.0, w as f32, h as f32]),
            seed: 99,
            sprite_path: Some(sprite_path.to_string_lossy().into_owned()),
            sprite_b64: None,
            spin_deg_per_sec: 180.0,
            gravity_y: 0.0,
            turbulence_amp: 0.0,
            turbulence_freq: 0.0,
        },
    ));

    // 7. Gradient + double-outline + skewed Text with PerspectiveQuad + Afterimage
    let mut t_txt = make_track(
        "callout",
        7,
        TrackKind::Text {
            canvas_w: w,
            canvas_h: h,
            text: "领域展开".to_owned(),
            x: 160.0,
            y: 72.0,
            font_size: 32.0,
            font_family: Some("Noto Sans CJK SC".to_owned()),
            font_path: None,
            color: [255, 255, 255, 255],
            stroke_color: Some([15, 18, 28, 255]),
            stroke_width: 3.0,
            align: TextAlign::Center,
            vertical: false,
            letter_spacing: 2.0,
            line_height: 1.2,
            typewriter: false,
            typewriter_start_frame: 0,
            typewriter_chars_per_sec: 12.0,
            max_width: None,
            stagger_mode: Default::default(),
            stagger_start_frame: 0,
            stagger_delay_frames: 1.0,
            path_points: None,
            fill_gradient: Some(vec![
                GradientStop {
                    pos: 0.0,
                    color: [255, 240, 120, 255],
                },
                GradientStop {
                    pos: 1.0,
                    color: [255, 70, 90, 255],
                },
            ]),
            gradient_angle_deg: 90.0,
            outer_stroke_color: Some([255, 255, 255, 255]),
            outer_stroke_width: 2.0,
            skew_x_deg: -14.0,
        },
    );
    t_txt.transform = AnimTrack {
        extrapolation: Default::default(),
        default_value: Transform2D::default(),
        keyframes: vec![
            Keyframe {
                frame: 0.0,
                value: Transform2D {
                    tx: -40.0,
                    ..Default::default()
                },
                easing: Easing::EaseInOutCubic,
            },
            Keyframe {
                frame: 8.0,
                value: Transform2D {
                    tx: 0.0,
                    ..Default::default()
                },
                easing: Easing::EaseInOutCubic,
            },
        ],
    };
    t_txt.effects = LayerEffects {
        perspective: Some(PerspectiveQuad {
            pitch_deg: 8.0,
            yaw_deg: -12.0,
            roll_deg: 0.0,
            focal_length: 700.0,
            ..Default::default()
        }),
        afterimage_count: 3,
        afterimage_step_frames: 1.0,
        afterimage_tint: Some([60, 220, 255, 255]),
        afterimage_decay: 0.55,
        ..Default::default()
    };
    proj.tracks.push(t_txt);

    // 8. Bilingual Subtitle track
    proj.tracks.push(make_track(
        "sub",
        20,
        TrackKind::Subtitle {
            canvas_w: w,
            canvas_h: h,
            srt_path: None,
            srt_content: Some(
                "1\n00:00:00,000 --> 00:00:02,000\n全功能管线已贯通\nFull pipeline verified\n"
                    .to_owned(),
            ),
            font_size: 16.0,
            secondary_font_size: 11.0,
            font_family: Some("Noto Sans CJK SC".to_owned()),
            font_path: None,
            color: [255, 255, 255, 255],
            secondary_color: [215, 225, 240, 255],
            stroke_color: Some([0, 0, 0, 255]),
            stroke_width: 2.0,
            bg_box_color: Some([0, 0, 0, 120]),
            bottom_margin_px: 10.0,
            line_spacing: 1.2,
        },
    ));

    // 9. Keyframed PostProcess (flash + tint)
    proj.post_process_keyframes = vec![
        PostProcessKeyframe {
            frame: 0.0,
            value: PostProcess::default(),
            easing: Easing::Linear,
        },
        PostProcessKeyframe {
            frame: 6.0,
            value: PostProcess {
                exposure_flash: 0.55,
                shake_amplitude: 4.0,
                tint_rgba: [255, 80, 90, 45],
                ..Default::default()
            },
            easing: Easing::Linear,
        },
    ];

    let mut engine = AnimationEngine::new(proj);
    let f0 = engine.render_frame(0);
    let f6 = engine.render_frame(6);
    assert!(non_bg_pixels(&f0, bg) > 5000);
    assert_ne!(f0, f6, "frame 0 and frame 6 must differ");

    let avg_luma = |buf: &[u8]| -> f64 {
        let sum: u64 = buf
            .chunks_exact(4)
            .map(|p| p[0] as u64 + p[1] as u64 + p[2] as u64)
            .sum();
        sum as f64 / (buf.len() / 4) as f64
    };
    assert!(
        avg_luma(&f6) > avg_luma(&f0) + 40.0,
        "exposure_flash keyframe should brighten frame 6"
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn test_shot_sequence_disk_cache_hits_on_second_run() {
    let tmp = std::env::temp_dir().join("yanshi_seq_cache_test");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let cache_dir = tmp.join("cache");
    let out_mp4 = tmp.join("out.mp4");

    let seq = ShotSequence {
        audio_tracks: Vec::new(),
        title: "cache_test".to_owned(),
        width: 160,
        height: 90,
        fps: 12,
        shots: vec![
            ShotClip {
                cross_transition_out: None,
                trim_start_frame: None,
                trim_end_frame: None,
                speed_scale: 1.0,
                reverse: false,
                id: "s1".to_owned(),
                name: "shot 1".to_owned(),
                project: Some(make_project("s1", 160, 90, 12, 6, [25, 45, 95, 255])),
                project_path: None,
                transition_out: Some(TransitionClip {
                    start_frame: 0.0,
                    end_frame: 3.0,
                    kind: TransitionKind::FlashCut,
                    color: [255, 255, 255, 255],
                }),
            },
            ShotClip {
                cross_transition_out: None,
                trim_start_frame: None,
                trim_end_frame: None,
                speed_scale: 1.0,
                reverse: false,
                id: "s2".to_owned(),
                name: "shot 2".to_owned(),
                project: Some(make_project("s2", 160, 90, 12, 6, [95, 25, 45, 255])),
                project_path: None,
                transition_out: None,
            },
        ],
        global_subtitle: Some(GlobalSubtitleConfig {
            srt_path: None,
            srt_content: Some(
                "1\n00:00:00,000 --> 00:00:01,500\n多镜头串片\nMulti-shot test\n".to_owned(),
            ),
            font_size: 14.0,
            secondary_font_size: 10.0,
            font_family: Some("Noto Sans CJK SC".to_owned()),
            font_path: None,
            color: [255, 255, 255, 255],
            secondary_color: [220, 225, 235, 255],
            stroke_color: [0, 0, 0, 255],
            stroke_width: 2.0,
            bg_box_color: None,
            bottom_margin_px: 8.0,
        }),
    };

    let opts = ExportOptions {
        format: ExportFormat::Mp4H264,
        scale: 1.0,
        crf: 23,
        ..Default::default()
    };

    // Pass 1: cold cache -> 2 rendered, 0 cached
    let r1 = export_shot_sequence(&seq, &out_mp4, opts.clone(), Some(&cache_dir))
        .expect("pass 1 export");
    assert_eq!(r1.total_shots, 2);
    assert_eq!(r1.rendered_shots, 2);
    assert_eq!(r1.cached_shots, 0);
    assert!(out_mp4.exists());

    // Pass 2: warm cache -> 0 rendered, 2 cached
    let out_mp4_2 = PathBuf::from(&tmp).join("out2.mp4");
    let r2 = export_shot_sequence(&seq, &out_mp4_2, opts, Some(&cache_dir))
        .expect("pass 2 export");
    assert_eq!(r2.total_shots, 2);
    assert_eq!(r2.rendered_shots, 0);
    assert_eq!(r2.cached_shots, 2);
    assert!(out_mp4_2.exists());

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn test_polish_effects_point_light_keyframes_and_letterbox_riso_scanlines() {
    let w = 320u32;
    let h = 180u32;
    let mut proj = make_project("polish_check", w, h, 24, 12, [30, 40, 55, 255]);

    let mut t_rect = make_track(
        "tinted",
        1,
        TrackKind::StaticShapes {
            canvas_w: w,
            canvas_h: h,
            shapes: vec![VectorShape::RoundedRect {
                x: 80.0,
                y: 40.0,
                w: 160.0,
                h: 100.0,
                rx: 0.0,
                fill: [10, 20, 200, 255],
                stroke: None,
                stroke_width: 0.0,
            }],
        },
    );
    t_rect.effects = LayerEffects {
        tint_color: Some([255, 255, 255, 200]),
        ..Default::default()
    };
    proj.tracks.push(t_rect);

    let t_light = make_track(
        "light_kf",
        2,
        TrackKind::PointLight {
            canvas_w: w,
            canvas_h: h,
            x: 160.0,
            y: 90.0,
            radius: 120.0,
            color: [255, 180, 60, 255],
            intensity: 0.0,
            intensity_keyframes: Some(AnimTrack {
                extrapolation: Default::default(),
                default_value: 0.0,
                keyframes: vec![
                    Keyframe { frame: 0.0, value: 0.0, easing: Easing::Linear },
                    Keyframe { frame: 10.0, value: 2.0, easing: Easing::Linear },
                ],
            }),
            flicker_hz: 0.0,
            flicker_amp: 0.0,
            falloff_power: 2.0,
            seed: 7,
        },
    );
    proj.tracks.push(t_light);

    proj.post_process = PostProcess {
        letterbox_ratio: 2.39,
        scanline_strength: 0.4,
        riso_misalign_px: 2.0,
        ..Default::default()
    };

    let mut eng = AnimationEngine::new(proj);
    let f0 = eng.render_frame(0);
    let f10 = eng.render_frame(10);

    assert_eq!(&f0[0..4], &[0, 0, 0, 255], "letterbox top bar should be solid black");
    let c_idx = ((90 * w + 160) * 4) as usize;
    assert!(
        f10[c_idx] >= f0[c_idx] && f10 != f0,
        "keyframed PointLight intensity must visibly brighten frame 10 vs frame 0"
    );
    assert!(f0[c_idx] > 150 && f0[c_idx + 1] > 150, "tint_color hit-flash must lift RGB channels");
}

#[test]
fn test_turn9_spring_ribbon_rim_light_tapered_morph_matte_feather_and_recipes() {
    let w = 320u32;
    let h = 180u32;
    let mut proj = AnimationProject {
        title: "turn9_integration".to_owned(),
        width: w,
        height: h,
        fps: 24,
        total_frames: 36,
        background_rgba: [12, 14, 20, 255],
        paper_lock: PaperLockMode::ScreenSpace,
        paper_grain_strength: 0.12,
        camera: Camera2D::centered(w, h),
        tracks: Vec::new(),
        markers: vec![
            TimelineMarker {
                frame: 12,
                label: "RimFlip".to_owned(),
                kind: "beat".to_owned(),
            },
            TimelineMarker {
                frame: 24,
                label: "MorphPeak".to_owned(),
                kind: "beat".to_owned(),
            },
        ],
        post_process: PostProcess::default(),
        post_process_keyframes: Vec::new(),
        transitions: Vec::new(),
        variables: HashMap::new(),
    };

    // 1. 静态底层（触发 flattened_base 预合并优化）
    proj.tracks.push(make_track(
        "static_bg",
        0,
        TrackKind::Gradient {
            canvas_w: w,
            canvas_h: h,
            gradient_kind: GradientKind::Linear,
            angle_deg: 90.0,
            center_x: 0.5,
            center_y: 0.5,
            radius: 0.8,
            stops: vec![
                GradientStop { pos: 0.0, color: [18, 22, 32, 255] },
                GradientStop { pos: 1.0, color: [8, 10, 16, 255] },
            ],
        },
    ));

    // 2. 移动点光源（从左侧移至右侧，驱动 RimLight::follow_point_light）
    let mut light_track = make_track(
        "moving_light",
        5,
        TrackKind::PointLight {
            canvas_w: w,
            canvas_h: h,
            x: 60.0,
            y: 90.0,
            radius: 120.0,
            color: [255, 200, 120, 255],
            intensity: 1.2,
            intensity_keyframes: None,
            flicker_hz: 0.0,
            flicker_amp: 0.0,
            falloff_power: 1.8,
            seed: 1,
        },
    );
    light_track.transform.set_keyframe(0.0, Transform2D { tx: 0.0, ..Default::default() }, Easing::Linear);
    light_track.transform.set_keyframe(24.0, Transform2D { tx: 200.0, ..Default::default() }, Easing::Linear);
    proj.tracks.push(light_track);

    // 3. 受光剪影：自动追踪点光源轮廓光 + 地面斜投影 + 独立调色 + TaperedStroke Trim Paths
    let mut subject = make_track(
        "rim_subject",
        10,
        TrackKind::StaticShapes {
            canvas_w: w,
            canvas_h: h,
            shapes: vec![
                VectorShape::Circle {
                    cx: 160.0,
                    cy: 90.0,
                    radius: 34.0,
                    fill: [30, 34, 46, 255],
                    stroke: None,
                    stroke_width: 0.0,
                },
                VectorShape::TaperedStroke {
                    points: vec![[110.0, 130.0], [160.0, 120.0], [210.0, 132.0]],
                    widths: vec![3.0, 10.0, 4.0],
                    color: [240, 210, 150, 255],
                    closed: false,
                    taper_start: 0.2,
                    taper_end: 0.2,
                    roughness: 0.25,
                    seed: 7,
                },
            ],
        },
    );
    subject.effects.rim_light = Some(RimLight {
        angle_deg: 0.0,
        follow_point_light: true,
        color: [255, 230, 160, 255],
        width_px: 6.0,
        intensity: 1.4,
    });
    subject.effects.cast_shadow = Some(CastShadow { skew_x: 0.45, scale_y: 0.28, offset_y: 0.0, opacity: 0.42, blur_px: 4.0, color: [10, 14, 22, 255] });
    subject.effects.color_adjust = Some(TrackColorAdjust {
        brightness: 0.05,
        contrast: 1.1,
        saturation: 1.05,
        hue_shift_deg: 0.0,
    });
    subject.effects.trim_start_frame = Some(0.0);
    subject.effects.trim_end_frame = Some(18.0);
    proj.tracks.push(subject);

    // 4. 闭合轮廓 Match Cut VectorMorph（三角形 -> 五角星，无扭结）
    let tri = vec![[50.0, 25.0], [80.0, 75.0], [20.0, 75.0]];
    let mut star = Vec::new();
    for i in 0..10 {
        let ang = (i as f32) * std::f32::consts::TAU / 10.0 - std::f32::consts::FRAC_PI_2;
        let r = if i % 2 == 0 { 32.0 } else { 14.0 };
        star.push([50.0 + ang.cos() * r, 55.0 + ang.sin() * r]);
    }
    proj.tracks.push(make_track(
        "match_cut_morph",
        15,
        TrackKind::VectorMorph {
            canvas_w: w,
            canvas_h: h,
            closed: true,
            keyframes: vec![
                MorphKeyframe {
                    frame: 0.0,
                    points: tri,
                    fill: [220, 70, 70, 255],
                    stroke: Some([255, 240, 220, 255]),
                    stroke_width: 2.0,
                easing: yanshi_animation::Easing::Linear,
                },
                MorphKeyframe {
                    frame: 24.0,
                    points: star,
                    fill: [255, 200, 70, 255],
                    stroke: Some([255, 255, 255, 255]),
                    stroke_width: 2.0,
                easing: yanshi_animation::Easing::Linear,
                },
            ],
        },
    ));

    // 5. 软羽化轨道蒙版（matte_feather_px）
    let mut mask = make_track(
        "soft_mask",
        18,
        TrackKind::StaticShapes {
            canvas_w: w,
            canvas_h: h,
            shapes: vec![VectorShape::Circle {
                cx: 260.0,
                cy: 90.0,
                radius: 26.0,
                fill: [255, 255, 255, 255],
                stroke: None,
                stroke_width: 0.0,
            }],
        },
    );
    mask.visible = false;
    proj.tracks.push(mask);
    let mut masked_fill = make_track(
        "soft_masked_fill",
        19,
        TrackKind::Gradient {
            canvas_w: w,
            canvas_h: h,
            gradient_kind: GradientKind::Linear,
            angle_deg: 0.0,
            center_x: 0.5,
            center_y: 0.5,
            radius: 0.8,
            stops: vec![
                GradientStop { pos: 0.0, color: [80, 190, 255, 255] },
                GradientStop { pos: 1.0, color: [240, 110, 220, 255] },
            ],
        },
    );
    masked_fill.matte_track_id = Some("soft_mask".to_owned());
    masked_fill.matte_feather_px = 8.0;
    proj.tracks.push(masked_fill);

    let mut engine = AnimationEngine::new(proj.clone());
    let f0 = engine.render_frame(0);
    let f12 = engine.render_frame(12);
    let f24 = engine.render_frame(24);
    assert_ne!(f0, f12);
    assert_ne!(f12, f24);

    // 验证事件驱动智能联系表正常生成
    let (sw, sh, sheet) = engine.render_smart_contact_sheet(6, 3, 120);
    assert!(sw > 300 && sh > 100 && sheet.len() == (sw as usize) * (sh as usize) * 4);

    // 验证 flattened_base 与禁用扁平化（Camera 极微小抖动）像素完全一致
    let mut proj_no_flat = proj;
    proj_no_flat.camera.x.set_keyframe(0.0, w as f32 * 0.5, Easing::Linear);
    proj_no_flat.camera.x.set_keyframe(35.0, w as f32 * 0.5, Easing::Linear);
    let mut engine_no_flat = AnimationEngine::new(proj_no_flat);
    let ref_f12 = engine_no_flat.render_frame(12);
    assert_eq!(f12, ref_f12, "静态底层预合并缓存必须与逐帧合成像素级完全一致");

    // 验证 3 套新风格配方卡均可正常渲染出动态变化
    for recipe in [
        shot_recipes::recipe_guofeng_darkroom(240, 135, 24, 24),
        shot_recipes::recipe_indie_selective_rain(240, 135, 24, 24),
        shot_recipes::recipe_riso_synth_panel(240, 135, 24, 24),
    ] {
        let mut eng = AnimationEngine::new(recipe);
        let a = eng.render_frame(0);
        let b = eng.render_frame(16);
        assert_ne!(a, b);
    }
}

#[test]
fn test_diagnostics_integrity_flexible_serde_and_point_light_no_clipping() {
    // 1. Flexible Hex color + aliases deserialization
    let rim: RimLight = serde_json::from_str(
        r##"{"follow_light": true, "color": "#FFCC66", "width_px": 5.0, "intensity": 1.1}"##,
    )
    .expect("deserialize RimLight with alias and hex");
    assert!(rim.follow_point_light);
    assert_eq!(rim.color, [255, 204, 102, 255]);

    let pp: PostProcess = serde_json::from_str(r#"{"film_grain": 0.15}"#).expect("PostProcess alias");
    assert!((pp.grain_strength - 0.15).abs() < 1e-5);

    // 2. PointLight placed near x=0 and translated right via transform must NOT produce a vertical clip edge
    let w = 240u32;
    let h = 135u32;
    let mut proj = make_project("pl_noclip", w, h, 24, 12, [0, 0, 0, 255]);
    let mut pl = make_track(
        "light",
        10,
        TrackKind::PointLight {
            canvas_w: w,
            canvas_h: h,
            x: 10.0,
            y: 67.0,
            radius: 70.0,
            color: [255, 180, 90, 255],
            intensity: 1.4,
            intensity_keyframes: None,
            flicker_hz: 0.0,
            flicker_amp: 0.0,
            falloff_power: 1.5,
            seed: 1,
        },
    );
    pl.blend_mode = BlendMode::Screen;
    pl.transform = AnimTrack::constant(Transform2D {
        tx: 110.0,
        ..Default::default()
    });
    proj.tracks.push(pl);
    let mut eng = AnimationEngine::new(proj);
    let frame = eng.render_frame(0);
    // Light center is now at x=120, y=67; check symmetric brightness at x=90 (left of center) vs x=150 (right of center)
    let px_left = frame[((67 * w + 90) * 4) as usize];
    let px_right = frame[((67 * w + 150) * 4) as usize];
    assert!(px_left > 20, "left side of shifted PointLight must not be clipped (got {px_left})");
    assert!(
        (px_left as i32 - px_right as i32).abs() <= 16,
        "shifted PointLight should be symmetric around screen center (left={px_left}, right={px_right})"
    );

    // 3. audit_project_diagnostics catches dangling parent_id, matte_track_id, cycle, and inverted in/out window
    let mut bad = make_project("bad_diag", 200, 100, 24, 24, [0, 0, 0, 255]);
    let mut t1 = make_track("a", 1, TrackKind::Group);
    t1.parent_id = Some("b".to_owned());
    let mut t2 = make_track("b", 2, TrackKind::Group);
    t2.parent_id = Some("a".to_owned());
    let mut t3 = make_track("c", 3, TrackKind::Group);
    t3.parent_id = Some("missing_parent".to_owned());
    t3.matte_track_id = Some("missing_matte".to_owned());
    t3.in_frame = Some(20);
    t3.out_frame = Some(10);
    bad.tracks.extend([t1, t2, t3]);

    let diag = yanshi_animation::audit_project_diagnostics(&bad);
    let joined = diag.layout_warnings.join(" | ");
    assert!(joined.contains("循环 parent_id"), "must detect cycle: {joined}");
    assert!(joined.contains("missing_parent"), "must detect dangling parent: {joined}");
    assert!(joined.contains("missing_matte"), "must detect dangling matte: {joined}");
    assert!(joined.contains("大于 out_frame"), "must detect inverted window: {joined}");
}

#[test]
fn test_perf_optimizations_rim_cast_shadow_letterbox_and_parallel_contact_sheet() {
    use yanshi_animation::text_and_fx::{apply_cast_shadow_in_place, apply_rim_light_in_place};
    use yanshi_animation::{CastShadow, RimLight};

    // 1. RimLight in-place (zero alpha_copy) preserves alpha and highlights lit edge
    let (w, h) = (160u32, 120u32);
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 30..90 {
        for x in 50..110 {
            let o = ((y * w + x) * 4) as usize;
            buf[o] = 40;
            buf[o + 1] = 44;
            buf[o + 2] = 52;
            buf[o + 3] = 255;
        }
    }
    let alpha_before: Vec<u8> = buf.chunks_exact(4).map(|p| p[3]).collect();
    apply_rim_light_in_place(
        &mut buf,
        w,
        h,
        RimLight {
            angle_deg: 180.0, // light from left (-x)
            follow_point_light: false,
            color: [255, 220, 140, 255],
            width_px: 4.0,
            intensity: 1.4,
        },
        None,
    );
    let alpha_after: Vec<u8> = buf.chunks_exact(4).map(|p| p[3]).collect();
    assert_eq!(alpha_before, alpha_after, "RimLight must not mutate alpha");
    let left_edge_r = buf[((60 * w + 51) * 4) as usize];
    let interior_r = buf[((60 * w + 80) * 4) as usize];
    assert!(
        left_edge_r > interior_r + 40,
        "lit edge ({left_edge_r}) should be much brighter than interior ({interior_r})"
    );

    // 2. CastShadow ROI blur/composite renders shadow below feet without overwriting opaque body
    apply_cast_shadow_in_place(
        &mut buf,
        w,
        h,
        CastShadow {
            skew_x: 0.35,
            scale_y: 0.25,
            offset_y: 2.0,
            opacity: 0.65,
            blur_px: 2.0,
            color: [10, 12, 18, 255],
        },
    );
    let shadow_alpha = buf[((96 * w + 82) * 4 + 3) as usize];
    assert!(shadow_alpha > 20, "CastShadow ROI should draw visible ground shadow (alpha={shadow_alpha})");
    assert_eq!(buf[((60 * w + 80) * 4 + 3) as usize], 255, "subject interior stays opaque");

    // 3. Letterbox post-process skip + parallel contact sheet + scratch_buf reuse across dynamic tracks
    let mut proj = yanshi_animation::shot_recipes::recipe_indie_selective_rain(320, 180, 24, 48);
    proj.post_process.letterbox_ratio = 2.39;
    let mut eng = AnimationEngine::new(proj);
    let f12 = eng.render_frame(12);
    // Top bar row (y=2) and bottom bar row (y=177) must be pure black opaque letterbox
    let top_px = &f12[((2 * 320 + 160) * 4) as usize..((2 * 320 + 160) * 4 + 4) as usize];
    let bot_px = &f12[((177 * 320 + 160) * 4) as usize..((177 * 320 + 160) * 4 + 4) as usize];
    assert_eq!(top_px, &[0, 0, 0, 255], "top letterbox bar must be pure black");
    assert_eq!(bot_px, &[0, 0, 0, 255], "bottom letterbox bar must be pure black");

    // Parallel contact sheet and smart contact sheet
    let (cw, ch, sheet) = eng.render_contact_sheet(6, 3, 120);
    assert!(cw > 300 && ch > 100 && sheet.len() == (cw * ch * 4) as usize);
    let (sw, sh, smart) = eng.render_smart_contact_sheet(6, 3, 120);
    assert!(sw > 300 && sh > 100 && smart.len() == (sw * sh * 4) as usize);
}


#[test]
fn test_agent_ergonomics_preflight_lints_auto_dof_qa_sheet_and_vrm_anim() {
    use yanshi_animation::{
        audit_project_diagnostics, collect_qa_key_frames, export_qa_contact_sheet,
        sample_gltf_animation_rotations, AnimePortraitAssets, AnimePortraitRigBuilder,
        AnimationEngine, AnimationProject, BlendMode, Camera2D, Easing, GltfAnimChannel,
        GltfAnimPath, GltfAnimationClip, PaperLockMode, ParamBinding,
        ParticleKind, ParticleTrackBuilder, PartMesh, PartTexture, PostProcess, Puppet25D,
        PuppetParam, PuppetPart, Track, TrackKind, Transform2D, WalkOnGroundPlane,
    };

    // 1. 验证语义级防呆诊断能精准拦截 4 类 AI Agent 高频翻车：
    //    (a) ScaleX 增量传入 1.0，(b) clip_by_part_id 层级倒置，(c) DeformMesh 顶点数不匹配，(d) 步态脚底出画
    let mut bad_puppet = Puppet25D::new("bad", 320, 180);
    bad_puppet.add_part(PuppetPart {
        id: "sclera".into(),
        name: "Sclera".into(),
        parent_id: None,
        z_sort: 5.0,
        texture: PartTexture::default(),
        mesh: PartMesh::grid(40.0, 30.0, 2, 2), // 3x3 = 9 vertices
        base_offset: [0.0, 0.0],
        base_rotation_deg: 0.0,
        base_scale: [1.0, 1.0],
        opacity: 1.0,
        blend_mode: BlendMode::SrcOver,
        clip_by_part_id: None,
        visible: true,
    });
    bad_puppet.add_part(PuppetPart {
        id: "iris".into(),
        name: "Iris".into(),
        parent_id: None,
        z_sort: 3.0, // 故意倒置 z_sort < sclera(5.0)
        texture: PartTexture::default(),
        mesh: PartMesh::grid(20.0, 20.0, 2, 2),
        base_offset: [0.0, 0.0],
        base_rotation_deg: 0.0,
        base_scale: [1.0, 1.0],
        opacity: 1.0,
        blend_mode: BlendMode::SrcOver,
        clip_by_part_id: Some("sclera".into()),
        visible: true,
    });
    let mut bad_param = PuppetParam::new_1d("BadScale", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    bad_param.bindings.push(ParamBinding::scale_x_delta("sclera", vec![0.9, 1.0, 1.1]));
    bad_param.bindings.push(ParamBinding::deform_mesh("sclera", vec![vec![[0.0, 0.0]; 4]])); // 故意 4 != 9
    bad_puppet.add_param(bad_param);

    let mut bad_walk = Track {
        id: "walk_clip".into(),
        name: "Walk".into(),
        z_index: 5,
        content: TrackKind::BitmapSequence {
            canvas_w: 100,
            canvas_h: 200,
            frames_dir: None,
            frame_paths: vec![],
            hold: 2,
            loop_mode: yanshi_animation::LoopMode::Loop,
            start_frame_offset: 0,
            time_remap: None,
        },
        ..Track::default()
    };
    bad_walk.transform.set_keyframe(
        0.0,
        Transform2D { ty: 60.0, sy: 1.0, ..Transform2D::default() }, // bottom = 260 > 180
        Easing::Linear,
    );

    let bad_proj = AnimationProject {
        title: "LintTest".into(),
        width: 320,
        height: 180,
        fps: 24,
        total_frames: 24,
        background_rgba: [20, 20, 24, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: Camera2D::centered(320, 180),
        tracks: vec![
            Track {
                id: "p_bad".into(),
                name: "BadPuppet".into(),
                z_index: 10,
                content: TrackKind::Puppet25D { puppet: Box::new(bad_puppet) },
                ..Track::default()
            },
            bad_walk,
        ],
        markers: vec![],
        transitions: vec![],
        post_process: PostProcess::default(),
        post_process_keyframes: vec![],
        variables: Default::default(),
    };

    let diag = audit_project_diagnostics(&bad_proj);
    let joined = diag.layout_warnings.join("\n");
    assert!(joined.contains("层级倒置"), "应拦截 clip_by_part_id 层级倒置: {joined}");
    assert!(joined.contains("ScaleXMul/ScaleYMul"), "应拦截 ScaleX>=0.8 误用: {joined}");
    assert!(joined.contains("顶点数"), "应拦截 DeformMesh 顶点数不匹配: {joined}");
    assert!(joined.contains("可能裁切脚底"), "应拦截步态脚底出画: {joined}");

    // 2. 验证高层构建器（AnimePortraitRigBuilder + ParticleTrackBuilder + WalkOnGroundPlane + Auto DoF + 自动 QA 接触表）
    let assets = AnimePortraitAssets::from_dir("/nonexistent_topology_only");
    let mut rig = AnimePortraitRigBuilder::new("AgentHero", 320, 180, assets).scale(0.4).build();
    rig.blink_at(1.0, 24.0); // frame 24 闭眼峰值
    rig.turn_head(1.5, 24.0, 0.7, 0.1, -0.2, Easing::EaseInOutCubic);
    rig.smile_at(1.8, 24.0, 0.9, Easing::EaseOutQuad);

    let motes = ParticleTrackBuilder::new(320, 180)
        .kind(ParticleKind::Bokeh)
        .count(12)
        .size(3.0, 8.0)
        .drift(-10.0, -5.0)
        .build("bokeh_bg", "Bokeh", 2);

    let walk = WalkOnGroundPlane {
        frame_paths: vec![],
        sprite_w: 100,
        sprite_h: 140,
        hold: 2,
        start_foot_xy: [240.0, 170.0],
        end_foot_xy: [80.0, 195.0], // 故意超出画布高度 180，应被自动夹紧到 <= 172 不切脚底！
        start_scale: 0.6,
        end_scale: 0.7,
        total_frames: 48,
        rim_light: None,
        cast_shadow: None,
        ..WalkOnGroundPlane::default()
    }
    .build_track("walk_safe", "SafeWalk", 5, 180);
    let tf_end = walk.transform.sample(47.0);
    assert!(
        tf_end.ty + 140.0 * tf_end.sy <= 173.0,
        "WalkOnGroundPlane 应自动夹紧鞋底防切底边"
    );

    // 验证 Auto DoF：给 depth=-0.5 的背景层开启 dof_strength=16.0 后，输出像素应明显柔和变化
    let mut bg_sharp = vec![20u8; 320 * 180 * 4];
    for y in 0..180 {
        for x in 0..320 {
            let i = (y * 320 + x) * 4;
            let checker = if ((x / 8) + (y / 8)) % 2 == 0 { 240u8 } else { 30u8 };
            bg_sharp[i..i + 4].copy_from_slice(&[checker, checker, checker, 255]);
        }
    }
    let bg_b64 = yanshi_animation::encode_base64(&bg_sharp);
    let mut proj_dof = AnimationProject {
        title: "AgentDofQa".into(),
        width: 320,
        height: 180,
        fps: 24,
        total_frames: 48,
        background_rgba: [20, 20, 24, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: Camera2D::centered(320, 180),
        tracks: vec![
            Track {
                id: "bg".into(),
                name: "CheckerBg".into(),
                z_index: 0,
                depth: -0.5,
                content: TrackKind::BitmapRgba {
                    width: 320,
                    height: 180,
                    rgba_b64: bg_b64,
                    file_path: None,
                    source_layer_id: None,
                },
                ..Track::default()
            },
            motes,
            Track {
                id: "hero".into(),
                name: "Hero".into(),
                z_index: 10,
                content: TrackKind::Puppet25D { puppet: Box::new(rig) },
                ..Track::default()
            },
        ],
        markers: vec![],
        transitions: vec![],
        post_process: PostProcess::default(),
        post_process_keyframes: vec![],
        variables: Default::default(),
    };
    let mut eng_sharp = AnimationEngine::new(proj_dof.clone());
    let f_sharp = eng_sharp.render_frame(0);
    proj_dof.post_process.dof_strength = 16.0;
    let mut eng_blur = AnimationEngine::new(proj_dof.clone());
    let f_blur = eng_blur.render_frame(0);
    assert_ne!(f_sharp, f_blur, "开启 Auto DoF 后 depth=-0.5 的背景层应当被自动景深虚化");

    // 验证 collect_qa_key_frames & export_qa_contact_sheet 自动捕获眨眼峰值帧 24
    let qa_frames = collect_qa_key_frames(&proj_dof, 6);
    assert!(qa_frames.contains(&24), "QA 抽帧必须自动包含眨眼闭合峰值帧 24，实际: {:?}", qa_frames);
    let qa_png = std::env::temp_dir().join("yanshi_test_auto_qa_sheet.png");
    let exported = export_qa_contact_sheet(&proj_dof, &qa_png, 3, 2, 160).expect("export qa sheet");
    assert_eq!(exported.len(), 6);
    assert!(qa_png.exists());

    // 3. 验证 glTF 动画通道旋转四元数插值采样
    let clip = GltfAnimationClip {
        name: "nod".into(),
        duration_sec: 1.0,
        channels: vec![GltfAnimChannel {
            target_node: 0,
            path: GltfAnimPath::Rotation,
            times: vec![0.0, 1.0],
            values: vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.70710677, 0.0, 0.70710677]],
        }],
    };
    let mut rots = vec![[0.0f32, 0.0, 0.0, 1.0]];
    sample_gltf_animation_rotations(&clip, 0.5, &mut rots);
    assert!(rots[0][1] > 0.3 && rots[0][1] < 0.45, "0.5s 四元数插值结果异常: {:?}", rots[0]);
}


#[test]
fn walk_on_ground_plane_auto_flips_facing_to_prevent_moonwalk() {
    let tr = yanshi_animation::WalkOnGroundPlane {
        frame_paths: vec![],
        sprite_w: 200,
        sprite_h: 400,
        hold: 2,
        start_foot_xy: [180.0, 480.0],
        end_foot_xy: [520.0, 500.0],
        start_scale: 0.5,
        end_scale: 0.55,
        total_frames: 24,
        sprite_facing: yanshi_animation::SpriteFacing::Left,
        auto_flip_to_velocity: true,
        ..yanshi_animation::WalkOnGroundPlane::default()
    }
    .build_track("w_flip", "Walk Flip", 5, 540);
    let tf0 = tr.transform.sample(0.0);
    assert!(tf0.sx < 0.0, "Moving right with Left-facing sprite must auto-flip sx < 0, got {}", tf0.sx);
    // 脚底中心应保持在 x=180 附近（tx = foot_x + sw*scale/2 = 180 + 50 = 230）
    assert!((tf0.tx - 230.0).abs() < 1.0, "Unexpected flipped tx={}", tf0.tx);
}

#[test]
fn dynamic_bitmap_sequence_cast_shadow_and_light_wrap_render_without_clipping() {
    let tmp = std::env::temp_dir().join("yanshi_test_dyn_shadow_wrap");
    let _ = std::fs::create_dir_all(&tmp);
    let sp_path = tmp.join("char.png");
    // 40×80 角色贴图：脚底紧贴 y=78（仅留 2px 底部空间，若无动态自动 padding，阴影会 100% 裁切）
    let mut sp = vec![0u8; 40 * 80 * 4];
    for y in 8..78 {
        for x in 12..28 {
            let i = (y * 40 + x) * 4;
            sp[i..i + 4].copy_from_slice(&[60, 70, 90, 255]);
        }
    }
    std::fs::write(&sp_path, yanshi_render::png::encode_png(40, 80, &sp).unwrap()).unwrap();

    let mut proj = AnimationProject {
        title: "DynShadowWrap".into(),
        width: 200,
        height: 160,
        fps: 24,
        total_frames: 4,
        background_rgba: [255, 200, 130, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: Camera2D::centered(200, 160),
        tracks: vec![],
        markers: vec![],
        transitions: vec![],
        post_process: PostProcess::default(),
        post_process_keyframes: vec![],
        variables: Default::default(),
    };
    proj.upsert_track(
        yanshi_animation::WalkOnGroundPlane {
            frame_paths: vec![sp_path.to_string_lossy().into_owned()],
            sprite_w: 40,
            sprite_h: 80,
            hold: 1,
            start_foot_xy: [80.0, 110.0],
            end_foot_xy: [80.0, 110.0],
            start_scale: 1.0,
            end_scale: 1.0,
            total_frames: 4,
            cast_shadow: Some(CastShadow {
                skew_x: 0.45,
                scale_y: 0.30,
                offset_y: 0.0,
                opacity: 0.70,
                blur_px: 2.0,
                color: [20, 12, 24, 255],
            }),
            light_wrap: 0.65,
            ..yanshi_animation::WalkOnGroundPlane::default()
        }
        .build_track("char", "Char", 5, 160),
    );

    let mut eng = AnimationEngine::new(proj);
    let frame = eng.render_frame(0);
    // 检查脚底下方区域 (y=114..132, x=72..120) 是否出现了明显暗于暖背景的接触阴影像素
    let mut shadow_hits = 0usize;
    for y in 114..132 {
        for x in 72..125 {
            let i = (y * 200 + x) * 4;
            if frame[i] < 220 {
                shadow_hits += 1;
            }
        }
    }
    assert!(shadow_hits > 30, "Dynamic BitmapSequence cast_shadow should render below feet without clipping (hits={shadow_hits})");
}

#[test]
fn diagnostics_catches_npr3d_turntable_and_missing_env_tint() {
    let mut proj = AnimationProject {
        title: "Npr3dLint".into(),
        width: 320,
        height: 180,
        fps: 24,
        total_frames: 12,
        background_rgba: [20, 20, 24, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: Camera2D::centered(320, 180),
        tracks: vec![],
        markers: vec![],
        transitions: vec![],
        post_process: PostProcess::default(),
        post_process_keyframes: vec![],
        variables: Default::default(),
    };
    proj.upsert_track(Track {
        id: "bg".into(),
        name: "BG".into(),
        z_index: 0,
        content: TrackKind::BitmapRgba {
            width: 320,
            height: 180,
            rgba_b64: String::new(),
            file_path: None,
            source_layer_id: None,
        },
        ..Track::default()
    });
    proj.upsert_track(Track {
        id: "vrm".into(),
        name: "VRM".into(),
        z_index: 10,
        content: TrackKind::Npr3DClip {
            spec: yanshi_animation::Npr3DClipSpec {
                canvas_w: 320,
                canvas_h: 180,
                action_preset: "turntable_360".into(),
                env_tint: None,
                ..yanshi_animation::Npr3DClipSpec::default()
            },
        },
        ..Track::default()
    });
    let diag = yanshi_animation::audit_project_diagnostics(&proj);
    assert!(diag.layout_warnings.iter().any(|w| w.contains("turntable_360")));
    assert!(diag.layout_warnings.iter().any(|w| w.contains("env_tint")));
}


#[test]
fn cross_genre_builders_speech_bubble_lipsync_ink_curve_and_diagnostics() {
    use yanshi_animation::{
        audit_project_diagnostics, AnimTrack, AnimationEngine, AnimationProject, BoneDef,
        GaugeKind, InkStrokeClip, LipSyncTrackBuilder, Rig2D, SpeechBubbleBuilder,
        SpeechBubbleStyle, SpringBoneConfig, Track, VectorShape,
    };

    // 1. SpeechBubbleBuilder + LipSyncTrackBuilder + InkStrokeClip::quadratic_brush_curve + ProceduralGauge theme
    let mut tracks = vec![
        Track::procedural_gauge(
            "g1",
            1,
            320,
            180,
            GaugeKind::Oscilloscope,
            20.0,
            20.0,
            140.0,
            80.0,
            AnimTrack::constant(0.6),
        )
        .with_gauge_colors([56, 240, 255, 255], [255, 72, 184, 255], [10, 14, 26, 255], [56, 230, 255, 255]),
        LipSyncTrackBuilder::new(320, 180)
            .slot_shapes("closed", vec![VectorShape::Circle { cx: 60.0, cy: 90.0, radius: 4.0, fill: [30, 30, 30, 255], stroke: None, stroke_width: 0.0 }])
            .slot_shapes("open", vec![VectorShape::Circle { cx: 60.0, cy: 90.0, radius: 10.0, fill: [200, 50, 50, 255], stroke: None, stroke_width: 0.0 }])
            .idle_slot("closed")
            .speak_span(2, 12, &["open"], 2)
            .build("lip", "lip", 5),
        Track::ink_physics(
            "ink",
            6,
            320,
            180,
            vec![InkStrokeClip::quadratic_brush_curve(
                0,
                6,
                [40.0, 140.0],
                [160.0, 110.0],
                [280.0, 140.0],
                12,
                8.0,
                "maobi-yanghao-wash",
            )],
        ),
    ];
    tracks.extend(
        SpeechBubbleBuilder::new(320, 180, "Hello!", 120.0, 20.0, 160.0, 60.0)
            .style(SpeechBubbleStyle::CyberHud)
            .tail_at(90.0, 95.0)
            .range(0, 15)
            .pop_in(4)
            .build_tracks("b1", 10),
    );
    let proj = AnimationProject::new("cross_genre_ok", 320, 180, 24, 16).with_tracks(tracks);
    let diag = audit_project_diagnostics(&proj);
    assert!(diag.layout_warnings.is_empty(), "unexpected warnings: {:?}", diag.layout_warnings);

    let mut eng = AnimationEngine::new(proj);
    let f0 = eng.render_frame(0);
    let f6 = eng.render_frame(6);
    assert_ne!(f0, f6, "cross-genre builders should animate across frames");

    // 2. Diagnostics catch invalid WaterReflection horizon_y, dangling Rig2D parent, and dangling SlotSwitch cue
    let bad_rig = Rig2D::new()
        .with_bone(BoneDef::new("child", Some("missing_parent"), 0.0, 0.0, 20.0, AnimTrack::constant(0.0))
            .with_spring(SpringBoneConfig::soft_sway(5.0, 1.0, 1)));
    let bad_proj = AnimationProject::new("cross_genre_bad", 320, 180, 24, 12).with_tracks(vec![
        Track::water_reflection("bad_water", 1, 320, 180, 260.0, 0.7),
        Track {
            id: "bad_rig".into(),
            name: "bad_rig".into(),
            z_index: 2,
            content: yanshi_animation::TrackKind::Rigged { canvas_w: 320, canvas_h: 180, rig: bad_rig },
            ..Default::default()
        },
        LipSyncTrackBuilder::new(320, 180)
            .slot_shapes("closed", vec![])
            .cue(3, "nonexistent_mouth")
            .build("bad_lip", "bad_lip", 3),
    ]);
    let bad_diag = audit_project_diagnostics(&bad_proj);
    assert!(bad_diag.layout_warnings.iter().any(|w| w.contains("bad_water")), "{:?}", bad_diag.layout_warnings);
    assert!(bad_diag.layout_warnings.iter().any(|w| w.contains("missing_parent")), "{:?}", bad_diag.layout_warnings);
    assert!(bad_diag.layout_warnings.iter().any(|w| w.contains("nonexistent_mouth")), "{:?}", bad_diag.layout_warnings);
}


#[test]
fn vector_morph_biped_rig_cel_fx_and_motion_path_diagnostics() {
    use yanshi_animation::{
        audit_project_diagnostics, build_stylized_biped_rig, morph_circle, morph_star,
        AnimationEngine, AnimationProject, BipedPalette, CelFxKind, GaitStyle, MotionPath,
        RevealKind, RevealMask, Track, TrackKind, VectorMorphBuilder,
    };

    let mut morph = VectorMorphBuilder::new(320, 180)
        .keyframe(0.0, morph_circle(160.0, 90.0, 40.0, 16), [80, 200, 255, 255], None, 0.0)
        .keyframe(10.0, morph_star(160.0, 90.0, 50.0, 22.0, 6), [255, 200, 80, 255], None, 0.0)
        .build("m1", "m1", 2);
    morph.reveal_mask = Some(RevealMask::wipe(RevealKind::WipeRight, 0.0, 8.0, 8.0));

    let rig = build_stylized_biped_rig(120.0, 165.0, 0.55, GaitStyle::CartoonRun, 14.0, BipedPalette::default());
    let proj = AnimationProject::new("morph_biped_ok", 320, 180, 24, 14).with_tracks(vec![
        morph,
        Track {
            id: "runner".into(),
            name: "runner".into(),
            z_index: 5,
            content: TrackKind::Rigged { canvas_w: 320, canvas_h: 180, rig },
            ..Default::default()
        },
        Track::cel_fx("dust", 6, 320, 180, CelFxKind::CelSmoke, 2, 10, [0.4, 0.8], 0.5),
    ]);
    let diag = audit_project_diagnostics(&proj);
    assert!(diag.layout_warnings.is_empty(), "unexpected warnings: {:?}", diag.layout_warnings);

    let mut eng = AnimationEngine::new(proj);
    assert_ne!(eng.render_frame(0), eng.render_frame(7));

    // Diagnostics catch invalid VectorMorph (< 2 keyframes) & invalid MotionPath (end <= start)
    let mut bad_track = VectorMorphBuilder::new(320, 180)
        .keyframe(0.0, vec![[10.0, 10.0], [20.0, 20.0]], [255, 255, 255, 255], None, 0.0)
        .build("bad_morph", "bad_morph", 1);
    bad_track.motion_path = Some(MotionPath {
        points: vec![[0.0, 0.0]],
        start_frame: 10.0,
        end_frame: 5.0,
        easing: yanshi_animation::Easing::Linear,
        auto_orient: false,
        orient_offset_deg: 0.0,
        loop_path: false,
    });
    let bad_proj = AnimationProject::new("morph_bad", 320, 180, 24, 12).with_tracks(vec![bad_track]);
    let bad_diag = audit_project_diagnostics(&bad_proj);
    assert!(bad_diag.layout_warnings.iter().any(|w| w.contains("bad_morph") && w.contains("关键帧少于 2")), "{:?}", bad_diag.layout_warnings);
    assert!(bad_diag.layout_warnings.iter().any(|w| w.contains("MotionPath")), "{:?}", bad_diag.layout_warnings);
}

#[test]
fn test_commercial_cutout_dqs_mesh_comic_panel_and_gradient_typography() {
    use yanshi_animation::{
        extract_clean_cutout, load_image_rgba, AnimationEngine, AnimationProject,
        ComicPanelBuilder, GradientStop, Rig2D, SubtitleTrackBuilder, TextAlign, TextStaggerMode,
        TextTrackBuilder, Track, TrackKind, VectorShape,
    };

    // 1. Verify extract_clean_cutout: white-bg sprite -> trimmed transparent PNG with opaque interior
    let tmp_dir = std::env::temp_dir().join("yanshi_test_commercial_cutout");
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let raw_path = tmp_dir.join("raw_sprite.png");
    let out_path = tmp_dir.join("clean_sprite.png");
    let (rw, rh) = (96u32, 96u32);
    let mut raw = vec![255u8; (rw * rh * 4) as usize]; // pure white background
    for y in 24..72 {
        for x in 32..64 {
            let idx = ((y * rw + x) * 4) as usize;
            raw[idx] = 40;
            raw[idx + 1] = 175;
            raw[idx + 2] = 140;
            raw[idx + 3] = 255;
        }
    }
    std::fs::write(&raw_path, yanshi_render::png::encode_png(rw, rh, &raw).unwrap()).unwrap();

    let (cw, ch, saved_path) = extract_clean_cutout(
        &raw_path,
        &out_path,
        240,
        false,
        4,
        64,
        None,
        0.0,
    )
    .expect("extract_clean_cutout should succeed");
    assert!(cw > 0 && ch > 0 && ch <= 64 + 8, "trimmed+padded height out of bounds: {cw}x{ch}");
    let loaded = load_image_rgba(&saved_path).expect("load clean png");
    assert_eq!((loaded.width, loaded.height), (cw, ch));
    assert_eq!(loaded.pixels[3], 0, "corner pixel must be fully transparent");
    let center_idx = (((loaded.height / 2) * loaded.width + (loaded.width / 2)) * 4) as usize;
    assert_eq!(loaded.pixels[center_idx + 3], 255, "subject center must remain opaque");

    // 2. Verify Rig2D::textured_mesh_sway renders and deforms across frames
    let rig = Rig2D::textured_mesh_sway(&saved_path, 120.0, 40.0, 64.0, 96.0, 24, 4.0, 6.0);
    assert_eq!(rig.bones.len(), 3, "textured_mesh_sway should build 3-bone hierarchy");
    let rig_proj = AnimationProject::new("dqs_mesh_test", 320, 180, 24, 24)
        .with_background([12, 16, 28, 255])
        .with_tracks(vec![Track {
            id: "sway_rig".into(),
            name: "sway_rig".into(),
            z_index: 5,
            content: TrackKind::Rigged {
                canvas_w: 320,
                canvas_h: 180,
                rig,
            },
            ..Default::default()
        }]);
    let mut rig_eng = AnimationEngine::new(rig_proj);
    let rf0 = rig_eng.render_frame(0);
    let rf12 = rig_eng.render_frame(12);
    assert_ne!(rf0, rf12, "DQS textured_mesh_sway should visibly deform across frames");

    // 3. Verify ComicPanelBuilder + TextTrackBuilder (fill_gradient/outer_stroke/skew_x) + SubtitleTrackBuilder::bottom_margin
    let content_track = Track {
        id: "panel_fill".into(),
        name: "panel_fill".into(),
        z_index: 4,
        content: TrackKind::StaticShapes {
            canvas_w: 320,
            canvas_h: 180,
            shapes: vec![VectorShape::RoundedRect {
                x: 0.0,
                y: 0.0,
                w: 320.0,
                h: 180.0,
                rx: 0.0,
                fill: [220, 60, 140, 255],
                stroke: None,
                stroke_width: 0.0,
            }],
        },
        ..Default::default()
    };
    let mut tracks = ComicPanelBuilder::new(
        320,
        180,
        vec![[40.0, 20.0], [180.0, 20.0], [150.0, 160.0], [40.0, 160.0]],
    )
    .border([52, 236, 255, 255], 4.0)
    .outer_glow([42, 224, 255, 200], 6.0, 0.8)
    .wrap_track("left_panel", content_track, 8);
    assert_eq!(tracks.len(), 3, "ComicPanelBuilder should emit matte + content + border tracks");

    tracks.push(
        TextTrackBuilder::new(320, 180, "NEON", 160.0, 72.0)
            .font_size(42.0)
            .fill_gradient(
                vec![
                    GradientStop { pos: 0.0, color: [80, 240, 255, 255] },
                    GradientStop { pos: 1.0, color: [255, 80, 190, 255] },
                ],
                90.0,
            )
            .stroke([10, 12, 24, 255], 4.0)
            .outer_stroke([56, 236, 255, 180], 7.0)
            .skew_x(-8.0)
            .align(TextAlign::Center)
            .stagger(TextStaggerMode::PopScale, 0, 1.0)
            .build("grad_title", "grad_title", 14),
    );
    tracks.push(
        SubtitleTrackBuilder::new(320, 180)
            .add_line(0.0, 1.0, "商业级字幕安全边距", Some("Letterbox Safe"))
            .font_size(16.0, 10.0)
            .bottom_margin(36.0)
            .build("safe_sub", "safe_sub", 18),
    );

    let panel_proj = AnimationProject::new("comic_panel_test", 320, 180, 24, 12)
        .with_background([8, 10, 18, 255])
        .with_tracks(tracks);
    let mut panel_eng = AnimationEngine::new(panel_proj);
    let pf = panel_eng.render_frame(6);
    // Inside panel polygon (x=100, y=90) should reflect magenta fill, outside right (x=300, y=90) should remain dark bg
    let inside_r = pf[((90 * 320 + 100) * 4) as usize];
    let outside_r = pf[((90 * 320 + 300) * 4) as usize];
    assert!(inside_r > 120, "inside comic panel should render clipped fill (r={inside_r})");
    assert!(outside_r < 30, "outside comic panel must be clipped to dark bg (r={outside_r})");
}

#[test]
fn test_live2d_expression_mesh_editorial_fonts_and_vermilion_seal() {
    use yanshi_animation::{
        AnimationEngine, AnimationProject, Rig2D, SubtitleTrackBuilder, TextAlign,
        TextTrackBuilder, Track, TrackKind,
    };

    let tmp_dir = std::env::temp_dir().join("yanshi_test_live2d_expr");
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let (w, h) = (48u32, 64u32);
    let make_png = |name: &str, rgba: [u8; 4]| -> String {
        let mut buf = vec![0u8; (w * h * 4) as usize];
        for px in buf.chunks_exact_mut(4) {
            px.copy_from_slice(&rgba);
        }
        let path = tmp_dir.join(name);
        std::fs::write(&path, yanshi_render::png::encode_png(w, h, &buf).unwrap()).unwrap();
        path.to_string_lossy().into_owned()
    };
    let base = make_png("base.png", [40, 80, 160, 255]);
    let blink = make_png("blink.png", [210, 90, 90, 255]);
    let speak = make_png("speak.png", [80, 190, 110, 255]);

    let rig = Rig2D::live2d_expression_mesh(
        &base,
        &blink,
        &speak,
        80.0,
        30.0,
        48.0,
        64.0,
        24,
        &[6],
        &[(12, 18)],
        1.5,
        2.0,
    );
    let mut tracks = vec![Track {
        id: "live2d_rig".into(),
        name: "live2d_rig".into(),
        z_index: 4,
        content: TrackKind::Rigged {
            canvas_w: 240,
            canvas_h: 135,
            rig,
        },
        ..Default::default()
    }];
    tracks.push(
        TextTrackBuilder::new(240, 135, "青绿江山", 180.0, 20.0)
            .font_size(24.0)
            .font_family("serif")
            .align(TextAlign::Center)
            .build("serif_title", "serif_title", 10),
    );
    tracks.extend(Track::vermilion_seal_tracks("seal", 12, 240, 135, 190.0, 70.0, 28.0, "印", 0));
    tracks.push(
        SubtitleTrackBuilder::new(240, 135)
            .add_line(0.0, 1.0, "商业级字体管线", Some("Editorial Typography"))
            .font_size(14.0, 10.0)
            .font_family("serif")
            .bottom_margin(12.0)
            .build("sub_serif", "sub_serif", 16),
    );

    let proj = AnimationProject::new("live2d_seal_test", 240, 135, 24, 24)
        .with_background([12, 14, 20, 255])
        .with_tracks(tracks);
    let mut eng = AnimationEngine::new(proj);
    let f0 = eng.render_frame(0);   // base blue
    let f6 = eng.render_frame(6);   // blink red
    let f13 = eng.render_frame(13); // speak green
    assert_ne!(f0, f6, "blink frame should swap expression texture");
    assert_ne!(f6, f13, "speak frame should swap expression texture");
    assert_ne!(f0, f13, "base and speak frames should differ");
}

#[test]
fn test_luma_gated_light_sweep_and_screen_space_camera_lock() {
    use yanshi_animation::text_and_fx::apply_light_sweep_in_place;
    use yanshi_animation::{
        AnimTrack, AnimationEngine, AnimationProject, Camera2D, LightSweep, SubtitleTrackBuilder,
        TextAlign, TextTrackBuilder,
    };

    // 1. Verify LightSweep::luma_threshold protects dark studio backgrounds while sweeping lit highlights
    let (w, h) = (120u32, 80u32);
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let off = ((y * w + x) * 4) as usize;
            if x < w / 2 {
                // Dark obsidian studio background (opaque alpha=255, low luma ~0.04)
                buf[off..off + 4].copy_from_slice(&[10, 10, 12, 255]);
            } else {
                // Lit metallic bezel highlight (luma ~0.75)
                buf[off..off + 4].copy_from_slice(&[190, 185, 178, 255]);
            }
        }
    }
    let sweep = LightSweep {
        angle_deg: 0.0,
        width_px: 160.0,
        color: [255, 240, 200, 255],
        intensity: 1.0,
        start_frame: 0.0,
        end_frame: 20.0,
        repeat: false,
        luma_threshold: 0.22,
    };
    apply_light_sweep_in_place(&mut buf, w, h, &sweep, 10.0);
    let dark_px = buf[((40 * w + 20) * 4) as usize];
    let bright_px = buf[((40 * w + 90) * 4) as usize];
    assert_eq!(dark_px, 10, "dark studio background below luma_threshold must remain untouched");
    assert!(bright_px > 210, "lit metallic highlight above luma_threshold should receive sweep (got {bright_px})");

    // 2. Verify Track::screen_space locks text & subtitles against dramatic Camera2D zoom/pan
    let build_proj = |zoom: f32, cam_x: f32| {
        let mut proj = AnimationProject::new("screen_space_test", 240, 135, 24, 12)
            .with_background([12, 14, 20, 255])
            .with_tracks(vec![
                TextTrackBuilder::new(240, 135, "HUD", 120.0, 20.0)
                    .font_size(24.0)
                    .align(TextAlign::Center)
                    .screen_space(true)
                    .build("hud_text", "hud_text", 10),
                SubtitleTrackBuilder::new(240, 135)
                    .add_line(0.0, 1.0, "锁屏字幕", None)
                    .font_size(16.0, 10.0)
                    .bg_box(None)
                    .bottom_margin(14.0)
                    .build("hud_sub", "hud_sub", 12),
            ]);
        let mut cam = Camera2D::centered(240, 135);
        cam.zoom = AnimTrack::constant(zoom);
        cam.x = AnimTrack::constant(cam_x);
        proj.camera = cam;
        proj
    };
    let mut eng_a = AnimationEngine::new(build_proj(1.0, 120.0));
    let mut eng_b = AnimationEngine::new(build_proj(2.4, 260.0));
    assert_eq!(
        eng_a.render_frame(4),
        eng_b.render_frame(4),
        "screen_space tracks must be 100% invariant to Camera2D zoom and pan"
    );
}

#[test]
fn ink_wash_unmixing_swimming_tail_rig_and_guqin_water_foley_work() {
    use yanshi_animation::{
        extract_ink_wash_layer, load_image_rgba, render_foley_wav, FoleyCue, FoleyKind, Rig2D,
    };

    // 1. Verify extract_ink_wash_layer preserves soft pale-grey wash & vibrant vermilion on white paper
    let tmp = std::env::temp_dir().join("yanshi_ink_wash_test");
    let _ = std::fs::create_dir_all(&tmp);
    let raw_path = tmp.join("ink_raw.png");
    let out_path = tmp.join("ink_unmixed.png");
    let w = 64u32;
    let h = 40u32;
    let mut img = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            // Warm white Xuan paper background
            let px = if (16..28).contains(&x) && (14..26).contains(&y) {
                // Dark sumi ink core
                [24u8, 24, 24, 255]
            } else if (28..40).contains(&x) && (14..26).contains(&y) {
                // Soft pale-grey ink wash
                [175u8, 173, 168, 255]
            } else if (40..50).contains(&x) && (14..26).contains(&y) {
                // Luminous vermilion mineral pigment
                [235u8, 72, 42, 255]
            } else {
                [248u8, 244, 236, 255]
            };
            img[i..i + 4].copy_from_slice(&px);
        }
    }
    let png = yanshi_render::png::encode_png(w, h, &img).expect("encode raw ink");
    std::fs::write(&raw_path, png).expect("write raw ink");

    let (ow, oh, saved) =
        extract_ink_wash_layer(&raw_path, &out_path, 0.05, 4, 128, false).expect("extract ink wash");
    assert!(ow > 20 && oh > 10);
    let unmixed = load_image_rgba(&saved).expect("reload unmixed png");
    // Corner padding must be 100% transparent
    assert_eq!(unmixed.pixels[3], 0, "paper corner must be transparent");
    // Must contain translucent wash pixels (20 < alpha < 220) AND opaque core/vermilion pixels
    let translucent_cnt = unmixed
        .pixels
        .chunks_exact(4)
        .filter(|p| p[3] > 20 && p[3] < 220)
        .count();
    let vermilion_cnt = unmixed
        .pixels
        .chunks_exact(4)
        .filter(|p| p[3] > 180 && p[0] > 180 && p[2] < 80)
        .count();
    assert!(
        translucent_cnt > 40,
        "soft pale ink wash must retain continuous alpha feathering (got {translucent_cnt})"
    );
    assert!(
        vermilion_cnt > 40,
        "vermilion mineral pigment must preserve R>>B saturation with high alpha (got {vermilion_cnt})"
    );

    // 2. Verify Rig2D::swimming_tail_rig bends tail organically across frames
    let rig = Rig2D::swimming_tail_rig(&saved, 10.0, 20.0, ow as f32, oh as f32, 48, true, 24.0, 2.5, 0.0);
    let bind = rig.evaluate_bind_pose();
    assert!(bind.contains_key("swim_head"));
    assert!(bind.contains_key("swim_mid"));
    assert!(bind.contains_key("swim_tail"));
    let f0 = rig.evaluate(0.0);
    let f6 = rig.evaluate(6.0);
    assert!(
        (f0["swim_tail"].world_angle_deg - f6["swim_tail"].world_angle_deg).abs() > 5.0,
        "swimming_tail_rig must visibly undulate tail angle across frames"
    );

    // 3. Verify GuqinPluck & WaterRipple foley synthesis
    let wav_path = tmp.join("guqin_water.wav");
    let cues = vec![
        FoleyCue::new(FoleyKind::GuqinPluck, 0.0).pitch(1.0).gain(0.6),
        FoleyCue::new(FoleyKind::WaterRipple, 0.3).pitch(1.1).gain(0.5),
    ];
    let clip = render_foley_wav(&cues, 1.2, &wav_path).expect("render guqin & water wav");
    assert_eq!(clip.path, wav_path.to_string_lossy());
    let bytes = std::fs::read(&wav_path).expect("read wav");
    assert!(bytes.len() > 44 + 44100 * 4);
}

#[test]
fn flowing_ribbon_rig_water_reflection_ratio_guard_and_pipa_jade_foley_work() {
    use yanshi_animation::{
        render_foley_wav, FoleyCue, FoleyKind, Rig2D, Track, TrackKind,
    };

    // 1. Track::water_reflection normalizes ratio horizon_y in (0, 1] into pixels and clamps strength
    let wr = Track::water_reflection("wr_ratio", 5, 1280, 720, 0.78, 3.2);
    match wr.content {
        TrackKind::WaterReflection {
            horizon_y,
            reflection_strength,
            ..
        } => {
            assert!((horizon_y - 561.6).abs() < 0.5, "expected pixel horizon_y ~561.6, got {horizon_y}");
            assert!((reflection_strength - 1.0).abs() < 1e-5, "expected clamped strength 1.0, got {reflection_strength}");
        }
        _ => panic!("expected WaterReflection track"),
    }

    // 2. Rig2D::flowing_ribbon_rig builds 4-bone chain with traveling wave & aerial hover
    let rig = Rig2D::flowing_ribbon_rig("dummy.png", 100.0, 120.0, 520.0, 280.0, 72, true, 16.0, 14.0, 2.0, 0.0);
    let bind = rig.evaluate_bind_pose();
    assert_eq!(bind.len(), 4);
    let tip_angles: Vec<f32> = (0..36).step_by(3).map(|f| rig.evaluate(f as f32)["ribbon_tip"].world_angle_deg).collect();
    let min_a = tip_angles.iter().copied().fold(f32::INFINITY, f32::min);
    let max_a = tip_angles.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    assert!(
        (max_a - min_a) > 10.0,
        "flowing_ribbon_rig must billow ribbon_tip across frames (span={})",
        max_a - min_a
    );

    // 3. PipaPluck & JadeChime synthesize valid stereo WAV
    let wav = std::env::temp_dir().join("yanshi_pipa_jade_test.wav");
    let cues = vec![
        FoleyCue::new(FoleyKind::PipaPluck, 0.0).pitch(1.0).gain(0.65),
        FoleyCue::new(FoleyKind::JadeChime, 0.25).pitch(1.125).gain(0.55),
    ];
    let clip = render_foley_wav(&cues, 1.2, &wav).expect("render pipa + jade wav");
    assert_eq!(clip.path, wav.to_string_lossy());
    assert!(std::fs::read(&wav).unwrap().len() > 44 + 44100 * 4);
}

#[test]
fn cutout_options_backlit_translucency_and_opera_percussion_foley_work() {
    use yanshi_animation::{
        extract_clean_cutout_opts, load_image_rgba, render_foley_wav, CutoutOptions, FoleyCue,
        FoleyKind,
    };

    let tmp = std::env::temp_dir().join("yanshi_cutout_opts_test");
    let _ = std::fs::create_dir_all(&tmp);
    let raw = tmp.join("puppet_raw.png");
    let out = tmp.join("puppet_out.png");
    let w = 48u32;
    let h = 48u32;
    let mut buf = vec![255u8; (w * h * 4) as usize];
    for y in 10..38 {
        for x in 10..38 {
            let i = ((y * w + x) * 4) as usize;
            // Bright amber-gold stained leather on left, dark outline on right
            if x < 24 {
                buf[i..i + 4].copy_from_slice(&[235, 175, 48, 255]);
            } else {
                buf[i..i + 4].copy_from_slice(&[20, 18, 16, 255]);
            }
        }
    }
    std::fs::write(&raw, yanshi_render::png::encode_png(w, h, &buf).unwrap()).unwrap();

    let opts = CutoutOptions::new()
        .white_threshold(240)
        .pad_px(4)
        .max_height(40)
        .flip_horizontal(true)
        .backlit_translucent(0.30);
    let (ow, oh, saved) = extract_clean_cutout_opts(&raw, &out, &opts).expect("extract cutout opts");
    assert!(ow >= 28 && oh >= 28);
    let res = load_image_rgba(&saved).unwrap();
    // Flipped horizontally: dark ink is now on the left, translucent amber-gold on the right
    let left_mid = ((oh / 2) * ow + (ow / 4)) as usize * 4;
    let right_mid = ((oh / 2) * ow + (ow * 3 / 4)) as usize * 4;
    assert!(res.pixels[left_mid] < 40 && res.pixels[left_mid + 3] >= 245, "dark outline must stay opaque after backlit_translucent");
    assert!(res.pixels[right_mid] > 180 && res.pixels[right_mid + 3] < 235 && res.pixels[right_mid + 3] > 140, "bright stained leather should become backlit-translucent");

    let wav = tmp.join("opera_perc.wav");
    let cues = vec![
        FoleyCue::new(FoleyKind::ClapperWood, 0.0).gain(0.7),
        FoleyCue::new(FoleyKind::PekingGong, 0.15).pitch(1.0).gain(0.75),
    ];
    let clip = render_foley_wav(&cues, 1.5, &wav).expect("render opera percussion");
    assert_eq!(clip.path, wav.to_string_lossy());
    assert!(std::fs::read(&wav).unwrap().len() > 44 + 44100 * 4);
}

#[test]
fn svg_import_groups_and_gradient_polygon_render_animated_frames() {
    use yanshi_animation::{
        import_svg_as_tracks, AnimTrack, AnimationProject, Easing, Keyframe,
    };

    let svg = r##"
    <svg viewBox="0 0 320 180">
      <defs>
        <linearGradient id="skyGrad" x1="0%" y1="0%" x2="0%" y2="100%">
          <stop offset="0%" stop-color="#182848"/>
          <stop offset="100%" stop-color="#e89a64"/>
        </linearGradient>
        <radialGradient id="moonGrad" cx="50%" cy="50%" r="50%">
          <stop offset="0%" stop-color="#fff8dc"/>
          <stop offset="100%" stop-color="#f2c464" stop-opacity="0.2"/>
        </radialGradient>
      </defs>
      <g id="bg">
        <rect x="0" y="0" width="320" height="180" fill="url(#skyGrad)"/>
        <circle cx="240" cy="54" r="28" fill="url(#moonGrad)"/>
        <path id="offscreen_neg" d="M -80 -80 L -20 -80 L -20 -20 L -80 -20 Z" fill="url(#moonGrad)"/>
      </g>
      <g id="crane" transform="translate(80, 70)">
        <path d="M -25 0 C -8 -24, 14 -24, 30 0 Q 6 12, -25 0 Z" fill="#faf6ee" stroke="#2a2420" stroke-width="2"/>
      </g>
    </svg>
    "##;

    let mut tracks = import_svg_as_tracks(svg, 320, 180, 0).expect("import svg");
    // Animate the SVG <g id="crane"> group directly!
    let crane = tracks.iter_mut().find(|t| t.id == "crane").expect("crane group");
    let tf0 = crane.transform.default_value;
    let mut tf1 = tf0;
    tf1.tx += 90.0;
    tf1.rot_deg = -14.0;
    crane.transform = AnimTrack {
        extrapolation: Default::default(),
        default_value: tf0,
        keyframes: vec![
            Keyframe::new(0.0, tf0, Easing::Linear),
            Keyframe::new(10.0, tf1, Easing::Linear),
        ],
    };

    let proj = AnimationProject::new("svg_test", 320, 180, 24, 12).with_tracks(tracks);
    let mut comp = yanshi_animation::AnimationEngine::new(proj);
    let f0 = comp.render_frame(0);
    let f10 = comp.render_frame(10);
    // Top sky pixel should be deep navy, bottom warm amber (linear gradient worked!)
    let top_px = ((5 * 320 + 20) * 4) as usize;
    let bot_px = ((170 * 320 + 20) * 4) as usize;
    assert!(f0[top_px + 2] > f0[top_px], "sky top should be cool blue");
    assert!(f0[bot_px] > f0[bot_px + 2], "sky bottom should be warm amber");
    // Crane moved between frame 0 and frame 10 via SVG Group hierarchy!
    let diff: usize = f0.iter().zip(f10.iter()).filter(|(a, b)| a != b).count();
    assert!(diff > 500, "animated SVG group must produce visibly moving pixels, diff={diff}");
}


#[test]
fn native_paint_morph_easing_and_gobo_styled_work() {
    use yanshi_animation::{
        audit_project_diagnostics, morph_droplet, morph_flying_bird, morph_full_moon,
        morph_lotus_petal, morph_seed, AnimationEngine, AnimationProject, BlendMode, Easing,
        GoboPattern, NativePaintCanvas, Track, VectorMorphBuilder,
    };

    // 1. Built-in organic morph shape helpers all produce valid 48-point closed contours
    for pts in [
        morph_droplet(160.0, 90.0, 40.0),
        morph_seed(160.0, 90.0, 32.0, 46.0),
        morph_lotus_petal(160.0, 90.0, 34.0, 48.0),
        morph_flying_bird(160.0, 90.0, 44.0, 0.5),
        morph_full_moon(160.0, 90.0, 38.0),
    ] {
        assert_eq!(pts.len(), 48);
    }

    // 2. NativePaintCanvas renders a non-empty painted background layer
    let tmp_png = std::env::temp_dir().join("yanshi_test_native_paint_layer.png");
    let mut canvas = NativePaintCanvas::new(320, 180);
    canvas
        .fill_vertical_gradient([244, 238, 224, 255], [220, 212, 196, 255])
        .paint_watercolor_wash(
            &[[30.0, 140.0, 0.7], [160.0, 75.0, 1.0], [290.0, 130.0, 0.6]],
            [52, 78, 92],
            44.0,
            0.55,
            7,
        )
        .paint_ink_stroke(
            &[[40.0, 145.0, 0.3], [160.0, 62.0, 0.95], [275.0, 118.0, 0.25]],
            [20, 24, 30],
            12.0,
            0.9,
            0.68,
            19,
        );
    let bg_track = canvas
        .to_bitmap_track("native_bg", 0, &tmp_png, BlendMode::SrcOver, 1.0)
        .expect("native paint track");

    // 3. VectorMorph with EaseInOutCubic produces different mid-interpolation pixels than Linear
    let mut proj_lin = AnimationProject::new("morph_lin", 320, 180, 24, 24);
    proj_lin.tracks.push(bg_track.clone());
    proj_lin.tracks.push(
        VectorMorphBuilder::new(320, 180)
            .keyframe_eased(0.0, morph_droplet(100.0, 90.0, 36.0), [30, 60, 90, 255], None, 0.0, Easing::Linear)
            .keyframe_eased(20.0, morph_full_moon(220.0, 90.0, 36.0), [240, 210, 120, 255], None, 0.0, Easing::Linear)
            .build("morph", "Morph", 10),
    );
    proj_lin.tracks.push(Track::gobo_shadow_styled(
        "gobo",
        20,
        320,
        180,
        GoboPattern::TreeCanopy,
        -22.0,
        64.0,
        0.28,
        8.0,
        [28, 36, 42, 255],
    ));

    let mut proj_eased = AnimationProject::new("morph_eased", 320, 180, 24, 24);
    proj_eased.tracks.push(bg_track);
    proj_eased.tracks.push(
        VectorMorphBuilder::new(320, 180)
            .keyframe_eased(0.0, morph_droplet(100.0, 90.0, 36.0), [30, 60, 90, 255], None, 0.0, Easing::EaseInOutCubic)
            .keyframe_eased(20.0, morph_full_moon(220.0, 90.0, 36.0), [240, 210, 120, 255], None, 0.0, Easing::EaseInOutCubic)
            .build("morph", "Morph", 10),
    );
    proj_eased.tracks.push(Track::gobo_shadow_styled(
        "gobo",
        20,
        320,
        180,
        GoboPattern::TreeCanopy,
        -22.0,
        64.0,
        0.28,
        8.0,
        [28, 36, 42, 255],
    ));

    // At frame 4 (u=0.2), EaseInOutCubic(0.2)=0.032 vs Linear(0.2)=0.200 -> pixels must differ
    let mut eng_lin = AnimationEngine::new(proj_lin);
    let f_lin = eng_lin.render_frame(4);
    let diag = audit_project_diagnostics(&proj_eased);
    let mut eng_eased = AnimationEngine::new(proj_eased);
    let f_eased = eng_eased.render_frame(4);
    let diff_bytes = f_lin.iter().zip(f_eased.iter()).filter(|(a, b)| a != b).count();
    assert!(diff_bytes > 500, "eased morph should differ from linear morph at u=0.2 (diff={diff_bytes})");

    // 4. Diagnostics honestly report GoboShadow in heavy_tracks
    assert!(
        diag.heavy_tracks.iter().any(|s| s.contains("gobo_shadow")),
        "expected gobo_shadow in heavy_tracks, got {:?}",
        diag.heavy_tracks
    );
    let _ = std::fs::remove_file(&tmp_png);
}

#[test]
fn bone_seam_lock_auto_foley_and_visual_collision_audit_work() {
    use yanshi_animation::{
        audit_project_diagnostics, audit_project_visual_collisions, AnimationEngine,
        AnimationProject, AnimTrack, BoneDef, Easing, FoleyKind, Keyframe, Rig2D, ShotClip,
        ShotSequence, Track, TrackKind, TransitionKind, VectorShape,
    };

    // 1. Cross-layer Rig2D bone Seam-Lock (parent_id = "hero_rig::arm")
    let arm_rot = AnimTrack::from_keyframes(
        0.0,
        vec![
            Keyframe { frame: 0.0, value: 0.0, easing: Easing::Linear },
            Keyframe { frame: 10.0, value: 90.0, easing: Easing::Linear },
        ],
    );
    let rig = Rig2D::new().with_bone(BoneDef::new("arm", None, 60.0, 60.0, 40.0, arm_rot));
    let mut proj = AnimationProject::new("seam_lock_test", 160, 160, 24, 12);
    proj.tracks.push(Track {
        id: "hero_rig".into(),
        name: "hero_rig".into(),
        z_index: 10,
        content: TrackKind::Rigged { canvas_w: 160, canvas_h: 160, rig },
        ..Default::default()
    });
    proj.tracks.push(
        Track {
            id: "tassel".into(),
            name: "tassel".into(),
            z_index: 20,
            content: TrackKind::StaticShapes {
                canvas_w: 160,
                canvas_h: 160,
                shapes: vec![VectorShape::Circle {
                    cx: 30.0,
                    cy: 20.0,
                    radius: 8.0,
                    fill: [220, 40, 40, 255],
                    stroke: None,
                    stroke_width: 0.0,
                }],
            },
            ..Default::default()
        }
        .attach_to_bone("hero_rig", "arm"),
    );

    let diag_ok = audit_project_diagnostics(&proj);
    assert!(diag_ok.layout_warnings.is_empty(), "valid bone lock should have 0 warnings: {:?}", diag_ok.layout_warnings);

    let mut eng = AnimationEngine::new(proj.clone());
    let f0 = eng.render_frame(0);
    let f10 = eng.render_frame(10);
    assert_ne!(f0, f10, "bone-locked child track must move with rotating Rig2D bone");

    // Misspelled bone ID must be caught by audit_project_diagnostics
    let mut bad_proj = proj.clone();
    bad_proj.tracks[1].parent_id = Some("hero_rig::nonexistent_bone".into());
    let diag_bad = audit_project_diagnostics(&bad_proj);
    assert!(
        diag_bad.layout_warnings.iter().any(|w| w.contains("nonexistent_bone")),
        "expected missing bone warning, got: {:?}",
        diag_bad.layout_warnings
    );

    // 2. ShotSequence::auto_generate_foley_cues
    let seq = ShotSequence::new("auto_foley", 160, 160, 24)
        .with_shot(ShotClip::new("s1", proj.clone()).with_transition(TransitionKind::InkWashWipe, 6, [10, 10, 10, 255]))
        .with_shot(ShotClip::new("s2", proj.clone()));
    let cues = seq.auto_generate_foley_cues(Some(FoleyKind::BambooWind));
    assert_eq!(cues.len(), 2);
    assert_eq!(cues[0].kind, FoleyKind::BambooWind);
    assert_eq!(cues[1].kind, FoleyKind::InkSplash);

    // 3. Pixel-level audit_project_visual_collisions catches screen-space title over opaque subject
    let mut col_proj = AnimationProject::new("collision_test", 160, 120, 24, 6);
    col_proj.tracks.push(Track {
        id: "subject".into(),
        name: "subject".into(),
        z_index: 10,
        content: TrackKind::StaticShapes {
            canvas_w: 160,
            canvas_h: 120,
            shapes: vec![VectorShape::Circle {
                cx: 80.0,
                cy: 60.0,
                radius: 55.0,
                fill: [30, 30, 30, 255],
                stroke: None,
                stroke_width: 0.0,
            }],
        },
        ..Default::default()
    });
    let mut title = yanshi_animation::TextTrackBuilder::new(160, 120, "TEST", 80.0, 50.0)
        .font_size(28.0)
        .color([255, 255, 255, 255])
        .build("title", "title", 50);
    title.screen_space = true;
    col_proj.tracks.push(title);
    let col_warns = audit_project_visual_collisions(&col_proj);
    assert!(!col_warns.is_empty(), "expected visual collision warning for text over opaque subject");
}
