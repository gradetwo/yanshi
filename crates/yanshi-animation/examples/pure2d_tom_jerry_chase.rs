//! 偃师纯 2D《猫和老鼠》专业混合管线重制版（7s · 960x540 · 24fps）
//!
//! 100% 纯 2D 骨骼蒙皮 + 极端关键帧换图（Rig + Cel Swap）工业管线（零视频生成模型）：
//! 1. **3 骨弹性脊柱躯干蒙皮（`tom_pelvis -> tom_waist -> tom_chest` + DQS 体积保持）**：
//!    彻底告别僵硬静态躯干贴图，奔跑聚力时脊椎大弧度 C 型弓背、腾空飞扑时 S 型拉直；
//! 2. **关节柔边无缝拼合 + 独立 4 肢 DQS 蒙皮**：腿根 18% 柔边融入躯干毛色，彻底消除“纸片皮影黑边缝”；
//! 3. **极端动作专属水彩换帧（Rig → Cel Swap）**：
//!    - 常规追逐（0..90 帧）：骨骼网格驱动；
//!    - 急停刹车（90..104 帧）：切槽换入专属水彩急停帧 `tom_skid_brake.png` + 脚底扬尘；
//!    - 贴墙撞扁（104..122 帧）：精准撞击右侧木柱墙面 `x=900`，切槽换入手风琴压扁帧 `tom_wall_splat.png` + 镜头震屏（彻底废除粗糙刚体拉扁）；
//!    - 眩晕瘫坐（122..168 帧）：切槽换入揉头包瘫坐帧 `tom_dizzy_sit.png`（带呼吸晃动次级运动）+ 头顶正上方 3 颗错拍盘旋金星元件；
//! 4. **鼠洞空间透视对齐**：杰瑞精准冲进右侧鼠洞 `(835, 415)` 消失，撞墙后从鼠洞拱门探出 `jerry_peek.png` 眨眼嘲讽。

use std::collections::BTreeMap;
use std::path::PathBuf;

use yanshi_animation::{
    export_animation, AnimTrack, AnimationEngine, AnimationProject, BlendMode, BoneAttachment,
    BoneAttachmentShape, BoneDef, BonePose, Camera2D, CastShadow, DropShadow, Easing, ExportFormat,
    ExportOptions, ExposureMode, Keyframe, LayerEffects, LoopMode, PaperLockMode, PoseCue,
    PoseLayer, PoseSnapshot, PostProcess, Reflection, Rig2D, RimLight, SpringBoneConfig, Track,
    TrackColorAdjust, TrackKind, Transform2D, VectorShape,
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

    // 1) 背景：暖阳木地板走廊（鼠洞中心 x≈835, y≈415；右侧木柱墙面 x≈900）
    let bg_track = Track {
        id: "bg_hallway".into(),
        name: "木地板走廊背景".into(),
        z_index: 0,
        parallax_factor: 1.0, // 锁死背景与角色空间透视，确保撞墙与鼠洞坐标 100% 严丝合缝
        content: TrackKind::BitmapRgba {
            source_layer_id: None,
            file_path: Some(bg_path.into()),
            rgba_b64: String::new(),
            width: 960,
            height: 540,
        },
        ..Default::default()
    };

    // 2) 可复用元件 A：高速奔跑与急停扬尘云团（定义 1 次，全片多实例复用）
    let sym_dust = Track {
        id: "sym_dust".into(),
        name: "元件：奔跑扬尘".into(),
        z_index: 1,
        content: TrackKind::SymbolDef {
            canvas_w: 110,
            canvas_h: 72,
            duration_frames: 14,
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
                                tx: 68.0,
                                ty: 48.0,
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
                                tx: 48.0,
                                ty: 36.0,
                                sx: 1.05,
                                sy: 0.85,
                                skew_x_deg: -16.0,
                                opacity: 0.82,
                                ..Default::default()
                            },
                            easing: Easing::EaseOutQuad,
                        },
                        Keyframe {
                            frame: 13.0,
                            value: Transform2D {
                                tx: 16.0,
                                ty: 18.0,
                                sx: 1.55,
                                sy: 1.15,
                                skew_x_deg: -26.0,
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
                            fill: [250, 242, 226, 225],
                            stroke: Some([175, 152, 128, 150]),
                            stroke_width: 1.4,
                        },
                        VectorShape::Circle {
                            cx: -14.0,
                            cy: 4.0,
                            radius: 11.0,
                            fill: [244, 234, 216, 205],
                            stroke: None,
                            stroke_width: 0.0,
                        },
                        VectorShape::Circle {
                            cx: 12.0,
                            cy: 5.0,
                            radius: 9.0,
                            fill: [252, 246, 236, 195],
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

    // 3) 可复用元件 B：眩晕盘旋金星（定义 1 次，3 颗星错拍实例化在汤姆头顶正上方）
    let mut star_tf = AnimTrack::constant(Transform2D::default());
    for f in (0..=18).step_by(2) {
        let a = (f as f32 / 18.0) * std::f32::consts::TAU;
        star_tf.set_keyframe(
            f as f32,
            Transform2D {
                tx: 75.0 + a.cos() * 48.0,
                ty: 32.0 + a.sin() * 13.0,
                sx: 0.85 + 0.35 * a.sin(),
                sy: 0.85 + 0.35 * a.sin(),
                rot_deg: f as f32 * 20.0,
                opacity: 0.98,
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
            canvas_w: 150,
            canvas_h: 64,
            duration_frames: 18,
            tracks: vec![Track {
                id: "star_orbiter".into(),
                name: "金星".into(),
                z_index: 1,
                transform: star_tf,
                content: TrackKind::StaticShapes {
                    canvas_w: 150,
                    canvas_h: 64,
                    shapes: vec![VectorShape::Polygon {
                        points: vec![
                            [0.0, -11.0],
                            [3.3, -3.3],
                            [11.0, -2.2],
                            [5.0, 2.8],
                            [7.2, 10.5],
                            [0.0, 6.0],
                            [-7.2, 10.5],
                            [-5.0, 2.8],
                            [-11.0, -2.2],
                            [-3.3, -3.3],
                        ],
                        fill: [255, 218, 58, 255],
                        stroke: Some([128, 76, 18, 255]),
                        stroke_width: 1.6,
                    }],
                },
                ..Default::default()
            }],
        },
        ..Default::default()
    };

    // 场景融合特效（贴合走廊左上窗光方向 -140° + 暖木地板反光 + 双层接触阴影/Contact AO + 去白边）
    let char_grounded_fx = LayerEffects {
        defringe_strength: 0.85,
        color_adjust: Some(TrackColorAdjust {
            brightness: -0.02,
            contrast: 1.05,
            saturation: 1.04,
            hue_shift_deg: 0.0,
        }),
        tint_color: Some([255, 224, 172, 22]), // 统一暖阳走廊色温
        rim_light: Some(RimLight {
            angle_deg: -140.0, // 左上窗户入射光方向
            follow_point_light: false,
            color: [255, 232, 178, 255],
            width_px: 5.0,
            intensity: 0.45,
        }),
        cast_shadow: Some(CastShadow {
            skew_x: 0.38, // 正值向右下倾倒，严丝合缝匹配走廊斜射窗光！
            scale_y: 0.18,
            offset_y: -3.0, // 紧咬脚底接触带，杜绝悬浮缝隙
            opacity: 0.50,  // 内置 Contact AO 自动在脚底压实至 ~0.76
            blur_px: 4.5,
            color: [42, 24, 10, 255], // 暖深木棕阴影，绝非死灰
        }),
        reflection: Some(Reflection {
            gap_px: 0.0,
            height_ratio: 0.20,
            opacity: 0.13, // 打蜡木地板微弱镜面反光
            blur_px: 3.5,
        }),
        ..Default::default()
    };

    // 贴墙撞扁专属特效：压在右侧木柱墙面，用墙面接触阴影替代地面长影
    let wall_splat_fx = LayerEffects {
        defringe_strength: 0.85,
        color_adjust: Some(TrackColorAdjust {
            brightness: -0.02,
            contrast: 1.06,
            saturation: 1.04,
            hue_shift_deg: 0.0,
        }),
        tint_color: Some([255, 224, 172, 22]),
        rim_light: Some(RimLight {
            angle_deg: -140.0,
            follow_point_light: false,
            color: [255, 232, 178, 255],
            width_px: 5.0,
            intensity: 0.42,
        }),
        drop_shadow: Some(DropShadow {
            dx: 6.0,
            dy: 5.0,
            blur_px: 5.0,
            color: [42, 24, 10, 145],
        }),
        ..Default::default()
    };

    // 4) 汤姆猫追逐骨骼层（仅在 0..90 帧显示：3 骨弹性脊柱躯干 + 柔边无缝四肢 DQS + 弹簧尾巴）
    let mut tom_chase_rig = Track {
        id: "tom_chase_rig".into(),
        name: "汤姆猫骨骼追逐层".into(),
        z_index: 24,
        in_frame: Some(0),
        out_frame: Some(90),
        exposure: ExposureMode::OnOnes,
        content: TrackKind::Rigged {
            canvas_w: w,
            canvas_h: h,
            rig: build_tom_flexible_chase_rig(parts),
        },
        ..Default::default()
    };
    tom_chase_rig.effects = char_grounded_fx.clone();

    // 5) 汤姆猫极端换帧 A：急停刹车滑行（90..104 帧，462x342 -> scale 0.56 ≈ 259x192）
    let mut tom_skid_cel = Track {
        id: "tom_skid_brake_cel".into(),
        name: "汤姆猫极端换帧：急停刹车".into(),
        z_index: 25,
        in_frame: Some(90),
        out_frame: Some(104),
        transform: AnimTrack::from_keyframes(
            Transform2D::default(),
            vec![
                Keyframe {
                    frame: 90.0,
                    value: Transform2D {
                        tx: 520.0,
                        ty: 266.0,
                        sx: 0.55,
                        sy: 0.55,
                        rot_deg: -4.0,
                        opacity: 1.0,
                        ..Default::default()
                    },
                    easing: Easing::EaseOutQuad,
                },
                Keyframe {
                    frame: 103.0,
                    value: Transform2D {
                        tx: 625.0,
                        ty: 270.0,
                        sx: 0.57,
                        sy: 0.54,
                        rot_deg: 2.0,
                        opacity: 1.0,
                        ..Default::default()
                    },
                    easing: Easing::EaseInQuad,
                },
            ],
        ),
        content: TrackKind::BitmapRgba {
            source_layer_id: None,
            file_path: Some(format!("{parts}/tom_skid_brake.png")),
            rgba_b64: String::new(),
            width: 462,
            height: 342,
        },
        ..Default::default()
    };
    tom_skid_cel.effects = char_grounded_fx.clone();

    // 6) 汤姆猫极端换帧 B：贴墙撞成手风琴（104..122 帧，精准贴紧右侧木柱墙面 x=900！）
    // tom_wall_splat.png = 433x280 @ sx=0.58 -> 251x162; tx=656 => 右边缘精准贴齐 x=907 墙面！
    let mut tom_splat_cel = Track {
        id: "tom_wall_splat_cel".into(),
        name: "汤姆猫极端换帧：撞墙压扁".into(),
        z_index: 25,
        in_frame: Some(104),
        out_frame: Some(122),
        transform: AnimTrack::from_keyframes(
            Transform2D::default(),
            vec![
                Keyframe {
                    frame: 104.0,
                    value: Transform2D {
                        tx: 668.0,
                        ty: 274.0,
                        sx: 0.55,
                        sy: 0.62,
                        opacity: 1.0,
                        ..Default::default()
                    },
                    easing: Easing::EaseOutCubic,
                },
                Keyframe {
                    frame: 108.0,
                    value: Transform2D {
                        tx: 656.0,
                        ty: 282.0,
                        sx: 0.58,
                        sy: 0.58,
                        opacity: 1.0,
                        ..Default::default()
                    },
                    easing: Easing::EaseInOutQuad,
                },
                Keyframe {
                    frame: 118.0,
                    value: Transform2D {
                        tx: 654.0,
                        ty: 294.0,
                        sx: 0.58,
                        sy: 0.57,
                        rot_deg: -2.0,
                        opacity: 1.0,
                        ..Default::default()
                    },
                    easing: Easing::EaseInQuad,
                },
                Keyframe {
                    frame: 121.0,
                    value: Transform2D {
                        tx: 642.0,
                        ty: 312.0,
                        sx: 0.57,
                        sy: 0.56,
                        rot_deg: -5.0,
                        opacity: 1.0,
                        ..Default::default()
                    },
                    easing: Easing::Linear,
                },
            ],
        ),
        content: TrackKind::BitmapRgba {
            source_layer_id: None,
            file_path: Some(format!("{parts}/tom_wall_splat.png")),
            rgba_b64: String::new(),
            width: 433,
            height: 280,
        },
        ..Default::default()
    };
    tom_splat_cel.effects = wall_splat_fx;

    // 7) 汤姆猫极端换帧 C：眩晕揉头瘫坐（122..168 帧，带呼吸和微晃次级动态，绝不死帧！）
    // tom_dizzy_sit.png = 369x354 @ 0.54 ≈ 199x191; pivot 放在底部中心，摇晃更自然
    let mut sit_tf = AnimTrack::constant(Transform2D::default());
    for f in (122..=168).step_by(6) {
        let phase = ((f - 122) as f32 / 18.0) * std::f32::consts::TAU;
        let sway = phase.sin() * 3.2;
        let breath = phase.cos() * 0.018;
        sit_tf.set_keyframe(
            f as f32,
            Transform2D {
                tx: 556.0 + phase.sin() * 3.0,
                ty: 268.0 - breath * 100.0,
                sx: 0.54 - breath * 0.5,
                sy: 0.54 + breath,
                rot_deg: sway,
                pivot_x: 0.0,
                pivot_y: 0.0,
                opacity: 1.0,
                ..Default::default()
            },
            Easing::EaseInOutQuad,
        );
    }
    let mut tom_dizzy_cel = Track {
        id: "tom_dizzy_sit_cel".into(),
        name: "汤姆猫极端换帧：眩晕揉头瘫坐".into(),
        z_index: 25,
        in_frame: Some(122),
        out_frame: Some(168),
        transform: sit_tf,
        content: TrackKind::BitmapRgba {
            source_layer_id: None,
            file_path: Some(format!("{parts}/tom_dizzy_sit.png")),
            rgba_b64: String::new(),
            width: 369,
            height: 354,
        },
        ..Default::default()
    };
    tom_dizzy_cel.effects = char_grounded_fx.clone();

    // 8) 杰瑞鼠奔跑骨骼层（0..88 帧：抱奶酪冲刺直奔鼠洞 x=835, y=415 钻入消失！）
    let mut jerry_chase_rig = Track {
        id: "jerry_chase_rig".into(),
        name: "杰瑞鼠奔跑进洞层".into(),
        z_index: 22,
        in_frame: Some(0),
        out_frame: Some(88),
        exposure: ExposureMode::OnOnes,
        content: TrackKind::Rigged {
            canvas_w: w,
            canvas_h: h,
            rig: build_jerry_sprint_rig(parts),
        },
        ..Default::default()
    };
    jerry_chase_rig.effects = LayerEffects {
        defringe_strength: 0.85,
        color_adjust: Some(TrackColorAdjust {
            brightness: -0.01,
            contrast: 1.05,
            saturation: 1.04,
            hue_shift_deg: 0.0,
        }),
        tint_color: Some([255, 224, 172, 20]),
        rim_light: Some(RimLight {
            angle_deg: -140.0,
            follow_point_light: false,
            color: [255, 232, 178, 255],
            width_px: 3.5,
            intensity: 0.42,
        }),
        cast_shadow: Some(CastShadow {
            skew_x: 0.34,
            scale_y: 0.17,
            offset_y: -2.0,
            opacity: 0.42,
            blur_px: 4.5,
            color: [42, 24, 10, 255],
        }),
        reflection: Some(Reflection {
            gap_px: 0.0,
            height_ratio: 0.18,
            opacity: 0.12,
            blur_px: 2.5,
        }),
        ..Default::default()
    };

    // 9) 杰瑞鼠极端换帧：从右侧鼠洞拱门 (835, 415) 探头抱奶酪眨眼嘲讽（130..168 帧，带弹性晃动）
    // jerry_peek.png = 225x247 @ 0.38 ≈ 85x94; 精准立在鼠洞拱门左侧地板上 (x=765..850, y=356..450)
    let mut jerry_peek_tf = AnimTrack::from_keyframes(
        Transform2D::default(),
        vec![
            Keyframe {
                frame: 130.0,
                value: Transform2D {
                    tx: 816.0,
                    ty: 374.0,
                    sx: 0.22,
                    sy: 0.24,
                    opacity: 0.0,
                    ..Default::default()
                },
                easing: Easing::EaseOutCubic,
            },
            Keyframe {
                frame: 138.0,
                value: Transform2D {
                    tx: 774.0,
                    ty: 362.0,
                    sx: 0.37,
                    sy: 0.37,
                    rot_deg: -4.0,
                    opacity: 1.0,
                    ..Default::default()
                },
                easing: Easing::EaseInOutQuad,
            },
        ],
    );
    for f in (144..=168).step_by(6) {
        let p = ((f - 138) as f32 / 12.0) * std::f32::consts::TAU;
        jerry_peek_tf.set_keyframe(
            f as f32,
            Transform2D {
                tx: 774.0 + p.sin() * 2.5,
                ty: 362.0 + p.cos().abs() * -4.0,
                sx: 0.37,
                sy: 0.37 + p.sin() * 0.015,
                rot_deg: -3.0 + p.sin() * 5.0,
                opacity: 1.0,
                ..Default::default()
            },
            Easing::EaseInOutQuad,
        );
    }
    let mut jerry_peek_cel = Track {
        id: "jerry_peek_cel".into(),
        name: "杰瑞鼠鼠洞探头嘲讽".into(),
        z_index: 26,
        in_frame: Some(130),
        out_frame: Some(168),
        transform: jerry_peek_tf,
        content: TrackKind::BitmapRgba {
            source_layer_id: None,
            file_path: Some(format!("{parts}/jerry_peek.png")),
            rgba_b64: String::new(),
            width: 225,
            height: 247,
        },
        ..Default::default()
    };
    jerry_peek_cel.effects = LayerEffects {
        defringe_strength: 0.85,
        color_adjust: Some(TrackColorAdjust {
            brightness: -0.01,
            contrast: 1.05,
            saturation: 1.04,
            hue_shift_deg: 0.0,
        }),
        tint_color: Some([255, 224, 172, 22]),
        rim_light: Some(RimLight {
            angle_deg: -140.0,
            follow_point_light: false,
            color: [255, 232, 178, 255],
            width_px: 3.5,
            intensity: 0.42,
        }),
        cast_shadow: Some(CastShadow {
            skew_x: 0.34,
            scale_y: 0.18,
            offset_y: -3.0,
            opacity: 0.46,
            blur_px: 4.5,
            color: [42, 24, 10, 255],
        }),
        reflection: Some(Reflection {
            gap_px: 0.0,
            height_ratio: 0.20,
            opacity: 0.13,
            blur_px: 2.5,
        }),
        ..Default::default()
    };

    // 9.5 正片叠底（Multiply）动态地面接触阴影池：完整保留木地板纹理，随跳跃高度实时收放虚实，严丝合缝锁死脚底与臀部！
    // 注意：StaticShapes 的 Transform2D (tx, ty) 为画布左上角坐标，因此 260x72 阴影以 (cx - 130, cy - 36) 对齐角色着地中心！
    let mut tom_ground_tf = AnimTrack::constant(Transform2D::default());
    // 追逐期 (0..88 帧)：与汤姆 EaseInQuad 水平位移 (u*u) 100% 同步，随腾空/落地实时收放虚实
    for f in (0..=88).step_by(4) {
        let u = f as f32 / 90.0;
        let ease_u = u * u;
        let cx = 165.0 + 490.0 * ease_u;
        let stride_phase = (f as f32 / 14.0) * std::f32::consts::TAU;
        let air = stride_phase.sin().max(0.0);
        tom_ground_tf.set_keyframe(
            f as f32,
            Transform2D {
                tx: cx - 130.0,
                ty: 444.0 - 36.0,
                sx: 0.96 + air * 0.12,
                sy: 0.90 - air * 0.14,
                pivot_x: 130.0,
                pivot_y: 36.0,
                opacity: 0.86 - air * 0.28,
                ..Default::default()
            },
            Easing::Linear,
        );
    }
    // 急停刹车 (90..103 帧)：重心下压，脚底接触影紧咬前倾脚掌
    tom_ground_tf.set_keyframe(
        90.0,
        Transform2D { tx: 655.0 - 130.0, ty: 452.0 - 36.0, sx: 1.02, sy: 0.95, pivot_x: 130.0, pivot_y: 36.0, opacity: 0.92, ..Default::default() },
        Easing::EaseOutQuad,
    );
    tom_ground_tf.set_keyframe(
        103.0,
        Transform2D { tx: 755.0 - 130.0, ty: 454.0 - 36.0, sx: 1.00, sy: 0.95, pivot_x: 130.0, pivot_y: 36.0, opacity: 0.94, ..Default::default() },
        Easing::EaseInQuad,
    );
    // 撞墙压扁 (104..121 帧)：紧贴右侧墙脚地面
    tom_ground_tf.set_keyframe(
        106.0,
        Transform2D { tx: 790.0 - 130.0, ty: 448.0 - 36.0, sx: 0.95, sy: 0.92, pivot_x: 130.0, pivot_y: 36.0, opacity: 0.88, ..Default::default() },
        Easing::EaseOutCubic,
    );
    tom_ground_tf.set_keyframe(
        121.0,
        Transform2D { tx: 755.0 - 130.0, ty: 452.0 - 36.0, sx: 0.95, sy: 0.95, pivot_x: 130.0, pivot_y: 36.0, opacity: 0.90, ..Default::default() },
        Easing::EaseInOutQuad,
    );
    // 眩晕瘫坐 (122..168 帧)：屁股+双脚大面积压实木地板，阴影精准锁死在臀部与双脚下方！
    tom_ground_tf.set_keyframe(
        123.0,
        Transform2D { tx: 658.0 - 130.0, ty: 453.0 - 36.0, sx: 1.08, sy: 1.02, pivot_x: 130.0, pivot_y: 36.0, opacity: 0.96, ..Default::default() },
        Easing::EaseOutQuad,
    );
    tom_ground_tf.set_keyframe(
        168.0,
        Transform2D { tx: 658.0 - 130.0, ty: 453.0 - 36.0, sx: 1.08, sy: 1.02, pivot_x: 130.0, pivot_y: 36.0, opacity: 0.96, ..Default::default() },
        Easing::Linear,
    );
    let mut tom_ground_shadow = Track {
        id: "tom_ground_contact_multiply".into(),
        name: "汤姆地面接触阴影池(Multiply)".into(),
        z_index: 18,
        blend_mode: BlendMode::Multiply,
        transform: tom_ground_tf,
        content: TrackKind::StaticShapes {
            canvas_w: 260,
            canvas_h: 72,
            shapes: vec![
                // 外层柔和暖棕环境投影（向右下窗光略偏移）
                VectorShape::Ellipse {
                    rot_deg: 0.0,
                    cx: 138.0,
                    cy: 38.0,
                    rx: 96.0,
                    ry: 17.0,
                    fill: [176, 144, 114, 255],
                    stroke: None,
                    stroke_width: 0.0,
                },
                // 内层紧实暖棕贴地 Contact AO 核心（牢牢锁死脚掌/臀部与木地板接缝）
                VectorShape::Ellipse {
                    rot_deg: 0.0,
                    cx: 128.0,
                    cy: 35.0,
                    rx: 66.0,
                    ry: 10.0,
                    fill: [124, 92, 64, 255],
                    stroke: None,
                    stroke_width: 0.0,
                },
            ],
        },
        ..Default::default()
    };
    tom_ground_shadow.effects = LayerEffects {
        blur_px: 6.5,
        ..Default::default()
    };

    // 杰瑞鼠地面接触影（z_index=19, Multiply，128x48 以 (cx - 64, cy - 24) 精确对齐双脚）
    let jerry_ground_tf = AnimTrack::from_keyframes(
        Transform2D::default(),
        vec![
            Keyframe {
                frame: 0.0,
                value: Transform2D { tx: 290.0 - 64.0, ty: 444.0 - 24.0, sx: 0.92, sy: 0.92, pivot_x: 64.0, pivot_y: 24.0, opacity: 0.88, ..Default::default() },
                easing: Easing::Linear,
            },
            Keyframe {
                frame: 84.0,
                value: Transform2D { tx: 822.0 - 64.0, ty: 442.0 - 24.0, sx: 0.82, sy: 0.82, pivot_x: 64.0, pivot_y: 24.0, opacity: 0.84, ..Default::default() },
                easing: Easing::Linear,
            },
            Keyframe {
                frame: 88.0,
                value: Transform2D { tx: 836.0 - 64.0, ty: 440.0 - 24.0, sx: 0.5, sy: 0.5, pivot_x: 64.0, pivot_y: 24.0, opacity: 0.0, ..Default::default() },
                easing: Easing::Linear,
            },
            Keyframe {
                frame: 130.0,
                value: Transform2D { tx: 824.0 - 64.0, ty: 448.0 - 24.0, sx: 0.6, sy: 0.6, pivot_x: 64.0, pivot_y: 24.0, opacity: 0.0, ..Default::default() },
                easing: Easing::EaseOutCubic,
            },
            Keyframe {
                frame: 138.0,
                value: Transform2D { tx: 816.0 - 64.0, ty: 450.0 - 24.0, sx: 0.95, sy: 0.95, pivot_x: 64.0, pivot_y: 24.0, opacity: 0.92, ..Default::default() },
                easing: Easing::Linear,
            },
            Keyframe {
                frame: 168.0,
                value: Transform2D { tx: 816.0 - 64.0, ty: 450.0 - 24.0, sx: 0.95, sy: 0.95, pivot_x: 64.0, pivot_y: 24.0, opacity: 0.92, ..Default::default() },
                easing: Easing::Linear,
            },
        ],
    );
    let mut jerry_ground_shadow = Track {
        id: "jerry_ground_contact_multiply".into(),
        name: "杰瑞地面接触阴影池(Multiply)".into(),
        z_index: 19,
        blend_mode: BlendMode::Multiply,
        transform: jerry_ground_tf,
        content: TrackKind::StaticShapes {
            canvas_w: 128,
            canvas_h: 48,
            shapes: vec![
                VectorShape::Ellipse {
                    rot_deg: 0.0,
                    cx: 67.0,
                    cy: 25.0,
                    rx: 38.0,
                    ry: 10.0,
                    fill: [180, 148, 118, 255],
                    stroke: None,
                    stroke_width: 0.0,
                },
                VectorShape::Ellipse {
                    rot_deg: 0.0,
                    cx: 63.0,
                    cy: 23.0,
                    rx: 24.0,
                    ry: 6.0,
                    fill: [122, 90, 62, 255],
                    stroke: None,
                    stroke_width: 0.0,
                },
            ],
        },
        ..Default::default()
    };
    jerry_ground_shadow.effects = LayerEffects {
        blur_px: 4.5,
        ..Default::default()
    };

    let mut tracks = vec![bg_track, sym_dust, sym_stars, tom_ground_shadow, jerry_ground_shadow];

    // 10) 多实例扬尘（追逐脚印 + 急停刹车烟尘 + 撞墙冲击尘云）
    let dust_beats: [(f32, f32, f32, f32); 7] = [
        (10.0, 175.0, 405.0, 0.90),
        (28.0, 295.0, 404.0, 0.95),
        (46.0, 420.0, 403.0, 1.00),
        (68.0, 540.0, 402.0, 1.05),
        (91.0, 680.0, 408.0, 1.25), // 急停刹车脚底大扬尘
        (96.0, 735.0, 410.0, 1.15),
        (104.0, 820.0, 355.0, 1.45), // 撞墙瞬间冲击尘云
    ];
    for (idx, (beat_f, dx, dy, sc)) in dust_beats.iter().enumerate() {
        tracks.push(Track {
            id: format!("dust_inst_{idx}"),
            name: format!("扬尘实例 {idx}"),
            z_index: 28,
            in_frame: Some(*beat_f as u32),
            out_frame: Some((*beat_f as u32) + 14),
            transform: AnimTrack::constant(Transform2D {
                tx: *dx,
                ty: *dy,
                sx: *sc,
                sy: *sc,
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

    // 11) 3 颗错拍盘旋金星元件实例：精准悬浮在瘫坐汤姆头包正上方 (tx=618, ty=228)！
    for i in 0..3 {
        tracks.push(Track {
            id: format!("dizzy_star_{i}"),
            name: format!("头顶眩晕金星 {i}"),
            z_index: 32 + i as i32,
            in_frame: Some(122),
            out_frame: Some(168),
            transform: AnimTrack::constant(Transform2D {
                tx: 576.0,
                ty: 230.0,
                sx: 1.25,
                sy: 1.25,
                ..Default::default()
            }),
            content: TrackKind::SymbolInstance {
                symbol_id: "sym_dizzy_stars".into(),
                time_offset: 122.0 + i as f32 * 6.0,
                speed_scale: 1.0,
                loop_mode: LoopMode::Loop,
                frame_override: None,
            },
            ..Default::default()
        });
    }

    tracks.push(jerry_chase_rig);
    tracks.push(tom_chase_rig);
    tracks.push(tom_skid_cel);
    tracks.push(tom_splat_cel);
    tracks.push(tom_dizzy_cel);
    tracks.push(jerry_peek_cel);

    // 11.5 前景斜射暖阳体积光柱（z_index=42, Screen 滤色模式）：角色奔跑穿过真实光束，彻底打破贴图感！
    let mut sunbeams_track = Track {
        id: "fg_window_sunbeams".into(),
        name: "前景窗户斜射暖阳体积光".into(),
        z_index: 42,
        blend_mode: BlendMode::Screen,
        transform: AnimTrack::constant(Transform2D {
            opacity: 0.17,
            ..Default::default()
        }),
        content: TrackKind::StaticShapes {
            canvas_w: w,
            canvas_h: h,
            shapes: vec![
                // 主窗光束 1（左侧）
                VectorShape::Polygon {
                    points: vec![[40.0, 0.0], [210.0, 0.0], [500.0, 540.0], [270.0, 540.0]],
                    fill: [255, 232, 174, 210],
                    stroke: None,
                    stroke_width: 0.0,
                },
                // 主窗光束 2（中段）
                VectorShape::Polygon {
                    points: vec![[310.0, 0.0], [455.0, 0.0], [770.0, 540.0], [585.0, 540.0]],
                    fill: [255, 228, 165, 190],
                    stroke: None,
                    stroke_width: 0.0,
                },
                // 地面暖光漫反射柔光带（微暖底部空气感）
                VectorShape::Polygon {
                    points: vec![[0.0, 428.0], [960.0, 428.0], [960.0, 540.0], [0.0, 540.0]],
                    fill: [255, 206, 138, 65],
                    stroke: None,
                    stroke_width: 0.0,
                },
            ],
        },
        ..Default::default()
    };
    sunbeams_track.effects = LayerEffects {
        blur_px: 18.0,
        ..Default::default()
    };
    tracks.push(sunbeams_track);

    // 12) 动感摄影机（跟拍追逐 + 104 帧撞墙剧烈阻尼震屏 + 稳住收尾双人喜剧构图）
    let mut cam = Camera2D::centered(w, h);
    cam.x = AnimTrack::from_keyframes(
        480.0,
        vec![
            Keyframe { frame: 0.0, value: 465.0, easing: Easing::EaseInOutQuad },
            Keyframe { frame: 88.0, value: 500.0, easing: Easing::EaseInOutQuad },
            Keyframe { frame: 104.0, value: 518.0, easing: Easing::Linear },
            Keyframe { frame: 106.0, value: 492.0, easing: Easing::Linear },
            Keyframe { frame: 108.0, value: 514.0, easing: Easing::Linear },
            Keyframe { frame: 111.0, value: 498.0, easing: Easing::Linear },
            Keyframe { frame: 115.0, value: 506.0, easing: Easing::EaseOutQuad },
            Keyframe { frame: 168.0, value: 504.0, easing: Easing::Linear },
        ],
    );
    cam.y = AnimTrack::from_keyframes(
        270.0,
        vec![
            Keyframe { frame: 0.0, value: 270.0, easing: Easing::Linear },
            Keyframe { frame: 103.0, value: 270.0, easing: Easing::Linear },
            Keyframe { frame: 105.0, value: 282.0, easing: Easing::Linear },
            Keyframe { frame: 107.0, value: 260.0, easing: Easing::Linear },
            Keyframe { frame: 110.0, value: 276.0, easing: Easing::Linear },
            Keyframe { frame: 114.0, value: 270.0, easing: Easing::EaseOutQuad },
        ],
    );
    cam.zoom = AnimTrack::from_keyframes(
        1.04,
        vec![
            Keyframe { frame: 0.0, value: 1.03, easing: Easing::EaseInOutQuad },
            Keyframe { frame: 90.0, value: 1.07, easing: Easing::EaseOutQuad },
            Keyframe { frame: 104.0, value: 1.11, easing: Easing::EaseOutCubic },
            Keyframe { frame: 126.0, value: 1.08, easing: Easing::EaseInOutQuad },
            Keyframe { frame: 168.0, value: 1.08, easing: Easing::Linear },
        ],
    );

    let project = AnimationProject {
        title: "Pure 2D Tom & Jerry Chase (Flexible Spine Mesh + Cel Swap)".into(),
        width: w,
        height: h,
        fps,
        total_frames,
        background_rgba: [242, 232, 214, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: cam,
        tracks,
        markers: Vec::new(),
        post_process: PostProcess {
            vignette_strength: 0.14,
            warmth: 0.06,
            bloom_strength: 0.04,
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
    .expect("export pure2d_tom_jerry_chase");
    println!(
        "Exported upgraded Tom & Jerry chase: {} ({} frames, {}x{})",
        mp4_path.display(),
        report.frames_rendered,
        report.output_width,
        report.output_height
    );
}

/// 汤姆猫 0..90 帧追逐骨架：
/// - 3 骨弹性脊柱（`tom_pelvis -> tom_waist -> tom_chest`）直接蒙皮驱动 `tom_torso.png`（C 型弓背 ↔ S 型拉直）；
/// - 4 肢独立 DQS 蒙皮 + 柔边关节贴图（`tom_front_leg_soft.png` / `tom_hind_leg_soft.png`）；
/// - 弹簧物理长尾。
fn build_tom_flexible_chase_rig(parts: &str) -> Rig2D {
    let x0 = 115.0f32;
    let y0 = 365.0f32;

    // 水平追逐位移：0 -> 90 帧冲刺至 x = 605（无缝衔接 90 帧急停换帧！）
    let root_ox = AnimTrack::from_keyframes(
        0.0,
        vec![
            Keyframe { frame: 0.0, value: 0.0, easing: Easing::EaseInQuad },
            Keyframe { frame: 90.0, value: 490.0, easing: Easing::Linear },
        ],
    );

    let bones = vec![
        // 3 骨弹性脊柱：pelvis -> waist -> chest
        BoneDef {
            id: "tom_pelvis".into(),
            parent: None,
            local_x: x0,
            local_y: y0,
            length: 40.0,
            angle_deg: AnimTrack::constant(0.0),
            rest_angle_deg: Some(0.0),
            offset_x: Some(root_ox),
            ..Default::default()
        },
        BoneDef {
            id: "tom_waist".into(),
            parent: Some("tom_pelvis".into()),
            local_x: 40.0,
            local_y: 0.0,
            length: 42.0,
            angle_deg: AnimTrack::constant(0.0),
            rest_angle_deg: Some(0.0),
            min_angle_deg: Some(-28.0),
            max_angle_deg: Some(24.0),
            ..Default::default()
        },
        BoneDef {
            id: "tom_chest".into(),
            parent: Some("tom_waist".into()),
            local_x: 42.0,
            local_y: 0.0,
            length: 36.0,
            angle_deg: AnimTrack::constant(0.0),
            rest_angle_deg: Some(0.0),
            min_angle_deg: Some(-24.0),
            max_angle_deg: Some(26.0),
            ..Default::default()
        },
        BoneDef {
            id: "tom_head".into(),
            parent: Some("tom_chest".into()),
            local_x: 24.0,
            local_y: -26.0,
            length: 48.0,
            angle_deg: AnimTrack::constant(0.0),
            rest_angle_deg: Some(0.0),
            min_angle_deg: Some(-24.0),
            max_angle_deg: Some(24.0),
            ..Default::default()
        },
        // 弹簧长尾
        BoneDef {
            id: "tom_tail_0".into(),
            parent: Some("tom_pelvis".into()),
            local_x: -14.0,
            local_y: -6.0,
            length: 42.0,
            angle_deg: AnimTrack::constant(-155.0),
            rest_angle_deg: Some(-155.0),
            spring: Some(SpringBoneConfig {
                stiffness: 34.0,
                damping: 4.2,
                gravity_y: 6.0,
                wind_x: 16.0,
                wind_hz: 2.8,
                max_angle_deg: 36.0,
                seed: 17,
            }),
            ..Default::default()
        },
        BoneDef {
            id: "tom_tail_1".into(),
            parent: Some("tom_tail_0".into()),
            local_x: 42.0,
            local_y: 0.0,
            length: 42.0,
            angle_deg: AnimTrack::constant(18.0),
            rest_angle_deg: Some(18.0),
            spring: Some(SpringBoneConfig {
                stiffness: 26.0,
                damping: 3.6,
                gravity_y: 4.0,
                wind_x: 20.0,
                wind_hz: 3.4,
                max_angle_deg: 46.0,
                seed: 29,
            }),
            ..Default::default()
        },
        // 远侧后腿
        BoneDef {
            id: "tom_hl_thigh".into(),
            parent: Some("tom_pelvis".into()),
            local_x: 8.0,
            local_y: 12.0,
            length: 36.0,
            angle_deg: AnimTrack::constant(90.0),
            rest_angle_deg: Some(90.0),
            ..Default::default()
        },
        BoneDef {
            id: "tom_hl_shin".into(),
            parent: Some("tom_hl_thigh".into()),
            local_x: 36.0,
            local_y: 0.0,
            length: 38.0,
            angle_deg: AnimTrack::constant(12.0),
            rest_angle_deg: Some(0.0),
            min_angle_deg: Some(-10.0),
            max_angle_deg: Some(105.0),
            ..Default::default()
        },
        // 近侧后腿
        BoneDef {
            id: "tom_hr_thigh".into(),
            parent: Some("tom_pelvis".into()),
            local_x: 0.0,
            local_y: 14.0,
            length: 36.0,
            angle_deg: AnimTrack::constant(90.0),
            rest_angle_deg: Some(90.0),
            ..Default::default()
        },
        BoneDef {
            id: "tom_hr_shin".into(),
            parent: Some("tom_hr_thigh".into()),
            local_x: 36.0,
            local_y: 0.0,
            length: 38.0,
            angle_deg: AnimTrack::constant(12.0),
            rest_angle_deg: Some(0.0),
            min_angle_deg: Some(-10.0),
            max_angle_deg: Some(105.0),
            ..Default::default()
        },
        // 远侧前腿
        BoneDef {
            id: "tom_fl_upper".into(),
            parent: Some("tom_chest".into()),
            local_x: 16.0,
            local_y: 10.0,
            length: 34.0,
            angle_deg: AnimTrack::constant(90.0),
            rest_angle_deg: Some(90.0),
            ..Default::default()
        },
        BoneDef {
            id: "tom_fl_lower".into(),
            parent: Some("tom_fl_upper".into()),
            local_x: 34.0,
            local_y: 0.0,
            length: 36.0,
            angle_deg: AnimTrack::constant(-14.0),
            rest_angle_deg: Some(0.0),
            min_angle_deg: Some(-100.0),
            max_angle_deg: Some(12.0),
            ..Default::default()
        },
        // 近侧前腿
        BoneDef {
            id: "tom_fr_upper".into(),
            parent: Some("tom_chest".into()),
            local_x: 10.0,
            local_y: 12.0,
            length: 34.0,
            angle_deg: AnimTrack::constant(90.0),
            rest_angle_deg: Some(90.0),
            ..Default::default()
        },
        BoneDef {
            id: "tom_fr_lower".into(),
            parent: Some("tom_fr_upper".into()),
            local_x: 34.0,
            local_y: 0.0,
            length: 36.0,
            angle_deg: AnimTrack::constant(-14.0),
            rest_angle_deg: Some(0.0),
            min_angle_deg: Some(-100.0),
            max_angle_deg: Some(12.0),
            ..Default::default()
        },
    ];

    // 四足猫科飞扑姿态库：真正弯曲 3 节脊柱（C 型蓄力弓背 ↔ S 型腾空拉直）！
    let mut pose_library = BTreeMap::new();
    // 1) 聚力团身（Gather / C-Arch）：脊柱大弧度弓起，前后腿向腹部收拢
    pose_library.insert(
        "gallop_gather".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                ("tom_pelvis".into(), BonePose { offset_y: Some(10.0), angle_deg: Some(14.0), ..Default::default() }),
                ("tom_waist".into(), BonePose { angle_deg: Some(-24.0), ..Default::default() }),
                ("tom_chest".into(), BonePose { angle_deg: Some(14.0), ..Default::default() }),
                ("tom_head".into(), BonePose { angle_deg: Some(-6.0), ..Default::default() }),
                ("tom_hr_thigh".into(), BonePose { angle_deg: Some(54.0), ..Default::default() }),
                ("tom_hr_shin".into(), BonePose { angle_deg: Some(58.0), ..Default::default() }),
                ("tom_hl_thigh".into(), BonePose { angle_deg: Some(66.0), ..Default::default() }),
                ("tom_hl_shin".into(), BonePose { angle_deg: Some(46.0), ..Default::default() }),
                ("tom_fr_upper".into(), BonePose { angle_deg: Some(124.0), ..Default::default() }),
                ("tom_fr_lower".into(), BonePose { angle_deg: Some(-42.0), ..Default::default() }),
                ("tom_fl_upper".into(), BonePose { angle_deg: Some(112.0), ..Default::default() }),
                ("tom_fl_lower".into(), BonePose { angle_deg: Some(-30.0), ..Default::default() }),
            ]),
            slots: BTreeMap::new(),
        },
    );
    // 2) 腾空拉直飞扑（Extended Lunge / S-Stretch）：脊柱反向拉直微凹，前爪伸直猛扑、后腿完全蹬直！
    pose_library.insert(
        "gallop_lunge".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                ("tom_pelvis".into(), BonePose { offset_y: Some(-18.0), angle_deg: Some(-10.0), ..Default::default() }),
                ("tom_waist".into(), BonePose { angle_deg: Some(16.0), ..Default::default() }),
                ("tom_chest".into(), BonePose { angle_deg: Some(-10.0), ..Default::default() }),
                ("tom_head".into(), BonePose { angle_deg: Some(6.0), ..Default::default() }),
                ("tom_hr_thigh".into(), BonePose { angle_deg: Some(138.0), ..Default::default() }),
                ("tom_hr_shin".into(), BonePose { angle_deg: Some(12.0), ..Default::default() }),
                ("tom_hl_thigh".into(), BonePose { angle_deg: Some(128.0), ..Default::default() }),
                ("tom_hl_shin".into(), BonePose { angle_deg: Some(22.0), ..Default::default() }),
                ("tom_fr_upper".into(), BonePose { angle_deg: Some(26.0), ..Default::default() }),
                ("tom_fr_lower".into(), BonePose { angle_deg: Some(-12.0), ..Default::default() }),
                ("tom_fl_upper".into(), BonePose { angle_deg: Some(40.0), ..Default::default() }),
                ("tom_fl_lower".into(), BonePose { angle_deg: Some(-18.0), ..Default::default() }),
            ]),
            slots: BTreeMap::new(),
        },
    );
    // 3) 前爪着地缓冲（Front Strike）
    pose_library.insert(
        "gallop_strike".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                ("tom_pelvis".into(), BonePose { offset_y: Some(2.0), angle_deg: Some(4.0), ..Default::default() }),
                ("tom_waist".into(), BonePose { angle_deg: Some(-6.0), ..Default::default() }),
                ("tom_chest".into(), BonePose { angle_deg: Some(4.0), ..Default::default() }),
                ("tom_head".into(), BonePose { angle_deg: Some(-2.0), ..Default::default() }),
                ("tom_hr_thigh".into(), BonePose { angle_deg: Some(98.0), ..Default::default() }),
                ("tom_hr_shin".into(), BonePose { angle_deg: Some(48.0), ..Default::default() }),
                ("tom_hl_thigh".into(), BonePose { angle_deg: Some(82.0), ..Default::default() }),
                ("tom_hl_shin".into(), BonePose { angle_deg: Some(60.0), ..Default::default() }),
                ("tom_fr_upper".into(), BonePose { angle_deg: Some(74.0), ..Default::default() }),
                ("tom_fr_lower".into(), BonePose { angle_deg: Some(-18.0), ..Default::default() }),
                ("tom_fl_upper".into(), BonePose { angle_deg: Some(90.0), ..Default::default() }),
                ("tom_fl_lower".into(), BonePose { angle_deg: Some(-24.0), ..Default::default() }),
            ]),
            slots: BTreeMap::new(),
        },
    );

    let gallop_layer = PoseLayer {
        name: "tom_gallop_cycle".into(),
        loop_period: Some(14.0),
        weight: 1.0,
        additive: false,
        cues: vec![
            PoseCue { frame: 0.0, pose_name: "gallop_gather".into(), easing: Easing::EaseInOutQuad },
            PoseCue { frame: 5.0, pose_name: "gallop_lunge".into(), easing: Easing::EaseOutQuad },
            PoseCue { frame: 10.0, pose_name: "gallop_strike".into(), easing: Easing::EaseInOutQuad },
            PoseCue { frame: 14.0, pose_name: "gallop_gather".into(), easing: Easing::EaseInOutQuad },
        ],
    };

    // 贴图尺度与绑定姿态对齐
    let hind_scale = 0.28f32;
    let front_scale = 0.27f32;
    let torso_scale = 0.36f32;
    let tail_scale = 0.32f32;

    let attachments = vec![
        // 弹簧长尾
        BoneAttachment {
            bone_id: "tom_tail_0".into(),
            z_order: 2,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(format!("{parts}/tom_tail.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                bone_ids: vec!["tom_tail_0".into(), "tom_tail_1".into()],
                x: x0 - 98.0,
                y: y0 - 72.0,
                scale_x: tail_scale,
                scale_y: tail_scale,
                grid_cols: 12,
                grid_rows: 10,
                weight_falloff: 2.6,
                max_influences: 2,
                custom_mesh: None,
                preserve_volume: true,
            },
        },
        // 远侧后腿（柔边关节，无缝融入骨盆）
        BoneAttachment {
            bone_id: "tom_hl_thigh".into(),
            z_order: 4,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(format!("{parts}/tom_hind_leg_soft.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                bone_ids: vec!["tom_hl_thigh".into(), "tom_hl_shin".into()],
                x: (x0 + 8.0) - 68.0 * hind_scale,
                y: (y0 + 12.0) - 24.0 * hind_scale,
                scale_x: hind_scale,
                scale_y: hind_scale,
                grid_cols: 8,
                grid_rows: 16,
                weight_falloff: 2.8,
                max_influences: 2,
                custom_mesh: None,
                preserve_volume: true,
            },
        },
        // 远侧前腿（柔边关节）
        BoneAttachment {
            bone_id: "tom_fl_upper".into(),
            z_order: 5,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(format!("{parts}/tom_front_leg_soft.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                bone_ids: vec!["tom_fl_upper".into(), "tom_fl_lower".into()],
                x: (x0 + 98.0) - 60.0 * front_scale,
                y: (y0 + 10.0) - 22.0 * front_scale,
                scale_x: front_scale,
                scale_y: front_scale,
                grid_cols: 8,
                grid_rows: 16,
                weight_falloff: 2.8,
                max_influences: 2,
                custom_mesh: None,
                preserve_volume: true,
            },
        },
        // 核心升级：3 骨弹性脊柱连续网格躯干（彻底消灭硬邦邦的静态躯干贴图！）
        BoneAttachment {
            bone_id: "tom_pelvis".into(),
            z_order: 8,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(format!("{parts}/tom_torso.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                bone_ids: vec!["tom_pelvis".into(), "tom_waist".into(), "tom_chest".into()],
                x: x0 - 28.0,
                y: y0 - 44.0,
                scale_x: torso_scale,
                scale_y: torso_scale,
                grid_cols: 16,
                grid_rows: 10,
                weight_falloff: 2.6,
                max_influences: 3,
                custom_mesh: None,
                preserve_volume: true,
            },
        },
        // 近侧后腿（柔边关节，零黑边拼贴缝！）
        BoneAttachment {
            bone_id: "tom_hr_thigh".into(),
            z_order: 11,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(format!("{parts}/tom_hind_leg_soft.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                bone_ids: vec!["tom_hr_thigh".into(), "tom_hr_shin".into()],
                x: x0 - 68.0 * hind_scale,
                y: (y0 + 14.0) - 24.0 * hind_scale,
                scale_x: hind_scale,
                scale_y: hind_scale,
                grid_cols: 8,
                grid_rows: 16,
                weight_falloff: 2.8,
                max_influences: 2,
                custom_mesh: None,
                preserve_volume: true,
            },
        },
        // 近侧前腿（柔边关节）
        BoneAttachment {
            bone_id: "tom_fr_upper".into(),
            z_order: 12,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(format!("{parts}/tom_front_leg_soft.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                bone_ids: vec!["tom_fr_upper".into(), "tom_fr_lower".into()],
                x: (x0 + 92.0) - 60.0 * front_scale,
                y: (y0 + 12.0) - 22.0 * front_scale,
                scale_x: front_scale,
                scale_y: front_scale,
                grid_cols: 8,
                grid_rows: 16,
                weight_falloff: 2.8,
                max_influences: 2,
                custom_mesh: None,
                preserve_volume: true,
            },
        },
        // 凶狠追击猫头
        BoneAttachment {
            bone_id: "tom_head".into(),
            z_order: 15,
            z_order_track: None,
            visual: BoneAttachmentShape::Sprite {
                file_path: Some(format!("{parts}/tom_head_fierce.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                offset_x: 12.0,
                offset_y: -4.0,
                scale_x: 0.34,
                scale_y: 0.34,
                anchor_x: 0.5,
                anchor_y: 0.5,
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
        pose_layers: vec![gallop_layer],
    }
}

/// 杰瑞鼠 0..88 帧抱奶酪冲刺直奔右侧鼠洞 `(835, 415)`！
fn build_jerry_sprint_rig(parts: &str) -> Rig2D {
    let x0 = 265.0f32;
    let y0 = 408.0f32;

    // 精准奔向鼠洞拱门 x = 835（82..88 帧缩身钻入洞内）
    let ox = AnimTrack::from_keyframes(
        0.0,
        vec![
            Keyframe { frame: 0.0, value: 0.0, easing: Easing::Linear },
            Keyframe { frame: 80.0, value: 550.0, easing: Easing::Linear },
            Keyframe { frame: 88.0, value: 572.0, easing: Easing::EaseInQuad },
        ],
    );
    let oy = AnimTrack::from_keyframes(
        0.0,
        vec![
            Keyframe { frame: 0.0, value: 0.0, easing: Easing::Linear },
            Keyframe { frame: 80.0, value: -4.0, easing: Easing::Linear },
            Keyframe { frame: 88.0, value: 4.0, easing: Easing::EaseInQuad },
        ],
    );
    let sc = AnimTrack::from_keyframes(
        1.0,
        vec![
            Keyframe { frame: 0.0, value: 1.0, easing: Easing::Linear },
            Keyframe { frame: 78.0, value: 0.92, easing: Easing::Linear },
            Keyframe { frame: 88.0, value: 0.55, easing: Easing::EaseInQuad },
        ],
    );

    let bones = vec![
        BoneDef {
            id: "j_hip".into(),
            parent: None,
            local_x: x0,
            local_y: y0,
            length: 10.0,
            angle_deg: AnimTrack::constant(0.0),
            rest_angle_deg: Some(0.0),
            offset_x: Some(ox),
            offset_y: Some(oy),
            scale_x: Some(sc.clone()),
            scale_y: Some(sc),
            ..Default::default()
        },
        BoneDef {
            id: "j_torso".into(),
            parent: Some("j_hip".into()),
            local_x: 0.0,
            local_y: 0.0,
            length: 26.0,
            angle_deg: AnimTrack::constant(-72.0),
            rest_angle_deg: Some(-90.0),
            ..Default::default()
        },
        BoneDef {
            id: "j_head".into(),
            parent: Some("j_torso".into()),
            local_x: 26.0,
            local_y: 0.0,
            length: 22.0,
            angle_deg: AnimTrack::constant(-10.0),
            rest_angle_deg: Some(0.0),
            ..Default::default()
        },
        BoneDef {
            id: "j_r_leg".into(),
            parent: Some("j_hip".into()),
            local_x: -2.0,
            local_y: 4.0,
            length: 24.0,
            angle_deg: AnimTrack::constant(90.0),
            rest_angle_deg: Some(90.0),
            ..Default::default()
        },
        BoneDef {
            id: "j_l_leg".into(),
            parent: Some("j_hip".into()),
            local_x: 2.0,
            local_y: 4.0,
            length: 24.0,
            angle_deg: AnimTrack::constant(90.0),
            rest_angle_deg: Some(90.0),
            ..Default::default()
        },
        BoneDef {
            id: "j_arm".into(),
            parent: Some("j_torso".into()),
            local_x: 16.0,
            local_y: 4.0,
            length: 20.0,
            angle_deg: AnimTrack::constant(118.0),
            rest_angle_deg: Some(118.0),
            ..Default::default()
        },
    ];

    let mut pose_library = BTreeMap::new();
    pose_library.insert(
        "j_step_a".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                ("j_hip".into(), BonePose { offset_y: Some(-4.0), ..Default::default() }),
                ("j_r_leg".into(), BonePose { angle_deg: Some(50.0), ..Default::default() }),
                ("j_l_leg".into(), BonePose { angle_deg: Some(132.0), ..Default::default() }),
            ]),
            slots: BTreeMap::new(),
        },
    );
    pose_library.insert(
        "j_step_b".into(),
        PoseSnapshot {
            bones: BTreeMap::from([
                ("j_hip".into(), BonePose { offset_y: Some(2.0), ..Default::default() }),
                ("j_r_leg".into(), BonePose { angle_deg: Some(132.0), ..Default::default() }),
                ("j_l_leg".into(), BonePose { angle_deg: Some(50.0), ..Default::default() }),
            ]),
            slots: BTreeMap::new(),
        },
    );
    let j_layer = PoseLayer {
        name: "j_sprint".into(),
        loop_period: Some(8.0),
        weight: 1.0,
        additive: false,
        cues: vec![
            PoseCue { frame: 0.0, pose_name: "j_step_a".into(), easing: Easing::EaseInOutQuad },
            PoseCue { frame: 4.0, pose_name: "j_step_b".into(), easing: Easing::EaseInOutQuad },
            PoseCue { frame: 8.0, pose_name: "j_step_a".into(), easing: Easing::EaseInOutQuad },
        ],
    };

    let attachments = vec![
        BoneAttachment {
            bone_id: "j_l_leg".into(),
            z_order: 2,
            z_order_track: None,
            visual: BoneAttachmentShape::Sprite {
                file_path: Some(format!("{parts}/jerry_leg.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                offset_x: 12.0,
                offset_y: 0.0,
                scale_x: 0.20,
                scale_y: 0.20,
                anchor_x: 0.5,
                anchor_y: 0.5,
                rot_offset_deg: -90.0,
            },
        },
        BoneAttachment {
            bone_id: "j_torso".into(),
            z_order: 5,
            z_order_track: None,
            visual: BoneAttachmentShape::Sprite {
                file_path: Some(format!("{parts}/jerry_torso.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                offset_x: 12.0,
                offset_y: 0.0,
                scale_x: 0.22,
                scale_y: 0.22,
                anchor_x: 0.5,
                anchor_y: 0.5,
                rot_offset_deg: 90.0,
            },
        },
        BoneAttachment {
            bone_id: "j_r_leg".into(),
            z_order: 7,
            z_order_track: None,
            visual: BoneAttachmentShape::Sprite {
                file_path: Some(format!("{parts}/jerry_leg.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                offset_x: 12.0,
                offset_y: 0.0,
                scale_x: 0.20,
                scale_y: 0.20,
                anchor_x: 0.5,
                anchor_y: 0.5,
                rot_offset_deg: -90.0,
            },
        },
        BoneAttachment {
            bone_id: "j_head".into(),
            z_order: 10,
            z_order_track: None,
            visual: BoneAttachmentShape::Sprite {
                file_path: Some(format!("{parts}/jerry_head_smirk.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                offset_x: 10.0,
                offset_y: 0.0,
                scale_x: 0.23,
                scale_y: 0.23,
                anchor_x: 0.5,
                anchor_y: 0.5,
                rot_offset_deg: 90.0,
            },
        },
        BoneAttachment {
            bone_id: "j_arm".into(),
            z_order: 12,
            z_order_track: None,
            visual: BoneAttachmentShape::Sprite {
                file_path: Some(format!("{parts}/cheese.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                offset_x: 14.0,
                offset_y: -4.0,
                scale_x: 0.20,
                scale_y: 0.20,
                anchor_x: 0.5,
                anchor_y: 0.5,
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
        pose_layers: vec![j_layer],
    }
}
