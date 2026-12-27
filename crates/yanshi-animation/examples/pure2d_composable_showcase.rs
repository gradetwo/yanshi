//! 偃师纯 2D 动画可复用/解耦引擎综合实验（6s · 960x540 · 24fps）
//!
//! 集中验证本次引擎全面升级的核心纯 2D 工业机制：
//! 1. **解剖学关节角度限位（`min_angle_deg` / `max_angle_deg`）+ 正确正向 `bend_dir = +1.0`**：彻底杜绝膝盖反弯与手肘过伸；
//! 2. **单肢体连续网格 + 2D 双四元数体积保持蒙皮（`TexturedMesh { preserve_volume: true }`）**：大腿小腿一体无缝弯曲，零 V 形裂口、零跨部位橡皮泥粘连；
//! 3. **姿态库与部位解耦分层（`PoseLibrary` + `PoseLayer`）**：下肢 24 帧循环步态层、上肢 48 帧独立挥手演技层、面部表情切槽层互不干扰；
//! 4. **矢量路径骨骼蒙皮（`SkinnedVector` + Catmull-Rom 平滑）+ 关节补丁（`JointPatch`）+ 速度门控赛璐璐残影弧（`SmearArc`）**；
//! 5. **元件库多实例复用（`TrackKind::SymbolDef` -> `TrackKind::SymbolInstance`）+ 关键帧一键循环复用（`AnimTrack::repeat_cycle`）**。

use std::collections::BTreeMap;
use std::path::PathBuf;

use yanshi_animation::{
    export_animation, AnimTrack, AnimationEngine, AnimationProject, BoneAttachment, BoneAttachmentShape,
    BoneDef, BonePose, Camera2D, CastShadow, Easing, ExportFormat, ExportOptions, ExposureMode,
    FootLockConstraint, FootPlantSpan, Keyframe, LayerEffects, LoopMode, PaperLockMode, PoseCue,
    PoseLayer, PoseSnapshot, PostProcess, Rig2D, SpringBoneConfig, Track, TrackKind, Transform2D,
    VectorShape,
};

fn main() {
    let w = 960u32;
    let h = 540u32;
    let fps = 24u32;
    let total_frames = 144u32; // 6 seconds

    let parts_dir = "/tmp/route1_parts";
    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).expect("create output dir");
    let mp4_path = out_dir.join("pure2d_composable_showcase_6s.mp4");

    // 1) 背景：吉卜力暖阳石墙小径
    let bg_track = Track {
        id: "bg_lane".into(),
        name: "石墙小径背景".into(),
        z_index: 0,
        parallax_factor: 0.72,
        content: TrackKind::BitmapRgba {
            source_layer_id: None,
            file_path: Some(format!("{parts_dir}/bg_lane.png")),
            rgba_b64: String::new(),
            width: 960,
            height: 540,
        },
        ..Default::default()
    };

    // 2) 可复用元件定义 A：微风飘落花瓣（定义一次，全片多实例不同速度/缩放/翻转复用）
    let mut petal_rot = AnimTrack::from_keyframes(
        0.0f32,
        vec![
            Keyframe { frame: 0.0, value: -18.0, easing: Easing::EaseInOutQuad },
            Keyframe { frame: 12.0, value: 24.0, easing: Easing::EaseInOutQuad },
        ],
    );
    petal_rot.repeat_cycle(0.0, 12.0, 1, true); // 关键帧镜像往返复用：0->12->24 无缝循环

    let mut petal_tf = AnimTrack::constant(Transform2D::default());
    for f in (0..=24).step_by(4) {
        let phase = (f as f32 / 24.0) * std::f32::consts::TAU;
        petal_tf.set_keyframe(
            f as f32,
            Transform2D {
                tx: 32.0 + phase.sin() * 14.0,
                ty: 32.0 + (phase * 2.0).cos() * 6.0,
                sx: 0.85 + 0.25 * phase.cos(),
                sy: 0.9,
                rot_deg: petal_rot.sample(f as f32),
                skew_x_deg: phase.sin() * 12.0,
                pivot_x: 0.0,
                pivot_y: 0.0,
                opacity: 0.88,
                ..Default::default()
            },
            Easing::EaseInOutQuad,
        );
    }

    let sym_petal = Track {
        id: "sym_petal".into(),
        name: "元件：微风花瓣".into(),
        z_index: 1,
        content: TrackKind::SymbolDef {
            canvas_w: 64,
            canvas_h: 64,
            duration_frames: 24,
            tracks: vec![Track {
                id: "petal_shape".into(),
                name: "花瓣".into(),
                z_index: 1,
                transform: petal_tf,
                content: TrackKind::StaticShapes {
                    canvas_w: 64,
                    canvas_h: 64,
                    shapes: vec![VectorShape::Polygon {
                        points: vec![
                            [0.0, -7.0],
                            [8.0, -2.0],
                            [5.0, 6.0],
                            [-4.0, 5.0],
                            [-8.0, -1.0],
                        ],
                        fill: [255, 226, 224, 235],
                        stroke: Some([216, 152, 156, 200]),
                        stroke_width: 1.2,
                    }],
                },
                ..Default::default()
            }],
        },
        ..Default::default()
    };

    // 3) 可复用元件定义 B：脚步扬尘（定义一次，每次落脚按 time_offset 复用）
    let sym_dust = Track {
        id: "sym_dust".into(),
        name: "元件：脚步扬尘".into(),
        z_index: 2,
        content: TrackKind::SymbolDef {
            canvas_w: 80,
            canvas_h: 50,
            duration_frames: 14,
            tracks: vec![Track {
                id: "dust_puff".into(),
                name: "尘云".into(),
                z_index: 1,
                transform: AnimTrack::from_keyframes(
                    Transform2D::default(),
                    vec![
                        Keyframe {
                            frame: 0.0,
                            value: Transform2D {
                                tx: 40.0,
                                ty: 32.0,
                                sx: 0.35,
                                sy: 0.3,
                                opacity: 0.0,
                                ..Default::default()
                            },
                            easing: Easing::EaseOutQuad,
                        },
                        Keyframe {
                            frame: 3.0,
                            value: Transform2D {
                                tx: 30.0,
                                ty: 26.0,
                                sx: 0.95,
                                sy: 0.75,
                                skew_x_deg: -14.0,
                                opacity: 0.52,
                                ..Default::default()
                            },
                            easing: Easing::EaseOutQuad,
                        },
                        Keyframe {
                            frame: 13.0,
                            value: Transform2D {
                                tx: 14.0,
                                ty: 18.0,
                                sx: 1.45,
                                sy: 1.05,
                                skew_x_deg: -22.0,
                                opacity: 0.0,
                                ..Default::default()
                            },
                            easing: Easing::Linear,
                        },
                    ],
                ),
                content: TrackKind::StaticShapes {
                    canvas_w: 80,
                    canvas_h: 50,
                    shapes: vec![
                        VectorShape::Circle {
                            cx: 0.0,
                            cy: 0.0,
                            radius: 10.0,
                            fill: [232, 220, 200, 195],
                            stroke: None,
                            stroke_width: 0.0,
                        },
                        VectorShape::Circle {
                            cx: -9.0,
                            cy: 3.0,
                            radius: 7.5,
                            fill: [224, 210, 188, 175],
                            stroke: None,
                            stroke_width: 0.0,
                        },
                        VectorShape::Circle {
                            cx: 8.0,
                            cy: 4.0,
                            radius: 6.5,
                            fill: [238, 228, 210, 165],
                            stroke: None,
                            stroke_width: 0.0,
                        },
                    ],
                },
                ..Default::default()
            }],
        },
        ..Default::default()
    };

    // 4) 主角骨架：连续单肢体 DQS 网格 + 解剖学限位 + 姿态库三层解耦 + 矢量飘带 + 残影弧
    let girl_rig = build_decoupled_girl_rig(parts_dir);
    let mut girl_track = Track {
        id: "girl_rig".into(),
        name: "解耦骨骼少女".into(),
        z_index: 20,
        exposure: ExposureMode::OnOnes,
        content: TrackKind::Rigged {
            canvas_w: w,
            canvas_h: h,
            rig: girl_rig,
        },
        ..Default::default()
    };
    girl_track.effects = LayerEffects {
        cast_shadow: Some(CastShadow {
            skew_x: -0.32,
            scale_y: 0.16,
            offset_y: 2.0,
            opacity: 0.36,
            blur_px: 5.0,
            color: [42, 48, 56, 255],
        }),
        ..Default::default()
    };

    // 5) 元件多实例：6 组飘落花瓣（不同位置/缩放/翻转/速度）+ 4 次脚步扬尘
    let mut tracks = vec![bg_track, sym_petal, sym_dust];

    let petal_configs: [(f32, f32, f32, f32, f32, f32); 6] = [
        (160.0, 40.0, 1.0, 1.0, 0.0, 1.0),
        (380.0, 15.0, -0.85, 0.85, 6.0, 1.25),
        (590.0, 55.0, 1.15, 1.1, 12.0, 0.85),
        (780.0, 25.0, -0.95, 0.9, 18.0, 1.1),
        (270.0, 110.0, 0.72, 0.72, 4.0, 1.35),
        (680.0, 95.0, -0.8, 0.8, 10.0, 0.95),
    ];
    for (idx, (x0, y0, sx, sy, toff, spd)) in petal_configs.iter().enumerate() {
        tracks.push(Track {
            id: format!("petal_inst_{idx}"),
            name: format!("花瓣实例 {idx}"),
            z_index: 30 + idx as i32,
            parallax_factor: 1.12,
            transform: AnimTrack::from_keyframes(
                Transform2D::default(),
                vec![
                    Keyframe {
                        frame: 0.0,
                        value: Transform2D {
                            tx: *x0,
                            ty: *y0,
                            sx: *sx,
                            sy: *sy,
                            ..Default::default()
                        },
                        easing: Easing::Linear,
                    },
                    Keyframe {
                        frame: total_frames as f32,
                        value: Transform2D {
                            tx: x0 - 190.0,
                            ty: y0 + 230.0,
                            sx: *sx,
                            sy: *sy,
                            ..Default::default()
                        },
                        easing: Easing::Linear,
                    },
                ],
            ),
            content: TrackKind::SymbolInstance {
                symbol_id: "sym_petal".into(),
                time_offset: *toff,
                speed_scale: *spd,
                loop_mode: LoopMode::Loop,
                frame_override: None,
            },
            ..Default::default()
        });
    }

    // 在每次落脚点复用 sym_dust 元件（仅 1 个 SymbolDef，按脚步位置与帧号实例化）
    let dust_beats: [(f32, f32); 5] = [
        (12.0, 235.0),
        (36.0, 345.0),
        (60.0, 455.0),
        (84.0, 565.0),
        (108.0, 675.0),
    ];
    for (idx, (beat_f, foot_x)) in dust_beats.iter().enumerate() {
        tracks.push(Track {
            id: format!("dust_inst_{idx}"),
            name: format!("脚步扬尘 {idx}"),
            z_index: 18,
            in_frame: Some(*beat_f as u32),
            out_frame: Some((*beat_f as u32) + 14),
            transform: AnimTrack::constant(Transform2D {
                tx: foot_x - 36.0,
                ty: 438.0,
                sx: 0.95,
                sy: 0.9,
                ..Default::default()
            }),
            content: TrackKind::SymbolInstance {
                symbol_id: "sym_dust".into(),
                time_offset: *beat_f,
                speed_scale: 1.0,
                loop_mode: LoopMode::HoldLast,
                frame_override: None,
            },
            ..Default::default()
        });
    }

    tracks.push(girl_track);

    // 温和跟拍摄影机（轻微横向追踪 + 呼吸感推镜）
    let mut cam = Camera2D::centered(w, h);
    cam.x = AnimTrack::from_keyframes(
        480.0,
        vec![
            Keyframe { frame: 0.0, value: 445.0, easing: Easing::EaseInOutQuad },
            Keyframe { frame: total_frames as f32, value: 525.0, easing: Easing::EaseInOutQuad },
        ],
    );
    cam.zoom = AnimTrack::from_keyframes(
        1.05,
        vec![
            Keyframe { frame: 0.0, value: 1.04, easing: Easing::EaseInOutQuad },
            Keyframe { frame: 72.0, value: 1.09, easing: Easing::EaseInOutQuad },
            Keyframe { frame: total_frames as f32, value: 1.06, easing: Easing::EaseInOutQuad },
        ],
    );

    let project = AnimationProject {
        title: "Pure 2D Composable & Decoupled Animation Showcase".into(),
        width: w,
        height: h,
        fps,
        total_frames,
        background_rgba: [242, 236, 224, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: cam,
        tracks,
        markers: Vec::new(),
        post_process: PostProcess {
            vignette_strength: 0.14,
            warmth: 0.08,
            bloom_strength: 0.05,
            ..Default::default()
        },
        post_process_keyframes: Vec::new(),
        transitions: Vec::new(),
        variables: std::collections::HashMap::new(),
    };

    let mut engine = AnimationEngine::new(project);
    let report = export_animation(
        &mut engine,
        &mp4_path,
        ExportOptions {
            format: ExportFormat::Mp4H264,
            crf: 18,
            ..Default::default()
        },
    )
    .expect("export pure2d_composable_showcase");
    println!(
        "Rendered {} ({} frames, {}x{})",
        mp4_path.display(),
        report.frames_rendered,
        report.output_width,
        report.output_height
    );
}

fn build_decoupled_girl_rig(parts_dir: &str) -> Rig2D {
    let total = 144.0f32;
    let hip_x0 = 200.0f32;
    let hip_x1 = 760.0f32;
    let hip_y0 = 350.0f32;
    let ground_y = 472.0f32;

    // 根骨骼水平行走轨迹
    let root_ox = AnimTrack::from_keyframes(
        0.0,
        vec![
            Keyframe { frame: 0.0, value: 0.0, easing: Easing::Linear },
            Keyframe { frame: total, value: hip_x1 - hip_x0, easing: Easing::Linear },
        ],
    );

    // 骨骼链：所有膝盖/手肘带硬性解剖学角度限位，数学上杜绝反弯！
    let thigh_len = 48.0f32;
    let shin_len = 74.0f32;
    let uarm_len = 40.0f32;
    let farm_len = 60.0f32;

    let bones = vec![
        BoneDef {
            id: "hip".into(),
            parent: None,
            local_x: hip_x0,
            local_y: hip_y0,
            length: 12.0,
            angle_deg: AnimTrack::constant(0.0),
            rest_angle_deg: Some(0.0),
            offset_x: Some(root_ox),
            ..Default::default()
        },
        BoneDef {
            id: "torso".into(),
            parent: Some("hip".into()),
            local_x: 0.0,
            local_y: 0.0,
            length: 76.0,
            angle_deg: AnimTrack::constant(-88.0),
            rest_angle_deg: Some(-90.0),
            min_angle_deg: Some(-105.0),
            max_angle_deg: Some(-70.0),
            ..Default::default()
        },
        BoneDef {
            id: "head".into(),
            parent: Some("torso".into()),
            local_x: 76.0,
            local_y: 0.0,
            length: 52.0,
            angle_deg: AnimTrack::constant(0.0),
            rest_angle_deg: Some(0.0),
            min_angle_deg: Some(-25.0),
            max_angle_deg: Some(25.0),
            ..Default::default()
        },
        // 飘带弹簧链（由 SkinnedVector 渲染，跟随行走自然飘动）
        BoneDef {
            id: "scarf_0".into(),
            parent: Some("torso".into()),
            local_x: 64.0,
            local_y: -4.0,
            length: 20.0,
            angle_deg: AnimTrack::constant(-135.0),
            rest_angle_deg: Some(-135.0),
            spring: Some(SpringBoneConfig {
                stiffness: 38.0,
                damping: 5.5,
                gravity_y: 10.0,
                wind_x: 11.0,
                wind_hz: 1.7,
                max_angle_deg: 38.0,
                seed: 101,
            }),
            ..Default::default()
        },
        BoneDef {
            id: "scarf_1".into(),
            parent: Some("scarf_0".into()),
            local_x: 26.0,
            local_y: 0.0,
            length: 26.0,
            angle_deg: AnimTrack::constant(-10.0),
            rest_angle_deg: Some(-10.0),
            spring: Some(SpringBoneConfig {
                stiffness: 28.0,
                damping: 4.5,
                gravity_y: 12.0,
                wind_x: 15.0,
                wind_hz: 2.1,
                max_angle_deg: 48.0,
                seed: 202,
            }),
            ..Default::default()
        },
        // 远侧腿（左腿）：膝盖硬性限位 [2°, 120°]，向右行走时只允许正常向后屈膝！
        BoneDef {
            id: "l_thigh".into(),
            parent: Some("hip".into()),
            local_x: 2.0,
            local_y: 2.0,
            length: thigh_len,
            angle_deg: AnimTrack::constant(90.0),
            rest_angle_deg: Some(90.0),
            min_angle_deg: Some(45.0),
            max_angle_deg: Some(135.0),
            ..Default::default()
        },
        BoneDef {
            id: "l_shin".into(),
            parent: Some("l_thigh".into()),
            local_x: thigh_len,
            local_y: 0.0,
            length: shin_len,
            angle_deg: AnimTrack::constant(6.0),
            rest_angle_deg: Some(0.0),
            min_angle_deg: Some(2.0),
            max_angle_deg: Some(120.0),
            ..Default::default()
        },
        // 近侧腿（右腿）：同样带硬性解剖学膝盖限位 [2°, 120°]
        BoneDef {
            id: "r_thigh".into(),
            parent: Some("hip".into()),
            local_x: -2.0,
            local_y: 2.0,
            length: thigh_len,
            angle_deg: AnimTrack::constant(90.0),
            rest_angle_deg: Some(90.0),
            min_angle_deg: Some(45.0),
            max_angle_deg: Some(135.0),
            ..Default::default()
        },
        BoneDef {
            id: "r_shin".into(),
            parent: Some("r_thigh".into()),
            local_x: thigh_len,
            local_y: 0.0,
            length: shin_len,
            angle_deg: AnimTrack::constant(6.0),
            rest_angle_deg: Some(0.0),
            min_angle_deg: Some(2.0),
            max_angle_deg: Some(120.0),
            ..Default::default()
        },
        // 远侧手臂（左臂）：手肘硬性限位 [-115°, -4°]（只允许自然向前屈肘）
        BoneDef {
            id: "l_uarm".into(),
            parent: Some("torso".into()),
            local_x: 62.0,
            local_y: 4.0,
            length: uarm_len,
            angle_deg: AnimTrack::constant(180.0),
            rest_angle_deg: Some(180.0),
            ..Default::default()
        },
        BoneDef {
            id: "l_farm".into(),
            parent: Some("l_uarm".into()),
            local_x: uarm_len,
            local_y: 0.0,
            length: farm_len,
            angle_deg: AnimTrack::constant(-14.0),
            rest_angle_deg: Some(0.0),
            min_angle_deg: Some(-115.0),
            max_angle_deg: Some(-4.0),
            ..Default::default()
        },
        // 近侧手臂（右臂）：独立挥手演技层驱动，带手肘限位
        BoneDef {
            id: "r_uarm".into(),
            parent: Some("torso".into()),
            local_x: 62.0,
            local_y: -3.0,
            length: uarm_len,
            angle_deg: AnimTrack::constant(180.0),
            rest_angle_deg: Some(180.0),
            ..Default::default()
        },
        BoneDef {
            id: "r_farm".into(),
            parent: Some("r_uarm".into()),
            local_x: uarm_len,
            local_y: 0.0,
            length: farm_len,
            angle_deg: AnimTrack::constant(-16.0),
            rest_angle_deg: Some(0.0),
            min_angle_deg: Some(-120.0),
            max_angle_deg: Some(-4.0),
            ..Default::default()
        },
    ];

    // === 姿态库（PoseLibrary）：下肢、上肢、表情完全解耦，可无限复用 ===
    let mut pose_library = BTreeMap::new();

    // 下肢步态 4 关键姿态（仅驱动 hip.offset_y + 左右腿，不碰手臂和表情！）
    pose_library.insert(
        "walk_contact_r".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                ("hip".into(), BonePose { offset_y: Some(4.0), ..Default::default() }),
                ("r_thigh".into(), BonePose { angle_deg: Some(66.0), ..Default::default() }),
                ("r_shin".into(), BonePose { angle_deg: Some(6.0), ..Default::default() }),
                ("l_thigh".into(), BonePose { angle_deg: Some(112.0), ..Default::default() }),
                ("l_shin".into(), BonePose { angle_deg: Some(28.0), ..Default::default() }),
            ]),
            slots: BTreeMap::new(),
        },
    );
    pose_library.insert(
        "walk_pass_r".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                ("hip".into(), BonePose { offset_y: Some(-5.0), ..Default::default() }),
                ("r_thigh".into(), BonePose { angle_deg: Some(88.0), ..Default::default() }),
                ("r_shin".into(), BonePose { angle_deg: Some(8.0), ..Default::default() }),
                ("l_thigh".into(), BonePose { angle_deg: Some(72.0), ..Default::default() }),
                ("l_shin".into(), BonePose { angle_deg: Some(54.0), ..Default::default() }),
            ]),
            slots: BTreeMap::new(),
        },
    );
    pose_library.insert(
        "walk_contact_l".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                ("hip".into(), BonePose { offset_y: Some(4.0), ..Default::default() }),
                ("l_thigh".into(), BonePose { angle_deg: Some(66.0), ..Default::default() }),
                ("l_shin".into(), BonePose { angle_deg: Some(6.0), ..Default::default() }),
                ("r_thigh".into(), BonePose { angle_deg: Some(112.0), ..Default::default() }),
                ("r_shin".into(), BonePose { angle_deg: Some(28.0), ..Default::default() }),
            ]),
            slots: BTreeMap::new(),
        },
    );
    pose_library.insert(
        "walk_pass_l".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                ("hip".into(), BonePose { offset_y: Some(-5.0), ..Default::default() }),
                ("l_thigh".into(), BonePose { angle_deg: Some(88.0), ..Default::default() }),
                ("l_shin".into(), BonePose { angle_deg: Some(8.0), ..Default::default() }),
                ("r_thigh".into(), BonePose { angle_deg: Some(72.0), ..Default::default() }),
                ("r_shin".into(), BonePose { angle_deg: Some(54.0), ..Default::default() }),
            ]),
            slots: BTreeMap::new(),
        },
    );

    // 上肢解耦姿态（仅驱动双臂与躯干轻微前倾，完全不干扰下肢循环！）
    pose_library.insert(
        "arm_swing_fwd".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                ("torso".into(), BonePose { angle_deg: Some(-85.0), ..Default::default() }),
                ("r_uarm".into(), BonePose { angle_deg: Some(162.0), ..Default::default() }),
                ("r_farm".into(), BonePose { angle_deg: Some(-24.0), ..Default::default() }),
                ("l_uarm".into(), BonePose { angle_deg: Some(198.0), ..Default::default() }),
                ("l_farm".into(), BonePose { angle_deg: Some(-14.0), ..Default::default() }),
            ]),
            slots: BTreeMap::new(),
        },
    );
    pose_library.insert(
        "arm_swing_back".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                ("torso".into(), BonePose { angle_deg: Some(-87.0), ..Default::default() }),
                ("r_uarm".into(), BonePose { angle_deg: Some(196.0), ..Default::default() }),
                ("r_farm".into(), BonePose { angle_deg: Some(-14.0), ..Default::default() }),
                ("l_uarm".into(), BonePose { angle_deg: Some(164.0), ..Default::default() }),
                ("l_farm".into(), BonePose { angle_deg: Some(-22.0), ..Default::default() }),
            ]),
            slots: BTreeMap::new(),
        },
    );
    pose_library.insert(
        "arm_wave_hi".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                ("torso".into(), BonePose { angle_deg: Some(-84.0), ..Default::default() }),
                ("r_uarm".into(), BonePose { angle_deg: Some(108.0), ..Default::default() }),
                ("r_farm".into(), BonePose { angle_deg: Some(-88.0), ..Default::default() }),
                ("l_uarm".into(), BonePose { angle_deg: Some(192.0), ..Default::default() }),
                ("l_farm".into(), BonePose { angle_deg: Some(-16.0), ..Default::default() }),
            ]),
            slots: BTreeMap::new(),
        },
    );
    pose_library.insert(
        "arm_wave_lo".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                ("torso".into(), BonePose { angle_deg: Some(-86.0), ..Default::default() }),
                ("r_uarm".into(), BonePose { angle_deg: Some(122.0), ..Default::default() }),
                ("r_farm".into(), BonePose { angle_deg: Some(-52.0), ..Default::default() }),
                ("l_uarm".into(), BonePose { angle_deg: Some(176.0), ..Default::default() }),
                ("l_farm".into(), BonePose { angle_deg: Some(-20.0), ..Default::default() }),
            ]),
            slots: BTreeMap::new(),
        },
    );

    // 面部表情与头部表演解耦姿态（联动 SlotSprite 切换表情！）
    pose_library.insert(
        "face_open".into(),
        PoseSnapshot {
            bones: BTreeMap::from([("head".into(), BonePose { angle_deg: Some(2.0), ..Default::default() })]),
            slots: BTreeMap::from([("head".into(), "open".into())]),
        },
    );
    pose_library.insert(
        "face_blink".into(),
        PoseSnapshot {
            bones: BTreeMap::from([("head".into(), BonePose { angle_deg: Some(5.0), ..Default::default() })]),
            slots: BTreeMap::from([("head".into(), "blink".into())]),
        },
    );
    pose_library.insert(
        "face_smile".into(),
        PoseSnapshot {
            bones: BTreeMap::from([("head".into(), BonePose { angle_deg: Some(-6.0), ..Default::default() })]),
            slots: BTreeMap::from([("head".into(), "smile".into())]),
        },
    );

    // 3 层独立解耦姿态轨道
    let pose_layers = vec![
        // Layer 0: 24 帧循环步态下肢层
        PoseLayer {
            name: "legs_walk_cycle".into(),
            loop_period: Some(24.0),
            weight: 1.0,
            additive: false,
            cues: vec![
                PoseCue { frame: 0.0, pose_name: "walk_contact_r".into(), easing: Easing::EaseInOutQuad },
                PoseCue { frame: 6.0, pose_name: "walk_pass_r".into(), easing: Easing::EaseInOutQuad },
                PoseCue { frame: 12.0, pose_name: "walk_contact_l".into(), easing: Easing::EaseInOutQuad },
                PoseCue { frame: 18.0, pose_name: "walk_pass_l".into(), easing: Easing::EaseInOutQuad },
            ],
        },
        // Layer 1: 上肢独立演技层（自然摆臂 -> 抬手挥手打招呼 -> 自然摆臂）
        PoseLayer {
            name: "upper_body_acting".into(),
            loop_period: None,
            weight: 1.0,
            additive: false,
            cues: vec![
                PoseCue { frame: 0.0, pose_name: "arm_swing_fwd".into(), easing: Easing::EaseInOutQuad },
                PoseCue { frame: 12.0, pose_name: "arm_swing_back".into(), easing: Easing::EaseInOutQuad },
                PoseCue { frame: 24.0, pose_name: "arm_swing_fwd".into(), easing: Easing::EaseInOutQuad },
                PoseCue { frame: 38.0, pose_name: "arm_wave_hi".into(), easing: Easing::EaseOutCubic },
                PoseCue { frame: 48.0, pose_name: "arm_wave_lo".into(), easing: Easing::EaseInOutQuad },
                PoseCue { frame: 58.0, pose_name: "arm_wave_hi".into(), easing: Easing::EaseInOutQuad },
                PoseCue { frame: 68.0, pose_name: "arm_wave_lo".into(), easing: Easing::EaseInOutQuad },
                PoseCue { frame: 78.0, pose_name: "arm_wave_hi".into(), easing: Easing::EaseInOutQuad },
                PoseCue { frame: 94.0, pose_name: "arm_swing_back".into(), easing: Easing::EaseInOutCubic },
                PoseCue { frame: 108.0, pose_name: "arm_swing_fwd".into(), easing: Easing::EaseInOutQuad },
                PoseCue { frame: 120.0, pose_name: "arm_swing_back".into(), easing: Easing::EaseInOutQuad },
                PoseCue { frame: 132.0, pose_name: "arm_swing_fwd".into(), easing: Easing::EaseInOutQuad },
                PoseCue { frame: 144.0, pose_name: "arm_swing_back".into(), easing: Easing::EaseInOutQuad },
            ],
        },
        // Layer 2: 表情切槽与头部微倾表演层
        PoseLayer {
            name: "face_expression".into(),
            loop_period: None,
            weight: 1.0,
            additive: false,
            cues: vec![
                PoseCue { frame: 0.0, pose_name: "face_open".into(), easing: Easing::EaseInOutQuad },
                PoseCue { frame: 22.0, pose_name: "face_blink".into(), easing: Easing::Step },
                PoseCue { frame: 26.0, pose_name: "face_open".into(), easing: Easing::EaseInOutQuad },
                PoseCue { frame: 40.0, pose_name: "face_smile".into(), easing: Easing::EaseInOutQuad },
                PoseCue { frame: 86.0, pose_name: "face_open".into(), easing: Easing::EaseInOutQuad },
                PoseCue { frame: 108.0, pose_name: "face_blink".into(), easing: Easing::Step },
                PoseCue { frame: 112.0, pose_name: "face_smile".into(), easing: Easing::EaseInOutQuad },
            ],
        },
    ];

    // 地面钉脚约束（bend_dir = +1.0 正向屈膝！彻底消除滑步与反弯膝盖）
    let mut r_plants = Vec::new();
    let mut l_plants = Vec::new();
    for step in 0..6 {
        let base_f = step as f32 * 24.0;
        let hip_at = |f: f32| hip_x0 + (hip_x1 - hip_x0) * (f / total);
        r_plants.push(FootPlantSpan {
            start_frame: base_f,
            end_frame: base_f + 10.0,
            lock_x: hip_at(base_f + 5.0) + 6.0,
            ground_y,
            blend_frames: 2.5,
        });
        l_plants.push(FootPlantSpan {
            start_frame: base_f + 12.0,
            end_frame: base_f + 22.0,
            lock_x: hip_at(base_f + 17.0) + 6.0,
            ground_y,
            blend_frames: 2.5,
        });
    }

    let foot_locks = vec![
        FootLockConstraint {
            upper_bone_id: "r_thigh".into(),
            lower_bone_id: "r_shin".into(),
            foot_bone_id: None,
            ground_world_angle_deg: 0.0,
            toe_roll_deg: 22.0,
            bend_dir: 1.0,
            plants: r_plants,
        },
        FootLockConstraint {
            upper_bone_id: "l_thigh".into(),
            lower_bone_id: "l_shin".into(),
            foot_bone_id: None,
            ground_world_angle_deg: 0.0,
            toe_roll_deg: 22.0,
            bend_dir: 1.0,
            plants: l_plants,
        },
    ];

    // 计算绑定姿态下单肢体连续贴图的对齐坐标
    // leg_scale = 0.27 -> 160*0.27=43.2, 480*0.27=129.6; hip center in PNG is (76, 18) -> (20.5, 4.9)
    let leg_scale = 0.27f32;
    let arm_scale = 0.24f32;
    let l_leg_x = (hip_x0 + 2.0) - 76.0 * leg_scale;
    let l_leg_y = (hip_y0 + 2.0) - 18.0 * leg_scale;
    let r_leg_x = (hip_x0 - 2.0) - 76.0 * leg_scale;
    let r_leg_y = (hip_y0 + 2.0) - 18.0 * leg_scale;

    // torso bind pose: hip(200, 350) -> torso(-90deg, len=76), shoulder at local (62, ±3) -> world (200∓3, 288)
    let l_arm_x = (hip_x0 + 4.0) - 62.0 * arm_scale;
    let l_arm_y = (hip_y0 - 62.0) - 26.0 * arm_scale;
    let r_arm_x = (hip_x0 - 3.0) - 62.0 * arm_scale;
    let r_arm_y = (hip_y0 - 62.0) - 26.0 * arm_scale;

    // 围巾矢量蒙皮轮廓（绑定姿态下沿 scarf_0 -> scarf_1 分布，经 DQS + Catmull-Rom 平滑）
    let scarf_pts = vec![
        [hip_x0 - 4.0, hip_y0 - 68.0],
        [hip_x0 - 16.0, hip_y0 - 60.0],
        [hip_x0 - 28.0, hip_y0 - 46.0],
        [hip_x0 - 36.0, hip_y0 - 30.0],
        [hip_x0 - 30.0, hip_y0 - 26.0],
        [hip_x0 - 20.0, hip_y0 - 42.0],
        [hip_x0 - 10.0, hip_y0 - 56.0],
    ];

    let head_slots = BTreeMap::from([
        ("open".into(), format!("{parts_dir}/head_open.png")),
        ("blink".into(), format!("{parts_dir}/head_blink.png")),
        ("smile".into(), format!("{parts_dir}/head_smile.png")),
    ]);

    let attachments = vec![
        // Z=2: 矢量蒙皮飘带（SkinnedVector + Catmull-Rom + 弹簧物理）
        BoneAttachment {
            bone_id: "scarf_0".into(),
            z_order: 2,
            z_order_track: None,
            visual: BoneAttachmentShape::SkinnedVector {
                points: scarf_pts,
                closed: true,
                bone_ids: vec!["torso".into(), "scarf_0".into(), "scarf_1".into()],
                weight_falloff: 2.6,
                max_influences: 3,
                subdivisions: 4,
                preserve_volume: true,
                fill: Some([188, 66, 62, 240]),
                stroke: Some([92, 42, 40, 235]),
                stroke_width: 1.8,
            },
        },
        // Z=4: 远侧手臂（连续单件 DQS 网格，仅绑定 l_uarm + l_farm）
        BoneAttachment {
            bone_id: "l_uarm".into(),
            z_order: 4,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(format!("{parts_dir}/continuous_arm.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                bone_ids: vec!["l_uarm".into(), "l_farm".into()],
                x: l_arm_x,
                y: l_arm_y,
                scale_x: arm_scale,
                scale_y: arm_scale,
                grid_cols: 8,
                grid_rows: 18,
                weight_falloff: 2.8,
                max_influences: 2,
                custom_mesh: None,
                preserve_volume: true,
            },
        },
        // Z=6: 远侧腿（连续单件 DQS 网格，仅绑定 l_thigh + l_shin，无缝屈膝）
        BoneAttachment {
            bone_id: "l_thigh".into(),
            z_order: 6,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(format!("{parts_dir}/continuous_leg.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                bone_ids: vec!["l_thigh".into(), "l_shin".into()],
                x: l_leg_x,
                y: l_leg_y,
                scale_x: leg_scale,
                scale_y: leg_scale,
                grid_cols: 8,
                grid_rows: 20,
                weight_falloff: 2.8,
                max_influences: 2,
                custom_mesh: None,
                preserve_volume: true,
            },
        },
        // Z=10: 近侧腿（连续单件 DQS 网格，仅绑定 r_thigh + r_shin）
        BoneAttachment {
            bone_id: "r_thigh".into(),
            z_order: 10,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(format!("{parts_dir}/continuous_leg.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                bone_ids: vec!["r_thigh".into(), "r_shin".into()],
                x: r_leg_x,
                y: r_leg_y,
                scale_x: leg_scale,
                scale_y: leg_scale,
                grid_cols: 8,
                grid_rows: 20,
                weight_falloff: 2.8,
                max_influences: 2,
                custom_mesh: None,
                preserve_volume: true,
            },
        },
        // Z=14: 躯干与裙摆（自然遮挡髋关节上沿）
        BoneAttachment {
            bone_id: "torso".into(),
            z_order: 14,
            z_order_track: None,
            visual: BoneAttachmentShape::Sprite {
                file_path: Some(format!("{parts_dir}/torso.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                offset_x: 34.0,
                offset_y: 0.0,
                scale_x: 0.30,
                scale_y: 0.30,
                anchor_x: 0.50,
                anchor_y: 0.50,
                rot_offset_deg: 90.0,
            },
        },
        // Z=16: 头部表情切槽（自动响应 face_expression 姿态层切槽）
        BoneAttachment {
            bone_id: "head".into(),
            z_order: 16,
            z_order_track: None,
            visual: BoneAttachmentShape::SlotSprite {
                slots: head_slots,
                cues: Vec::new(),
                default_slot: Some("open".into()),
                offset_x: 24.0,
                offset_y: 2.0,
                scale_x: 0.34,
                scale_y: 0.34,
                anchor_x: 0.48,
                anchor_y: 0.56,
                rot_offset_deg: 90.0,
            },
        },
        // Z=17: 挥手高速赛璐璐运动残影弧（仅在挥手加速超过阈值时自动触发）
        BoneAttachment {
            bone_id: "r_farm".into(),
            z_order: 17,
            z_order_track: None,
            visual: BoneAttachmentShape::SmearArc {
                trail_frames: 3.0,
                min_speed_px: 8.5,
                bone_t: 0.92,
                width: 14.0,
                color: [248, 240, 224, 155],
            },
        },
        // Z=18: 肩关节自动补丁（遮盖近侧肩袖旋转接缝）
        BoneAttachment {
            bone_id: "r_uarm".into(),
            z_order: 18,
            z_order_track: None,
            visual: BoneAttachmentShape::JointPatch {
                offset_x: 3.0,
                offset_y: 0.0,
                radius: 9.0,
                color: [244, 236, 218, 255],
                feather: 2.0,
            },
        },
        // Z=20: 近侧手臂（连续单件 DQS 网格，挥手时肘部柔顺无折缝）
        BoneAttachment {
            bone_id: "r_uarm".into(),
            z_order: 20,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(format!("{parts_dir}/continuous_arm.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                bone_ids: vec!["r_uarm".into(), "r_farm".into()],
                x: r_arm_x,
                y: r_arm_y,
                scale_x: arm_scale,
                scale_y: arm_scale,
                grid_cols: 8,
                grid_rows: 18,
                weight_falloff: 2.8,
                max_influences: 2,
                custom_mesh: None,
                preserve_volume: true,
            },
        },
    ];

    Rig2D {
        bones,
        ik_constraints: Vec::new(),
        fabrik_constraints: Vec::new(),
        foot_locks,
        attachments,
        pose_library,
        pose_layers,
    }
}
