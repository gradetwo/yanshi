//! Showcase V4: 综合演示弹簧链柔体丝带（SpringBone + SkinnedRibbon）、
//! 动态追踪点光源轮廓光（RimLight follow_point_light）、地面斜投影（CastShadow）、
//! 闭合轮廓无扭结 Match Cut 形变（VectorMorph）、可变笔压手绘描边（TaperedStroke + Trim Paths）、
//! 软羽化遮罩（matte_feather_px）、景深字幕豁免（DoF Subtitle Exemption）与事件驱动智能联系表。

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use yanshi_animation::{
    export_animation, AnimTrack, AnimationEngine, AnimationProject, BlendMode, BoneAttachment,
    BoneAttachmentShape, BoneDef, Camera2D, CastShadow, Easing, ExportFormat, ExportOptions,
    ExposureMode, GradientKind, GradientStop, LayerEffects, MorphKeyframe, PaperLockMode,
    ParticleKind, PostProcess, Rig2D, RimLight, SpringBoneConfig, TextAlign, TextStaggerMode,
    TimelineMarker, Track, TrackColorAdjust, TrackKind, Transform2D, VectorShape,
};

fn base_track(id: &str, name: &str, z_index: i32, content: TrackKind) -> Track {
    Track {
        id: id.to_owned(),
        name: name.to_owned(),
        parent_id: None,
        z_index,
        depth: 0.0,
        parallax_factor: 1.0,
        visible: true,
        blend_mode: BlendMode::SrcOver,
        exposure: ExposureMode::OnOnes,
        transform: AnimTrack::constant(Transform2D::default()),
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

fn regular_polygon(cx: f32, cy: f32, r: f32, sides: usize, rot_offset: f32) -> Vec<[f32; 2]> {
    (0..sides)
        .map(|i| {
            let a = (i as f32) * std::f32::consts::TAU / (sides as f32) + rot_offset;
            [cx + a.cos() * r, cy + a.sin() * r]
        })
        .collect()
}

fn star_polygon(cx: f32, cy: f32, r_outer: f32, r_inner: f32, points: usize) -> Vec<[f32; 2]> {
    (0..(points * 2))
        .map(|i| {
            let a = (i as f32) * std::f32::consts::TAU / ((points * 2) as f32)
                - std::f32::consts::FRAC_PI_2;
            let r = if i % 2 == 0 { r_outer } else { r_inner };
            [cx + a.cos() * r, cy + a.sin() * r]
        })
        .collect()
}

fn main() {
    let w = 1280u32;
    let h = 720u32;
    let wf = w as f32;
    let hf = h as f32;
    let fps = 24u32;
    let total_frames = 96u32;

    let mut tracks = Vec::new();

    // 1. 静态多层次暗房底景（触发 flattened_base 底层预合并优化，每帧 memcpy 零重算）
    tracks.push(base_track(
        "bg_grad",
        "Darkroom Backdrop",
        0,
        TrackKind::Gradient {
            canvas_w: w,
            canvas_h: h,
            gradient_kind: GradientKind::Radial,
            angle_deg: 0.0,
            center_x: 0.5,
            center_y: 0.44,
            radius: 0.85,
            stops: vec![
                GradientStop { pos: 0.0, color: [34, 28, 36, 255] },
                GradientStop { pos: 0.58, color: [16, 17, 24, 255] },
                GradientStop { pos: 1.0, color: [8, 9, 14, 255] },
            ],
        },
    ));

    // 静态木质地平线与中式窗格剪影（同样并入 flattened_base）
    tracks.push(base_track(
        "bg_floor_arch",
        "Static Floor & Lattice",
        2,
        TrackKind::StaticShapes {
            canvas_w: w,
            canvas_h: h,
            shapes: vec![
                VectorShape::RoundedRect {
                    x: 0.0,
                    y: hf * 0.74,
                    w: wf,
                    h: hf * 0.28,
                    rx: 0.0,
                    fill: [20, 18, 22, 255],
                    stroke: Some([62, 52, 46, 255]),
                    stroke_width: 2.0,
                },
                VectorShape::Ring {
                    cx: wf * 0.50,
                    cy: hf * 0.44,
                    radius: hf * 0.34,
                    thickness: 4.0,
                    start_deg: 0.0,
                    end_deg: 360.0,
                    fill: [58, 48, 42, 130],
                },
            ],
        },
    ));

    // 2. 软羽化遮罩揭示的月华流光窗（matte_feather_px = 18.0）
    let mut moon_mask = base_track(
        "moon_mask",
        "Feathered Window Matte",
        4,
        TrackKind::StaticShapes {
            canvas_w: w,
            canvas_h: h,
            shapes: vec![VectorShape::Circle {
                cx: wf * 0.50,
                cy: hf * 0.44,
                radius: hf * 0.28,
                fill: [255, 255, 255, 255],
                stroke: None,
                stroke_width: 0.0,
            }],
        },
    );
    moon_mask.visible = false;
    tracks.push(moon_mask);

    let mut moon_glow = base_track(
        "moon_window_fill",
        "Soft Feathered Moon Glow",
        6,
        TrackKind::Gradient {
            canvas_w: w,
            canvas_h: h,
            gradient_kind: GradientKind::LinearOklch,
            angle_deg: 135.0,
            center_x: 0.5,
            center_y: 0.5,
            radius: 0.7,
            stops: vec![
                GradientStop { pos: 0.0, color: [52, 66, 98, 170] },
                GradientStop { pos: 0.5, color: [88, 62, 82, 145] },
                GradientStop { pos: 1.0, color: [30, 32, 48, 160] },
            ],
        },
    );
    moon_glow.matte_track_id = Some("moon_mask".to_owned());
    moon_glow.matte_feather_px = 18.0;
    moon_glow.depth = -2.2; // 轻度景深虚化背景月窗
    tracks.push(moon_glow);

    // 3. 游走烛火点光源（从左侧弧线扫到右侧，实时驱动角色轮廓光翻面）
    let mut light_int = AnimTrack::constant(1.1);
    light_int.set_keyframe(0.0, 0.95, Easing::EaseInOutQuad);
    light_int.set_keyframe(48.0, 1.38, Easing::EaseInOutCubic);
    light_int.set_keyframe(95.0, 1.05, Easing::EaseInOutQuad);
    let mut candle_light = base_track(
        "sweeping_candle",
        "Sweeping Candle PointLight",
        10,
        TrackKind::PointLight {
            canvas_w: w,
            canvas_h: h,
            x: wf * 0.50,
            y: hf * 0.50,
            radius: hf * 0.46,
            color: [255, 184, 92, 255],
            intensity: 1.15,
            intensity_keyframes: Some(light_int),
            flicker_hz: 6.0,
            flicker_amp: 0.14,
            falloff_power: 1.85,
            seed: 42,
        },
    );
    candle_light.blend_mode = BlendMode::Screen;
    candle_light.transform.set_keyframe(0.0, Transform2D { tx: -wf * 0.28, ty: -hf * 0.08, ..Default::default() }, Easing::EaseInOutCubic);
    candle_light.transform.set_keyframe(48.0, Transform2D { tx: wf * 0.28, ty: -hf * 0.14, ..Default::default() }, Easing::EaseInOutCubic);
    candle_light.transform.set_keyframe(95.0, Transform2D { tx: -wf * 0.24, ty: -hf * 0.04, ..Default::default() }, Easing::EaseInOutCubic);
    tracks.push(candle_light);

    // 4. 弹簧链柔体骨骼角色（头部 + 躯干 + 3 节弹簧物理飘带 SkinnedRibbon）
    // 同时叠加：RimLight (follow_point_light=true) + CastShadow + TrackColorAdjust
    let mut torso_rot = AnimTrack::constant(-6.0);
    torso_rot.set_keyframe(0.0, -8.0, Easing::EaseInOutQuad);
    torso_rot.set_keyframe(32.0, 12.0, Easing::EaseInOutCubic);
    torso_rot.set_keyframe(64.0, -10.0, Easing::EaseInOutCubic);
    torso_rot.set_keyframe(95.0, -4.0, Easing::EaseInOutQuad);

    let rig = Rig2D {
        bones: vec![
            BoneDef {
                id: "shoulder".into(),
                parent: None,
                local_x: wf * 0.48,
                local_y: hf * 0.44,
                length: wf * 0.06,
                angle_deg: torso_rot,
                spring: None,
                    ..Default::default()
            },
            BoneDef {
                id: "ribbon_1".into(),
                parent: Some("shoulder".into()),
                local_x: wf * 0.06,
                local_y: 0.0,
                length: wf * 0.09,
                angle_deg: AnimTrack::constant(6.0),
                spring: Some(SpringBoneConfig {
                    stiffness: 36.0,
                    damping: 5.2,
                    gravity_y: 9.0,
                    wind_x: 11.0,
                    wind_hz: 1.9,
                    max_angle_deg: 50.0,
                    seed: 101,
                }),
                ..Default::default()
            },
            BoneDef {
                id: "ribbon_2".into(),
                parent: Some("ribbon_1".into()),
                local_x: wf * 0.09,
                local_y: 0.0,
                length: wf * 0.095,
                angle_deg: AnimTrack::constant(8.0),
                spring: Some(SpringBoneConfig {
                    stiffness: 28.0,
                    damping: 4.4,
                    gravity_y: 11.0,
                    wind_x: 16.0,
                    wind_hz: 2.3,
                    max_angle_deg: 60.0,
                    seed: 202,
                }),
                ..Default::default()
            },
            BoneDef {
                id: "ribbon_3".into(),
                parent: Some("ribbon_2".into()),
                local_x: wf * 0.095,
                local_y: 0.0,
                length: wf * 0.09,
                angle_deg: AnimTrack::constant(6.0),
                spring: Some(SpringBoneConfig {
                    stiffness: 22.0,
                    damping: 3.6,
                    gravity_y: 12.0,
                    wind_x: 20.0,
                    wind_hz: 2.7,
                    max_angle_deg: 68.0,
                    seed: 303,
                }),
                ..Default::default()
            },
        ],
        ik_constraints: Vec::new(),
        fabrik_constraints: Vec::new(),
        foot_locks: Vec::new(),
        pose_library: std::collections::BTreeMap::new(),
        pose_layers: Vec::new(),
        attachments: vec![
            // 多骨骼平滑蒙皮朱红飘带
            BoneAttachment {
                bone_id: "shoulder".into(),
                z_order: 2,
            z_order_track: None,
                visual: BoneAttachmentShape::SkinnedRibbon {
                    bone_ids: vec![
                        "shoulder".into(),
                        "ribbon_1".into(),
                        "ribbon_2".into(),
                        "ribbon_3".into(),
                    ],
                    width_start: 42.0,
                    width_end: 10.0,
                    color: [212, 48, 46, 255],
                    stroke: Some([96, 18, 22, 255]),
                    stroke_width: 2.5,
                },
            },
            // 人物剪影躯干与头部
            BoneAttachment {
                bone_id: "shoulder".into(),
                z_order: 3,
            z_order_track: None,
                visual: BoneAttachmentShape::Polygon {
                    points: vec![
                        [-36.0, 0.0],
                        [24.0, 4.0],
                        [52.0, 175.0],
                        [-62.0, 175.0],
                    ],
                    fill: [30, 34, 46, 255],
                    stroke: Some([16, 18, 26, 255]),
                    stroke_width: 2.0,
                },
            },
            BoneAttachment {
                bone_id: "shoulder".into(),
                z_order: 4,
            z_order_track: None,
                visual: BoneAttachmentShape::Circle {
                    offset_x: -6.0,
                    offset_y: -48.0,
                    radius: 38.0,
                    color: [34, 38, 52, 255],
                },
            },
        ],
    };
    let mut rig_track = base_track(
        "spring_hero",
        "Spring Ribbon Hero with Tracking RimLight",
        20,
        TrackKind::Rigged {
            canvas_w: w,
            canvas_h: h,
            rig,
        },
    );
    rig_track.effects.rim_light = Some(RimLight {
        angle_deg: 180.0,
        follow_point_light: true,
        color: [255, 224, 148, 255],
        width_px: 8.5,
        intensity: 1.35,
    });
    rig_track.effects.cast_shadow = Some(CastShadow {
        skew_x: 0.48,
        scale_y: 0.25,
        offset_y: 0.0,
        opacity: 0.52,
        blur_px: 6.0,
        color: [6, 8, 12, 255],
    });
    rig_track.effects.color_adjust = Some(TrackColorAdjust {
        brightness: 0.02,
        contrast: 1.08,
        saturation: 1.12,
        hue_shift_deg: 0.0,
    });
    tracks.push(rig_track);

    // 5. 闭合轮廓 Match Cut VectorMorph（圆月 -> 五芒星 -> 六边令牌，零扭结自动对齐）
    let morph_cx = wf * 0.20;
    let morph_cy = hf * 0.36;
    let circle_pts = regular_polygon(morph_cx, morph_cy, 58.0, 28, 0.0);
    let star_pts = star_polygon(morph_cx, morph_cy, 68.0, 28.0, 5);
    let hex_pts = regular_polygon(morph_cx, morph_cy, 60.0, 6, std::f32::consts::FRAC_PI_6);
    let mut morph_track = base_track(
        "match_cut_seal",
        "Match Cut Closed VectorMorph",
        24,
        TrackKind::VectorMorph {
            canvas_w: w,
            canvas_h: h,
            closed: true,
            keyframes: vec![
                MorphKeyframe {
                    frame: 0.0,
                    points: circle_pts.clone(),
                    fill: [242, 198, 104, 235],
                    stroke: Some([255, 244, 210, 255]),
                    stroke_width: 3.0,
                easing: yanshi_animation::Easing::Linear,
                },
                MorphKeyframe {
                    frame: 36.0,
                    points: star_pts,
                    fill: [232, 86, 68, 240],
                    stroke: Some([255, 224, 176, 255]),
                    stroke_width: 3.0,
                easing: yanshi_animation::Easing::Linear,
                },
                MorphKeyframe {
                    frame: 72.0,
                    points: hex_pts,
                    fill: [92, 196, 214, 235],
                    stroke: Some([220, 248, 255, 255]),
                    stroke_width: 3.0,
                easing: yanshi_animation::Easing::Linear,
                },
                MorphKeyframe {
                    frame: 95.0,
                    points: circle_pts,
                    fill: [242, 198, 104, 235],
                    stroke: Some([255, 244, 210, 255]),
                    stroke_width: 3.0,
                easing: yanshi_animation::Easing::Linear,
                },
            ],
        },
    );
    morph_track.effects.rim_light = Some(RimLight {
        angle_deg: -45.0,
        follow_point_light: true,
        color: [255, 236, 180, 255],
        width_px: 5.0,
        intensity: 0.9,
    });
    tracks.push(morph_track);

    // 6. 可变笔压手绘描边（TaperedStroke + Trim Paths 实时运笔）
    let mut brush_arc = base_track(
        "tapered_calligraphy",
        "TaperedStroke Calligraphy Arc",
        28,
        TrackKind::StaticShapes {
            canvas_w: w,
            canvas_h: h,
            shapes: vec![
                VectorShape::TaperedStroke {
                    points: vec![
                        [wf * 0.14, hf * 0.68],
                        [wf * 0.28, hf * 0.62],
                        [wf * 0.44, hf * 0.67],
                        [wf * 0.62, hf * 0.64],
                        [wf * 0.78, hf * 0.69],
                        [wf * 0.88, hf * 0.63],
                    ],
                    widths: vec![3.0, 14.0, 7.0, 16.0, 9.0, 3.0],
                    color: [244, 212, 142, 220],
                    closed: false,
                    taper_start: 0.22,
                    taper_end: 0.25,
                    roughness: 0.30,
                    seed: 17,
                },
            ],
        },
    );
    brush_arc.effects.trim_start_frame = Some(4.0);
    brush_arc.effects.trim_end_frame = Some(42.0);
    tracks.push(brush_arc);

    // 7. 漂浮金尘微粒（景深微虚化）
    let mut dust = base_track(
        "golden_dust",
        "Floating Embers",
        32,
        TrackKind::Particles {
            canvas_w: w,
            canvas_h: h,
            particle_kind: ParticleKind::Bokeh,
            count: 32,
            seed: 55,
            color: [255, 210, 130, 130],
            secondary_color: Some([240, 140, 90, 95]),
            min_size: 2.5,
            max_size: 7.0,
            speed_px_per_sec: 28.0,
            drift_x: 18.0,
            drift_y: -22.0,
            region: None,
            sprite_path: None,
            sprite_b64: None,
            spin_deg_per_sec: 0.0,
            gravity_y: 0.0,
            turbulence_amp: 0.0,
            turbulence_freq: 0.0,
        },
    );
    dust.depth = 1.6;
    tracks.push(dust);

    // 8. 顶标标题
    tracks.push(base_track(
        "title_text",
        "Header Title",
        40,
        TrackKind::Text {
            canvas_w: w,
            canvas_h: h,
            text: "SPRING RIBBON · TRACKING RIMLIGHT · MATCH CUT".into(),
            x: wf * 0.50,
            y: hf * 0.11,
            font_size: 24.0,
            font_family: Some("sans".into()),
            font_path: None,
            color: [242, 226, 192, 235],
            stroke_color: None,
            stroke_width: 0.0,
            align: TextAlign::Center,
            vertical: false,
            letter_spacing: 4.0,
            line_height: 1.2,
            typewriter: false,
            typewriter_start_frame: 0,
            typewriter_chars_per_sec: 16.0,
            max_width: None,
            stagger_mode: TextStaggerMode::None,
            stagger_start_frame: 0,
            stagger_delay_frames: 1.5,
            path_points: None,
            fill_gradient: None,
            gradient_angle_deg: 90.0,
            outer_stroke_color: None,
            outer_stroke_width: 0.0,
            skew_x_deg: 0.0,
        },
    ));

    // 9. 双语字幕（挂在非焦平面 depth=3.0 上，验证景深字幕豁免保持绝对锐利！）
    let mut subtitle = base_track(
        "bilingual_sub",
        "DoF-Exempt Bilingual Subtitle",
        50,
        TrackKind::Subtitle {
            canvas_w: w,
            canvas_h: h,
            srt_path: None,
            srt_content: Some(
                "1\n00:00:00,000 --> 00:00:02,000\n弹簧柔体飘带 · 动态追踪点光源轮廓光\nSpring Ribbon Physics & Auto-Tracking RimLight\n\n\
                 2\n00:00:02,000 --> 00:00:04,000\n闭合 Match Cut 无扭结形变 · 字幕自动豁免景深模糊\nClosed-Loop Match Cut Morph & DoF-Exempt Subtitles\n"
                    .to_owned(),
            ),
            font_size: 24.0,
            secondary_font_size: 16.0,
            font_family: Some("Noto Sans CJK SC".to_owned()),
            font_path: None,
            color: [255, 248, 234, 255],
            secondary_color: [216, 206, 188, 235],
            stroke_color: Some([12, 14, 18, 230]),
            stroke_width: 3.0,
            bg_box_color: Some([10, 12, 18, 130]),
            bottom_margin_px: 58.0,
            line_spacing: 6.0,
        },
    );
    subtitle.depth = 3.0;
    tracks.push(subtitle);

    let mut cam = Camera2D::centered(w, h);
    cam.focus_depth = AnimTrack::constant(0.0);
    cam.dof_strength = AnimTrack::constant(1.4);

    let project = AnimationProject {
        title: "Yanshi Advanced V4 Showcase".into(),
        width: w,
        height: h,
        fps,
        total_frames,
        background_rgba: [10, 11, 16, 255],
        paper_lock: PaperLockMode::ScreenSpace,
        paper_grain_strength: 0.14,
        camera: cam,
        post_process: PostProcess {
            vignette_strength: 0.34,
            grain_strength: 0.06,
            contrast: 1.06,
            letterbox_ratio: 2.35,
            ..Default::default()
        },
        tracks,
        post_process_keyframes: Vec::new(),
        markers: vec![
            TimelineMarker { kind: "beat".into(), frame: 0, label: "Left Candle".into() },
            TimelineMarker { kind: "beat".into(), frame: 36, label: "Star Morph".into() },
            TimelineMarker { kind: "beat".into(), frame: 48, label: "Right Rim Flip".into() },
            TimelineMarker { kind: "beat".into(), frame: 72, label: "Hex Morph".into() },
        ],
        transitions: Vec::new(),
        variables: HashMap::new(),
    };

    let out_dir = PathBuf::from("/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output");
    std::fs::create_dir_all(&out_dir).expect("create output dir");
    let mp4_path = out_dir.join("demo_v4_rig_rim_morph_tapered.mp4");
    let sheet_path = out_dir.join("demo_v4_sheet.png");

    let mut engine = AnimationEngine::new(project);
    let t0 = Instant::now();
    let report = export_animation(
        &mut engine,
        &mp4_path,
        ExportOptions {
            format: ExportFormat::Mp4H264,
            crf: 18,
            ..Default::default()
        },
    )
    .expect("export demo_v4 mp4");
    let file_size = std::fs::metadata(&mp4_path).map(|m| m.len()).unwrap_or(0);
    println!(
        "Exported {} ({} frames, {} bytes) in {} ms",
        mp4_path.display(),
        report.frames_rendered,
        file_size,
        t0.elapsed().as_millis()
    );

    // 导出事件驱动智能联系表（优先覆盖 4 个 markers 关键节拍点）
    let (sw, sh, rgba) = engine.render_smart_contact_sheet(6, 3, 420);
    let png = yanshi_render::png::encode_png_fast(sw, sh, &rgba).expect("encode sheet png");
    std::fs::write(&sheet_path, &png).expect("save smart contact sheet");
    println!("Saved smart contact sheet {} ({}x{}, {} bytes)", sheet_path.display(), sw, sh, png.len());
}
