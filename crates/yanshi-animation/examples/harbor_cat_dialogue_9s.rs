//! 9 秒 3 镜头 2D 骨骼角色演出 + 漫画气泡对白 + 自动口型切换 + 水面倒影 + 丁达尔光束（《雨夜灯塔港 · 小猫船长日记》）。
//!
//! 压测目标子系统：
//! - `WaterReflection` 屏幕空间水面倒影 + `VolumetricRays` 灯塔丁达尔光束 + `InkStrokeClip::quadratic_brush_curve`
//! - `Rig2D`（`BoneDef::new` + `SpringBoneConfig` 次级物理尾巴/帽穗 + 挥手演出）
//! - `LipSyncTrackBuilder`（`TrackKind::SlotSwitch` 矢量口型自动随对白张合）
//! - `SpeechBubbleBuilder(Storybook)` 漫画对话气泡 + 尾巴自动指向 + 弹性弹出
//! - `GoboShadow` 窗格光影 + `SmokeFlow` 热可可蒸汽 + `TransitionKind::IrisCircle` / `LightLeak`
//! - 纯 Rust `foley.rs`（`HarborBell` / `RainAmbience` / `ComicPop` / `SpeechBlip`）

use std::path::PathBuf;
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence, render_foley_wav,
    AnimTrack, AnimationProject, BoneAttachmentShape, BoneDef, Easing, ExportFormat,
    ExportOptions, FoleyCue, FoleyKind, GoboPattern, GradientKind, GradientStop, InkStrokeClip,
    Keyframe, LipSyncTrackBuilder, PostProcess, Rig2D, ShotClip, ShotSequence,
    SpeechBubbleBuilder, SpeechBubbleStyle, SpringBoneConfig, SubtitleTrackBuilder, TextStaggerMode, TextTrackBuilder, Track, TrackKind, TransitionKind, VectorShape,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72;

fn base_project(name: &str, tracks: Vec<Track>, pp: PostProcess) -> AnimationProject {
    AnimationProject::new(name, W, H, FPS, SHOT_FRAMES)
        .with_background([12, 18, 34, 255])
        .with_tracks(tracks)
        .with_post_process(pp)
}

fn build_shot1_harbor() -> AnimationProject {
    let tracks = vec![
        // 深蓝夜海渐变天空
        Track {
            id: "harbor_sky".into(),
            name: "harbor_sky".into(),
            z_index: 0,
            content: TrackKind::Gradient {
                canvas_w: W,
                canvas_h: H,
                gradient_kind: GradientKind::Linear,
                angle_deg: 90.0,
                center_x: 0.5,
                center_y: 0.5,
                radius: 0.7,
                stops: vec![
                    GradientStop { pos: 0.0, color: [10, 18, 38, 255] },
                    GradientStop { pos: 0.58, color: [24, 42, 74, 255] },
                    GradientStop { pos: 0.68, color: [18, 30, 56, 255] },
                    GradientStop { pos: 1.0, color: [8, 14, 28, 255] },
                ],
            },
            ..Default::default()
        },
        // 远山礁石、灯塔、渔船剪影
        Track {
            id: "harbor_scene".into(),
            name: "harbor_scene".into(),
            z_index: 5,
            content: TrackKind::StaticShapes {
                canvas_w: W,
                canvas_h: H,
                shapes: vec![
                    // 圆月
                    VectorShape::Circle {
                        cx: 980.0,
                        cy: 155.0,
                        radius: 48.0,
                        fill: [255, 244, 210, 245],
                        stroke: None,
                        stroke_width: 0.0,
                    },
                    // 礁石山崖
                    VectorShape::Polygon {
                        points: vec![[120.0, 468.0], [220.0, 390.0], [385.0, 392.0], [490.0, 468.0]],
                        fill: [18, 24, 40, 255],
                        stroke: None,
                        stroke_width: 0.0,
                    },
                    // 灯塔塔身
                    VectorShape::Polygon {
                        points: vec![[262.0, 396.0], [282.0, 178.0], [326.0, 178.0], [346.0, 396.0]],
                        fill: [232, 224, 210, 255],
                        stroke: Some([36, 40, 54, 255]),
                        stroke_width: 3.0,
                    },
                    // 灯塔红白条纹
                    VectorShape::Polygon {
                        points: vec![[270.0, 308.0], [276.0, 248.0], [332.0, 248.0], [338.0, 308.0]],
                        fill: [204, 62, 58, 255],
                        stroke: None,
                        stroke_width: 0.0,
                    },
                    // 灯室玻璃与尖顶
                    VectorShape::RoundedRect {
                        x: 278.0,
                        y: 136.0,
                        w: 52.0,
                        h: 42.0,
                        rx: 4.0,
                        fill: [255, 226, 132, 255],
                        stroke: Some([32, 36, 48, 255]),
                        stroke_width: 3.0,
                    },
                    VectorShape::Polygon {
                        points: vec![[270.0, 138.0], [304.0, 102.0], [338.0, 138.0]],
                        fill: [184, 52, 48, 255],
                        stroke: Some([32, 36, 48, 255]),
                        stroke_width: 3.0,
                    },
                    // 港湾小木船
                    VectorShape::Polygon {
                        points: vec![[760.0, 444.0], [875.0, 444.0], [855.0, 466.0], [782.0, 466.0]],
                        fill: [108, 66, 44, 255],
                        stroke: Some([28, 20, 18, 255]),
                        stroke_width: 2.5,
                    },
                    VectorShape::Polygon {
                        points: vec![[816.0, 368.0], [866.0, 438.0], [816.0, 438.0]],
                        fill: [244, 232, 206, 235],
                        stroke: None,
                        stroke_width: 0.0,
                    },
                ],
            },
            ..Default::default()
        },
        // 灯塔暖金丁达尔光束 + 点光源
        Track::volumetric_rays("lighthouse_rays", 10, W, H, 304.0, 156.0, 16.0, [255, 224, 142, 210]),
        Track::point_light("beacon_glow", 11, W, H, 304.0, 156.0, 260.0, [255, 216, 128, 255], 0.85),
        // 屏幕空间水面倒影（反射上方灯塔、圆月、光束与小船！）
        Track::water_reflection("harbor_water", 15, W, H, 466.0, 0.78),
        // 用新 InkStrokeClip::quadratic_brush_curve 绘制海风墨韵装饰笔触
        {
            let mut stroke = InkStrokeClip::quadratic_brush_curve(
                8,
                26,
                [510.0, 272.0],
                [740.0, 254.0],
                [970.0, 274.0],
                18,
                9.0,
                "maobi-yanghao-wash",
            );
            stroke.tip_rgb = [235, 212, 162];
            stroke.belly_rgb = [196, 174, 128];
            Track::ink_physics("ink_flourish", 18, W, H, vec![stroke])
        },
        Track::rain_glass("sea_mist_rain", 22, W, H, 36, 0.28),
        TextTrackBuilder::new(W, H, "灯塔港 · 小猫船长", 740.0, 198.0)
            .font_size(52.0)
            .color([255, 246, 222, 255])
            .stroke([20, 26, 44, 230], 4.0)
            .stagger(TextStaggerMode::FadeUp, 6, 3.0)
            .drop_shadow([8, 12, 24, 160], 0.0, 4.0, 8.0)
            .build("harbor_title", "harbor_title", 28),
    ];

    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.25;
    pp.bloom_strength = 0.20;
    base_project("harbor_s1_establishing", tracks, pp)
}

fn build_cat_captain_rig() -> Rig2D {
    // 根骨骼（身体躯干，微呼吸起伏）
    let torso = BoneDef::new(
        "torso",
        None,
        420.0,
        560.0,
        145.0,
        AnimTrack {
            default_value: -90.0,
            keyframes: vec![
                Keyframe::new(0.0, -91.5, Easing::EaseInOutCubic),
                Keyframe::new(36.0, -88.0, Easing::EaseInOutCubic),
                Keyframe::new(71.0, -91.5, Easing::EaseInOutCubic),
            ],
        },
    )
    .with_offset_y(AnimTrack {
        default_value: 0.0,
        keyframes: vec![
            Keyframe::new(0.0, 0.0, Easing::EaseInOutCubic),
            Keyframe::new(18.0, -7.0, Easing::EaseInOutCubic),
            Keyframe::new(36.0, 0.0, Easing::EaseInOutCubic),
            Keyframe::new(54.0, -7.0, Easing::EaseInOutCubic),
            Keyframe::new(71.0, 0.0, Easing::EaseInOutCubic),
        ],
    });

    // 头部（随说话节奏轻微点头）
    let head = BoneDef::new(
        "head",
        Some("torso"),
        145.0,
        0.0,
        92.0,
        AnimTrack {
            default_value: 0.0,
            keyframes: vec![
                Keyframe::new(0.0, -3.0, Easing::EaseInOutCubic),
                Keyframe::new(14.0, 6.0, Easing::EaseInOutCubic),
                Keyframe::new(28.0, -5.0, Easing::EaseInOutCubic),
                Keyframe::new(46.0, 7.0, Easing::EaseInOutCubic),
                Keyframe::new(62.0, -2.0, Easing::EaseInOutCubic),
            ],
        },
    );

    // 弹簧物理红围巾飘带
    let scarf = BoneDef::new("scarf", Some("torso"), 126.0, 12.0, 78.0, AnimTrack::constant(138.0))
        .with_spring(SpringBoneConfig::soft_sway(10.0, 1.6, 11));

    // 挥手打招呼的右臂
    let arm_r = BoneDef::new(
        "arm_r",
        Some("torso"),
        118.0,
        24.0,
        88.0,
        AnimTrack {
            default_value: 52.0,
            keyframes: vec![
                Keyframe::new(0.0, 58.0, Easing::EaseOutCubic),
                Keyframe::new(14.0, -24.0, Easing::EaseInOutCubic),
                Keyframe::new(24.0, -5.0, Easing::EaseInOutCubic),
                Keyframe::new(34.0, -28.0, Easing::EaseInOutCubic),
                Keyframe::new(50.0, 22.0, Easing::EaseInOutCubic),
                Keyframe::new(71.0, 48.0, Easing::EaseOutCubic),
            ],
        },
    );

    // 左臂（扶腰）
    let arm_l = BoneDef::new("arm_l", Some("torso"), 118.0, -24.0, 82.0, AnimTrack::constant(-135.0));

    // 弹簧物理猫尾巴
    let tail = BoneDef::new("tail", Some("torso"), 26.0, -28.0, 96.0, AnimTrack::constant(-148.0))
        .with_spring(SpringBoneConfig::soft_sway(14.0, 1.3, 29));

    Rig2D::new()
        .with_bone(torso)
        .with_bone(head)
        .with_bone(scarf)
        .with_bone(arm_r)
        .with_bone(arm_l)
        .with_bone(tail)
        // 猫尾巴
        .with_attachment("tail", 1, BoneAttachmentShape::Capsule { radius_start: 16.0, radius_end: 11.0, color: [232, 152, 74, 255] })
        // 船长深蓝海军外套躯干
        .with_attachment("torso", 4, BoneAttachmentShape::Capsule { radius_start: 62.0, radius_end: 46.0, color: [34, 54, 92, 255] })
        // 左臂与右臂
        .with_attachment("arm_l", 3, BoneAttachmentShape::Capsule { radius_start: 18.0, radius_end: 15.0, color: [38, 60, 102, 255] })
        .with_attachment("arm_r", 8, BoneAttachmentShape::Capsule { radius_start: 18.0, radius_end: 15.0, color: [242, 168, 92, 255] })
        // 红围巾
        .with_attachment("scarf", 7, BoneAttachmentShape::Capsule { radius_start: 18.0, radius_end: 12.0, color: [212, 56, 56, 255] })
        // 橘猫圆脸 + 双耳 + 船长帽 + 双眼
        .with_attachment("head", 10, BoneAttachmentShape::Circle { offset_x: 34.0, offset_y: 0.0, radius: 66.0, color: [244, 174, 98, 255] })
        .with_attachment("head", 9, BoneAttachmentShape::Polygon {
            points: vec![[76.0, -52.0], [116.0, -34.0], [82.0, -14.0]],
            fill: [232, 148, 72, 255],
            stroke: Some([58, 38, 24, 255]),
            stroke_width: 3.0,
        })
        .with_attachment("head", 9, BoneAttachmentShape::Polygon {
            points: vec![[76.0, 52.0], [116.0, 34.0], [82.0, 14.0]],
            fill: [232, 148, 72, 255],
            stroke: Some([58, 38, 24, 255]),
            stroke_width: 3.0,
        })
        // 船长白色海军帽
        .with_attachment("head", 12, BoneAttachmentShape::Polygon {
            points: vec![[86.0, -58.0], [122.0, -48.0], [122.0, 48.0], [86.0, 58.0]],
            fill: [248, 246, 240, 255],
            stroke: Some([34, 48, 78, 255]),
            stroke_width: 3.0,
        })
        .with_attachment("head", 13, BoneAttachmentShape::Polygon {
            points: vec![[80.0, -64.0], [92.0, -64.0], [92.0, 64.0], [80.0, 64.0]],
            fill: [24, 34, 58, 255],
            stroke: None,
            stroke_width: 0.0,
        })
        // 粉色小鼻头
        .with_attachment("head", 14, BoneAttachmentShape::Circle { offset_x: 24.0, offset_y: 0.0, radius: 6.5, color: [216, 108, 102, 255] })
        // 眼睛
        .with_attachment("head", 14, BoneAttachmentShape::Circle { offset_x: 46.0, offset_y: -22.0, radius: 8.5, color: [28, 24, 24, 255] })
        .with_attachment("head", 14, BoneAttachmentShape::Circle { offset_x: 46.0, offset_y: 22.0, radius: 8.5, color: [28, 24, 24, 255] })
        .with_attachment("head", 15, BoneAttachmentShape::Circle { offset_x: 49.0, offset_y: -24.0, radius: 3.0, color: [255, 255, 255, 255] })
        .with_attachment("head", 15, BoneAttachmentShape::Circle { offset_x: 49.0, offset_y: 20.0, radius: 3.0, color: [255, 255, 255, 255] })
}

fn build_shot2_dialogue() -> AnimationProject {
    let mut tracks = vec![
        // 温暖船舱木质背景
        Track {
            id: "cabin_bg".into(),
            name: "cabin_bg".into(),
            z_index: 0,
            content: TrackKind::Gradient {
                canvas_w: W,
                canvas_h: H,
                gradient_kind: GradientKind::Linear,
                angle_deg: 90.0,
                center_x: 0.5,
                center_y: 0.5,
                radius: 0.7,
                stops: vec![
                    GradientStop { pos: 0.0, color: [52, 34, 24, 255] },
                    GradientStop { pos: 0.7, color: [76, 48, 32, 255] },
                    GradientStop { pos: 1.0, color: [42, 26, 18, 255] },
                ],
            },
            ..Default::default()
        },
        // 船舱圆窗与舵轮装饰
        Track {
            id: "cabin_props".into(),
            name: "cabin_props".into(),
            z_index: 3,
            content: TrackKind::StaticShapes {
                canvas_w: W,
                canvas_h: H,
                shapes: vec![
                    // 圆窗外夜空
                    VectorShape::Circle {
                        cx: 980.0,
                        cy: 250.0,
                        radius: 132.0,
                        fill: [18, 30, 58, 255],
                        stroke: Some([178, 134, 72, 255]),
                        stroke_width: 14.0,
                    },
                    // 窗外月亮
                    VectorShape::Circle {
                        cx: 1020.0,
                        cy: 205.0,
                        radius: 26.0,
                        fill: [255, 244, 206, 235],
                        stroke: None,
                        stroke_width: 0.0,
                    },
                    // 船舱木台面
                    VectorShape::RoundedRect {
                        x: 0.0,
                        y: 580.0,
                        w: W as f32,
                        h: 140.0,
                        rx: 4.0,
                        fill: [64, 38, 24, 255],
                        stroke: Some([102, 66, 40, 255]),
                        stroke_width: 4.0,
                    },
                ],
            },
            ..Default::default()
        },
        Track::volumetric_rays("porthole_rays", 5, W, H, 980.0, 250.0, 145.0, [255, 228, 168, 140]),
        // 2D 骨骼小猫船长角色轨道
        Track {
            id: "cat_captain_rig".into(),
            name: "cat_captain_rig".into(),
            z_index: 12,
            content: TrackKind::Rigged {
                canvas_w: W,
                canvas_h: H,
                rig: build_cat_captain_rig(),
            },
            ..Default::default()
        },
        // 与两段对白精准同步的矢量口型切换（LipSyncTrackBuilder）
        LipSyncTrackBuilder::new(W, H)
            .slot_shapes("closed", vec![
                VectorShape::Polyline {
                    points: vec![[404.0, 396.0], [420.0, 404.0], [436.0, 396.0]],
                    width_start: 4.0,
                    width_end: 4.0,
                    color: [68, 36, 26, 255],
                },
            ])
            .slot_shapes("open_a", vec![
                VectorShape::Ellipse {
                    cx: 420.0,
                    cy: 400.0,
                    rx: 13.0,
                    ry: 10.0,
                    rot_deg: 0.0,
                    fill: [188, 64, 68, 255],
                    stroke: Some([68, 36, 26, 255]),
                    stroke_width: 3.0,
                },
            ])
            .slot_shapes("open_o", vec![
                VectorShape::Circle {
                    cx: 420.0,
                    cy: 401.0,
                    radius: 8.5,
                    fill: [168, 52, 58, 255],
                    stroke: Some([68, 36, 26, 255]),
                    stroke_width: 3.0,
                },
            ])
            .idle_slot("closed")
            .speak_span(8, 37, &["open_a", "open_o"], 3)
            .speak_span(42, 68, &["open_o", "open_a"], 3)
            .build("cat_lipsync", "cat_lipsync", 16),
        Track::point_light("cabin_lamp", 18, W, H, 220.0, 140.0, 460.0, [255, 204, 128, 255], 0.36),
    ];

    // 第一句漫画对白气泡（f8..f38）
    tracks.extend(
        SpeechBubbleBuilder::new(
            W,
            H,
            "喵！今晚雾气好大，\n灯塔已经点亮啦！",
            555.0,
            150.0,
            390.0,
            124.0,
        )
        .style(SpeechBubbleStyle::Storybook)
        .tail_at(488.0, 336.0)
        .font_size(28.0)
        .range(8, 38)
        .pop_in(7)
        .build_tracks("bubble_1", 24),
    );

    // 第二句漫画对白气泡（f42..f70）
    tracks.extend(
        SpeechBubbleBuilder::new(
            W,
            H,
            "来杯热可可，\n准备启航咯！",
            575.0,
            165.0,
            350.0,
            118.0,
        )
        .style(SpeechBubbleStyle::Storybook)
        .tail_at(488.0, 336.0)
        .font_size(28.0)
        .range(42, 70)
        .pop_in(7)
        .build_tracks("bubble_2", 26),
    );

    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.24;
    pp.bloom_strength = 0.14;
    base_project("harbor_s2_dialogue", tracks, pp)
}

fn build_shot3_cocoa() -> AnimationProject {
    let mut tracks = vec![
        Track {
            id: "cocoa_bg".into(),
            name: "cocoa_bg".into(),
            z_index: 0,
            content: TrackKind::Gradient {
                canvas_w: W,
                canvas_h: H,
                gradient_kind: GradientKind::Radial,
                angle_deg: 0.0,
                center_x: 0.48,
                center_y: 0.56,
                radius: 0.78,
                stops: vec![
                    GradientStop { pos: 0.0, color: [118, 76, 46, 255] },
                    GradientStop { pos: 0.65, color: [58, 36, 24, 255] },
                    GradientStop { pos: 1.0, color: [24, 16, 14, 255] },
                ],
            },
            ..Default::default()
        },
        Track::gobo_shadow("window_grid", 3, W, H, GoboPattern::WindowBlinds, -12.0, 92.0),
        // 桌上的热可可马克杯与黄铜指南针
        Track {
            id: "cocoa_mug".into(),
            name: "cocoa_mug".into(),
            z_index: 8,
            content: TrackKind::StaticShapes {
                canvas_w: W,
                canvas_h: H,
                shapes: vec![
                    // 桌面
                    VectorShape::RoundedRect {
                        x: 0.0,
                        y: 510.0,
                        w: W as f32,
                        h: 210.0,
                        rx: 2.0,
                        fill: [72, 44, 28, 255],
                        stroke: None,
                        stroke_width: 0.0,
                    },
                    // 杯把
                    VectorShape::Ring {
                        cx: 726.0,
                        cy: 465.0,
                        radius: 42.0,
                        thickness: 14.0,
                        start_deg: -75.0,
                        end_deg: 75.0,
                        fill: [238, 224, 202, 255],
                    },
                    // 杯身
                    VectorShape::RoundedRect {
                        x: 540.0,
                        y: 382.0,
                        w: 185.0,
                        h: 168.0,
                        rx: 24.0,
                        fill: [242, 230, 210, 255],
                        stroke: Some([68, 46, 34, 255]),
                        stroke_width: 4.0,
                    },
                    // 热可可液面
                    VectorShape::Ellipse {
                        cx: 632.0,
                        cy: 394.0,
                        rx: 82.0,
                        ry: 20.0,
                        rot_deg: 0.0,
                        fill: [94, 52, 32, 255],
                        stroke: Some([68, 46, 34, 255]),
                        stroke_width: 3.0,
                    },
                    // 指南针
                    VectorShape::Circle {
                        cx: 410.0,
                        cy: 535.0,
                        radius: 52.0,
                        fill: [212, 166, 78, 255],
                        stroke: Some([72, 48, 22, 255]),
                        stroke_width: 4.0,
                    },
                    VectorShape::Circle {
                        cx: 410.0,
                        cy: 535.0,
                        radius: 40.0,
                        fill: [246, 238, 216, 255],
                        stroke: None,
                        stroke_width: 0.0,
                    },
                    VectorShape::Polygon {
                        points: vec![[410.0, 502.0], [418.0, 535.0], [410.0, 568.0], [402.0, 535.0]],
                        fill: [196, 54, 48, 255],
                        stroke: None,
                        stroke_width: 0.0,
                    },
                ],
            },
            ..Default::default()
        },
        // 热可可袅袅上升蒸汽
        Track::smoke_flow(
            "cocoa_steam",
            12,
            W,
            H,
            [255, 246, 232, 118],
            [255, 226, 188, 64],
            0.78,
            Some([520.0, 120.0, 240.0, 280.0]),
        ),
        Track::point_light("lantern_warm", 16, W, H, 632.0, 340.0, 440.0, [255, 206, 134, 255], 0.42),
        SubtitleTrackBuilder::new(W, H)
            .add_line(0.2, 2.8, "晚安，灯塔港。", Some("Good Night, Harbor Cat Captain"))
            .font_size(24.0, 14.0)
            .build("cocoa_sub", "cocoa_sub", 30),
    ];

    tracks.extend(
        SpeechBubbleBuilder::new(W, H, "晚安，灯塔港。", 775.0, 185.0, 270.0, 86.0)
            .style(SpeechBubbleStyle::Storybook)
            .tail_at(690.0, 315.0)
            .font_size(28.0)
            .range(12, 68)
            .pop_in(8)
            .build_tracks("goodnight_bubble", 24),
    );

    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.28;
    pp.bloom_strength = 0.20;
    base_project("harbor_s3_cocoa", tracks, pp)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = PathBuf::from("/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output");
    std::fs::create_dir_all(&out_dir)?;

    let s1 = build_shot1_harbor();
    let s2 = build_shot2_dialogue();
    let s3 = build_shot3_cocoa();

    for (label, proj) in [("Shot1", &s1), ("Shot2", &s2), ("Shot3", &s3)] {
        let diag = audit_project_diagnostics(proj);
        println!("[preflight] {label} warnings = {:?}", diag.layout_warnings);
    }

    let wav_path = PathBuf::from("/tmp/harbor_cat_dialogue_foley.wav");
    let cues = vec![
        FoleyCue::new(FoleyKind::RainAmbience, 0.0).duration(9.0).gain(0.24),
        FoleyCue::new(FoleyKind::HarborBell, 0.35).duration(2.2).gain(0.65).pitch(0.92),
        FoleyCue::new(FoleyKind::WhooshTransition, 2.5).gain(0.55),
        // 对白气泡 1（约 3.0 + 8/24 = 3.33s）
        FoleyCue::new(FoleyKind::ComicPop, 2.85).gain(0.75).pitch(1.08),
        FoleyCue::new(FoleyKind::SpeechBlip, 2.92).duration(1.15).gain(0.62).pitch(1.18),
        // 对白气泡 2（约 3.0 + 42/24 = 4.75s，扣掉 0.5s 转场约 4.25s）
        FoleyCue::new(FoleyKind::ComicPop, 4.25).gain(0.75).pitch(1.22),
        FoleyCue::new(FoleyKind::SpeechBlip, 4.32).duration(0.95).gain(0.62).pitch(1.28),
        // 晚安收尾
        FoleyCue::new(FoleyKind::ComicPop, 6.0).gain(0.65).pitch(0.95),
        FoleyCue::new(FoleyKind::HarborBell, 6.5).duration(2.2).gain(0.52).pitch(1.12),
    ];
    let audio_clip = render_foley_wav(&cues, 9.0, &wav_path)?;

    let seq = ShotSequence::new("harbor_cat_dialogue_9s", W, H, FPS)
        .with_shot(ShotClip::new("s1_harbor", s1).with_transition(TransitionKind::IrisCircle, 12, [10, 14, 28, 255]))
        .with_shot(ShotClip::new("s2_dialogue", s2).with_transition(TransitionKind::LightLeak, 12, [255, 206, 132, 255]))
        .with_shot(ShotClip::new("s3_cocoa", s3))
        .with_audio(audio_clip);

    let qa_path = out_dir.join("harbor_cat_dialogue_9s_seq_qa.png");
    let labels = export_qa_sequence_sheet(&seq, &qa_path, 4)?;
    println!("[auto-qa] 灯塔港小猫船长 QA: {:?}", labels);

    let mp4_path = out_dir.join("harbor_cat_dialogue_9s.mp4");
    let opts = ExportOptions {
        format: ExportFormat::Mp4H264,
        crf: 18,
        ..Default::default()
    };
    let report = export_shot_sequence(&seq, &mp4_path, opts, None)?;
    println!(
        "[done] {} ({}x{}, {} frames, {}ms)",
        mp4_path.display(),
        report.width,
        report.height,
        report.total_frames,
        report.elapsed_ms
    );
    Ok(())
}
