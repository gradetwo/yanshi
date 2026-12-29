//! 路线 1 实测：严格分部件拆层 + 钉脚 IK（FootLockConstraint）+ 骨骼表情切槽（SlotSprite）+ 脚底投影（CastShadow）。
//!
//! 展示与“整图橡皮泥扭曲”截然不同的专业 2D 拆件骨骼管线：
//! - 8 个独立透明手绘水彩部件（头×3表情、躯干裙摆、上臂、前臂、大腿、小腿鞋），严格独立 Z 序；
//! - `FootLockConstraint` 在支撑期将脚掌钉死在人行道路面，彻底消除滑步；
//! - `BoneAttachmentShape::SlotSprite` 挂在头骨上自然眨眼与微笑；
//! - `LayerEffects::cast_shadow` 生成真实落地投影，彻底告别“浮空贴纸感”。

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use yanshi_animation::{
    export_animation, AnimTrack, AnimationEngine, AnimationProject, BlendMode, BoneAttachment,
    BoneAttachmentShape, BoneDef, Camera2D, CastShadow, Easing, ExportFormat, ExportOptions,
    ExposureMode, FootLockConstraint, FootPlantSpan, Keyframe, LayerEffects, PaperLockMode,
    PostProcess, Rig2D, Track, TrackKind, Transform2D,
};

fn make_swing_track(
    total_frames: u32,
    period: f32,
    base: f32,
    amp: f32,
    phase: f32,
) -> AnimTrack<f32> {
    let mut kfs = Vec::new();
    for f in (0..=total_frames).step_by(2) {
        let ff = f as f32;
        let val = base + amp * (ff / period * std::f32::consts::TAU + phase).sin();
        kfs.push(Keyframe {
            frame: ff,
            value: val,
            easing: Easing::Linear,
        });
    }
    AnimTrack::from_keyframes(base, kfs)
}

fn build_layered_girl_rig(parts_dir: &str, total_frames: u32) -> Rig2D {
    let s = 0.34f32;
    let start_x = 140.0f32;
    let speed_px_per_f = 4.4f32; // 144帧前进 ~634px
    let hip_base_y = 338.0f32;
    let ground_y = 480.0f32;
    let stride_period = 32.0f32; // 16帧迈一步（极自然的吉卜力散步节拍）

    // 根骨骼水平匀速前进 + 双倍频自然重心起伏（迈步最高、支撑最低）
    let mut hip_ox_kfs = Vec::new();
    let mut hip_oy_kfs = Vec::new();
    for f in (0..=total_frames).step_by(2) {
        let ff = f as f32;
        hip_ox_kfs.push(Keyframe {
            frame: ff,
            value: ff * speed_px_per_f,
            easing: Easing::Linear,
        });
        // 每半步（16帧）起伏一次
        let bob = -7.0 * (ff / (stride_period * 0.5) * std::f32::consts::TAU).sin().abs();
        hip_oy_kfs.push(Keyframe {
            frame: ff,
            value: bob,
            easing: Easing::Linear,
        });
    }

    // 脚底钉脚区间：支撑期精确锁定到当前落脚点路面坐标，零滑步！
    let mut far_plants = Vec::new();
    let mut near_plants = Vec::new();
    let mut step_idx = 0;
    loop {
        let sf = step_idx as f32 * stride_period;
        if sf > total_frames as f32 {
            break;
        }
        // 远侧腿：前半周期 [sf, sf+14] 落地支撑
        let far_mid_f = sf + 7.0;
        far_plants.push(FootPlantSpan {
            start_frame: sf,
            end_frame: sf + 14.0,
            lock_x: start_x + far_mid_f * speed_px_per_f + 4.0,
            ground_y,
            blend_frames: 2.5,
        });
        // 近侧腿：后半周期 [sf+16, sf+30] 落地支撑
        let near_sf = sf + 16.0;
        let near_mid_f = near_sf + 7.0;
        near_plants.push(FootPlantSpan {
            start_frame: near_sf,
            end_frame: near_sf + 14.0,
            lock_x: start_x + near_mid_f * speed_px_per_f + 4.0,
            ground_y,
            blend_frames: 2.5,
        });
        step_idx += 1;
    }

    let bones = vec![
        // 根骨：胯部/躯干
        BoneDef {
            id: "hip".into(),
            parent: None,
            local_x: start_x,
            local_y: hip_base_y,
            length: 100.0,
            angle_deg: make_swing_track(total_frames, stride_period * 0.5, 3.0, 2.2, 0.0),
            rest_angle_deg: Some(0.0),
            offset_x: Some(AnimTrack::from_keyframes(0.0, hip_ox_kfs)),
            offset_y: Some(AnimTrack::from_keyframes(0.0, hip_oy_kfs)),
            ..Default::default()
        },
        // 头部（微微随步态点头）
        BoneDef {
            id: "head".into(),
            parent: Some("hip".into()),
            local_x: -2.0,
            local_y: -98.0,
            length: 60.0,
            angle_deg: make_swing_track(total_frames, stride_period * 0.5, 0.0, 3.2, 1.2),
            rest_angle_deg: Some(0.0),
            ..Default::default()
        },
        // 远侧手臂（与近侧腿同相自然摆臂）
        BoneDef {
            id: "far_upper_arm".into(),
            parent: Some("hip".into()),
            local_x: 4.0,
            local_y: -78.0,
            length: 56.0,
            angle_deg: make_swing_track(total_frames, stride_period, 92.0, 22.0, std::f32::consts::PI),
            rest_angle_deg: Some(90.0),
            ..Default::default()
        },
        BoneDef {
            id: "far_forearm".into(),
            parent: Some("far_upper_arm".into()),
            local_x: 56.0,
            local_y: 0.0,
            length: 62.0,
            angle_deg: make_swing_track(total_frames, stride_period, -16.0, 12.0, std::f32::consts::PI - 0.6),
            rest_angle_deg: Some(0.0),
            ..Default::default()
        },
        // 近侧手臂（与远侧腿同相自然摆臂）
        BoneDef {
            id: "near_upper_arm".into(),
            parent: Some("hip".into()),
            local_x: -7.0,
            local_y: -76.0,
            length: 56.0,
            angle_deg: make_swing_track(total_frames, stride_period, 92.0, 24.0, 0.0),
            rest_angle_deg: Some(90.0),
            ..Default::default()
        },
        BoneDef {
            id: "near_forearm".into(),
            parent: Some("near_upper_arm".into()),
            local_x: 56.0,
            local_y: 0.0,
            length: 62.0,
            angle_deg: make_swing_track(total_frames, stride_period, -18.0, 14.0, -0.6),
            rest_angle_deg: Some(0.0),
            ..Default::default()
        },
        // 远侧腿（摆动期自然抬腿，支撑期由 FootLockConstraint 钉死地面）
        BoneDef {
            id: "far_thigh".into(),
            parent: Some("hip".into()),
            local_x: 4.0,
            local_y: 4.0,
            length: 66.0,
            angle_deg: make_swing_track(total_frames, stride_period, 88.0, 26.0, 0.0),
            rest_angle_deg: Some(90.0),
            ..Default::default()
        },
        BoneDef {
            id: "far_shin".into(),
            parent: Some("far_thigh".into()),
            local_x: 66.0,
            local_y: 0.0,
            length: 84.0,
            angle_deg: make_swing_track(total_frames, stride_period, 18.0, 16.0, -1.1),
            rest_angle_deg: Some(0.0),
            ..Default::default()
        },
        // 近侧腿
        BoneDef {
            id: "near_thigh".into(),
            parent: Some("hip".into()),
            local_x: -3.0,
            local_y: 4.0,
            length: 66.0,
            angle_deg: make_swing_track(total_frames, stride_period, 88.0, 26.0, std::f32::consts::PI),
            rest_angle_deg: Some(90.0),
            ..Default::default()
        },
        BoneDef {
            id: "near_shin".into(),
            parent: Some("near_thigh".into()),
            local_x: 66.0,
            local_y: 0.0,
            length: 84.0,
            angle_deg: make_swing_track(total_frames, stride_period, 18.0, 16.0, std::f32::consts::PI - 1.1),
            rest_angle_deg: Some(0.0),
            ..Default::default()
        },
    ];

    let mut head_slots = BTreeMap::new();
    head_slots.insert("open".into(), format!("{parts_dir}/head_open.png"));
    head_slots.insert("blink".into(), format!("{parts_dir}/head_blink.png"));
    head_slots.insert("smile".into(), format!("{parts_dir}/head_smile.png"));

    let head_cues = vec![
        (0.0, "open".into()),
        (34.0, "blink".into()),
        (38.0, "open".into()),
        (74.0, "blink".into()),
        (78.0, "smile".into()),
        (114.0, "blink".into()),
        (118.0, "smile".into()),
    ];

    let limb_sprite = |path: String, ax: f32, ay: f32| BoneAttachmentShape::Sprite {
        file_path: Some(path),
        rgba_b64: None,
        width: 0,
        height: 0,
        offset_x: 0.0,
        offset_y: 0.0,
        scale_x: s,
        scale_y: s,
        anchor_x: ax,
        anchor_y: ay,
        rot_offset_deg: -90.0,
    };

    let attachments = vec![
        // 严格分层 Z 序：远侧臂(-5/-4) -> 远侧腿(-3/-2) -> 躯干裙摆(0) -> 头部表情槽(2) -> 近侧腿(3/4) -> 近侧臂(5/6)
        BoneAttachment {
            bone_id: "far_forearm".into(),
            z_order: -5,
            z_order_track: None,
            visual: limb_sprite(format!("{parts_dir}/forearm.png"), 0.45, 0.10),
        },
        BoneAttachment {
            bone_id: "far_upper_arm".into(),
            z_order: -4,
            z_order_track: None,
            visual: limb_sprite(format!("{parts_dir}/upper_arm.png"), 0.50, 0.12),
        },
        BoneAttachment {
            bone_id: "far_shin".into(),
            z_order: -3,
            z_order_track: None,
            visual: limb_sprite(format!("{parts_dir}/lower_leg.png"), 0.34, 0.08),
        },
        BoneAttachment {
            bone_id: "far_thigh".into(),
            z_order: -2,
            z_order_track: None,
            visual: limb_sprite(format!("{parts_dir}/upper_leg.png"), 0.52, 0.10),
        },
        BoneAttachment {
            bone_id: "hip".into(),
            z_order: 5,
            z_order_track: None,
            visual: BoneAttachmentShape::Sprite {
                file_path: Some(format!("{parts_dir}/torso.png")),
                rgba_b64: None,
                width: 0,
                height: 0,
                offset_x: 0.0,
                offset_y: 0.0,
                scale_x: s,
                scale_y: s,
                anchor_x: 0.50,
                anchor_y: 0.78,
                rot_offset_deg: 0.0,
            },
        },
        BoneAttachment {
            bone_id: "head".into(),
            z_order: 6,
            z_order_track: None,
            visual: BoneAttachmentShape::SlotSprite {
                slots: head_slots,
                cues: head_cues,
                default_slot: Some("open".into()),
                offset_x: 0.0,
                offset_y: 0.0,
                scale_x: s,
                scale_y: s,
                anchor_x: 0.48,
                anchor_y: 0.90,
                rot_offset_deg: 0.0,
            },
        },
        BoneAttachment {
            bone_id: "near_shin".into(),
            z_order: 3,
            z_order_track: None,
            visual: limb_sprite(format!("{parts_dir}/lower_leg.png"), 0.34, 0.08),
        },
        BoneAttachment {
            bone_id: "near_thigh".into(),
            z_order: 4,
            z_order_track: None,
            visual: limb_sprite(format!("{parts_dir}/upper_leg.png"), 0.52, 0.10),
        },
        BoneAttachment {
            bone_id: "near_forearm".into(),
            z_order: 7,
            z_order_track: None,
            visual: limb_sprite(format!("{parts_dir}/forearm.png"), 0.45, 0.10),
        },
        BoneAttachment {
            bone_id: "near_upper_arm".into(),
            z_order: 8,
            z_order_track: None,
            visual: limb_sprite(format!("{parts_dir}/upper_arm.png"), 0.50, 0.12),
        },
    ];

    Rig2D {
        bones,
        ik_constraints: Vec::new(),
        fabrik_constraints: Vec::new(),
        foot_locks: vec![
            FootLockConstraint {
                upper_bone_id: "far_thigh".into(),
                lower_bone_id: "far_shin".into(),
                foot_bone_id: None,
                ground_world_angle_deg: 0.0,
                toe_roll_deg: 22.0,
                bend_dir: 1.0,
                plants: far_plants,
            },
            FootLockConstraint {
                upper_bone_id: "near_thigh".into(),
                lower_bone_id: "near_shin".into(),
                foot_bone_id: None,
                ground_world_angle_deg: 0.0,
                toe_roll_deg: 22.0,
                bend_dir: 1.0,
                plants: near_plants,
            },
        ],
        attachments,
        ..Default::default()
    }
}

fn main() {
    let w = 960u32;
    let h = 540u32;
    let fps = 24u32;
    let total_frames = 144u32; // 6.0s
    let parts_dir = "/tmp/route1_parts";

    let bg_track = Track {
        id: "bg".into(),
        name: "极简吉卜力午后街道背景".into(),
        parent_id: None,
        z_index: 0,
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
        content: TrackKind::BitmapRgba {
            source_layer_id: None,
            file_path: Some(format!("{parts_dir}/bg_lane.png")),
            rgba_b64: String::new(),
            width: w,
            height: h,
        },
    };

    let mut girl_fx = LayerEffects::default();
    girl_fx.cast_shadow = Some(CastShadow {
        skew_x: -0.35,
        scale_y: 0.20,
        offset_y: 0.0,
        opacity: 0.28,
        blur_px: 5.0,
        color: [42, 36, 30, 255],
    });

    let girl_track = Track {
        id: "girl_rig".into(),
        name: "拆件骨骼少女（钉脚IK+表情槽+落地影）".into(),
        parent_id: None,
        z_index: 20,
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
        effects: girl_fx,
        oscillate: None,
        matte_track_id: None,
        matte_inverted: false,
        matte_feather_px: 0.0,
        matte_mode: Default::default(),
        time_remap: None,
        wind_warp: None,
        content: TrackKind::Rigged {
            canvas_w: w,
            canvas_h: h,
            rig: build_layered_girl_rig(parts_dir, total_frames),
        },
    };

    let mut cam = Camera2D::centered(w, h);
    cam.zoom = AnimTrack::from_keyframes(
        1.04,
        vec![
            Keyframe { frame: 0.0, value: 1.04, easing: Easing::EaseInOutQuad },
            Keyframe { frame: 143.0, value: 1.08, easing: Easing::Linear },
        ],
    );

    let proj = AnimationProject {
        title: "route1_layered_rig".into(),
        width: w,
        height: h,
        fps,
        total_frames,
        background_rgba: [242, 236, 224, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: cam,
        tracks: vec![bg_track, girl_track],
        markers: Vec::new(),
        post_process: PostProcess {
            vignette_strength: 0.10,
            bloom_strength: 0.05,
            bloom_threshold: 0.85,
            ..Default::default()
        },
        post_process_keyframes: Vec::new(),
        transitions: Vec::new(),
        variables: HashMap::new(),
    };

    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).expect("create out dir");

    let mut engine = AnimationEngine::new(proj);
    let mp4_path = out_dir.join("route1_layered_rig_6s.mp4");
    let report = export_animation(
        &mut engine,
        &mp4_path,
        ExportOptions {
            format: ExportFormat::Mp4H264,
            crf: 19,
            ..Default::default()
        },
    )
    .expect("export route1 mp4");
    println!(
        "Route 1 exported: {} ({} frames, {}x{} @ {}fps)",
        mp4_path.display(),
        report.frames_rendered,
        report.output_width,
        report.output_height,
        report.fps
    );
}
