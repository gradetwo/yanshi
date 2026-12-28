//! 9 秒三镜纯 Rust「水墨竹林·一闪剑影」武侠动作短片（零 Python 脚本、零外部音频）：
//! 重点压测此前未覆盖的动作/水墨/音效/非等宽姿态切分子系统，验证新补齐的 4 项引擎能力：
//! 1. `slice_character_sheet_auto`：自动垂直投影留白分割非等宽三姿态剑客图（蓄力/宽跨步挥剑/立姿收剑），不切剑尖；
//! 2. `CelFxKind::SlashArc` + `add_sakuga_impact_beat`：一键帧锁定「弧形剑气 + 2 帧绯红冲击帧 + 火花 + 相机震动爆发」；
//! 3. `PaperLockMode::WorldSpace` + `TrackKind::InkPhysics` + `SmearConfig` + `afterimage` + `LightWrap` + `CastShadow`；
//! 4. `foley::render_foley_wav`：纯 Rust 零依赖合成竹林风声、拔剑清鸣、破空斩击、冲击低音与竹梆收尾。

use std::path::PathBuf;

use yanshi_animation::{
    add_sakuga_impact_beat, audit_project_diagnostics, build_pv_camera, export_qa_sequence_sheet,
    export_shot_sequence, render_foley_wav, slice_character_sheet_auto, AnimationProject,
    Camera2D, CastShadow, CelFxKind, CelFxParams, Easing, ExportFormat, ExportOptions, FoleyCue,
    FoleyKind, ImpactFrameStyle, InkStrokeClip, LayerEffects, PaperLockMode, ParticleKind,
    ParticleTrackBuilder, PostProcess, PvCameraPreset, RimLight, ShotClip, ShotSequence,
    SmearConfig, SpriteSliceOptions, SubtitleTrackBuilder, TextStaggerMode, TextTrackBuilder, Track, TrackKind,
    Transform2D, TransitionClip, TransitionKind, VectorShape,
};

fn base_ink_project(title: &str, w: u32, h: u32, fps: u32, total_frames: u32) -> AnimationProject {
    AnimationProject {
        title: title.into(),
        width: w,
        height: h,
        fps,
        total_frames,
        background_rgba: [242, 236, 222, 255],
        paper_lock: PaperLockMode::WorldSpace,
        paper_grain_strength: 0.22,
        camera: Camera2D::centered(w, h),
        tracks: Vec::new(),
        markers: Vec::new(),
        transitions: Vec::new(),
        post_process: PostProcess {
            vignette_strength: 0.26,
            ..PostProcess::default()
        },
        post_process_keyframes: Vec::new(),
        variables: Default::default(),
    }
}

fn main() {
    let w = 960u32;
    let h = 540u32;
    let fps = 24u32;
    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).expect("mkdir out_dir");

    let bg_bamboo = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_17890675891903608305.jpg";
    let swordsman_sheet = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_14875785094586036821.jpg";

    // 1. 纯 Rust 自适应非等宽姿态切分（自动避开宽跨步剑尖，统一脚底基线并融入竹林宣纸暖调）
    let pose_dir = PathBuf::from("/tmp/ink_duel_poses");
    let poses = slice_character_sheet_auto(
        swordsman_sheet,
        &pose_dir,
        &SpriteSliceOptions {
            target_w: 620,
            target_h: 620,
            bottom_pad_px: 18,
            top_pad_px: 20,
            side_pad_px: 20,
            bg_white_threshold: 234,
            color_match_bg: Some(PathBuf::from(bg_bamboo)),
            color_match_strength: 0.28,
            ..SpriteSliceOptions::default()
        },
    )
    .expect("auto segment 3 uneven swordsman poses");
    println!(
        "[asset_prep] 自动分割 {} 个非等宽水墨剑客姿态（不切剑尖），脚底基线 y={}",
        poses.frame_paths.len(),
        poses.aligned_foot_y
    );
    assert!(poses.frame_paths.len() >= 3, "需要切出 3 个独立姿态");
    let pose_crouch = poses.frame_paths[0].clone();
    let pose_slash = poses.frame_paths[1].clone();
    let pose_sheathe = poses.frame_paths[2].clone();
    let pw = poses.target_w;
    let ph = poses.target_h;

    // 2. 纯 Rust 程序化合成 9 秒全片动作拟音与竹林风声 WAV（精准帧同步！）
    let foley_wav = PathBuf::from("/tmp/ink_bamboo_duel_foley.wav");
    let foley_cues = vec![
        FoleyCue::new(FoleyKind::BambooWind, 0.0).duration(9.0).gain(0.55),
        FoleyCue::new(FoleyKind::BambooClack, 0.45).gain(0.45).pitch(0.95),
        FoleyCue::new(FoleyKind::SwordUnsheathe, 2.25).gain(0.85).pan(-0.2),
        FoleyCue::new(FoleyKind::SwordSlash, 3.72).gain(1.15).pitch(1.08),
        FoleyCue::new(FoleyKind::ImpactBoom, 4.00).gain(1.30).pitch(0.92),
        FoleyCue::new(FoleyKind::InkSplash, 4.08).gain(0.75).pan(0.25),
        FoleyCue::new(FoleyKind::SwordUnsheathe, 6.95).gain(0.62).pitch(1.22).pan(0.1),
        FoleyCue::new(FoleyKind::BambooClack, 8.05).gain(0.58).pitch(0.86),
    ];
    let audio_clip = render_foley_wav(&foley_cues, 9.0, &foley_wav).expect("render foley wav");

    // ================= 镜 1（0.0–3.0s，72 帧）：蓄势·竹林听风 =================
    let s1_frames = 72u32;
    let mut shot1 = base_ink_project("Shot 1 - Bamboo Stance", w, h, fps, s1_frames);
    shot1.camera = build_pv_camera(
        w,
        h,
        s1_frames,
        PvCameraPreset::SlowPushIn {
            start_zoom: 1.00,
            end_zoom: 1.08,
        },
    );
    shot1.upsert_track(Track {
        id: "bg_bamboo_1".into(),
        name: "Ink Bamboo Forest".into(),
        z_index: 0,
        depth: -0.35,
        content: TrackKind::BitmapRgba {
            width: w,
            height: h,
            rgba_b64: String::new(),
            file_path: Some(bg_bamboo.into()),
            source_layer_id: None,
        },
        ..Track::default()
    });
    // 晨雾丁达尔光束
    shot1.upsert_track(Track {
        id: "rays_1".into(),
        name: "Morning Shafts".into(),
        z_index: 4,
        content: TrackKind::VolumetricRays {
            canvas_w: w,
            canvas_h: h,
            origin_x: w as f32 * 0.16,
            origin_y: h as f32 * 0.06,
            angle_deg: 42.0,
            spread_deg: 44.0,
            ray_count: 7,
            length: 720.0,
            color: [255, 242, 206, 115],
            intensity: 0.62,
            shimmer_hz: 0.35,
            dust_strength: 0.28,
            seed: 101,
        },
        ..Track::default()
    });
    // 蓄力剑客（左下方蹲姿按剑，轻微呼吸起伏 + 地面阴影 + 晨光包边）
    let mut tr_crouch = Track {
        id: "swordsman_crouch".into(),
        name: "Crouching Swordsman".into(),
        z_index: 10,
        content: TrackKind::BitmapRgba {
            width: pw,
            height: ph,
            rgba_b64: String::new(),
            file_path: Some(pose_crouch),
            source_layer_id: None,
        },
        effects: LayerEffects {
            defringe_strength: 0.72,
            light_wrap: 0.42,
            light_wrap_radius_px: 6.0,
            cast_shadow: Some(CastShadow {
                skew_x: 0.48,
                scale_y: 0.20,
                offset_y: -8.0,
                opacity: 0.48,
                blur_px: 5.0,
                color: [28, 26, 24, 255],
            }),
            rim_light: Some(RimLight {
                angle_deg: -145.0,
                follow_point_light: false,
                color: [255, 246, 218, 210],
                width_px: 3.0,
                intensity: 0.85,
            }),
            ..LayerEffects::default()
        },
        ..Track::default()
    };
    let sc1 = 0.56f32;
    let base_tx1 = 360.0 - pw as f32 * sc1 * 0.5;
    let base_ty1 = 516.0 - ph as f32 * sc1;
    tr_crouch.transform.set_keyframe(
        0.0,
        Transform2D { tx: base_tx1, ty: base_ty1, sx: sc1, sy: sc1, ..Transform2D::default() },
        Easing::EaseInOutQuad,
    );
    tr_crouch.transform.set_keyframe(
        36.0,
        Transform2D { tx: base_tx1 + 4.0, ty: base_ty1 + 5.0, sx: sc1 * 1.01, sy: sc1 * 0.99, ..Transform2D::default() },
        Easing::EaseInOutQuad,
    );
    tr_crouch.transform.set_keyframe(
        71.0,
        Transform2D { tx: base_tx1 + 14.0, ty: base_ty1 + 10.0, sx: sc1 * 1.03, sy: sc1 * 0.97, ..Transform2D::default() },
        Easing::EaseInQuad,
    );
    shot1.upsert_track(tr_crouch);
    // 飘落红枫与墨竹叶
    shot1.upsert_track(
        ParticleTrackBuilder::new(w, h)
            .kind(ParticleKind::Petal)
            .count(24)
            .color([186, 44, 42, 225])
            .secondary_color([42, 50, 40, 210])
            .size(4.5, 11.0)
            .drift(-38.0, 24.0)
            .seed(301)
            .build("leaves_1", "Crimson Leaves", 16),
    );
    // 竖排书法片名（TextTrackBuilder 6 行替代 24 个原始字段）
    shot1.upsert_track(
        TextTrackBuilder::new(w, h, "竹林一闪", 848.0, 72.0)
            .font_size(46.0)
            .color([28, 24, 22, 242])
            .stroke([246, 240, 226, 210], 2.2)
            .vertical(true)
            .stagger(TextStaggerMode::FadeUp, 8, 4.0)
            .range(8, 66)
            .build("title_vert", "Vertical Title", 20),
    );

    // ================= 镜 2（3.0–6.0s，72 帧）：破空·一闪拔刀斩 =================
    let s2_frames = 72u32;
    let mut shot2 = base_ink_project("Shot 2 - Sakuga Ink Slash", w, h, fps, s2_frames);
    shot2.post_process.dof_focus_depth = 0.0;
    shot2.post_process.dof_strength = 9.0;
    shot2.upsert_track(Track {
        id: "bg_bamboo_2".into(),
        name: "Ink Bamboo Blur".into(),
        z_index: 0,
        depth: -0.40,
        content: TrackKind::BitmapRgba {
            width: w,
            height: h,
            rgba_b64: String::new(),
            file_path: Some(bg_bamboo.into()),
            source_layer_id: None,
        },
        ..Track::default()
    });
    // 实时宣纸湿墨泼洒晕染（同步剑气爆发）
    shot2.upsert_track(Track {
        id: "ink_splash".into(),
        name: "Wet Ink Slash Bloom".into(),
        z_index: 6,
        content: TrackKind::InkPhysics {
            canvas_w: w,
            canvas_h: h,
            seed: 404,
            paper_kind: "xuan_raw".into(),
            live_wet_bloom: true,
            bloom_substeps_per_frame: 2,
            advection_px_per_frame: [1.2, -0.3],
            strokes: vec![InkStrokeClip {
                start_frame: 18,
                draw_frames: 10,
                points: (0..=16)
                    .map(|i| {
                        let u = i as f32 / 16.0;
                        let x = 140.0 + u * 700.0;
                        let y = 335.0 - u * 115.0 + (u * std::f32::consts::PI).sin() * -24.0;
                        let p = (u * std::f32::consts::PI).sin().clamp(0.25, 1.0);
                        [x, y, p]
                    })
                    .collect(),
                size_px: 46.0,
                brush_name: "maobi-yanghao-wash".into(),
                tip_rgb: [22, 20, 24],
                belly_rgb: [52, 48, 56],
                tip_ink: 0.92,
                belly_ink: 0.68,
                water: 0.78,
                pigment_type: "pine_soot".into(),
                evolve_steps: 4,
                ..Default::default()
            }],
        },
        ..Track::default()
    });
    // 疾冲挥剑剑客（高速 Smear 拉扯 + 4 层水墨残影 + 顿帧停顿感）
    let mut tr_slash = Track {
        id: "swordsman_slash".into(),
        name: "Lunging Slash".into(),
        z_index: 12,
        content: TrackKind::BitmapRgba {
            width: pw,
            height: ph,
            rgba_b64: String::new(),
            file_path: Some(pose_slash),
            source_layer_id: None,
        },
        effects: LayerEffects {
            defringe_strength: 0.72,
            light_wrap: 0.45,
            afterimage_count: 4,
            afterimage_step_frames: 0.75,
            afterimage_tint: Some([34, 30, 38, 175]),
            afterimage_decay: 0.62,
            smear: Some(SmearConfig {
                velocity_threshold_px: 12.0,
                stretch_factor: 1.65,
                echo_count: 5,
                opacity: 0.55,
                tint_rgba: Some([28, 24, 32, 165]),
            }),
            cast_shadow: Some(CastShadow {
                skew_x: 0.52,
                scale_y: 0.20,
                offset_y: -8.0,
                opacity: 0.50,
                blur_px: 4.5,
                color: [24, 20, 24, 255],
            }),
            ..LayerEffects::default()
        },
        ..Track::default()
    };
    let sc2 = 0.62f32;
    let ty2 = 524.0 - ph as f32 * sc2;
    tr_slash.transform.set_keyframe(
        0.0,
        Transform2D { tx: 140.0 - pw as f32 * sc2 * 0.5, ty: ty2, sx: sc2 * 0.92, sy: sc2 * 0.92, ..Transform2D::default() },
        Easing::EaseInQuad,
    );
    tr_slash.transform.set_keyframe(
        20.0,
        Transform2D { tx: 520.0 - pw as f32 * sc2 * 0.5, ty: ty2, sx: sc2 * 1.04, sy: sc2 * 1.04, ..Transform2D::default() },
        Easing::EaseOutCubic,
    );
    // 20..28 顿帧微动，制造刀锋入肉/破风蓄能感
    tr_slash.transform.set_keyframe(
        28.0,
        Transform2D { tx: 536.0 - pw as f32 * sc2 * 0.5, ty: ty2, sx: sc2 * 1.05, sy: sc2 * 1.05, ..Transform2D::default() },
        Easing::Linear,
    );
    tr_slash.transform.set_keyframe(
        71.0,
        Transform2D { tx: 600.0 - pw as f32 * sc2 * 0.5, ty: ty2 + 4.0, sx: sc2 * 1.02, sy: sc2 * 1.02, ..Transform2D::default() },
        Easing::EaseOutCubic,
    );
    shot2.upsert_track(tr_slash);
    // 新增的弧形剑气刀光（CelFxKind::SlashArc）
    shot2.upsert_track(Track {
        id: "slash_arc".into(),
        name: "Calligraphic Slash Arc".into(),
        z_index: 16,
        content: TrackKind::CelFx {
            params: CelFxParams {
                canvas_w: w,
                canvas_h: h,
                kind: CelFxKind::SlashArc,
                start_frame: 17,
                duration_frames: 18,
                origin_uv: [0.52, 0.56],
                lit_color: [255, 250, 236, 255],
                shade_color: [212, 48, 44, 240],
                outline_color: [20, 16, 20, 245],
                count: 42,
                scale: 1.25,
                seed: 555,
            },
        },
        ..Track::default()
    });
    // 一键帧锁定 Sakuga 爆发打击点（第 24 帧：绯红冲击帧 + 火花 + 相机震动）
    add_sakuga_impact_beat(
        &mut shot2,
        "duel_clash",
        24,
        [0.56, 0.47],
        ImpactFrameStyle::CrimsonBurst,
        16.0,
        20,
    );

    // ================= 镜 3（6.0–9.0s，72 帧）：残墨·收剑落叶 =================
    let s3_frames = 72u32;
    let mut shot3 = base_ink_project("Shot 3 - Sheathe & Falling Leaves", w, h, fps, s3_frames);
    shot3.camera = build_pv_camera(
        w,
        h,
        s3_frames,
        PvCameraPreset::SlowPushIn {
            start_zoom: 1.04,
            end_zoom: 1.00,
        },
    );
    shot3.post_process.dof_focus_depth = 0.0;
    shot3.post_process.dof_strength = 13.0;
    shot3.upsert_track(Track {
        id: "bg_bamboo_3".into(),
        name: "Soft Ink Bamboo".into(),
        z_index: 0,
        depth: -0.45,
        content: TrackKind::BitmapRgba {
            width: w,
            height: h,
            rgba_b64: String::new(),
            file_path: Some(bg_bamboo.into()),
            source_layer_id: None,
        },
        ..Track::default()
    });
    let mut tr_sheathe = Track {
        id: "swordsman_sheathe".into(),
        name: "Calm Sheathing Swordsman".into(),
        z_index: 10,
        content: TrackKind::BitmapRgba {
            width: pw,
            height: ph,
            rgba_b64: String::new(),
            file_path: Some(pose_sheathe),
            source_layer_id: None,
        },
        effects: LayerEffects {
            defringe_strength: 0.72,
            light_wrap: 0.50,
            light_wrap_radius_px: 7.0,
            cast_shadow: Some(CastShadow {
                skew_x: 0.44,
                scale_y: 0.19,
                offset_y: -8.0,
                opacity: 0.46,
                blur_px: 5.0,
                color: [28, 24, 24, 255],
            }),
            ..LayerEffects::default()
        },
        ..Track::default()
    };
    let sc3 = 0.64f32;
    tr_sheathe.transform.set_keyframe(
        0.0,
        Transform2D {
            tx: 480.0 - pw as f32 * sc3 * 0.5,
            ty: 526.0 - ph as f32 * sc3,
            sx: sc3,
            sy: sc3,
            ..Transform2D::default()
        },
        Easing::Linear,
    );
    shot3.upsert_track(tr_sheathe);
    // 朱红印章（静态矢量）
    shot3.upsert_track(Track {
        id: "red_seal".into(),
        name: "Crimson Seal".into(),
        z_index: 14,
        in_frame: Some(16),
        content: TrackKind::StaticShapes {
            canvas_w: w,
            canvas_h: h,
            shapes: vec![VectorShape::RoundedRect {
                x: 840.0,
                y: 382.0,
                w: 44.0,
                h: 44.0,
                rx: 4.0,
                fill: [184, 38, 34, 232],
                stroke: Some([248, 238, 224, 220]),
                stroke_width: 2.5,
            }],
        },
        ..Track::default()
    });
    shot3.upsert_track(
        ParticleTrackBuilder::new(w, h)
            .kind(ParticleKind::Petal)
            .count(28)
            .color([186, 44, 42, 230])
            .secondary_color([38, 46, 36, 195])
            .size(4.5, 12.0)
            .drift(-26.0, 22.0)
            .seed(808)
            .build("leaves_3", "Slow Falling Leaves", 16),
    );
    // 收尾诗句字幕（SubtitleTrackBuilder 4 行替代手拼 SRT 与 15 个字段）
    shot3.upsert_track(
        SubtitleTrackBuilder::new(w, h)
            .add_line(
                0.5,
                2.8,
                "风起竹林，一剑归鞘。",
                Some("Wind rises in the bamboo grove; one flash returns to the sheath."),
            )
            .build("sub_closing", "Closing Line", 25),
    );

    // 3. 渲染前防呆自检（三镜必须零 layout_warnings）
    for (label, proj) in [("Shot1", &shot1), ("Shot2", &shot2), ("Shot3", &shot3)] {
        let diag = audit_project_diagnostics(proj);
        println!("[preflight] {label} warnings = {:?}", diag.layout_warnings);
        assert!(diag.layout_warnings.is_empty(), "{label} 存在警告: {:?}", diag.layout_warnings);
    }

    let seq = ShotSequence {
        title: "Ink Bamboo Forest Sword Duel (9s)".into(),
        width: w,
        height: h,
        fps,
        shots: vec![
            ShotClip {
                id: "s1".into(),
                name: "Bamboo Stance".into(),
                project_path: None,
                project: Some(shot1),
                transition_out: Some(TransitionClip {
                    kind: TransitionKind::InkWashWipe,
                    start_frame: 0.0,
                    end_frame: 8.0,
                    color: [22, 20, 22, 255],
                }),
            },
            ShotClip {
                id: "s2".into(),
                name: "Sakuga Slash".into(),
                project_path: None,
                project: Some(shot2),
                transition_out: Some(TransitionClip {
                    kind: TransitionKind::LightLeak,
                    start_frame: 0.0,
                    end_frame: 10.0,
                    color: [248, 240, 222, 255],
                }),
            },
            ShotClip {
                id: "s3".into(),
                name: "Calm Sheathe".into(),
                project_path: None,
                project: Some(shot3),
                transition_out: None,
            },
        ],
        global_subtitle: None,
        audio_tracks: vec![audio_clip],
    };

    let qa_png = out_dir.join("ink_bamboo_duel_9s_seq_qa.png");
    let qa_labels = export_qa_sequence_sheet(&seq, &qa_png, 480).expect("export seq qa sheet");
    println!("[auto-qa] 水墨剑戟全片 + 2× 细节 QA: {:?}", qa_labels);

    let out_mp4 = out_dir.join("ink_bamboo_duel_9s.mp4");
    let t0 = std::time::Instant::now();
    export_shot_sequence(
        &seq,
        &out_mp4,
        ExportOptions {
            format: ExportFormat::Mp4H264,
            crf: 17,
            ..ExportOptions::default()
        },
        None,
    )
    .expect("export ink bamboo duel");
    println!(
        "水墨武侠剑戟短片渲染完成: {} ({}ms)",
        out_mp4.display(),
        t0.elapsed().as_millis()
    );
}
