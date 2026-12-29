//! 偃师 2D 位图三角网格蒙皮（TexturedMesh）实战演示：手绘极简水彩《猫和老鼠》走廊追逐（8秒 24fps）。
//!
//! 展示升级后的 `yanshi-animation` 核心能力：
//! - `BoneAttachmentShape::TexturedMesh`（借鉴 OpenToonz Plastic Tool + SkelForm 的自动网格与平滑权重蒙皮）
//! - `BoneDef` 动态位移（`offset_x`/`offset_y`）与挤压拉伸（`scale_x`/`scale_y`）
//! - `SpringBoneConfig` 次级物理弹簧尾巴
//! - 摄影机跟随与撞击震动 + 电影感后处理合成

use std::collections::HashMap;
use std::path::PathBuf;

use yanshi_animation::{
    export_animation, AnimTrack, AnimationEngine, AnimationProject, BlendMode, BoneAttachment,
    BoneAttachmentShape, BoneDef, Camera2D, Easing, ExportFormat, ExportOptions, ExposureMode,
    Keyframe, LayerEffects, PaperLockMode, PostProcess, PostProcessKeyframe, Rig2D,
    SpringBoneConfig, Track, TrackKind, Transform2D,
};

fn make_cycle_track(
    total_frames: u32,
    period: f32,
    base: f32,
    amp: f32,
    phase: f32,
    stop_frame: f32,
) -> AnimTrack<f32> {
    let mut kfs = Vec::new();
    for f in (0..=total_frames).step_by(2) {
        let ff = f as f32;
        let val = if ff <= stop_frame {
            let env = if ff > stop_frame - 10.0 {
                ((stop_frame - ff) / 10.0).clamp(0.0, 1.0)
            } else {
                1.0
            };
            base + amp * env * (ff / period * std::f32::consts::TAU + phase).sin()
        } else {
            base
        };
        kfs.push(Keyframe {
            frame: ff,
            value: val,
            easing: Easing::Linear,
        });
    }
    AnimTrack::from_keyframes(base, kfs)
}

fn make_track(
    id: &str,
    name: &str,
    z_index: i32,
    parallax_factor: f32,
    transform: AnimTrack<Transform2D>,
    content: TrackKind,
) -> Track {
    Track {
        id: id.into(),
        name: name.into(),
        parent_id: None,
        z_index,
        depth: 0.0,
        parallax_factor,
        blend_mode: BlendMode::SrcOver,
        exposure: ExposureMode::OnOnes,
        transform,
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

fn build_cat_rig(cat_png: &str, total_frames: u32) -> Rig2D {
    let s = 384.0 * 0.80;
    let p = |u: f32, v: f32| (u * s, v * s);

    let (pelvis_x, pelvis_y) = p(0.34, 0.52);
    let (chest_x, chest_y) = p(0.62, 0.50);
    let (head_x, head_y) = p(0.70, 0.45);

    let spine_len = ((chest_x - pelvis_x).powi(2) + (chest_y - pelvis_y).powi(2)).sqrt();
    let spine_ang = (chest_y - pelvis_y).atan2(chest_x - pelvis_x).to_degrees();
    let stop_f = 152.0;

    // 根骨骼上下起伏（奔跑弹跳 + 152帧急刹下蹲）
    let mut hip_oy_kfs = Vec::new();
    for f in (0..=total_frames).step_by(2) {
        let ff = f as f32;
        let v = if ff < 148.0 {
            -12.0 * (ff / 12.0 * std::f32::consts::TAU).sin().abs()
        } else if ff < 158.0 {
            let t = (ff - 148.0) / 10.0;
            14.0 * (t * std::f32::consts::PI).sin()
        } else {
            2.0 * ((ff - 158.0) / 28.0 * std::f32::consts::TAU).sin()
        };
        hip_oy_kfs.push(Keyframe {
            frame: ff,
            value: v,
            easing: Easing::Linear,
        });
    }

    // 挤压拉伸（奔跑伸展 -> 152帧急刹压缩 -> 弹性回弹）
    let hip_sx = AnimTrack::from_keyframes(
        1.0,
        vec![
            Keyframe { frame: 0.0, value: 1.04, easing: Easing::EaseInOutQuad },
            Keyframe { frame: 144.0, value: 1.06, easing: Easing::EaseInQuad },
            Keyframe { frame: 152.0, value: 0.78, easing: Easing::PerceptualSpring { bounce: 0.45 } },
            Keyframe { frame: 164.0, value: 1.08, easing: Easing::EaseOutCubic },
            Keyframe { frame: 176.0, value: 1.0, easing: Easing::Linear },
        ],
    );
    let hip_sy = AnimTrack::from_keyframes(
        1.0,
        vec![
            Keyframe { frame: 0.0, value: 0.97, easing: Easing::EaseInOutQuad },
            Keyframe { frame: 144.0, value: 0.96, easing: Easing::EaseInQuad },
            Keyframe { frame: 152.0, value: 1.24, easing: Easing::PerceptualSpring { bounce: 0.45 } },
            Keyframe { frame: 164.0, value: 0.93, easing: Easing::EaseOutCubic },
            Keyframe { frame: 176.0, value: 1.0, easing: Easing::Linear },
        ],
    );

    // 头部：追逐时微点头，152帧后低头偷看鼠洞
    let mut head_kfs = Vec::new();
    for f in (0..=total_frames).step_by(4) {
        let ff = f as f32;
        let val = if ff < 148.0 {
            -28.0 + 7.0 * (ff / 12.0 * std::f32::consts::TAU).sin()
        } else if ff < 166.0 {
            let t = ((ff - 148.0) / 18.0).clamp(0.0, 1.0);
            -28.0 + 38.0 * t
        } else {
            10.0 + 4.0 * ((ff - 166.0) / 24.0 * std::f32::consts::TAU).sin()
        };
        head_kfs.push(Keyframe {
            frame: ff,
            value: val,
            easing: Easing::Linear,
        });
    }

    let bones = vec![
        BoneDef {
            id: "spine".into(),
            parent: None,
            local_x: pelvis_x,
            local_y: pelvis_y,
            length: spine_len,
            angle_deg: make_cycle_track(total_frames, 12.0, spine_ang, 7.5, 0.0, stop_f),
            rest_angle_deg: Some(spine_ang),
            offset_y: Some(AnimTrack::from_keyframes(0.0, hip_oy_kfs)),
            scale_x: Some(hip_sx),
            scale_y: Some(hip_sy),
            ..Default::default()
        },
        BoneDef {
            id: "head".into(),
            parent: Some("spine".into()),
            local_x: head_x - pelvis_x,
            local_y: head_y - pelvis_y,
            length: 0.16 * s,
            angle_deg: AnimTrack::from_keyframes(-28.0, head_kfs),
            rest_angle_deg: Some(-28.0),
            ..Default::default()
        },
        BoneDef {
            id: "tail0".into(),
            parent: Some("spine".into()),
            local_x: -0.07 * s,
            local_y: -0.03 * s,
            length: 0.14 * s,
            angle_deg: AnimTrack::constant(-130.0),
            rest_angle_deg: Some(-130.0),
            spring: Some(SpringBoneConfig {
                stiffness: 38.0,
                damping: 4.8,
                gravity_y: 4.0,
                wind_x: 16.0,
                wind_hz: 2.2,
                max_angle_deg: 42.0,
                seed: 11,
            }),
            ..Default::default()
        },
        BoneDef {
            id: "tail1".into(),
            parent: Some("tail0".into()),
            local_x: 0.14 * s,
            local_y: 0.0,
            length: 0.15 * s,
            angle_deg: AnimTrack::constant(35.0),
            rest_angle_deg: Some(35.0),
            spring: Some(SpringBoneConfig {
                stiffness: 28.0,
                damping: 3.6,
                gravity_y: 5.0,
                wind_x: 24.0,
                wind_hz: 2.5,
                max_angle_deg: 55.0,
                seed: 29,
            }),
            ..Default::default()
        },
        BoneDef {
            id: "leg_bl".into(),
            parent: Some("spine".into()),
            local_x: -0.04 * s,
            local_y: 0.04 * s,
            length: 0.27 * s,
            angle_deg: make_cycle_track(total_frames, 12.0, 114.0, 34.0, 0.0, stop_f),
            rest_angle_deg: Some(114.0),
            ..Default::default()
        },
        BoneDef {
            id: "leg_br".into(),
            parent: Some("spine".into()),
            local_x: 0.05 * s,
            local_y: 0.05 * s,
            length: 0.24 * s,
            angle_deg: make_cycle_track(total_frames, 12.0, 82.0, 32.0, 0.7, stop_f),
            rest_angle_deg: Some(82.0),
            ..Default::default()
        },
        BoneDef {
            id: "leg_fl".into(),
            parent: Some("spine".into()),
            local_x: 0.26 * s,
            local_y: 0.04 * s,
            length: 0.24 * s,
            angle_deg: make_cycle_track(total_frames, 12.0, 96.0, 32.0, 3.14, stop_f),
            rest_angle_deg: Some(96.0),
            ..Default::default()
        },
        BoneDef {
            id: "leg_fr".into(),
            parent: Some("spine".into()),
            local_x: 0.31 * s,
            local_y: 0.03 * s,
            length: 0.28 * s,
            angle_deg: make_cycle_track(total_frames, 12.0, 52.0, 36.0, 3.7, stop_f),
            rest_angle_deg: Some(52.0),
            ..Default::default()
        },
    ];

    Rig2D {
        bones,
        ik_constraints: Vec::new(),
        fabrik_constraints: Vec::new(),
        foot_locks: Vec::new(),
        pose_library: std::collections::BTreeMap::new(),
        pose_layers: Vec::new(),
        attachments: vec![BoneAttachment {
            bone_id: "spine".into(),
            z_order: 0,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(cat_png.to_owned()),
                rgba_b64: None,
                width: 0,
                height: 0,
                bone_ids: Vec::new(),
                x: 0.0,
                y: 0.0,
                scale_x: 0.80,
                scale_y: 0.80,
                grid_cols: 20,
                grid_rows: 20,
                weight_falloff: 2.8,
                max_influences: 4,
                custom_mesh: None,
                preserve_volume: true,
            },
        }],
    }
}

fn build_mouse_rig(mouse_png: &str, total_frames: u32) -> Rig2D {
    let s = 256.0 * 0.42;
    let p = |u: f32, v: f32| (u * s, v * s);
    let (bx, by) = p(0.48, 0.62);
    let stop_f = 148.0;

    let mut bounce_kfs = Vec::new();
    for f in (0..=total_frames).step_by(2) {
        let ff = f as f32;
        bounce_kfs.push(Keyframe {
            frame: ff,
            value: -8.0 * (ff / 7.5 * std::f32::consts::TAU).sin().abs(),
            easing: Easing::Linear,
        });
    }

    let bones = vec![
        BoneDef {
            id: "body".into(),
            parent: None,
            local_x: bx,
            local_y: by,
            length: 0.18 * s,
            angle_deg: make_cycle_track(total_frames, 7.5, -35.0, 10.0, 0.0, stop_f),
            rest_angle_deg: Some(-35.0),
            offset_y: Some(AnimTrack::from_keyframes(0.0, bounce_kfs)),
            scale_x: Some(make_cycle_track(total_frames, 7.5, 1.03, 0.06, 0.0, stop_f)),
            scale_y: Some(make_cycle_track(total_frames, 7.5, 0.97, 0.06, 3.14, stop_f)),
            ..Default::default()
        },
        BoneDef {
            id: "head".into(),
            parent: Some("body".into()),
            local_x: 0.16 * s,
            local_y: -0.02 * s,
            length: 0.16 * s,
            angle_deg: make_cycle_track(total_frames, 7.5, 10.0, 8.0, 1.0, stop_f),
            rest_angle_deg: Some(10.0),
            ..Default::default()
        },
        BoneDef {
            id: "tail0".into(),
            parent: Some("body".into()),
            local_x: -0.08 * s,
            local_y: 0.06 * s,
            length: 0.16 * s,
            angle_deg: AnimTrack::constant(-150.0),
            rest_angle_deg: Some(-150.0),
            spring: Some(SpringBoneConfig {
                stiffness: 42.0,
                damping: 4.5,
                gravity_y: 3.0,
                wind_x: 20.0,
                wind_hz: 3.5,
                max_angle_deg: 45.0,
                seed: 5,
            }),
            ..Default::default()
        },
        BoneDef {
            id: "tail1".into(),
            parent: Some("tail0".into()),
            local_x: 0.16 * s,
            local_y: 0.0,
            length: 0.16 * s,
            angle_deg: AnimTrack::constant(20.0),
            rest_angle_deg: Some(20.0),
            spring: Some(SpringBoneConfig {
                stiffness: 30.0,
                damping: 3.5,
                gravity_y: 4.0,
                wind_x: 28.0,
                wind_hz: 4.0,
                max_angle_deg: 55.0,
                seed: 19,
            }),
            ..Default::default()
        },
        BoneDef {
            id: "arm_b".into(),
            parent: Some("body".into()),
            local_x: 0.06 * s,
            local_y: -0.06 * s,
            length: 0.14 * s,
            angle_deg: make_cycle_track(total_frames, 7.5, 165.0, 34.0, 0.0, stop_f),
            rest_angle_deg: Some(165.0),
            ..Default::default()
        },
        BoneDef {
            id: "arm_f".into(),
            parent: Some("body".into()),
            local_x: 0.18 * s,
            local_y: 0.02 * s,
            length: 0.15 * s,
            angle_deg: make_cycle_track(total_frames, 7.5, 25.0, 34.0, 3.14, stop_f),
            rest_angle_deg: Some(25.0),
            ..Default::default()
        },
        BoneDef {
            id: "leg_b".into(),
            parent: Some("body".into()),
            local_x: -0.04 * s,
            local_y: 0.10 * s,
            length: 0.16 * s,
            angle_deg: make_cycle_track(total_frames, 7.5, 140.0, 42.0, 3.14, stop_f),
            rest_angle_deg: Some(140.0),
            ..Default::default()
        },
        BoneDef {
            id: "leg_f".into(),
            parent: Some("body".into()),
            local_x: 0.08 * s,
            local_y: 0.12 * s,
            length: 0.16 * s,
            angle_deg: make_cycle_track(total_frames, 7.5, 65.0, 42.0, 0.0, stop_f),
            rest_angle_deg: Some(65.0),
            ..Default::default()
        },
    ];

    Rig2D {
        bones,
        ik_constraints: Vec::new(),
        fabrik_constraints: Vec::new(),
        foot_locks: Vec::new(),
        pose_library: std::collections::BTreeMap::new(),
        pose_layers: Vec::new(),
        attachments: vec![BoneAttachment {
            bone_id: "body".into(),
            z_order: 0,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(mouse_png.to_owned()),
                rgba_b64: None,
                width: 0,
                height: 0,
                bone_ids: Vec::new(),
                x: 0.0,
                y: 0.0,
                scale_x: 0.42,
                scale_y: 0.42,
                grid_cols: 16,
                grid_rows: 16,
                weight_falloff: 2.6,
                max_influences: 4,
                custom_mesh: None,
                preserve_volume: true,
            },
        }],
    }
}

fn main() {
    let w = 960u32;
    let h = 540u32;
    let fps = 24u32;
    let total_frames = 192u32; // 8.0s

    let bg_path = "/tmp/tj_assets/bg_hallway.png";
    let cat_path = "/tmp/tj_assets/cat.png";
    let mouse_path = "/tmp/tj_assets/mouse.png";

    let bg_track = make_track(
        "bg",
        "极简水彩走廊背景",
        0,
        1.0,
        AnimTrack::constant(Transform2D::default()),
        TrackKind::BitmapRgba {
            source_layer_id: None,
            file_path: Some(bg_path.into()),
            rgba_b64: String::new(),
            width: w,
            height: h,
        },
    );

    let mouse_tf = AnimTrack::from_keyframes(
        Transform2D { tx: 40.0, ty: 364.0, opacity: 1.0, ..Default::default() },
        vec![
            Keyframe {
                frame: 0.0,
                value: Transform2D { tx: 40.0, ty: 364.0, opacity: 1.0, ..Default::default() },
                easing: Easing::Linear,
            },
            Keyframe {
                frame: 118.0,
                value: Transform2D { tx: 710.0, ty: 360.0, opacity: 1.0, ..Default::default() },
                easing: Easing::EaseInOutQuad,
            },
            Keyframe {
                frame: 138.0,
                value: Transform2D {
                    tx: 786.0,
                    ty: 362.0,
                    sx: 0.82,
                    sy: 0.82,
                    pivot_x: 54.0,
                    pivot_y: 54.0,
                    opacity: 1.0,
                    ..Default::default()
                },
                easing: Easing::EaseInCubic,
            },
            Keyframe {
                frame: 146.0,
                value: Transform2D {
                    tx: 816.0,
                    ty: 382.0,
                    sx: 0.14,
                    sy: 0.14,
                    pivot_x: 54.0,
                    pivot_y: 54.0,
                    opacity: 0.0,
                    ..Default::default()
                },
                easing: Easing::Step,
            },
        ],
    );

    let mouse_track = make_track(
        "jerry",
        "水彩棕鼠网格骨骼",
        35,
        1.0,
        mouse_tf,
        TrackKind::Rigged {
            canvas_w: 180,
            canvas_h: 180,
            rig: build_mouse_rig(mouse_path, total_frames),
        },
    );

    let cat_tf = AnimTrack::from_keyframes(
        Transform2D { tx: -340.0, ty: 208.0, opacity: 1.0, ..Default::default() },
        vec![
            Keyframe {
                frame: 12.0,
                value: Transform2D { tx: -320.0, ty: 208.0, opacity: 1.0, ..Default::default() },
                easing: Easing::EaseOutQuad,
            },
            Keyframe {
                frame: 136.0,
                value: Transform2D { tx: 460.0, ty: 206.0, opacity: 1.0, ..Default::default() },
                easing: Easing::EaseOutCubic,
            },
            Keyframe {
                frame: 152.0,
                value: Transform2D { tx: 545.0, ty: 210.0, opacity: 1.0, ..Default::default() },
                easing: Easing::PerceptualSpring { bounce: 0.32 },
            },
            Keyframe {
                frame: 168.0,
                value: Transform2D { tx: 532.0, ty: 208.0, opacity: 1.0, ..Default::default() },
                easing: Easing::Linear,
            },
        ],
    );

    let cat_track = make_track(
        "tom",
        "水彩灰猫网格骨骼",
        30,
        1.0,
        cat_tf,
        TrackKind::Rigged {
            canvas_w: 384,
            canvas_h: 384,
            rig: build_cat_rig(cat_path, total_frames),
        },
    );

    let mut cam = Camera2D::centered(w, h);
    cam.zoom = AnimTrack::from_keyframes(
        1.0,
        vec![
            Keyframe { frame: 0.0, value: 1.02, easing: Easing::EaseInOutQuad },
            Keyframe { frame: 140.0, value: 1.06, easing: Easing::EaseOutCubic },
            Keyframe { frame: 160.0, value: 1.10, easing: Easing::EaseInOutQuad },
            Keyframe { frame: 191.0, value: 1.08, easing: Easing::Linear },
        ],
    );
    cam.x = AnimTrack::from_keyframes(
        w as f32 * 0.5,
        vec![
            Keyframe { frame: 0.0, value: w as f32 * 0.48, easing: Easing::EaseInOutQuad },
            Keyframe { frame: 152.0, value: w as f32 * 0.525, easing: Easing::EaseOutCubic },
            Keyframe { frame: 191.0, value: w as f32 * 0.525, easing: Easing::Linear },
        ],
    );

    let base_pp = PostProcess {
        vignette_strength: 0.14,
        bloom_strength: 0.06,
        bloom_threshold: 0.82,
        ..Default::default()
    };
    let mut impact_pp = base_pp;
    impact_pp.shake_amplitude = 9.0;

    let proj = AnimationProject {
        title: "yanshi_mesh_tom_jerry".into(),
        width: w,
        height: h,
        fps,
        total_frames,
        background_rgba: [242, 232, 214, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: cam,
        tracks: vec![bg_track, mouse_track, cat_track],
        markers: Vec::new(),
        post_process: base_pp,
        post_process_keyframes: vec![
            PostProcessKeyframe { frame: 0.0, value: base_pp, easing: Easing::Linear },
            PostProcessKeyframe { frame: 148.0, value: base_pp, easing: Easing::Linear },
            PostProcessKeyframe { frame: 152.0, value: impact_pp, easing: Easing::EaseOutCubic },
            PostProcessKeyframe { frame: 164.0, value: base_pp, easing: Easing::Linear },
        ],
        transitions: Vec::new(),
        variables: HashMap::new(),
    };

    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).expect("create out dir");

    let mut engine = AnimationEngine::new(proj);
    let mp4_path = out_dir.join("yanshi_mesh_tom_jerry_8s.mp4");
    let report = export_animation(
        &mut engine,
        &mp4_path,
        ExportOptions {
            format: ExportFormat::Mp4H264,
            crf: 20,
            ..Default::default()
        },
    )
    .expect("export mp4");
    println!(
        "Exported MP4: {} ({} frames, {}x{} @ {}fps)",
        mp4_path.display(),
        report.frames_rendered,
        report.output_width,
        report.output_height,
        report.fps
    );
}
