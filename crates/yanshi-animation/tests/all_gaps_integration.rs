use std::collections::BTreeMap;
use std::path::PathBuf;

use yanshi_animation::{
    export_shot_sequence, AnimTrack, AnimationEngine, AnimationProject, BlendMode, BoneAttachment,
    BoneAttachmentShape, BoneDef, Camera2D, Easing, ExportFormat, ExportOptions, ExposureMode,
    GlobalSubtitleConfig, GradientStop, Keyframe, LayerEffects, LoopMode, MeshWarp,
    MeshWarpKeyframe, PaperLockMode, ParticleKind, PerspectiveQuad, PostProcess,
    PostProcessKeyframe, Rig2D, ShotClip, ShotSequence, SlotAsset, SlotCue, TextAlign, Track,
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
        }],
        ik_constraints: Vec::new(),
        attachments: vec![BoneAttachment {
            bone_id: "root".to_owned(),
            z_order: 1,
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
        title: "cache_test".to_owned(),
        width: 160,
        height: 90,
        fps: 12,
        shots: vec![
            ShotClip {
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
