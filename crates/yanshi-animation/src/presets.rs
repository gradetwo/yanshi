//! 内置端到端动画实验预设：
//! 1. `tadpoles_looking_for_mama` — 《小蝌蚪找妈妈》水墨动画实验（真物理水墨 + 宣纸锁屏 + 元素组 + 2D 骨骼摆尾 + 2-Bone IK 青蛙 + 多平面视差运镜）
//! 2. `cartoon_rig_bounce` — 通用卡通动画实验（2-Bone IK 角色 + 矢量弹性形变 + 一拍二逐帧表情）
//! 3. `product_ad_showcase` — 产品广告动态视频实验（渐进水墨笔触背景 + 产品元素组弹簧入场旋转缩放 + 装饰光环群组 + 镜头微推进）

use crate::text_and_fx::{DropShadow, LayerEffects, OuterGlow, ParticleKind, TextAlign};

use crate::camera::Camera2D;
use crate::keyframe::{AnimTrack, Easing, Transform2D};
use crate::rig::{BoneAttachment, BoneAttachmentShape, BoneDef, Rig2D, TwoBoneIkConstraint};
use crate::timeline::{
    AnimationProject, BlendMode, CelFrame, ExposureMode, InkStrokeClip, LoopMode, MorphKeyframe,
    PaperLockMode, TimelineMarker, Track, TrackKind, VectorShape,
};

/// 预设 1：《小蝌蚪找妈妈》水墨动画实验。
///
/// 推荐测试分辨率：`640x360`（快速验证）或 `960x540` / `1280x720`，`24 fps`，`96` 帧（4 秒）。
#[must_use]
pub fn tadpoles_looking_for_mama(
    width: u32,
    height: u32,
    fps: u32,
    total_frames: u32,
) -> AnimationProject {
    let w = width as f32;
    let h = height as f32;
    let sx = w / 640.0;
    let sy = h / 360.0;
    let tf = total_frames.max(24) as f32;

    // 虚拟摄影机：从左侧水草塘缓缓右移并柔和推进至荷叶旁的青蛙妈妈
    let mut camera = Camera2D::centered(width, height);
    camera.x.set_keyframe(0.0, w * 0.45, Easing::EaseInOutCubic);
    camera.x.set_keyframe(tf - 1.0, w * 0.56, Easing::Linear);
    camera.y.set_keyframe(0.0, h * 0.52, Easing::EaseInOutQuad);
    camera.y.set_keyframe(tf - 1.0, h * 0.48, Easing::Linear);
    camera.zoom.set_keyframe(0.0, 1.0, Easing::EaseInOutCubic);
    camera.zoom.set_keyframe(tf - 1.0, 1.12, Easing::Linear);
    camera.focus_depth = AnimTrack::constant(0.0);
    camera.dof_strength = AnimTrack::constant(1.2);

    let mut tracks = Vec::new();

    // 1. 远景淡墨水波与远山（视差 0.35 + 景深微糊）
    tracks.push(Track {
        id: "bg_far_ink_wash".into(),
        name: "远景淡墨水塘".into(),
        parent_id: None,
        z_index: 10,
        depth: -1.5,
        parallax_factor: 0.35,
        screen_space: false,
        blend_mode: BlendMode::Multiply,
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
        content: TrackKind::StaticShapes {
            canvas_w: width,
            canvas_h: height,
            shapes: vec![
                VectorShape::Ellipse {
                    cx: 160.0 * sx,
                    cy: 110.0 * sy,
                    rx: 150.0 * sx,
                    ry: 38.0 * sy,
                    rot_deg: -6.0,
                    fill: [216, 220, 214, 130],
                    stroke: None,
                    stroke_width: 0.0,
                },
                VectorShape::Ellipse {
                    cx: 480.0 * sx,
                    cy: 95.0 * sy,
                    rx: 170.0 * sx,
                    ry: 42.0 * sy,
                    rot_deg: 5.0,
                    fill: [210, 216, 210, 120],
                    stroke: None,
                    stroke_width: 0.0,
                },
                // 远景水草剪影
                VectorShape::Polyline {
                    points: vec![
                        [85.0 * sx, 360.0 * sy],
                        [95.0 * sx, 280.0 * sy],
                        [80.0 * sx, 200.0 * sy],
                        [102.0 * sx, 135.0 * sy],
                    ],
                    width_start: 10.0 * sx,
                    width_end: 2.0 * sx,
                    color: [175, 184, 174, 135],
                },
                VectorShape::Polyline {
                    points: vec![
                        [130.0 * sx, 360.0 * sy],
                        [122.0 * sx, 290.0 * sy],
                        [142.0 * sx, 225.0 * sy],
                        [134.0 * sx, 170.0 * sy],
                    ],
                    width_start: 8.0 * sx,
                    width_end: 1.8 * sx,
                    color: [182, 190, 180, 120],
                },
            ],
        },
    });

    // 2. 真物理水墨荷叶、焦墨荷梗、胭脂荷花与水草（接入 yanshi-ink-physics 实时湿墨晕染）
    tracks.push(Track {
        id: "ink_lotus_pond".into(),
        name: "真物理水墨荷塘".into(),
        parent_id: None,
        z_index: 20,
        depth: -0.2,
        parallax_factor: 0.85,
        screen_space: false,
        blend_mode: BlendMode::Multiply,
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
        content: TrackKind::InkPhysics {
            canvas_w: width,
            canvas_h: height,
            seed: 196_001,
            paper_kind: "xuan_raw".into(),
            live_wet_bloom: true,
            bloom_substeps_per_frame: 1,
            advection_px_per_frame: [0.0, 0.0],
            strokes: vec![
                // 大片湿墨荷叶（第 0 帧落墨，随后续帧在生宣上持续晕染）
                InkStrokeClip {
                    start_frame: 0,
                    draw_frames: 1,
                    points: vec![
                        [410.0 * sx, 225.0 * sy, 0.92],
                        [465.0 * sx, 212.0 * sy, 1.00],
                        [530.0 * sx, 218.0 * sy, 0.95],
                        [568.0 * sx, 238.0 * sy, 0.82],
                    ],
                    size_px: 64.0 * sx,
                    brush_name: "maobi-yanghao-wash".into(),
                    tip_rgb: [28, 36, 30],
                    belly_rgb: [52, 66, 54],
                    tip_ink: 0.72,
                    belly_ink: 0.42,
                    water: 0.90,
                    pigment_type: "pine_soot".into(),
                    evolve_steps: 2,
                    ..Default::default()
                },
                // 荷叶下缘淡墨补笔
                InkStrokeClip {
                    start_frame: 0,
                    draw_frames: 1,
                    points: vec![
                        [428.0 * sx, 246.0 * sy, 0.85],
                        [492.0 * sx, 250.0 * sy, 0.90],
                        [552.0 * sx, 244.0 * sy, 0.75],
                    ],
                    size_px: 46.0 * sx,
                    brush_name: "maobi-yanghao-wash".into(),
                    tip_rgb: [42, 52, 44],
                    belly_rgb: [72, 84, 74],
                    tip_ink: 0.58,
                    belly_ink: 0.34,
                    water: 0.92,
                    pigment_type: "pine_soot".into(),
                    evolve_steps: 2,
                    ..Default::default()
                },
                // 焦墨荷梗（中锋挺拔）
                InkStrokeClip {
                    start_frame: 0,
                    draw_frames: 1,
                    points: vec![
                        [515.0 * sx, 355.0 * sy, 0.80],
                        [502.0 * sx, 290.0 * sy, 0.72],
                        [486.0 * sx, 232.0 * sy, 0.65],
                    ],
                    size_px: 7.5 * sx,
                    brush_name: "maobi-langhao".into(),
                    tip_rgb: [18, 18, 18],
                    belly_rgb: [28, 28, 26],
                    tip_ink: 0.92,
                    belly_ink: 0.75,
                    water: 0.35,
                    pigment_type: "pine_soot".into(),
                    evolve_steps: 1,
                    ..Default::default()
                },
                // 左侧水草渐进书写（第 2~20 帧生长）
                InkStrokeClip {
                    start_frame: 2,
                    draw_frames: 18,
                    points: vec![
                        [58.0 * sx, 352.0 * sy, 0.78],
                        [72.0 * sx, 295.0 * sy, 0.72],
                        [62.0 * sx, 235.0 * sy, 0.62],
                        [84.0 * sx, 178.0 * sy, 0.48],
                        [74.0 * sx, 132.0 * sy, 0.30],
                    ],
                    size_px: 12.0 * sx,
                    brush_name: "maobi-langhao".into(),
                    tip_rgb: [24, 30, 26],
                    belly_rgb: [46, 56, 48],
                    tip_ink: 0.78,
                    belly_ink: 0.50,
                    water: 0.78,
                    pigment_type: "pine_soot".into(),
                    evolve_steps: 1,
                    ..Default::default()
                },
                // 胭脂淡彩荷花花苞（第 6~18 帧绽放落墨）
                InkStrokeClip {
                    start_frame: 6,
                    draw_frames: 12,
                    points: vec![
                        [552.0 * sx, 178.0 * sy, 0.75],
                        [566.0 * sx, 146.0 * sy, 0.90],
                        [582.0 * sx, 168.0 * sy, 0.70],
                    ],
                    size_px: 26.0 * sx,
                    brush_name: "maobi-yanghao-wash".into(),
                    tip_rgb: [195, 68, 86],
                    belly_rgb: [228, 142, 152],
                    tip_ink: 0.68,
                    belly_ink: 0.38,
                    water: 0.85,
                    pigment_type: "yan_zhi".into(),
                    evolve_steps: 2,
                    ..Default::default()
                },
            ],
        },
    });

    // 3. 水面涟漪（矢量变形 VectorMorph）
    tracks.push(Track {
        id: "water_ripple".into(),
        name: "荷塘水波涟漪".into(),
        parent_id: None,
        z_index: 25,
        depth: 0.0,
        parallax_factor: 0.95,
        screen_space: false,
        blend_mode: BlendMode::Multiply,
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
        content: TrackKind::VectorMorph {
            canvas_w: width,
            canvas_h: height,
            closed: true,
            keyframes: vec![
                MorphKeyframe {
                    frame: 0.0,
                    points: ellipse_points(340.0 * sx, 272.0 * sy, 18.0 * sx, 5.0 * sy, 16),
                    fill: [0, 0, 0, 0],
                    stroke: Some([120, 134, 128, 120]),
                    stroke_width: 2.0 * sx,
                easing: crate::keyframe::Easing::Linear,
                },
                MorphKeyframe {
                    frame: tf * 0.5,
                    points: ellipse_points(340.0 * sx, 272.0 * sy, 76.0 * sx, 18.0 * sy, 16),
                    fill: [0, 0, 0, 0],
                    stroke: Some([140, 152, 146, 55]),
                    stroke_width: 1.5 * sx,
                easing: crate::keyframe::Easing::Linear,
                },
                MorphKeyframe {
                    frame: tf - 1.0,
                    points: ellipse_points(340.0 * sx, 272.0 * sy, 120.0 * sx, 26.0 * sy, 16),
                    fill: [0, 0, 0, 0],
                    stroke: Some([160, 168, 162, 10]),
                    stroke_width: 1.0 * sx,
                easing: crate::keyframe::Easing::Linear,
                },
            ],
        },
    });

    // 4. 青蛙妈妈元素组（Group：整体呼吸微动 + 微微点头转向小蝌蚪）
    let mut frog_group_tf = AnimTrack::constant(Transform2D {
        tx: 0.0,
        ty: 0.0,
        sx: 1.0,
        sy: 1.0,
        rot_deg: 0.0,
        skew_x_deg: 0.0,
        skew_y_deg: 0.0,
        pivot_x: 492.0 * sx,
        pivot_y: 214.0 * sy,
        opacity: 1.0,
    });
    frog_group_tf.set_keyframe(
        0.0,
        Transform2D {
            pivot_x: 492.0 * sx,
            pivot_y: 214.0 * sy,
            ..Default::default()
        },
        Easing::EaseInOutQuad,
    );
    frog_group_tf.set_keyframe(
        tf * 0.45,
        Transform2D {
            ty: -3.5 * sy,
            sx: 1.02,
            sy: 0.98,
            rot_deg: -3.5,
            skew_x_deg: 0.0,
            skew_y_deg: 0.0,
            pivot_x: 492.0 * sx,
            pivot_y: 214.0 * sy,
            ..Default::default()
        },
        Easing::EaseInOutQuad,
    );
    frog_group_tf.set_keyframe(
        tf - 1.0,
        Transform2D {
            ty: -sy,
            sx: 1.0,
            sy: 1.0,
            rot_deg: -5.0,
            skew_x_deg: 0.0,
            skew_y_deg: 0.0,
            pivot_x: 492.0 * sx,
            pivot_y: 214.0 * sy,
            ..Default::default()
        },
        Easing::Linear,
    );

    tracks.push(Track {
        id: "frog_mama_group".into(),
        name: "青蛙妈妈元素组".into(),
        parent_id: None,
        z_index: 39,
        depth: 0.0,
        parallax_factor: 1.0,
        screen_space: false,
        blend_mode: BlendMode::SrcOver,
        exposure: ExposureMode::OnOnes,
        transform: frog_group_tf,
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
        content: TrackKind::Group,
    });

    // 4a. 青蛙妈妈躯干与 2-Bone IK 后腿（挂载在 frog_mama_group 下）
    let mut leg_target_x = AnimTrack::constant(526.0 * sx);
    leg_target_x.set_keyframe(0.0, 526.0 * sx, Easing::EaseInOutQuad);
    leg_target_x.set_keyframe(tf * 0.5, 534.0 * sx, Easing::EaseInOutQuad);
    leg_target_x.set_keyframe(tf - 1.0, 526.0 * sx, Easing::Linear);

    let frog_rig = Rig2D {
        bones: vec![
            BoneDef {
                id: "body".into(),
                parent: None,
                local_x: 492.0 * sx,
                local_y: 214.0 * sy,
                length: 34.0 * sx,
                angle_deg: AnimTrack::constant(-155.0),
                spring: None,
                    ..Default::default()
            },
            BoneDef {
                id: "upper_leg".into(),
                parent: Some("body".into()),
                local_x: 6.0 * sx,
                local_y: 6.0 * sy,
                length: 24.0 * sx,
                angle_deg: AnimTrack::constant(40.0),
                spring: None,
                    ..Default::default()
            },
            BoneDef {
                id: "lower_leg".into(),
                parent: Some("upper_leg".into()),
                local_x: 24.0 * sx,
                local_y: 0.0,
                length: 22.0 * sx,
                angle_deg: AnimTrack::constant(-70.0),
                spring: None,
                    ..Default::default()
            },
        ],
        ik_constraints: vec![TwoBoneIkConstraint {
            upper_bone_id: "upper_leg".into(),
            lower_bone_id: "lower_leg".into(),
            target_x: leg_target_x,
            target_y: AnimTrack::constant(228.0 * sy),
            bend_dir: -1.0,
            weight: AnimTrack::constant(1.0),
        }],
        fabrik_constraints: Vec::new(),
        foot_locks: Vec::new(),
        pose_library: std::collections::BTreeMap::new(),
        pose_layers: Vec::new(),
        attachments: vec![
            BoneAttachment {
                bone_id: "upper_leg".into(),
                z_order: 1,
            z_order_track: None,
                visual: BoneAttachmentShape::Capsule {
                    radius_start: 8.5 * sx,
                    radius_end: 5.5 * sx,
                    color: [38, 62, 42, 235],
                },
            },
            BoneAttachment {
                bone_id: "lower_leg".into(),
                z_order: 2,
            z_order_track: None,
                visual: BoneAttachmentShape::Capsule {
                    radius_start: 5.0 * sx,
                    radius_end: 3.5 * sx,
                    color: [30, 52, 34, 235],
                },
            },
            BoneAttachment {
                bone_id: "body".into(),
                z_order: 3,
            z_order_track: None,
                visual: BoneAttachmentShape::Capsule {
                    radius_start: 19.0 * sx,
                    radius_end: 14.0 * sx,
                    color: [42, 74, 46, 245],
                },
            },
            // 青蛙雪白肚皮（水墨留白质感）
            BoneAttachment {
                bone_id: "body".into(),
                z_order: 4,
            z_order_track: None,
                visual: BoneAttachmentShape::Circle {
                    offset_x: 16.0 * sx,
                    offset_y: -7.0 * sy,
                    radius: 10.5 * sx,
                    color: [236, 234, 224, 215],
                },
            },
        ],
    };

    tracks.push(Track {
        id: "frog_mama_body".into(),
        name: "青蛙妈妈骨骼".into(),
        parent_id: Some("frog_mama_group".into()),
        z_index: 40,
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
        content: TrackKind::Rigged {
            canvas_w: width,
            canvas_h: height,
            rig: frog_rig,
        },
    });

    // 4b. 青蛙妈妈赛璐璐逐帧眨眼与呼唤气泡（一拍二曝光表，挂载在 frog_mama_group 下）
    tracks.push(Track {
        id: "frog_mama_eyes_cel".into(),
        name: "青蛙妈妈眨眼逐帧".into(),
        parent_id: Some("frog_mama_group".into()),
        z_index: 41,
        depth: 0.0,
        parallax_factor: 1.0,
        screen_space: false,
        blend_mode: BlendMode::SrcOver,
        exposure: ExposureMode::OnTwos,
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
        content: TrackKind::CelSequence {
            canvas_w: width,
            canvas_h: height,
            loop_mode: LoopMode::Loop,
            cels: vec![
                // 睁眼（保持 26 帧）
                CelFrame {
                    hold: 26,
                    shapes: vec![
                        VectorShape::Circle {
                            cx: 464.0 * sx,
                            cy: 186.0 * sy,
                            radius: 6.2 * sx,
                            fill: [246, 244, 236, 255],
                            stroke: Some([28, 36, 30, 230]),
                            stroke_width: 1.8 * sx,
                        },
                        VectorShape::Circle {
                            cx: 462.5 * sx,
                            cy: 186.0 * sy,
                            radius: 2.8 * sx,
                            fill: [18, 18, 18, 255],
                            stroke: None,
                            stroke_width: 0.0,
                        },
                        VectorShape::Circle {
                            cx: 477.0 * sx,
                            cy: 184.0 * sy,
                            radius: 5.8 * sx,
                            fill: [246, 244, 236, 255],
                            stroke: Some([28, 36, 30, 230]),
                            stroke_width: 1.8 * sx,
                        },
                        VectorShape::Circle {
                            cx: 475.5 * sx,
                            cy: 184.0 * sy,
                            radius: 2.6 * sx,
                            fill: [18, 18, 18, 255],
                            stroke: None,
                            stroke_width: 0.0,
                        },
                    ],
                },
                // 眨眼闭合（保持 4 帧）
                CelFrame {
                    hold: 4,
                    shapes: vec![
                        VectorShape::Capsule {
                            x0: 458.0 * sx,
                            y0: 186.0 * sy,
                            x1: 470.0 * sx,
                            y1: 186.0 * sy,
                            r0: 1.4 * sx,
                            r1: 1.4 * sx,
                            color: [24, 30, 26, 240],
                        },
                        VectorShape::Capsule {
                            x0: 472.0 * sx,
                            y0: 184.0 * sy,
                            x1: 483.0 * sx,
                            y1: 184.0 * sy,
                            r0: 1.4 * sx,
                            r1: 1.4 * sx,
                            color: [24, 30, 26, 240],
                        },
                    ],
                },
            ],
        },
    });

    // 5. 小蝌蚪群元素组（Group：整群小蝌蚪沿柔和弧线从左下池塘游向荷叶旁的青蛙妈妈）
    let mut school_tf = AnimTrack::constant(Transform2D::default());
    school_tf.set_keyframe(
        0.0,
        Transform2D {
            tx: -40.0 * sx,
            ty: 24.0 * sy,
            rot_deg: -6.0,
            ..Default::default()
        },
        Easing::EaseInOutQuad,
    );
    school_tf.set_keyframe(
        tf * 0.52,
        Transform2D {
            tx: 110.0 * sx,
            ty: -12.0 * sy,
            rot_deg: 2.0,
            ..Default::default()
        },
        Easing::EaseInOutQuad,
    );
    school_tf.set_keyframe(
        tf - 1.0,
        Transform2D {
            tx: 215.0 * sx,
            ty: -32.0 * sy,
            rot_deg: -4.0,
            ..Default::default()
        },
        Easing::Linear,
    );

    tracks.push(Track {
        id: "tadpole_school_group".into(),
        name: "小蝌蚪群元素组".into(),
        parent_id: None,
        z_index: 49,
        depth: 0.0,
        parallax_factor: 1.0,
        screen_space: false,
        blend_mode: BlendMode::SrcOver,
        exposure: ExposureMode::OnOnes,
        transform: school_tf,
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
        content: TrackKind::Group,
    });

    // 5a-5d. 4 只水墨小蝌蚪（每只独立 3 节摆尾 FK 骨骼 + 独立局部浮动/旋转，同时继承 tadpole_school_group）
    let tadpole_specs: [(f32, f32, f32, f32, f32); 4] = [
        (175.0, 250.0, 1.05, 0.0, -8.0),
        (142.0, 278.0, 0.92, 1.7, -4.0),
        (158.0, 226.0, 0.88, 3.1, -12.0),
        (118.0, 255.0, 0.80, 4.6, -6.0),
    ];

    for (i, &(bx, by, scale_k, phase, base_rot)) in tadpole_specs.iter().enumerate() {
        let rig = build_ink_tadpole_rig(
            bx * sx,
            by * sy,
            scale_k * sx,
            phase,
            base_rot,
            total_frames,
        );
        let mut local_tf = AnimTrack::constant(Transform2D::default());
        for step in 0..=8 {
            let f = (step as f32 / 8.0) * (tf - 1.0);
            let wave = libm::sinf(step as f32 * 1.1 + phase);
            local_tf.set_keyframe(
                f,
                Transform2D {
                    tx: 0.0,
                    ty: wave * 6.5 * sy,
                    sx: 1.0,
                    sy: 1.0,
                    rot_deg: wave * 5.0,
                    skew_x_deg: 0.0,
                    skew_y_deg: 0.0,
                    pivot_x: bx * sx,
                    pivot_y: by * sy,
                    opacity: 1.0,
                },
                Easing::EaseInOutQuad,
            );
        }

        tracks.push(Track {
            id: format!("tadpole_{}", i + 1),
            name: format!("水墨小蝌蚪 {}", i + 1),
            parent_id: Some("tadpole_school_group".into()),
            z_index: 50 + i as i32,
            depth: 0.05 * i as f32,
            parallax_factor: 1.0,
            screen_space: false,
            blend_mode: BlendMode::Multiply,
            exposure: ExposureMode::OnOnes,
            transform: local_tf,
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
        content: TrackKind::Rigged {
                canvas_w: width,
                canvas_h: height,
                rig,
            },
        });
    }

    // 6. 前景芦苇/水草（视差 1.35 + 柔和前景虚化，增强空间纵深）
    tracks.push(Track {
        id: "fg_reeds".into(),
        name: "前景水草".into(),
        parent_id: None,
        z_index: 80,
        depth: 1.2,
        parallax_factor: 1.35,
        screen_space: false,
        blend_mode: BlendMode::Multiply,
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
        content: TrackKind::StaticShapes {
            canvas_w: width,
            canvas_h: height,
            shapes: vec![
                VectorShape::Polyline {
                    points: vec![
                        [24.0 * sx, 360.0 * sy],
                        [44.0 * sx, 290.0 * sy],
                        [34.0 * sx, 230.0 * sy],
                    ],
                    width_start: 11.0 * sx,
                    width_end: 2.5 * sx,
                    color: [34, 42, 36, 170],
                },
                VectorShape::Polyline {
                    points: vec![
                        [615.0 * sx, 360.0 * sy],
                        [592.0 * sx, 285.0 * sy],
                        [604.0 * sx, 215.0 * sy],
                    ],
                    width_start: 12.0 * sx,
                    width_end: 2.5 * sx,
                    color: [34, 42, 36, 165],
                },
            ],
        },
    });

    // 8. 水墨池塘涟漪粒子（同心淡墨波纹）
    tracks.push(Track {
        id: "pond_ripples".to_owned(),
        name: "水墨池塘涟漪".to_owned(),
        parent_id: None,
        z_index: 25,
        depth: -0.1,
        parallax_factor: 0.92,
        screen_space: false,
        blend_mode: BlendMode::Multiply,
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
        content: TrackKind::Particles {
            canvas_w: width,
            canvas_h: height,
            particle_kind: ParticleKind::WaterRipple,
            seed: 1960,
            count: 9,
            color: [72, 84, 92, 115],
            secondary_color: Some([110, 120, 125, 85]),
            min_size: 12.0,
            max_size: 32.0,
            speed_px_per_sec: 8.0,
            drift_x: 0.4,
            drift_y: 0.1,
            sprite_path: None,
            sprite_b64: None,
            spin_deg_per_sec: 140.0,
            gravity_y: 0.0,
            turbulence_amp: 0.0,
            turbulence_freq: 0.0,
            region: Some([60.0, 160.0, w - 120.0, h - 200.0]),
        },
    });

    // 9. 传统国画竖排题跋片名（右上角自上而下逐字显现）
    tracks.push(Track {
        id: "ink_title".to_owned(),
        name: "水墨竖排题跋".to_owned(),
        parent_id: None,
        z_index: 95,
        depth: 0.0,
        parallax_factor: 0.0,
        screen_space: false,
        blend_mode: BlendMode::Multiply,
        exposure: ExposureMode::OnOnes,
        transform: AnimTrack::constant(Transform2D::default()),
        visible: true,
        in_frame: Some(4),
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
        content: TrackKind::Text {
            canvas_w: width,
            canvas_h: height,
            text: "小蝌蚪找妈妈".to_owned(),
            x: w - 42.0,
            y: 26.0,
            font_size: 24.0,
            font_family: Some("serif".to_owned()),
            font_path: None,
            color: [32, 30, 28, 225],
            stroke_color: None,
            stroke_width: 0.0,
            align: TextAlign::Left,
            vertical: true,
            letter_spacing: 4.0,
            line_height: 1.3,
            typewriter: true,
            typewriter_start_frame: 4,
            max_width: None,
                stagger_mode: crate::text_and_fx::TextStaggerMode::None,
                stagger_start_frame: 0,
                stagger_delay_frames: 2.0,
                path_points: None,
                        fill_gradient: None,
                        gradient_angle_deg: 90.0,
                        outer_stroke_color: None,
                        outer_stroke_width: 0.0,
                        skew_x_deg: 0.0,
                typewriter_chars_per_sec: 5.0,
        },
    });

    AnimationProject {
        title: "小蝌蚪找妈妈（偃师水墨动画实验）".into(),
        width,
        height,
        fps,
        total_frames,
        background_rgba: [244, 239, 226, 255], // 暖调生宣底色
        paper_lock: PaperLockMode::ScreenSpace,
        paper_grain_strength: 0.24,
        camera,
        tracks,
        post_process: crate::timeline::PostProcess::default(),
            post_process_keyframes: Vec::new(),
        transitions: Vec::new(),
        markers: vec![
            TimelineMarker {
                frame: 0,
                label: "荷塘落墨起势".into(),
                kind: "shot".into(),
            },
            TimelineMarker {
                frame: total_frames / 2,
                label: "小蝌蚪穿过水波".into(),
                kind: "action".into(),
            },
            TimelineMarker {
                frame: total_frames.saturating_sub(12),
                label: "游近青蛙妈妈".into(),
                kind: "climax".into(),
            },
        ],
        variables: Default::default(),
    }
}

/// 构造单只水墨小蝌蚪的 3 节摆尾 FK 骨骼（头朝右，尾朝左柔和正弦波动）。
fn build_ink_tadpole_rig(
    head_x: f32,
    head_y: f32,
    scale: f32,
    phase: f32,
    heading_deg: f32,
    total_frames: u32,
) -> Rig2D {
    let mut tail1_ang = AnimTrack::constant(180.0);
    let mut tail2_ang = AnimTrack::constant(0.0);
    let mut tail3_ang = AnimTrack::constant(0.0);

    for f in (0..total_frames).step_by(3) {
        let t = f as f32 * 0.42 + phase;
        tail1_ang.set_keyframe(f as f32, 180.0 + libm::sinf(t) * 20.0, Easing::Linear);
        tail2_ang.set_keyframe(f as f32, libm::sinf(t - 0.9) * 26.0, Easing::Linear);
        tail3_ang.set_keyframe(f as f32, libm::sinf(t - 1.8) * 32.0, Easing::Linear);
    }

    Rig2D {
        bones: vec![
            BoneDef {
                id: "head".into(),
                parent: None,
                local_x: head_x,
                local_y: head_y,
                length: 12.0 * scale,
                angle_deg: AnimTrack::constant(heading_deg),
                spring: None,
                    ..Default::default()
            },
            BoneDef {
                id: "tail1".into(),
                parent: Some("head".into()),
                local_x: -4.0 * scale,
                local_y: 0.0,
                length: 11.0 * scale,
                angle_deg: tail1_ang,
                spring: None,
                    ..Default::default()
            },
            BoneDef {
                id: "tail2".into(),
                parent: Some("tail1".into()),
                local_x: 11.0 * scale,
                local_y: 0.0,
                length: 11.0 * scale,
                angle_deg: tail2_ang,
                spring: None,
                    ..Default::default()
            },
            BoneDef {
                id: "tail3".into(),
                parent: Some("tail2".into()),
                local_x: 11.0 * scale,
                local_y: 0.0,
                length: 10.0 * scale,
                angle_deg: tail3_ang,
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
            // 淡淡水墨晕边（柔和墨韵）
            BoneAttachment {
                bone_id: "head".into(),
                z_order: 1,
            z_order_track: None,
                visual: BoneAttachmentShape::Circle {
                    offset_x: 0.0,
                    offset_y: 0.0,
                    radius: 9.8 * scale,
                    color: [42, 42, 40, 88],
                },
            },
            // 浓墨圆润蝌蚪头
            BoneAttachment {
                bone_id: "head".into(),
                z_order: 2,
            z_order_track: None,
                visual: BoneAttachmentShape::Capsule {
                    radius_start: 7.4 * scale,
                    radius_end: 5.2 * scale,
                    color: [16, 16, 15, 245],
                },
            },
            // 三节渐细水墨长尾
            BoneAttachment {
                bone_id: "tail1".into(),
                z_order: 3,
            z_order_track: None,
                visual: BoneAttachmentShape::Capsule {
                    radius_start: 4.0 * scale,
                    radius_end: 2.4 * scale,
                    color: [22, 22, 20, 230],
                },
            },
            BoneAttachment {
                bone_id: "tail2".into(),
                z_order: 4,
            z_order_track: None,
                visual: BoneAttachmentShape::Capsule {
                    radius_start: 2.3 * scale,
                    radius_end: 1.4 * scale,
                    color: [34, 34, 32, 205],
                },
            },
            BoneAttachment {
                bone_id: "tail3".into(),
                z_order: 5,
            z_order_track: None,
                visual: BoneAttachmentShape::Capsule {
                    radius_start: 1.3 * scale,
                    radius_end: 0.6 * scale,
                    color: [56, 56, 52, 165],
                },
            },
        ],
    }
}

/// 预设 2：产品广告动态视频实验（例如国风茶饮 / 墨韵香氛产品展示）。
///
/// 展示：渐进水墨笔触背景 + 产品元素组（瓶身/标签/高光）弹簧入场与旋转缩放 + 装饰光环群组 + 镜头推进。
#[must_use]
pub fn product_ad_showcase(
    width: u32,
    height: u32,
    fps: u32,
    total_frames: u32,
) -> AnimationProject {
    let w = width as f32;
    let h = height as f32;
    let sx = w / 640.0;
    let sy = h / 360.0;
    let tf = total_frames.max(24) as f32;

    let mut camera = Camera2D::centered(width, height);
    camera.zoom.set_keyframe(0.0, 0.96, Easing::EaseInOutCubic);
    camera.zoom.set_keyframe(tf - 1.0, 1.08, Easing::Linear);

    // 产品元素组：弹簧缓动入场（从下方升起 + 轻微旋转归正 + 缩放到位）
    let mut product_group_tf = AnimTrack::constant(Transform2D::default());
    product_group_tf.set_keyframe(
        0.0,
        Transform2D {
            tx: 0.0,
            ty: 90.0 * sy,
            sx: 0.72,
            sy: 0.72,
            rot_deg: -14.0,
            skew_x_deg: 0.0,
            skew_y_deg: 0.0,
            pivot_x: w * 0.5,
            pivot_y: h * 0.54,
            opacity: 0.0,
        },
        Easing::Spring {
            stiffness: 140.0,
            damping: 14.0,
        },
    );
    product_group_tf.set_keyframe(
        tf * 0.45,
        Transform2D {
            tx: 0.0,
            ty: 0.0,
            sx: 1.0,
            sy: 1.0,
            rot_deg: 0.0,
            skew_x_deg: 0.0,
            skew_y_deg: 0.0,
            pivot_x: w * 0.5,
            pivot_y: h * 0.54,
            opacity: 1.0,
        },
        Easing::EaseInOutQuad,
    );
    product_group_tf.set_keyframe(
        tf - 1.0,
        Transform2D {
            tx: 0.0,
            ty: -6.0 * sy,
            sx: 1.04,
            sy: 1.04,
            rot_deg: 3.0,
            skew_x_deg: 0.0,
            skew_y_deg: 0.0,
            pivot_x: w * 0.5,
            pivot_y: h * 0.54,
            opacity: 1.0,
        },
        Easing::Linear,
    );

    // 几何金环装饰组（缓慢旋转）
    let mut ring_group_tf = AnimTrack::constant(Transform2D::default());
    ring_group_tf.set_keyframe(
        0.0,
        Transform2D {
            rot_deg: 0.0,
            skew_x_deg: 0.0,
            skew_y_deg: 0.0,
            pivot_x: w * 0.5,
            pivot_y: h * 0.52,
            opacity: 0.0,
            ..Default::default()
        },
        Easing::EaseOutQuad,
    );
    ring_group_tf.set_keyframe(
        tf * 0.3,
        Transform2D {
            rot_deg: 24.0,
            skew_x_deg: 0.0,
            skew_y_deg: 0.0,
            pivot_x: w * 0.5,
            pivot_y: h * 0.52,
            opacity: 0.85,
            ..Default::default()
        },
        Easing::Linear,
    );
    ring_group_tf.set_keyframe(
        tf - 1.0,
        Transform2D {
            rot_deg: 90.0,
            skew_x_deg: 0.0,
            skew_y_deg: 0.0,
            pivot_x: w * 0.5,
            pivot_y: h * 0.52,
            opacity: 0.9,
            ..Default::default()
        },
        Easing::Linear,
    );

    let mut tracks = vec![
        // 1. 渐进挥毫水墨背景笔触
        Track {
            id: "ad_ink_swoosh".into(),
            name: "广告水墨飞白背景".into(),
            parent_id: None,
            z_index: 10,
            depth: -0.5,
            parallax_factor: 0.7,
            screen_space: false,
            blend_mode: BlendMode::Multiply,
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
        content: TrackKind::InkPhysics {
                canvas_w: width,
                canvas_h: height,
                seed: 202_688,
                paper_kind: "xuan_raw".into(),
                live_wet_bloom: true,
                bloom_substeps_per_frame: 1,
                advection_px_per_frame: [0.0, 0.0],
                strokes: vec![InkStrokeClip {
                    start_frame: 0,
                    draw_frames: 24,
                    points: vec![
                        [80.0 * sx, 250.0 * sy, 0.65],
                        [210.0 * sx, 165.0 * sy, 0.95],
                        [370.0 * sx, 195.0 * sy, 0.88],
                        [545.0 * sx, 118.0 * sy, 0.45],
                    ],
                    size_px: 48.0 * sx,
                    brush_name: "maobi-yanghao-wash".into(),
                    tip_rgb: [28, 38, 44],
                    belly_rgb: [64, 82, 92],
                    tip_ink: 0.65,
                    belly_ink: 0.35,
                    water: 0.88,
                    pigment_type: "hua_qing".into(),
                    evolve_steps: 2,
                    ..Default::default()
                }],
            },
        },
        // 2. 装饰金环元素组
        Track {
            id: "ad_ring_group".into(),
            name: "装饰金环组".into(),
            parent_id: None,
            z_index: 20,
            depth: -0.2,
            parallax_factor: 0.9,
            screen_space: false,
            blend_mode: BlendMode::SrcOver,
            exposure: ExposureMode::OnOnes,
            transform: ring_group_tf,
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
        content: TrackKind::Group,
        },
        Track {
            id: "ad_ring_visual".into(),
            name: "金色装饰环".into(),
            parent_id: Some("ad_ring_group".into()),
            z_index: 21,
            depth: -0.2,
            parallax_factor: 0.9,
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
        content: TrackKind::StaticShapes {
                canvas_w: width,
                canvas_h: height,
                shapes: vec![
                    VectorShape::Circle {
                        cx: w * 0.5,
                        cy: h * 0.52,
                        radius: 112.0 * sx,
                        fill: [0, 0, 0, 0],
                        stroke: Some([198, 158, 82, 190]),
                        stroke_width: 2.2 * sx,
                    },
                    VectorShape::Circle {
                        cx: w * 0.5 + 112.0 * sx,
                        cy: h * 0.52,
                        radius: 5.5 * sx,
                        fill: [212, 172, 92, 235],
                        stroke: None,
                        stroke_width: 0.0,
                    },
                ],
            },
        },
        // 3. 产品主体元素组
        Track {
            id: "product_hero_group".into(),
            name: "产品主体元素组".into(),
            parent_id: None,
            z_index: 40,
            depth: 0.0,
            parallax_factor: 1.0,
            screen_space: false,
            blend_mode: BlendMode::SrcOver,
            exposure: ExposureMode::OnOnes,
            transform: product_group_tf,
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
        content: TrackKind::Group,
        },
        // 3a. 瓶身与瓶盖（子元素）
        Track {
            id: "product_bottle".into(),
            name: "墨韵香氛瓶身".into(),
            parent_id: Some("product_hero_group".into()),
            z_index: 41,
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
        content: TrackKind::StaticShapes {
                canvas_w: width,
                canvas_h: height,
                shapes: vec![
                    // 瓶底投影
                    VectorShape::Ellipse {
                        cx: w * 0.5,
                        cy: 274.0 * sy,
                        rx: 46.0 * sx,
                        ry: 9.0 * sy,
                        rot_deg: 0.0,
                        fill: [30, 28, 24, 55],
                        stroke: None,
                        stroke_width: 0.0,
                    },
                    // 琉璃瓶身
                    VectorShape::Polygon {
                        points: vec![
                            [276.0 * sx, 146.0 * sy],
                            [364.0 * sx, 146.0 * sy],
                            [368.0 * sx, 266.0 * sy],
                            [272.0 * sx, 266.0 * sy],
                        ],
                        fill: [32, 42, 46, 242],
                        stroke: Some([198, 162, 92, 220]),
                        stroke_width: 2.0 * sx,
                    },
                    // 瓶肩与瓶盖
                    VectorShape::Polygon {
                        points: vec![
                            [302.0 * sx, 114.0 * sy],
                            [338.0 * sx, 114.0 * sy],
                            [340.0 * sx, 146.0 * sy],
                            [300.0 * sx, 146.0 * sy],
                        ],
                        fill: [188, 148, 76, 255],
                        stroke: None,
                        stroke_width: 0.0,
                    },
                    // 正面宣纸贴标
                    VectorShape::Polygon {
                        points: vec![
                            [292.0 * sx, 174.0 * sy],
                            [348.0 * sx, 174.0 * sy],
                            [348.0 * sx, 240.0 * sy],
                            [292.0 * sx, 240.0 * sy],
                        ],
                        fill: [246, 240, 226, 245],
                        stroke: Some([168, 46, 46, 200]),
                        stroke_width: 1.5 * sx,
                    },
                    // 贴标朱砂印章点缀
                    VectorShape::Circle {
                        cx: 320.0 * sx,
                        cy: 207.0 * sy,
                        radius: 10.0 * sx,
                        fill: [182, 42, 42, 235],
                        stroke: None,
                        stroke_width: 0.0,
                    },
                ],
            },
        },
    ];

    // 5. 商业广告背景散景光斑 + 金色星芒粒子
    tracks.push(Track {
        id: "ad_bokeh".to_owned(),
        name: "广告散景光斑".to_owned(),
        parent_id: None,
        z_index: 15,
        depth: -0.35,
        parallax_factor: 0.6,
        screen_space: false,
        blend_mode: BlendMode::Screen,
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
        content: TrackKind::Particles {
            canvas_w: width,
            canvas_h: height,
            particle_kind: ParticleKind::Bokeh,
            seed: 8848,
            count: 14,
            color: [248, 214, 140, 110],
            secondary_color: Some([120, 195, 255, 95]),
            min_size: 10.0,
            max_size: 28.0,
            speed_px_per_sec: 16.0,
            drift_x: 6.0,
            drift_y: -4.0,
            region: None,
                        sprite_path: None,
                        sprite_b64: None,
                        spin_deg_per_sec: 140.0,
                        gravity_y: 0.0,
                        turbulence_amp: 0.0,
                        turbulence_freq: 0.0,
        },
    });

    tracks.push(Track {
        id: "ad_sparkles".to_owned(),
        name: "星芒高光粒子".to_owned(),
        parent_id: None,
        z_index: 88,
        depth: 0.15,
        parallax_factor: 1.1,
        screen_space: false,
        blend_mode: BlendMode::Screen,
        exposure: ExposureMode::OnOnes,
        transform: AnimTrack::constant(Transform2D::default()),
        visible: true,
        in_frame: Some(8),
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
        content: TrackKind::Particles {
            canvas_w: width,
            canvas_h: height,
            particle_kind: ParticleKind::Sparkle,
            seed: 2048,
            count: 12,
            color: [255, 240, 195, 220],
            secondary_color: Some([255, 255, 255, 235]),
            min_size: 4.0,
            max_size: 11.0,
            speed_px_per_sec: 8.0,
            drift_x: 0.0,
            drift_y: -3.0,
            sprite_path: None,
            sprite_b64: None,
            spin_deg_per_sec: 140.0,
            gravity_y: 0.0,
            turbulence_amp: 0.0,
            turbulence_freq: 0.0,
            region: Some([60.0, 40.0, w - 120.0, h - 80.0]),
        },
    });

    // 6. 商业广告动态主标与副标（带柔和投影与外发光 + 羽化擦除揭幕）
    let mut headline_reveal = AnimTrack::constant(0.0f32);
    headline_reveal.set_keyframe(8.0, 0.0, Easing::EaseOutQuad);
    headline_reveal.set_keyframe(28.0, 1.0, Easing::Linear);
    tracks.push(Track {
        id: "ad_headline_text".to_owned(),
        name: "产品主标题文案".to_owned(),
        parent_id: None,
        z_index: 95,
        depth: 0.0,
        parallax_factor: 0.0,
        screen_space: false,
        blend_mode: BlendMode::SrcOver,
        exposure: ExposureMode::OnOnes,
        transform: AnimTrack::constant(Transform2D::default()),
        visible: true,
        in_frame: Some(8),
        out_frame: None,
        motion_path: None,
        reveal_mask: Some(crate::timeline::RevealMask {
            kind: crate::timeline::RevealKind::WipeRight,
            progress: headline_reveal,
            feather_px: 24.0,
            invert: false,
        }),
        effects: LayerEffects {
            drop_shadow: Some(DropShadow {
                dx: 0.0,
                dy: 2.0,
                blur_px: 4.0,
                color: [24, 28, 36, 85],
            }),
            glow: Some(OuterGlow {
                radius_px: 4.0,
                color: [212, 162, 76, 110],
                intensity: 0.75,
            }),
            blur_px: 0.0,
            light_sweep: None,
            reflection: None,
            boil_px: 0.0,
            boil_fps: 8.0,
            ..Default::default()
        },
        oscillate: None,
            matte_track_id: None,
            matte_inverted: false,
            matte_feather_px: 0.0,
            matte_mode: Default::default(),
            time_remap: None,
                    wind_warp: None,
        content: TrackKind::Text {
            canvas_w: width,
            canvas_h: height,
            text: "偃师 · 墨韵
INK & MOTION ENGINE"
                .to_owned(),
            x: 34.0,
            y: 28.0,
            font_size: 26.0,
            font_family: Some("sans".to_owned()),
            font_path: None,
            color: [26, 32, 42, 255],
            stroke_color: None,
            stroke_width: 0.0,
            align: TextAlign::Left,
            vertical: false,
            letter_spacing: 1.5,
            line_height: 1.32,
            typewriter: false,
            typewriter_start_frame: 8,
            max_width: None,
                stagger_mode: crate::text_and_fx::TextStaggerMode::None,
                stagger_start_frame: 0,
                stagger_delay_frames: 2.0,
                path_points: None,
                        fill_gradient: None,
                        gradient_angle_deg: 90.0,
                        outer_stroke_color: None,
                        outer_stroke_width: 0.0,
                        skew_x_deg: 0.0,
                typewriter_chars_per_sec: 16.0,
        },
    });

    AnimationProject {
        title: "产品广告动态视频实验".into(),
        width,
        height,
        fps,
        total_frames,
        background_rgba: [246, 242, 233, 255],
        paper_lock: PaperLockMode::ScreenSpace,
        paper_grain_strength: 0.14,
        camera,
        tracks,
        post_process: crate::timeline::PostProcess::default(),
            post_process_keyframes: Vec::new(),
        transitions: Vec::new(),
        markers: vec![TimelineMarker {
            frame: 0,
            label: "产品入场".into(),
            kind: "hero".into(),
        }],
        variables: Default::default(),
    }
}

/// 预设 3：卡通 2D 骨骼 + 矢量弹性形变 + 一拍二逐帧动画实验。
#[must_use]
pub fn cartoon_rig_bounce(
    width: u32,
    height: u32,
    fps: u32,
    total_frames: u32,
) -> AnimationProject {
    let w = width as f32;
    let h = height as f32;
    let sx = w / 640.0;
    let sy = h / 360.0;
    let tf = total_frames.max(24) as f32;

    let camera = Camera2D::centered(width, height);

    let mut hand_y = AnimTrack::constant(155.0 * sy);
    hand_y.set_keyframe(0.0, 175.0 * sy, Easing::EaseInOutQuad);
    hand_y.set_keyframe(tf * 0.5, 118.0 * sy, Easing::EaseInOutQuad);
    hand_y.set_keyframe(tf - 1.0, 175.0 * sy, Easing::Linear);

    let rig = Rig2D {
        bones: vec![
            BoneDef {
                id: "torso".into(),
                parent: None,
                local_x: 220.0 * sx,
                local_y: 260.0 * sy,
                length: 72.0 * sy,
                angle_deg: AnimTrack::constant(-90.0),
                spring: None,
                    ..Default::default()
            },
            BoneDef {
                id: "upper_arm".into(),
                parent: Some("torso".into()),
                local_x: 56.0 * sy,
                local_y: 10.0 * sx,
                length: 44.0 * sx,
                angle_deg: AnimTrack::constant(45.0),
                spring: None,
                    ..Default::default()
            },
            BoneDef {
                id: "forearm".into(),
                parent: Some("upper_arm".into()),
                local_x: 44.0 * sx,
                local_y: 0.0,
                length: 40.0 * sx,
                angle_deg: AnimTrack::constant(-30.0),
                spring: None,
                    ..Default::default()
            },
        ],
        ik_constraints: vec![TwoBoneIkConstraint {
            upper_bone_id: "upper_arm".into(),
            lower_bone_id: "forearm".into(),
            target_x: AnimTrack::constant(292.0 * sx),
            target_y: hand_y,
            bend_dir: 1.0,
            weight: AnimTrack::constant(1.0),
        }],
        fabrik_constraints: Vec::new(),
        foot_locks: Vec::new(),
        pose_library: std::collections::BTreeMap::new(),
        pose_layers: Vec::new(),
        attachments: vec![
            BoneAttachment {
                bone_id: "torso".into(),
                z_order: 1,
            z_order_track: None,
                visual: BoneAttachmentShape::Capsule {
                    radius_start: 22.0 * sx,
                    radius_end: 18.0 * sx,
                    color: [66, 133, 244, 255],
                },
            },
            BoneAttachment {
                bone_id: "torso".into(),
                z_order: 2,
            z_order_track: None,
                visual: BoneAttachmentShape::Circle {
                    offset_x: 92.0 * sy,
                    offset_y: 0.0,
                    radius: 26.0 * sx,
                    color: [255, 214, 170, 255],
                },
            },
            BoneAttachment {
                bone_id: "upper_arm".into(),
                z_order: 3,
            z_order_track: None,
                visual: BoneAttachmentShape::Capsule {
                    radius_start: 8.5 * sx,
                    radius_end: 7.5 * sx,
                    color: [244, 180, 0, 255],
                },
            },
            BoneAttachment {
                bone_id: "forearm".into(),
                z_order: 4,
            z_order_track: None,
                visual: BoneAttachmentShape::Capsule {
                    radius_start: 7.5 * sx,
                    radius_end: 6.5 * sx,
                    color: [255, 214, 170, 255],
                },
            },
        ],
    };

    let tracks = vec![
        Track {
            id: "cartoon_character".into(),
            name: "2-Bone IK 卡通角色".into(),
            parent_id: None,
            z_index: 20,
            depth: 0.0,
            parallax_factor: 1.0,
            screen_space: false,
            blend_mode: BlendMode::SrcOver,
            exposure: ExposureMode::OnTwos,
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
        content: TrackKind::Rigged {
                canvas_w: width,
                canvas_h: height,
                rig,
            },
        },
        Track {
            id: "squash_ball".into(),
            name: "矢量弹性形变球".into(),
            parent_id: None,
            z_index: 30,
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
        content: TrackKind::VectorMorph {
                canvas_w: width,
                canvas_h: height,
                closed: true,
                keyframes: vec![
                    MorphKeyframe {
                        frame: 0.0,
                        points: ellipse_points(430.0 * sx, 130.0 * sy, 28.0 * sx, 34.0 * sy, 20),
                        fill: [234, 67, 53, 255],
                        stroke: Some([40, 30, 30, 255]),
                        stroke_width: 3.0 * sx,
                    easing: crate::keyframe::Easing::Linear,
                },
                    MorphKeyframe {
                        frame: tf * 0.5,
                        points: ellipse_points(430.0 * sx, 268.0 * sy, 42.0 * sx, 18.0 * sy, 20),
                        fill: [251, 188, 5, 255],
                        stroke: Some([40, 30, 30, 255]),
                        stroke_width: 3.0 * sx,
                    easing: crate::keyframe::Easing::Linear,
                },
                    MorphKeyframe {
                        frame: tf - 1.0,
                        points: ellipse_points(430.0 * sx, 130.0 * sy, 28.0 * sx, 34.0 * sy, 20),
                        fill: [52, 168, 83, 255],
                        stroke: Some([40, 30, 30, 255]),
                        stroke_width: 3.0 * sx,
                    easing: crate::keyframe::Easing::Linear,
                },
                ],
            },
        },
    ];

    AnimationProject {
        title: "卡通骨骼与矢量形变实验".into(),
        width,
        height,
        fps,
        total_frames,
        background_rgba: [244, 248, 252, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera,
        tracks,
        post_process: crate::timeline::PostProcess::default(),
            post_process_keyframes: Vec::new(),
        markers: Vec::new(),
        transitions: Vec::new(),
        variables: Default::default(),
    }
}

fn ellipse_points(cx: f32, cy: f32, rx: f32, ry: f32, count: usize) -> Vec<[f32; 2]> {
    let n = count.max(8);
    (0..n)
        .map(|i| {
            let a = (i as f32 / n as f32) * std::f32::consts::TAU;
            [cx + rx * libm::cosf(a), cy + ry * libm::sinf(a)]
        })
        .collect()
}
