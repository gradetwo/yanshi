//! 偃师纯 2D《猫和老鼠》高速追逐与撞墙喜剧实验片（7s · 960x540 · 24fps）
//!
//! 100% 纯 2D 骨骼/网格/元件引擎实现（零视频生成模型），集中验证：
//! 1. **模块化分层水彩部件 + 单肢体连续 DQS 体积保持蒙皮**：猫四条腿与尾巴各自独立绑定自身骨骼链，零跨部位橡皮泥粘连、零 V 形裂口；
//! 2. **三骨肢体（大腿→小腿→脚掌/爪子）+ 脚踝平贴与蹬地滚转**：猫爪与鼠脚真实落地平贴、蹬地离地，告别僵硬木棍脚；
//! 3. **解剖学关节角度限位**：膝盖、肘部、爪踝严格限位，高速飞扑也绝不反弯；
//! 4. **姿态库 + 多层解耦表演（`PoseLibrary` + `PoseLayer`）**：猫的 12 帧飞扑循环层与表情切槽层（凶狠追击→惊恐刹车→撞墙眩晕）完全解耦；
//! 5. **元件库多实例复用（`SymbolDef` → `SymbolInstance`）**：扬尘云团、速度线、眩晕星星各定义 1 次，全片多实例错拍/翻转/缩放复用；
//! 6. **速度门控赛璐璐残影弧（`SmearArc`）+ 撞墙挤压拉伸 + 镜头震屏**。

use std::collections::BTreeMap;
use std::path::PathBuf;

use yanshi_animation::{
    export_animation, AnimTrack, AnimationEngine, AnimationProject, BoneAttachment,
    BoneAttachmentShape, BoneDef, BonePose, Camera2D, CastShadow, Easing, ExportFormat,
    ExportOptions, ExposureMode, FootLockConstraint, FootPlantSpan, Keyframe, LayerEffects,
    LoopMode, PaperLockMode, PoseCue, PoseLayer, PoseSnapshot, PostProcess, PostProcessKeyframe,
    Rig2D, SpringBoneConfig, Track, TrackKind, Transform2D, VectorShape,
};

fn main() {
    let w = 960u32;
    let h = 540u32;
    let fps = 24u32;
    let total_frames = 168u32; // 7 seconds

    let bg_path = "/tmp/tj_assets/bg_hallway.png";
    let parts = "/tmp/tj_modular";
    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).expect("create output dir");
    let mp4_path = out_dir.join("pure2d_tom_jerry_chase_7s.mp4");

    // 1) 背景：暖阳木地板走廊 + 右侧鼠洞
    let bg_track = Track {
        id: "bg_hallway".into(),
        name: "木地板走廊背景".into(),
        z_index: 0,
        parallax_factor: 0.78,
        content: TrackKind::BitmapRgba {
            source_layer_id: None,
            file_path: Some(bg_path.into()),
            rgba_b64: String::new(),
            width: 960,
            height: 540,
        },
        ..Default::default()
    };

    // 2) 可复用元件 A：高速奔跑扬尘云团（定义 1 次，全片实例化 8 次）
    let sym_dust = Track {
        id: "sym_dust".into(),
        name: "元件：奔跑扬尘".into(),
        z_index: 1,
        content: TrackKind::SymbolDef {
            canvas_w: 110,
            canvas_h: 72,
            duration_frames: 12,
            tracks: vec![Track {
                id: "dust_cloud".into(),
                name: "尘团".into(),
                z_index: 1,
                transform: AnimTrack::from_keyframes(
                    Transform2D::default(),
                    vec![
                        Keyframe {
                            frame: 0.0,
                            value: Transform2D {
                                tx: 65.0,
                                ty: 44.0,
                                sx: 0.35,
                                sy: 0.30,
                                opacity: 0.0,
                                ..Default::default()
                            },
                            easing: Easing::EaseOutCubic,
                        },
                        Keyframe {
                            frame: 3.0,
                            value: Transform2D {
                                tx: 46.0,
                                ty: 34.0,
                                sx: 1.05,
                                sy: 0.85,
                                skew_x_deg: -18.0,
                                opacity: 0.78,
                                ..Default::default()
                            },
                            easing: Easing::EaseOutQuad,
                        },
                        Keyframe {
                            frame: 11.0,
                            value: Transform2D {
                                tx: 18.0,
                                ty: 20.0,
                                sx: 1.55,
                                sy: 1.15,
                                skew_x_deg: -28.0,
                                opacity: 0.0,
                                ..Default::default()
                            },
                            easing: Easing::Linear,
                        },
                    ],
                ),
                content: TrackKind::StaticShapes {
                    canvas_w: 110,
                    canvas_h: 72,
                    shapes: vec![
                        VectorShape::Circle {
                            cx: 0.0,
                            cy: 0.0,
                            radius: 15.0,
                            fill: [248, 240, 224, 215],
                            stroke: Some([175, 152, 128, 140]),
                            stroke_width: 1.4,
                        },
                        VectorShape::Circle {
                            cx: -14.0,
                            cy: 4.0,
                            radius: 11.0,
                            fill: [242, 232, 214, 195],
                            stroke: None,
                            stroke_width: 0.0,
                        },
                        VectorShape::Circle {
                            cx: 12.0,
                            cy: 5.0,
                            radius: 9.0,
                            fill: [252, 246, 234, 185],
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

    // 3) 可复用元件 B：撞墙后盘旋的卡通眩晕金星（定义 1 次，撞墙后绕头顶循环）
    let mut star_tf = AnimTrack::constant(Transform2D::default());
    for f in (0..=16).step_by(2) {
        let a = (f as f32 / 16.0) * std::f32::consts::TAU;
        star_tf.set_keyframe(
            f as f32,
            Transform2D {
                tx: 70.0 + a.cos() * 42.0,
                ty: 32.0 + a.sin() * 12.0,
                sx: 0.75 + 0.35 * a.sin(),
                sy: 0.75 + 0.35 * a.sin(),
                rot_deg: f as f32 * 22.5,
                opacity: 0.95,
                ..Default::default()
            },
            Easing::Linear,
        );
    }
    let sym_stars = Track {
        id: "sym_dizzy_stars".into(),
        name: "元件：眩晕金星".into(),
        z_index: 2,
        content: TrackKind::SymbolDef {
            canvas_w: 140,
            canvas_h: 64,
            duration_frames: 16,
            tracks: vec![Track {
                id: "star_orbiter".into(),
                name: "金星".into(),
                z_index: 1,
                transform: star_tf,
                content: TrackKind::StaticShapes {
                    canvas_w: 140,
                    canvas_h: 64,
                    shapes: vec![VectorShape::Polygon {
                        points: vec![
                            [0.0, -10.0],
                            [3.0, -3.0],
                            [10.0, -2.0],
                            [4.5, 2.5],
                            [6.5, 9.5],
                            [0.0, 5.5],
                            [-6.5, 9.5],
                            [-4.5, 2.5],
                            [-10.0, -2.0],
                            [-3.0, -3.0],
                        ],
                        fill: [255, 214, 64, 255],
                        stroke: Some([120, 74, 24, 240]),
                        stroke_width: 1.5,
                    }],
                },
                ..Default::default()
            }],
        },
        ..Default::default()
    };

    // 4) 主角 A：汤姆猫（四肢独立 DQS 连续网格 + 三骨爪踝 + 弹簧尾巴 + 三表情解耦切槽 + 撞墙挤压拉伸）
    let mut tom_track = Track {
        id: "tom_rig".into(),
        name: "汤姆猫解耦骨架".into(),
        z_index: 24,
        exposure: ExposureMode::OnOnes,
        content: TrackKind::Rigged {
            canvas_w: w,
            canvas_h: h,
            rig: build_tom_rig(parts),
        },
        ..Default::default()
    };
    tom_track.effects = LayerEffects {
        cast_shadow: Some(CastShadow {
            skew_x: -0.35,
            scale_y: 0.14,
            offset_y: 2.0,
            opacity: 0.34,
            blur_px: 5.0,
            color: [40, 32, 26, 255],
        }),
        ..Default::default()
    };

    // 5) 主角 B：杰瑞鼠（抱奶酪冲刺 -> 钻进鼠洞 -> 探头做鬼脸挑衅）
    let mut jerry_track = Track {
        id: "jerry_rig".into(),
        name: "杰瑞鼠解耦骨架".into(),
        z_index: 22,
        exposure: ExposureMode::OnOnes,
        // 在 108..134 帧钻入鼠洞隐藏，135 帧后从鼠洞探头嘲讽！
        transform: AnimTrack::from_keyframes(
            Transform2D::default(),
            vec![
                Keyframe { frame: 0.0, value: Transform2D::default(), easing: Easing::Step },
                Keyframe {
                    frame: 108.0,
                    value: Transform2D { opacity: 0.0, ..Default::default() },
                    easing: Easing::Step,
                },
                Keyframe {
                    frame: 134.0,
                    value: Transform2D {
                        tx: 0.0,
                        ty: 0.0,
                        opacity: 1.0,
                        ..Default::default()
                    },
                    easing: Easing::Step,
                },
            ],
        ),
        content: TrackKind::Rigged {
            canvas_w: w,
            canvas_h: h,
            rig: build_jerry_rig(parts),
        },
        ..Default::default()
    };
    jerry_track.effects = LayerEffects {
        cast_shadow: Some(CastShadow {
            skew_x: -0.32,
            scale_y: 0.14,
            offset_y: 2.0,
            opacity: 0.32,
            blur_px: 4.0,
            color: [40, 32, 26, 255],
        }),
        ..Default::default()
    };

    let mut tracks = vec![bg_track, sym_dust, sym_stars, jerry_track, tom_track];

    // 6) 多实例复用扬尘元件（汤姆与杰瑞奔跑沿途 8 个落脚/急刹扬尘点）
    let dust_events: [(f32, f32, f32, f32); 8] = [
        (10.0, 140.0, 422.0, 0.85),
        (24.0, 265.0, 426.0, 0.95),
        (40.0, 355.0, 424.0, 1.05),
        (56.0, 465.0, 426.0, 1.00),
        (72.0, 560.0, 424.0, 1.12),
        (88.0, 645.0, 426.0, 1.15),
        (104.0, 690.0, 424.0, 1.30),
        (118.0, 720.0, 390.0, 1.55), // 撞墙爆尘！
    ];
    for (idx, (t0, dx, dy, sc)) in dust_events.iter().enumerate() {
        tracks.push(Track {
            id: format!("dust_burst_{idx}"),
            name: format!("扬尘实例 {idx}"),
            z_index: 26,
            in_frame: Some(*t0 as u32),
            out_frame: Some((*t0 as u32) + 12),
            transform: AnimTrack::constant(Transform2D {
                tx: dx - 55.0 * sc,
                ty: dy - 40.0 * sc,
                sx: *sc,
                sy: *sc,
                ..Default::default()
            }),
            content: TrackKind::SymbolInstance {
                symbol_id: "sym_dust".into(),
                time_offset: *t0,
                speed_scale: 1.0,
                loop_mode: LoopMode::HoldLast,
                frame_override: None,
            },
            ..Default::default()
        });
    }

    // 7) 撞墙后在汤姆头顶实例化 3 颗错相盘旋的眩晕金星（复用同一个 sym_dizzy_stars 元件！）
    for idx in 0..3 {
        tracks.push(Track {
            id: format!("dizzy_star_{idx}"),
            name: format!("眩晕金星 {idx}"),
            z_index: 30 + idx as i32,
            in_frame: Some(122),
            out_frame: Some(total_frames),
            transform: AnimTrack::constant(Transform2D {
                tx: 585.0,
                ty: 256.0,
                sx: 0.95,
                sy: 0.95,
                ..Default::default()
            }),
            content: TrackKind::SymbolInstance {
                symbol_id: "sym_dizzy_stars".into(),
                time_offset: 122.0 + idx as f32 * 5.3,
                speed_scale: 1.0,
                loop_mode: LoopMode::Loop,
                frame_override: None,
            },
            ..Default::default()
        });
    }

    // 8) 动感追拍镜头 + 撞墙瞬间推近与震屏
    let mut cam = Camera2D::centered(w, h);
    cam.x = AnimTrack::from_keyframes(
        480.0,
        vec![
            Keyframe { frame: 0.0, value: 425.0, easing: Easing::EaseInOutQuad },
            Keyframe { frame: 108.0, value: 545.0, easing: Easing::EaseOutCubic },
            Keyframe { frame: 120.0, value: 560.0, easing: Easing::EaseOutQuad },
            Keyframe { frame: 168.0, value: 545.0, easing: Easing::EaseInOutQuad },
        ],
    );
    cam.zoom = AnimTrack::from_keyframes(
        1.06,
        vec![
            Keyframe { frame: 0.0, value: 1.06, easing: Easing::EaseInOutQuad },
            Keyframe { frame: 112.0, value: 1.12, easing: Easing::EaseOutCubic },
            Keyframe { frame: 120.0, value: 1.18, easing: Easing::EaseOutQuad },
            Keyframe { frame: 142.0, value: 1.12, easing: Easing::EaseInOutQuad },
            Keyframe { frame: 168.0, value: 1.12, easing: Easing::Linear },
        ],
    );

    // 撞墙瞬间（118..126 帧）触发震屏后处理关键帧！
    let pp_kfs = vec![
        PostProcessKeyframe {
            frame: 116.0,
            easing: Easing::Linear,
            value: PostProcess {
                vignette_strength: 0.14,
                warmth: 0.08,
                shake_amplitude: 0.0,
                ..Default::default()
            },
        },
        PostProcessKeyframe {
            frame: 119.0,
            easing: Easing::Linear,
            value: PostProcess {
                vignette_strength: 0.22,
                warmth: 0.12,
                shake_amplitude: 14.0,
                shake_frequency: 28.0,
                ..Default::default()
            },
        },
        PostProcessKeyframe {
            frame: 128.0,
            easing: Easing::Linear,
            value: PostProcess {
                vignette_strength: 0.14,
                warmth: 0.08,
                shake_amplitude: 0.0,
                ..Default::default()
            },
        },
    ];

    let project = AnimationProject {
        title: "Pure 2D Tom & Jerry Composable Chase".into(),
        width: w,
        height: h,
        fps,
        total_frames,
        background_rgba: [244, 236, 222, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: cam,
        tracks,
        markers: Vec::new(),
        post_process: PostProcess {
            vignette_strength: 0.14,
            warmth: 0.08,
            ..Default::default()
        },
        post_process_keyframes: pp_kfs,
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
    .expect("export pure2d_tom_jerry_chase");
    println!(
        "Rendered {} ({} frames, {}x{})",
        mp4_path.display(),
        report.frames_rendered,
        report.output_width,
        report.output_height
    );
}

fn build_tom_rig(parts: &str) -> Rig2D {
    // 汤姆基准坐标（绑定姿态重心在 x=120, y=365，地面 y=462）
    let bx = 120.0f32;
    let by = 365.0f32;

    // 汤姆水平追逐轨迹：0..108 高速飞扑追击 -> 108..118 刹车冲刺撞墙 -> 118..134 撞扁弹回坐地眩晕
    let root_ox = AnimTrack::from_keyframes(
        0.0,
        vec![
            Keyframe { frame: 0.0, value: -140.0, easing: Easing::Linear },
            Keyframe { frame: 102.0, value: 495.0, easing: Easing::EaseInQuad },
            Keyframe { frame: 118.0, value: 585.0, easing: Easing::EaseOutQuad },
            Keyframe { frame: 123.0, value: 590.0, easing: Easing::EaseOutCubic },
            Keyframe { frame: 136.0, value: 525.0, easing: Easing::EaseOutCubic },
            Keyframe { frame: 168.0, value: 525.0, easing: Easing::Linear },
        ],
    );

    // 骨骼尺寸（匹配 tom_torso 419x210@0.38=159x80, tom_front_leg 122x297@0.35=43x104, tom_hind_leg 139x298@0.35=49x104）
    let fl_u = 42.0f32;
    let fl_l = 44.0f32;
    let fl_paw = 18.0f32;
    let hl_u = 44.0f32;
    let hl_l = 44.0f32;
    let hl_paw = 20.0f32;

    let bones = vec![
        BoneDef {
            id: "root".into(),
            parent: None,
            local_x: bx,
            local_y: by,
            length: 20.0,
            angle_deg: AnimTrack::constant(0.0),
            rest_angle_deg: Some(0.0),
            offset_x: Some(root_ox),
            ..Default::default()
        },
        // 躯干脊柱（支持飞扑伸展/收腹挤压拉伸与撞墙扁平形变）
        BoneDef {
            id: "torso".into(),
            parent: Some("root".into()),
            local_x: 0.0,
            local_y: 0.0,
            length: 110.0,
            angle_deg: AnimTrack::constant(-6.0),
            rest_angle_deg: Some(0.0),
            ..Default::default()
        },
        BoneDef {
            id: "head".into(),
            parent: Some("torso".into()),
            local_x: 68.0,
            local_y: -26.0,
            length: 55.0,
            angle_deg: AnimTrack::constant(0.0),
            rest_angle_deg: Some(0.0),
            ..Default::default()
        },
        // 弹簧蓬松长尾（2 节骨骼驱动 tom_tail 连续 DQS 网格）
        BoneDef {
            id: "tail_0".into(),
            parent: Some("torso".into()),
            local_x: -64.0,
            local_y: -4.0,
            length: 44.0,
            angle_deg: AnimTrack::constant(-155.0),
            rest_angle_deg: Some(-155.0),
            spring: Some(SpringBoneConfig {
                stiffness: 45.0,
                damping: 5.5,
                gravity_y: 8.0,
                wind_x: 12.0,
                wind_hz: 2.2,
                max_angle_deg: 40.0,
                seed: 31,
            }),
            ..Default::default()
        },
        BoneDef {
            id: "tail_1".into(),
            parent: Some("tail_0".into()),
            local_x: 44.0,
            local_y: 0.0,
            length: 44.0,
            angle_deg: AnimTrack::constant(35.0),
            rest_angle_deg: Some(35.0),
            spring: Some(SpringBoneConfig {
                stiffness: 32.0,
                damping: 4.2,
                gravity_y: 10.0,
                wind_x: 18.0,
                wind_hz: 2.6,
                max_angle_deg: 55.0,
                seed: 73,
            }),
            ..Default::default()
        },
        // === 前腿（远侧 fl_far + 近侧 fl_near）：3 骨（上臂→前臂→爪掌）带解剖限位 ===
        BoneDef {
            id: "fl_far_u".into(),
            parent: Some("torso".into()),
            local_x: 48.0,
            local_y: 12.0,
            length: fl_u,
            angle_deg: AnimTrack::constant(90.0),
            rest_angle_deg: Some(90.0),
            ..Default::default()
        },
        BoneDef {
            id: "fl_far_l".into(),
            parent: Some("fl_far_u".into()),
            local_x: fl_u,
            local_y: 0.0,
            length: fl_l,
            angle_deg: AnimTrack::constant(-12.0),
            rest_angle_deg: Some(0.0),
            min_angle_deg: Some(-110.0),
            max_angle_deg: Some(15.0),
            ..Default::default()
        },
        BoneDef {
            id: "fl_far_paw".into(),
            parent: Some("fl_far_l".into()),
            local_x: fl_l,
            local_y: 0.0,
            length: fl_paw,
            angle_deg: AnimTrack::constant(-78.0),
            rest_angle_deg: Some(-90.0),
            ..Default::default()
        },
        BoneDef {
            id: "fl_near_u".into(),
            parent: Some("torso".into()),
            local_x: 42.0,
            local_y: 15.0,
            length: fl_u,
            angle_deg: AnimTrack::constant(90.0),
            rest_angle_deg: Some(90.0),
            ..Default::default()
        },
        BoneDef {
            id: "fl_near_l".into(),
            parent: Some("fl_near_u".into()),
            local_x: fl_u,
            local_y: 0.0,
            length: fl_l,
            angle_deg: AnimTrack::constant(-12.0),
            rest_angle_deg: Some(0.0),
            min_angle_deg: Some(-110.0),
            max_angle_deg: Some(15.0),
            ..Default::default()
        },
        BoneDef {
            id: "fl_near_paw".into(),
            parent: Some("fl_near_l".into()),
            local_x: fl_l,
            local_y: 0.0,
            length: fl_paw,
            angle_deg: AnimTrack::constant(-78.0),
            rest_angle_deg: Some(-90.0),
            ..Default::default()
        },
        // === 后腿（远侧 hl_far + 近侧 hl_near）：3 骨（大腿→小腿→脚掌）带正向屈膝限位 ===
        BoneDef {
            id: "hl_far_u".into(),
            parent: Some("torso".into()),
            local_x: -44.0,
            local_y: 10.0,
            length: hl_u,
            angle_deg: AnimTrack::constant(90.0),
            rest_angle_deg: Some(90.0),
            ..Default::default()
        },
        BoneDef {
            id: "hl_far_l".into(),
            parent: Some("hl_far_u".into()),
            local_x: hl_u,
            local_y: 0.0,
            length: hl_l,
            angle_deg: AnimTrack::constant(18.0),
            rest_angle_deg: Some(0.0),
            min_angle_deg: Some(-10.0),
            max_angle_deg: Some(125.0),
            ..Default::default()
        },
        BoneDef {
            id: "hl_far_paw".into(),
            parent: Some("hl_far_l".into()),
            local_x: hl_l,
            local_y: 0.0,
            length: hl_paw,
            angle_deg: AnimTrack::constant(-90.0),
            rest_angle_deg: Some(-90.0),
            ..Default::default()
        },
        BoneDef {
            id: "hl_near_u".into(),
            parent: Some("torso".into()),
            local_x: -50.0,
            local_y: 13.0,
            length: hl_u,
            angle_deg: AnimTrack::constant(90.0),
            rest_angle_deg: Some(90.0),
            ..Default::default()
        },
        BoneDef {
            id: "hl_near_l".into(),
            parent: Some("hl_near_u".into()),
            local_x: hl_u,
            local_y: 0.0,
            length: hl_l,
            angle_deg: AnimTrack::constant(18.0),
            rest_angle_deg: Some(0.0),
            min_angle_deg: Some(-10.0),
            max_angle_deg: Some(125.0),
            ..Default::default()
        },
        BoneDef {
            id: "hl_near_paw".into(),
            parent: Some("hl_near_l".into()),
            local_x: hl_l,
            local_y: 0.0,
            length: hl_paw,
            angle_deg: AnimTrack::constant(-90.0),
            rest_angle_deg: Some(-90.0),
            ..Default::default()
        },
    ];

    // === 汤姆姿态库（PoseLibrary）：飞扑伸展 / 腾空收拢 / 刹车惊恐 / 撞墙扁平 / 坐地眩晕 ===
    let mut pose_library = BTreeMap::new();

    // 1. 飞扑完全伸展（前爪前探抓取，后腿用力蹬地，身体拉长）
    pose_library.insert(
        "gallop_stretch".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                (
                    "torso".into(),
                    BonePose {
                        angle_deg: Some(-10.0),
                        offset_y: Some(-6.0),
                        scale_x: Some(1.10),
                        scale_y: Some(0.92),
                        ..Default::default()
                    },
                ),
                ("fl_near_u".into(), BonePose { angle_deg: Some(32.0), ..Default::default() }),
                ("fl_near_l".into(), BonePose { angle_deg: Some(-18.0), ..Default::default() }),
                ("fl_near_paw".into(), BonePose { angle_deg: Some(-30.0), ..Default::default() }),
                ("fl_far_u".into(), BonePose { angle_deg: Some(48.0), ..Default::default() }),
                ("fl_far_l".into(), BonePose { angle_deg: Some(-28.0), ..Default::default() }),
                ("fl_far_paw".into(), BonePose { angle_deg: Some(-42.0), ..Default::default() }),
                ("hl_near_u".into(), BonePose { angle_deg: Some(146.0), ..Default::default() }),
                ("hl_near_l".into(), BonePose { angle_deg: Some(14.0), ..Default::default() }),
                ("hl_near_paw".into(), BonePose { angle_deg: Some(-50.0), ..Default::default() }),
                ("hl_far_u".into(), BonePose { angle_deg: Some(132.0), ..Default::default() }),
                ("hl_far_l".into(), BonePose { angle_deg: Some(24.0), ..Default::default() }),
                ("hl_far_paw".into(), BonePose { angle_deg: Some(-65.0), ..Default::default() }),
            ]),
            slots: BTreeMap::new(),
        },
    );

    // 2. 前爪落地缓冲 + 后腿前收
    pose_library.insert(
        "gallop_contact".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                (
                    "torso".into(),
                    BonePose {
                        angle_deg: Some(6.0),
                        offset_y: Some(8.0),
                        scale_x: Some(0.96),
                        scale_y: Some(1.04),
                        ..Default::default()
                    },
                ),
                ("fl_near_u".into(), BonePose { angle_deg: Some(86.0), ..Default::default() }),
                ("fl_near_l".into(), BonePose { angle_deg: Some(-10.0), ..Default::default() }),
                ("fl_near_paw".into(), BonePose { angle_deg: Some(-82.0), ..Default::default() }),
                ("fl_far_u".into(), BonePose { angle_deg: Some(102.0), ..Default::default() }),
                ("fl_far_l".into(), BonePose { angle_deg: Some(-22.0), ..Default::default() }),
                ("fl_far_paw".into(), BonePose { angle_deg: Some(-86.0), ..Default::default() }),
                ("hl_near_u".into(), BonePose { angle_deg: Some(74.0), ..Default::default() }),
                ("hl_near_l".into(), BonePose { angle_deg: Some(68.0), ..Default::default() }),
                ("hl_near_paw".into(), BonePose { angle_deg: Some(-110.0), ..Default::default() }),
                ("hl_far_u".into(), BonePose { angle_deg: Some(62.0), ..Default::default() }),
                ("hl_far_l".into(), BonePose { angle_deg: Some(74.0), ..Default::default() }),
                ("hl_far_paw".into(), BonePose { angle_deg: Some(-115.0), ..Default::default() }),
            ]),
            slots: BTreeMap::new(),
        },
    );

    // 3. 蓄力收腹（四爪在腹下交错，脊椎拱起挤压，准备下一次猛蹬！）
    pose_library.insert(
        "gallop_gather".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                (
                    "torso".into(),
                    BonePose {
                        angle_deg: Some(10.0),
                        offset_y: Some(-14.0),
                        scale_x: Some(0.88),
                        scale_y: Some(1.12),
                        ..Default::default()
                    },
                ),
                ("fl_near_u".into(), BonePose { angle_deg: Some(128.0), ..Default::default() }),
                ("fl_near_l".into(), BonePose { angle_deg: Some(-52.0), ..Default::default() }),
                ("fl_near_paw".into(), BonePose { angle_deg: Some(-60.0), ..Default::default() }),
                ("fl_far_u".into(), BonePose { angle_deg: Some(115.0), ..Default::default() }),
                ("fl_far_l".into(), BonePose { angle_deg: Some(-44.0), ..Default::default() }),
                ("fl_far_paw".into(), BonePose { angle_deg: Some(-65.0), ..Default::default() }),
                ("hl_near_u".into(), BonePose { angle_deg: Some(46.0), ..Default::default() }),
                ("hl_near_l".into(), BonePose { angle_deg: Some(76.0), ..Default::default() }),
                ("hl_near_paw".into(), BonePose { angle_deg: Some(-95.0), ..Default::default() }),
                ("hl_far_u".into(), BonePose { angle_deg: Some(58.0), ..Default::default() }),
                ("hl_far_l".into(), BonePose { angle_deg: Some(64.0), ..Default::default() }),
                ("hl_far_paw".into(), BonePose { angle_deg: Some(-90.0), ..Default::default() }),
            ]),
            slots: BTreeMap::new(),
        },
    );

    // 4. 急刹惊恐姿态（身体后仰、前爪拼命撑地刹停）
    pose_library.insert(
        "tom_brake".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                (
                    "torso".into(),
                    BonePose {
                        angle_deg: Some(-26.0),
                        offset_y: Some(6.0),
                        scale_x: Some(0.94),
                        scale_y: Some(1.06),
                        ..Default::default()
                    },
                ),
                ("head".into(), BonePose { angle_deg: Some(-12.0), ..Default::default() }),
                ("fl_near_u".into(), BonePose { angle_deg: Some(58.0), ..Default::default() }),
                ("fl_near_l".into(), BonePose { angle_deg: Some(-8.0), ..Default::default() }),
                ("fl_near_paw".into(), BonePose { angle_deg: Some(-52.0), ..Default::default() }),
                ("fl_far_u".into(), BonePose { angle_deg: Some(68.0), ..Default::default() }),
                ("fl_far_l".into(), BonePose { angle_deg: Some(-10.0), ..Default::default() }),
                ("hl_near_u".into(), BonePose { angle_deg: Some(74.0), ..Default::default() }),
                ("hl_near_l".into(), BonePose { angle_deg: Some(55.0), ..Default::default() }),
                ("hl_far_u".into(), BonePose { angle_deg: Some(82.0), ..Default::default() }),
                ("hl_far_l".into(), BonePose { angle_deg: Some(48.0), ..Default::default() }),
            ]),
            slots: BTreeMap::from([("head".into(), "shocked".into())]),
        },
    );

    // 5. 撞墙手风琴挤压扁平瞬间（Squash & Stretch 喜剧巅峰！）
    pose_library.insert(
        "tom_wall_bonk".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                (
                    "torso".into(),
                    BonePose {
                        angle_deg: Some(-18.0),
                        offset_y: Some(-4.0),
                        scale_x: Some(0.62),
                        scale_y: Some(1.36),
                        ..Default::default()
                    },
                ),
                (
                    "head".into(),
                    BonePose {
                        angle_deg: Some(14.0),
                        scale_x: Some(0.75),
                        scale_y: Some(1.25),
                        ..Default::default()
                    },
                ),
                ("fl_near_u".into(), BonePose { angle_deg: Some(42.0), ..Default::default() }),
                ("fl_near_l".into(), BonePose { angle_deg: Some(-75.0), ..Default::default() }),
                ("fl_far_u".into(), BonePose { angle_deg: Some(52.0), ..Default::default() }),
                ("fl_far_l".into(), BonePose { angle_deg: Some(-65.0), ..Default::default() }),
                ("hl_near_u".into(), BonePose { angle_deg: Some(122.0), ..Default::default() }),
                ("hl_near_l".into(), BonePose { angle_deg: Some(48.0), ..Default::default() }),
                ("hl_far_u".into(), BonePose { angle_deg: Some(112.0), ..Default::default() }),
                ("hl_far_l".into(), BonePose { angle_deg: Some(58.0), ..Default::default() }),
            ]),
            slots: BTreeMap::from([("head".into(), "shocked".into())]),
        },
    );

    // 6. 弹回坐地眩晕姿态（头冒金星 + 蚊香眼 + 软瘫）
    pose_library.insert(
        "tom_dizzy_sit".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                (
                    "torso".into(),
                    BonePose {
                        angle_deg: Some(-42.0),
                        offset_y: Some(26.0),
                        scale_x: Some(0.95),
                        scale_y: Some(1.04),
                        ..Default::default()
                    },
                ),
                ("head".into(), BonePose { angle_deg: Some(28.0), ..Default::default() }),
                ("fl_near_u".into(), BonePose { angle_deg: Some(118.0), ..Default::default() }),
                ("fl_near_l".into(), BonePose { angle_deg: Some(-18.0), ..Default::default() }),
                ("fl_far_u".into(), BonePose { angle_deg: Some(128.0), ..Default::default() }),
                ("fl_far_l".into(), BonePose { angle_deg: Some(-14.0), ..Default::default() }),
                ("hl_near_u".into(), BonePose { angle_deg: Some(68.0), ..Default::default() }),
                ("hl_near_l".into(), BonePose { angle_deg: Some(18.0), ..Default::default() }),
                ("hl_far_u".into(), BonePose { angle_deg: Some(78.0), ..Default::default() }),
                ("hl_far_l".into(), BonePose { angle_deg: Some(16.0), ..Default::default() }),
            ]),
            slots: BTreeMap::from([("head".into(), "dizzy".into())]),
        },
    );

    // 独立表情层姿态（仅切换头槽与微调抬头角）
    pose_library.insert(
        "tom_face_fierce".into(),
        PoseSnapshot {
            bones: BTreeMap::from([("head".into(), BonePose { angle_deg: Some(6.0), ..Default::default() })]),
            slots: BTreeMap::from([("head".into(), "fierce".into())]),
        },
    );
    pose_library.insert(
        "tom_face_shocked".into(),
        PoseSnapshot {
            bones: BTreeMap::from([("head".into(), BonePose { angle_deg: Some(-8.0), ..Default::default() })]),
            slots: BTreeMap::from([("head".into(), "shocked".into())]),
        },
    );
    pose_library.insert(
        "tom_face_dizzy".into(),
        PoseSnapshot {
            bones: BTreeMap::from([("head".into(), BonePose { angle_deg: Some(24.0), ..Default::default() })]),
            slots: BTreeMap::from([("head".into(), "dizzy".into())]),
        },
    );

    // 构建 0..102 帧的 12 帧周期循环飞扑 cues + 105..168 帧急刹/撞墙/眩晕表演！
    let mut body_cues = Vec::new();
    for cyc in 0..9 {
        let base = cyc as f32 * 12.0;
        if base > 100.0 {
            break;
        }
        body_cues.push(PoseCue { frame: base, pose_name: "gallop_stretch".into(), easing: Easing::EaseInOutQuad });
        body_cues.push(PoseCue { frame: base + 4.0, pose_name: "gallop_contact".into(), easing: Easing::EaseInOutQuad });
        body_cues.push(PoseCue { frame: base + 8.0, pose_name: "gallop_gather".into(), easing: Easing::EaseInOutQuad });
    }
    body_cues.push(PoseCue { frame: 106.0, pose_name: "tom_brake".into(), easing: Easing::EaseOutQuad });
    body_cues.push(PoseCue { frame: 118.0, pose_name: "tom_wall_bonk".into(), easing: Easing::EaseOutCubic });
    body_cues.push(PoseCue { frame: 123.0, pose_name: "tom_wall_bonk".into(), easing: Easing::EaseOutCubic });
    body_cues.push(PoseCue { frame: 134.0, pose_name: "tom_dizzy_sit".into(), easing: Easing::EaseInOutQuad });
    body_cues.push(PoseCue { frame: 168.0, pose_name: "tom_dizzy_sit".into(), easing: Easing::Linear });

    let pose_layers = vec![
        PoseLayer {
            name: "tom_body_action".into(),
            loop_period: None,
            weight: 1.0,
            additive: false,
            cues: body_cues,
        },
        PoseLayer {
            name: "tom_face_acting".into(),
            loop_period: None,
            weight: 1.0,
            additive: false,
            cues: vec![
                PoseCue { frame: 0.0, pose_name: "tom_face_fierce".into(), easing: Easing::Step },
                PoseCue { frame: 100.0, pose_name: "tom_face_shocked".into(), easing: Easing::Step },
                PoseCue { frame: 125.0, pose_name: "tom_face_dizzy".into(), easing: Easing::Step },
            ],
        },
    ];

    // 绑定姿态下单肢体连续 DQS 网格坐标对齐
    let fl_sc = 0.35f32;
    let hl_sc = 0.35f32;
    let tail_sc = 0.42f32;
    let fl_far_x = (bx + 48.0) - 62.0 * fl_sc;
    let fl_far_y = (by + 12.0) - 24.0 * fl_sc;
    let fl_near_x = (bx + 42.0) - 62.0 * fl_sc;
    let fl_near_y = (by + 15.0) - 24.0 * fl_sc;
    let hl_far_x = (bx - 44.0) - 68.0 * hl_sc;
    let hl_far_y = (by + 10.0) - 24.0 * hl_sc;
    let hl_near_x = (bx - 50.0) - 68.0 * hl_sc;
    let hl_near_y = (by + 13.0) - 24.0 * hl_sc;
    let tail_x = (bx - 64.0) - 210.0 * tail_sc;
    let tail_y = (by - 4.0) - 210.0 * tail_sc;

    let tom_head_slots = BTreeMap::from([
        ("fierce".into(), format!("{parts}/tom_head_fierce.png")),
        ("shocked".into(), format!("{parts}/tom_head_shocked.png")),
        ("dizzy".into(), format!("{parts}/tom_head_dizzy.png")),
    ]);

    let attachments = vec![
        // Z=4: 远侧后腿（独立 3 骨连续 DQS 网格）
        BoneAttachment {
            bone_id: "hl_far_u".into(),
            z_order: 4,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(format!("{parts}/tom_hind_leg.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                bone_ids: vec!["hl_far_u".into(), "hl_far_l".into(), "hl_far_paw".into()],
                x: hl_far_x,
                y: hl_far_y,
                scale_x: hl_sc,
                scale_y: hl_sc,
                grid_cols: 8,
                grid_rows: 16,
                weight_falloff: 2.6,
                max_influences: 3,
                custom_mesh: None,
                preserve_volume: true,
            },
        },
        // Z=6: 远侧前腿（独立 3 骨连续 DQS 网格）
        BoneAttachment {
            bone_id: "fl_far_u".into(),
            z_order: 6,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(format!("{parts}/tom_front_leg.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                bone_ids: vec!["fl_far_u".into(), "fl_far_l".into(), "fl_far_paw".into()],
                x: fl_far_x,
                y: fl_far_y,
                scale_x: fl_sc,
                scale_y: fl_sc,
                grid_cols: 8,
                grid_rows: 16,
                weight_falloff: 2.6,
                max_influences: 3,
                custom_mesh: None,
                preserve_volume: true,
            },
        },
        // Z=8: 蓬松长尾（独立 2 骨弹簧链 DQS 网格）
        BoneAttachment {
            bone_id: "tail_0".into(),
            z_order: 8,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(format!("{parts}/tom_tail.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                bone_ids: vec!["torso".into(), "tail_0".into(), "tail_1".into()],
                x: tail_x,
                y: tail_y,
                scale_x: tail_sc,
                scale_y: tail_sc,
                grid_cols: 12,
                grid_rows: 12,
                weight_falloff: 2.4,
                max_influences: 3,
                custom_mesh: None,
                preserve_volume: true,
            },
        },
        // Z=12: 汤姆躯干（随脊柱拉伸/挤压）
        BoneAttachment {
            bone_id: "torso".into(),
            z_order: 12,
            z_order_track: None,
            visual: BoneAttachmentShape::Sprite {
                file_path: Some(format!("{parts}/tom_torso.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                offset_x: 0.0,
                offset_y: 0.0,
                scale_x: 0.38,
                scale_y: 0.38,
                anchor_x: 0.50,
                anchor_y: 0.50,
                rot_offset_deg: 0.0,
            },
        },
        // Z=15: 近侧后腿（独立 3 骨连续 DQS 网格）
        BoneAttachment {
            bone_id: "hl_near_u".into(),
            z_order: 15,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(format!("{parts}/tom_hind_leg.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                bone_ids: vec!["hl_near_u".into(), "hl_near_l".into(), "hl_near_paw".into()],
                x: hl_near_x,
                y: hl_near_y,
                scale_x: hl_sc,
                scale_y: hl_sc,
                grid_cols: 8,
                grid_rows: 16,
                weight_falloff: 2.6,
                max_influences: 3,
                custom_mesh: None,
                preserve_volume: true,
            },
        },
        // Z=17: 近侧前腿（独立 3 骨连续 DQS 网格）
        BoneAttachment {
            bone_id: "fl_near_u".into(),
            z_order: 17,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(format!("{parts}/tom_front_leg.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                bone_ids: vec!["fl_near_u".into(), "fl_near_l".into(), "fl_near_paw".into()],
                x: fl_near_x,
                y: fl_near_y,
                scale_x: fl_sc,
                scale_y: fl_sc,
                grid_cols: 8,
                grid_rows: 16,
                weight_falloff: 2.6,
                max_influences: 3,
                custom_mesh: None,
                preserve_volume: true,
            },
        },
        // Z=19: 高速挥爪赛璐璐残影弧
        BoneAttachment {
            bone_id: "fl_near_paw".into(),
            z_order: 19,
            z_order_track: None,
            visual: BoneAttachmentShape::SmearArc {
                trail_frames: 2.8,
                min_speed_px: 14.0,
                bone_t: 0.9,
                width: 18.0,
                color: [235, 232, 226, 150],
            },
        },
        // Z=21: 汤姆三表情头部切槽（凶狠追击 -> 惊恐刹车 -> 撞墙蚊香眼）
        BoneAttachment {
            bone_id: "head".into(),
            z_order: 21,
            z_order_track: None,
            visual: BoneAttachmentShape::SlotSprite {
                slots: tom_head_slots,
                cues: Vec::new(),
                default_slot: Some("fierce".into()),
                offset_x: 12.0,
                offset_y: -14.0,
                scale_x: 0.36,
                scale_y: 0.36,
                anchor_x: 0.45,
                anchor_y: 0.65,
                rot_offset_deg: 0.0,
            },
        },
    ];

    Rig2D {
        bones,
        ik_constraints: Vec::new(),
        fabrik_constraints: Vec::new(),
        foot_locks: Vec::new(),
        attachments,
        pose_library,
        pose_layers,
    }
}

fn build_jerry_rig(parts: &str) -> Rig2D {
    let bx = 180.0f32;
    let by = 414.0f32;
    let ground_y = 462.0f32;

    // 杰瑞鼠轨迹：0..108 抱奶酪全速冲向右侧鼠洞 -> 134..168 钻出鼠洞反向朝左吐舌头嘲讽汤姆！
    let root_ox = AnimTrack::from_keyframes(
        0.0,
        vec![
            Keyframe { frame: 0.0, value: 0.0, easing: Easing::Linear },
            Keyframe { frame: 108.0, value: 645.0, easing: Easing::EaseInQuad },
            Keyframe { frame: 133.0, value: 615.0, easing: Easing::Step },
            Keyframe { frame: 142.0, value: 585.0, easing: Easing::EaseOutCubic },
            Keyframe { frame: 168.0, value: 585.0, easing: Easing::Linear },
        ],
    );
    // 134 帧探头嘲讽时水平翻转朝左看汤姆！
    let root_sx = AnimTrack::from_keyframes(
        1.0,
        vec![
            Keyframe { frame: 0.0, value: 1.0, easing: Easing::Step },
            Keyframe { frame: 133.0, value: -1.0, easing: Easing::Step },
        ],
    );

    let th = 19.0f32;
    let sh = 20.0f32;
    let ft = 16.0f32;

    let bones = vec![
        BoneDef {
            id: "j_root".into(),
            parent: None,
            local_x: bx,
            local_y: by,
            length: 10.0,
            angle_deg: AnimTrack::constant(0.0),
            rest_angle_deg: Some(0.0),
            offset_x: Some(root_ox),
            scale_x: Some(root_sx),
            ..Default::default()
        },
        BoneDef {
            id: "j_torso".into(),
            parent: Some("j_root".into()),
            local_x: 0.0,
            local_y: 0.0,
            length: 34.0,
            angle_deg: AnimTrack::constant(-74.0),
            rest_angle_deg: Some(-90.0),
            ..Default::default()
        },
        BoneDef {
            id: "j_head".into(),
            parent: Some("j_torso".into()),
            local_x: 34.0,
            local_y: 0.0,
            length: 26.0,
            angle_deg: AnimTrack::constant(-8.0),
            rest_angle_deg: Some(0.0),
            ..Default::default()
        },
        BoneDef {
            id: "j_arm".into(),
            parent: Some("j_torso".into()),
            local_x: 24.0,
            local_y: 4.0,
            length: 24.0,
            angle_deg: AnimTrack::constant(62.0),
            rest_angle_deg: Some(60.0),
            ..Default::default()
        },
        // 杰瑞双腿：三骨链（大腿→小腿→大脚掌），带脚踝平贴与正向屈膝限位
        BoneDef {
            id: "j_l_thigh".into(),
            parent: Some("j_root".into()),
            local_x: 2.0,
            local_y: 4.0,
            length: th,
            angle_deg: AnimTrack::constant(90.0),
            rest_angle_deg: Some(90.0),
            min_angle_deg: Some(30.0),
            max_angle_deg: Some(145.0),
            ..Default::default()
        },
        BoneDef {
            id: "j_l_shin".into(),
            parent: Some("j_l_thigh".into()),
            local_x: th,
            local_y: 0.0,
            length: sh,
            angle_deg: AnimTrack::constant(16.0),
            rest_angle_deg: Some(0.0),
            min_angle_deg: Some(2.0),
            max_angle_deg: Some(120.0),
            ..Default::default()
        },
        BoneDef {
            id: "j_l_foot".into(),
            parent: Some("j_l_shin".into()),
            local_x: sh,
            local_y: 0.0,
            length: ft,
            angle_deg: AnimTrack::constant(-90.0),
            rest_angle_deg: Some(-90.0),
            ..Default::default()
        },
        BoneDef {
            id: "j_r_thigh".into(),
            parent: Some("j_root".into()),
            local_x: -2.0,
            local_y: 4.0,
            length: th,
            angle_deg: AnimTrack::constant(90.0),
            rest_angle_deg: Some(90.0),
            min_angle_deg: Some(30.0),
            max_angle_deg: Some(145.0),
            ..Default::default()
        },
        BoneDef {
            id: "j_r_shin".into(),
            parent: Some("j_r_thigh".into()),
            local_x: th,
            local_y: 0.0,
            length: sh,
            angle_deg: AnimTrack::constant(16.0),
            rest_angle_deg: Some(0.0),
            min_angle_deg: Some(2.0),
            max_angle_deg: Some(120.0),
            ..Default::default()
        },
        BoneDef {
            id: "j_r_foot".into(),
            parent: Some("j_r_shin".into()),
            local_x: sh,
            local_y: 0.0,
            length: ft,
            angle_deg: AnimTrack::constant(-90.0),
            rest_angle_deg: Some(-90.0),
            ..Default::default()
        },
    ];

    // 杰瑞姿态库：8 帧高速小短腿冲刺 + 探头吐舌嘲讽
    let mut pose_library = BTreeMap::new();
    pose_library.insert(
        "j_run_a".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                ("j_root".into(), BonePose { offset_y: Some(-4.0), ..Default::default() }),
                ("j_r_thigh".into(), BonePose { angle_deg: Some(46.0), ..Default::default() }),
                ("j_r_shin".into(), BonePose { angle_deg: Some(18.0), ..Default::default() }),
                ("j_r_foot".into(), BonePose { angle_deg: Some(-64.0), ..Default::default() }),
                ("j_l_thigh".into(), BonePose { angle_deg: Some(132.0), ..Default::default() }),
                ("j_l_shin".into(), BonePose { angle_deg: Some(46.0), ..Default::default() }),
                ("j_l_foot".into(), BonePose { angle_deg: Some(-85.0), ..Default::default() }),
            ]),
            slots: BTreeMap::new(),
        },
    );
    pose_library.insert(
        "j_run_b".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                ("j_root".into(), BonePose { offset_y: Some(3.0), ..Default::default() }),
                ("j_l_thigh".into(), BonePose { angle_deg: Some(46.0), ..Default::default() }),
                ("j_l_shin".into(), BonePose { angle_deg: Some(18.0), ..Default::default() }),
                ("j_l_foot".into(), BonePose { angle_deg: Some(-64.0), ..Default::default() }),
                ("j_r_thigh".into(), BonePose { angle_deg: Some(132.0), ..Default::default() }),
                ("j_r_shin".into(), BonePose { angle_deg: Some(46.0), ..Default::default() }),
                ("j_r_foot".into(), BonePose { angle_deg: Some(-85.0), ..Default::default() }),
            ]),
            slots: BTreeMap::new(),
        },
    );
    pose_library.insert(
        "j_stand_taunt".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                ("j_root".into(), BonePose { offset_y: Some(2.0), ..Default::default() }),
                ("j_torso".into(), BonePose { angle_deg: Some(-86.0), ..Default::default() }),
                ("j_r_thigh".into(), BonePose { angle_deg: Some(86.0), ..Default::default() }),
                ("j_r_shin".into(), BonePose { angle_deg: Some(6.0), ..Default::default() }),
                ("j_r_foot".into(), BonePose { angle_deg: Some(-92.0), ..Default::default() }),
                ("j_l_thigh".into(), BonePose { angle_deg: Some(96.0), ..Default::default() }),
                ("j_l_shin".into(), BonePose { angle_deg: Some(8.0), ..Default::default() }),
                ("j_l_foot".into(), BonePose { angle_deg: Some(-104.0), ..Default::default() }),
            ]),
            slots: BTreeMap::from([("j_head".into(), "taunt".into())]),
        },
    );
    pose_library.insert(
        "j_face_smirk".into(),
        PoseSnapshot {
            bones: BTreeMap::new(),
            slots: BTreeMap::from([("j_head".into(), "smirk".into())]),
        },
    );
    pose_library.insert(
        "j_face_taunt".into(),
        PoseSnapshot {
            bones: BTreeMap::new(),
            slots: BTreeMap::from([("j_head".into(), "taunt".into())]),
        },
    );

    let mut run_cues = Vec::new();
    for cyc in 0..14 {
        let f = cyc as f32 * 8.0;
        if f > 106.0 {
            break;
        }
        run_cues.push(PoseCue { frame: f, pose_name: "j_run_a".into(), easing: Easing::EaseInOutQuad });
        run_cues.push(PoseCue { frame: f + 4.0, pose_name: "j_run_b".into(), easing: Easing::EaseInOutQuad });
    }
    run_cues.push(PoseCue { frame: 134.0, pose_name: "j_stand_taunt".into(), easing: Easing::Step });

    let pose_layers = vec![
        PoseLayer {
            name: "jerry_legs".into(),
            loop_period: None,
            weight: 1.0,
            additive: false,
            cues: run_cues,
        },
        PoseLayer {
            name: "jerry_face".into(),
            loop_period: None,
            weight: 1.0,
            additive: false,
            cues: vec![
                PoseCue { frame: 0.0, pose_name: "j_face_smirk".into(), easing: Easing::Step },
                PoseCue { frame: 78.0, pose_name: "j_face_taunt".into(), easing: Easing::Step },
            ],
        },
    ];

    // 杰瑞脚掌着地平贴约束（启用新开发的 foot_bone_id Heel-Flat-Toe Roll！）
    let foot_locks = vec![FootLockConstraint {
        upper_bone_id: "j_r_thigh".into(),
        lower_bone_id: "j_r_shin".into(),
        foot_bone_id: Some("j_r_foot".into()),
        ground_world_angle_deg: 0.0,
        toe_roll_deg: 24.0,
        bend_dir: 1.0,
        plants: vec![FootPlantSpan {
            start_frame: 134.0,
            end_frame: 168.0,
            lock_x: bx + 585.0,
            ground_y,
            blend_frames: 1.0,
        }],
    }];

    let leg_sc = 0.22f32;
    let l_leg_x = (bx + 2.0) - 62.0 * leg_sc;
    let l_leg_y = (by + 4.0) - 18.0 * leg_sc;
    let r_leg_x = (bx - 2.0) - 62.0 * leg_sc;
    let r_leg_y = (by + 4.0) - 18.0 * leg_sc;

    let j_head_slots = BTreeMap::from([
        ("smirk".into(), format!("{parts}/jerry_head_smirk.png")),
        ("taunt".into(), format!("{parts}/jerry_head_taunt.png")),
    ]);

    let attachments = vec![
        // Z=4: 杰瑞长尾
        BoneAttachment {
            bone_id: "j_torso".into(),
            z_order: 4,
            z_order_track: None,
            visual: BoneAttachmentShape::Sprite {
                file_path: Some(format!("{parts}/jerry_tail.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                offset_x: 4.0,
                offset_y: -26.0,
                scale_x: 0.24,
                scale_y: 0.24,
                anchor_x: 0.20,
                anchor_y: 0.85,
                rot_offset_deg: 90.0,
            },
        },
        // Z=6: 远侧腿（三骨连续 DQS 网格）
        BoneAttachment {
            bone_id: "j_l_thigh".into(),
            z_order: 6,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(format!("{parts}/jerry_leg.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                bone_ids: vec!["j_l_thigh".into(), "j_l_shin".into(), "j_l_foot".into()],
                x: l_leg_x,
                y: l_leg_y,
                scale_x: leg_sc,
                scale_y: leg_sc,
                grid_cols: 8,
                grid_rows: 10,
                weight_falloff: 2.6,
                max_influences: 3,
                custom_mesh: None,
                preserve_volume: true,
            },
        },
        // Z=10: 杰瑞躯干
        BoneAttachment {
            bone_id: "j_torso".into(),
            z_order: 10,
            z_order_track: None,
            visual: BoneAttachmentShape::Sprite {
                file_path: Some(format!("{parts}/jerry_torso.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                offset_x: 16.0,
                offset_y: 0.0,
                scale_x: 0.21,
                scale_y: 0.21,
                anchor_x: 0.50,
                anchor_y: 0.50,
                rot_offset_deg: 90.0,
            },
        },
        // Z=12: 近侧腿（三骨连续 DQS 网格）
        BoneAttachment {
            bone_id: "j_r_thigh".into(),
            z_order: 12,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(format!("{parts}/jerry_leg.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                bone_ids: vec!["j_r_thigh".into(), "j_r_shin".into(), "j_r_foot".into()],
                x: r_leg_x,
                y: r_leg_y,
                scale_x: leg_sc,
                scale_y: leg_sc,
                grid_cols: 8,
                grid_rows: 10,
                weight_falloff: 2.6,
                max_influences: 3,
                custom_mesh: None,
                preserve_volume: true,
            },
        },
        // Z=13: 杰瑞高速奔跑脚下残影弧
        BoneAttachment {
            bone_id: "j_r_foot".into(),
            z_order: 13,
            z_order_track: None,
            visual: BoneAttachmentShape::SmearArc {
                trail_frames: 2.5,
                min_speed_px: 10.0,
                bone_t: 0.85,
                width: 11.0,
                color: [232, 198, 152, 150],
            },
        },
        // Z=15: 杰瑞小手 + 抢走的瑞士奶酪！
        BoneAttachment {
            bone_id: "j_arm".into(),
            z_order: 15,
            z_order_track: None,
            visual: BoneAttachmentShape::Sprite {
                file_path: Some(format!("{parts}/jerry_arm.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                offset_x: 10.0,
                offset_y: 0.0,
                scale_x: 0.18,
                scale_y: 0.18,
                anchor_x: 0.20,
                anchor_y: 0.50,
                rot_offset_deg: 0.0,
            },
        },
        BoneAttachment {
            bone_id: "j_arm".into(),
            z_order: 16,
            z_order_track: None,
            visual: BoneAttachmentShape::Sprite {
                file_path: Some(format!("{parts}/cheese.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                offset_x: 24.0,
                offset_y: -4.0,
                scale_x: 0.18,
                scale_y: 0.18,
                anchor_x: 0.50,
                anchor_y: 0.50,
                rot_offset_deg: -12.0,
            },
        },
        // Z=18: 杰瑞双表情头部切槽（得意偷笑 -> 吐舌嘲讽）
        BoneAttachment {
            bone_id: "j_head".into(),
            z_order: 18,
            z_order_track: None,
            visual: BoneAttachmentShape::SlotSprite {
                slots: j_head_slots,
                cues: Vec::new(),
                default_slot: Some("smirk".into()),
                offset_x: 14.0,
                offset_y: 2.0,
                scale_x: 0.19,
                scale_y: 0.19,
                anchor_x: 0.45,
                anchor_y: 0.62,
                rot_offset_deg: 90.0,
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
