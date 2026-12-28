//! 全流程纯 Rust、零外部脚本的「偃师易用性新 API」实战验证 PV（10.5 秒三镜）：
//! - 零 Python 预处理：直接用 `slice_sprite_sheet_aligned` + `color_match_bg` 纯 Rust 自动切分 8 帧步态、对齐脚底并融合夕阳色温；
//! - 镜 1（0.0–3.5s）：`WalkOnGroundPlane` 透视防切脚行走 + `ParticleTrackBuilder` 暖金光斑；
//! - 镜 2（3.5–8.0s）：`AnimePortraitRigBuilder` 12 行代码一键装配 14 层 Live2D + 声明式表演（`blink_at`/`turn_head`/`look_at`/`smile_at`/`add_breath_cycle`）+ **Auto DoF** 直接实时虚化清晰原背景图（无需离线 `_bokeh.png`）；
//! - 镜 3（8.0–10.5s）：3D VRM 骨骼蒙皮 + `VRMC_springBone` 弹簧随动 + 暖棕深度描边三渲二镜头 + Auto DoF；
//! - 全程启用 `audit_project_diagnostics` 渲染前零警告断言 + 纯 Rust `export_qa_contact_sheet` 自动捕获眨眼闭合峰值帧。

use std::path::PathBuf;

use yanshi_animation::{
    audit_project_diagnostics, build_pv_camera, export_qa_contact_sheet, export_qa_sequence_sheet,
    export_shot_sequence, prepare_puppet_parts, sample_bg_env_tint, slice_sprite_sheet_aligned,
    AnimePortraitAssets, AnimePortraitRigBuilder, AnimationProject, AudioClip, Camera2D,
    CastShadow, Easing, ExportFormat, ExportOptions, LayerEffects, Npr3DClipSpec, PaperLockMode,
    ParticleKind, ParticleTrackBuilder, PostProcess, PvCameraPreset, RimLight, ShotClip,
    ShotSequence, SpriteFacing, SpriteSliceOptions, Track, TrackKind, TransitionClip,
    TransitionKind, WalkOnGroundPlane,
};

fn base_project(title: &str, w: u32, h: u32, fps: u32, total_frames: u32) -> AnimationProject {
    AnimationProject {
        title: title.into(),
        width: w,
        height: h,
        fps,
        total_frames,
        background_rgba: [28, 20, 30, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: Camera2D::centered(w, h),
        tracks: Vec::new(),
        markers: Vec::new(),
        transitions: Vec::new(),
        post_process: PostProcess::default(),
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

    let bg_bridge = "/tmp/pv_v2_assets/bg_bridge.png";
    let bg_alley = "/tmp/pv_v2_assets/bg_alley.png";
    let walk_sheet = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_16657869791274921998.jpg";
    let vrm_file = "/tmp/vrm_samples/VRM1_Constraint_Twist_Sample.vrm";

    // 1. 纯 Rust 一键切分 2×4 步态图 + 统一脚底基线对齐 + 自动融合黄昏天桥背景色温！
    let walk_out_dir = PathBuf::from("/tmp/pv_ergonomic_walk8");
    let slice_res = slice_sprite_sheet_aligned(
        walk_sheet,
        &walk_out_dir,
        4,
        2,
        &SpriteSliceOptions {
            target_w: 440,
            target_h: 720,
            bottom_pad_px: 18,
            bg_white_threshold: 234,
            color_match_bg: Some(PathBuf::from(bg_bridge)),
            color_match_strength: 0.45,
            ..SpriteSliceOptions::default()
        },
    )
    .expect("pure-Rust sprite sheet slice + auto color match");
    println!(
        "[asset_prep] 纯 Rust 切分 {} 帧步态并融合背景色温，脚底统一对齐至 y={}",
        slice_res.frame_paths.len(),
        slice_res.aligned_foot_y
    );

    // ================= 镜 1（0.0–3.5s，84 帧）：WalkOnGroundPlane 透视防切脚行走 =================
    let s1_frames = 84u32;
    let mut shot1 = base_project("Shot 1 - Ergonomic Ground-Locked Walk", w, h, fps, s1_frames);
    shot1.camera = build_pv_camera(
        w,
        h,
        s1_frames,
        PvCameraPreset::SlowPushIn {
            start_zoom: 1.00,
            end_zoom: 1.06,
        },
    );
    shot1.upsert_track(Track {
        id: "bg_bridge".into(),
        name: "Sunset Bridge".into(),
        z_index: 0,
        depth: -0.35,
        content: TrackKind::BitmapRgba {
            width: w,
            height: h,
            rgba_b64: String::new(),
            file_path: Some(bg_bridge.into()),
            source_layer_id: None,
        },
        ..Track::default()
    });
    shot1.upsert_track(
        WalkOnGroundPlane {
            frame_paths: slice_res.frame_paths,
            sprite_w: slice_res.target_w,
            sprite_h: slice_res.target_h,
            hold: 2,
            start_foot_xy: [360.0, 494.0],
            end_foot_xy: [220.0, 524.0],
            start_scale: 0.46,
            end_scale: 0.54,
            total_frames: s1_frames,
            sprite_facing: SpriteFacing::Left,
            auto_flip_to_velocity: true,
            light_wrap: 0.48,
            cast_shadow: Some(CastShadow {
                skew_x: 0.46,
                scale_y: 0.22,
                offset_y: -8.0,
                opacity: 0.52,
                blur_px: 4.5,
                color: [34, 18, 38, 255],
            }),
            rim_light: Some(RimLight {
                angle_deg: -28.0,
                follow_point_light: false,
                color: [255, 204, 134, 220],
                width_px: 3.5,
                intensity: 0.95,
            }),
        }
        .build_track("girl_walk8", "8-Frame Walk", 10, h),
    );
    shot1.upsert_track(
        ParticleTrackBuilder::new(w, h)
            .kind(ParticleKind::Bokeh)
            .count(20)
            .color([255, 218, 152, 70])
            .secondary_color([255, 190, 120, 45])
            .size(2.5, 7.5)
            .drift(-14.0, -8.0)
            .seed(2026)
            .build("motes_1", "Sunset Motes", 16),
    );

    // ================= 镜 2（3.5–8.0s，108 帧）：AnimePortraitRigBuilder + Auto DoF =================
    let s2_frames = 108u32;
    let mut shot2 = base_project("Shot 2 - Ergonomic Live2D + Auto DoF", w, h, fps, s2_frames);
    shot2.camera = build_pv_camera(
        w,
        h,
        s2_frames,
        PvCameraPreset::SlowPushIn {
            start_zoom: 1.00,
            end_zoom: 1.045,
        },
    );
    // 直接开启 Auto DoF（无需离线提前做 _bokeh.png，depth=-0.5 的清晰天桥背景自动柔化虚焦！）
    shot2.post_process.dof_focus_depth = 0.0;
    shot2.post_process.dof_strength = 18.0;

    shot2.upsert_track(Track {
        id: "bg_bridge_auto_dof".into(),
        name: "Sharp Bridge (Auto DoF)".into(),
        z_index: 0,
        depth: -0.50,
        content: TrackKind::BitmapRgba {
            width: w,
            height: h,
            rgba_b64: String::new(),
            file_path: Some(bg_bridge.into()),
            source_layer_id: None,
        },
        ..Track::default()
    });
    shot2.upsert_track(
        ParticleTrackBuilder::new(w, h)
            .kind(ParticleKind::Bokeh)
            .count(18)
            .color([255, 206, 138, 65])
            .size(5.0, 13.0)
            .drift(-10.0, -6.0)
            .depth(-0.2)
            .seed(707)
            .build("bg_motes", "Bg Bokeh", 4),
    );

    // 纯 Rust 自动清洗立绘部件：清除发缝/颈部封闭白洞 + 柔化矩形硬切痕 + 同步融合夕阳背景色温
    let clean_puppet_dir = PathBuf::from("/tmp/pv_ergonomic_puppet_clean");
    let prep_rep = prepare_puppet_parts(
        "/tmp/pv_master_assets/puppet",
        &clean_puppet_dir,
        Some(std::path::Path::new(bg_bridge)),
        0.34,
    )
    .expect("pure-Rust puppet part cleaning");
    println!(
        "[asset_prep] 立绘清洗完成: {} 个部件，清理白洞 {}px，柔化硬切边 {}px",
        prep_rep.processed_files, prep_rep.total_white_holes_cleaned, prep_rep.total_hard_edges_feathered
    );

    // 只需 10 行声明式演出代码，替代原先 500 行手工网格/坐标/参数绑定！
    let mut rig = AnimePortraitRigBuilder::new(
        "SunsetGirl",
        w,
        h,
        AnimePortraitAssets::from_dir(&clean_puppet_dir),
    )
    .scale(0.88)
    .breeze_strength(0.50)
    .build();
    rig.add_breath_cycle(4.5, fps as f32, 2.2);
    rig.turn_head(0.0, fps as f32, -0.35, -0.05, -0.15, Easing::Linear);
    rig.look_at(0.0, fps as f32, -0.35, 0.0, Easing::Linear);
    rig.blink_at(1.0, fps as f32);
    rig.turn_head(1.8, fps as f32, 0.55, 0.15, 0.25, Easing::EaseInOutCubic);
    rig.look_at(1.8, fps as f32, 0.50, 0.10, Easing::EaseInOutCubic);
    rig.blink_at(3.1, fps as f32);
    rig.turn_head(3.6, fps as f32, 0.15, 0.10, -0.20, Easing::EaseInOutCubic);
    rig.look_at(3.6, fps as f32, 0.0, 0.05, Easing::EaseOutQuad);
    rig.smile_at(2.4, fps as f32, 0.2, Easing::EaseInOutQuad);
    rig.smile_at(3.8, fps as f32, 1.0, Easing::EaseOutQuad);

    shot2.upsert_track(Track {
        id: "hero_live2d".into(),
        name: "Live2D Hero".into(),
        z_index: 10,
        depth: 0.0,
        content: TrackKind::Puppet25D {
            puppet: Box::new(rig),
        },
        effects: LayerEffects {
            defringe_strength: 0.55,
            light_wrap: 0.54,
            light_wrap_radius_px: 7.0,
            rim_light: Some(RimLight {
                angle_deg: -24.0,
                follow_point_light: false,
                color: [255, 212, 148, 215],
                width_px: 3.2,
                intensity: 0.95,
            }),
            ..LayerEffects::default()
        },
        ..Track::default()
    });
    shot2.upsert_track(
        ParticleTrackBuilder::new(w, h)
            .kind(ParticleKind::Bokeh)
            .count(12)
            .color([255, 226, 168, 52])
            .size(2.5, 8.0)
            .drift(-20.0, -9.0)
            .seed(909)
            .build("fg_motes", "Fg Dust", 16),
    );

    // ================= 镜 3（8.0–10.5s，60 帧）：3D VRM 骨骼蒙皮 + SpringBone 随动 + Auto DoF =================
    let s3_frames = 60u32;
    let mut shot3 = base_project("Shot 3 - 3D VRM SpringBone & Depth Outline", w, h, fps, s3_frames);
    shot3.post_process.dof_focus_depth = 0.0;
    shot3.post_process.dof_strength = 14.0;
    shot3.upsert_track(Track {
        id: "bg_alley".into(),
        name: "Sunset Alley".into(),
        z_index: 0,
        depth: -0.45,
        content: TrackKind::BitmapRgba {
            width: w,
            height: h,
            rgba_b64: String::new(),
            file_path: Some(bg_alley.into()),
            source_layer_id: None,
        },
        ..Track::default()
    });
    let alley_env = sample_bg_env_tint(bg_alley).ok();
    println!("[asset_prep] 自动采样夕阳小巷环境光色温: {:?}", alley_env);
    shot3.upsert_track(Track {
        id: "vrm_hero".into(),
        name: "VRM 1.0 Relaxed Lookback & Grounded".into(),
        z_index: 10,
        depth: 0.0,
        content: TrackKind::Npr3DClip {
            spec: Npr3DClipSpec {
                canvas_w: w,
                canvas_h: h,
                vrm_path: Some(vrm_file.into()),
                action_preset: "relaxed_idle_lookback".into(),
                camera_preset: "slow_push_in".into(),
                light_dir: [0.45, 0.55, 0.70],
                rim_color: [255, 204, 132],
                env_tint: alley_env,
                shade_boost: 1.25,
                fov_deg: 36.0,
                duration_sec: 2.5,
            },
        },
        effects: LayerEffects {
            defringe_strength: 0.40,
            light_wrap: 0.48,
            light_wrap_radius_px: 6.0,
            cast_shadow: Some(CastShadow {
                skew_x: 0.52,
                scale_y: 0.22,
                offset_y: -6.0,
                opacity: 0.54,
                blur_px: 5.0,
                color: [36, 20, 32, 255],
            }),
            ..LayerEffects::default()
        },
        ..Track::default()
    });

    // 2. 渲染前语义防呆自检（所有 3 个镜头必须零 layout_warnings！）
    for (label, proj) in [("Shot1", &shot1), ("Shot2", &shot2), ("Shot3", &shot3)] {
        let diag = audit_project_diagnostics(proj);
        println!("[preflight] {label} warnings = {:?}", diag.layout_warnings);
        assert!(
            diag.layout_warnings.is_empty(),
            "{label} 存在防呆警告: {:?}",
            diag.layout_warnings
        );
    }

    // 3. 纯 Rust 一键导出镜 2 关键动作自动 QA 接触表（自动锁定眨眼峰值帧，零 ffmpeg！）
    let qa_png = out_dir.join("anime_girl_pv_ergonomic_qa_auto.png");
    let qa_frames = export_qa_contact_sheet(&shot2, &qa_png, 4, 2, 480).expect("export qa sheet");
    println!("[auto-qa] 纯 Rust 自动捕获镜 2 关键帧: {:?}", qa_frames);

    // 4. 导出完整 10.5 秒三镜 PV（复用柔和黄昏 BGM）
    let bgm_path = "/tmp/pv_master_sunset_bgm.wav";
    let audio_tracks = if std::path::Path::new(bgm_path).exists() {
        vec![AudioClip {
            path: bgm_path.into(),
            start_sec: 0.0,
            trim_in_sec: 0.0,
            duration_sec: None,
            volume: 0.65,
            fade_in_sec: 0.5,
            fade_out_sec: 0.8,
            loop_audio: false,
        }]
    } else {
        vec![]
    };

    let seq = ShotSequence {
        title: "Ergonomic Agent-Native 3-Shot Anime PV (10.5s)".into(),
        width: w,
        height: h,
        fps,
        shots: vec![
            ShotClip {
                id: "s1".into(),
                name: "WalkOnGroundPlane".into(),
                project_path: None,
                project: Some(shot1),
                transition_out: Some(TransitionClip {
                    kind: TransitionKind::LightLeak,
                    start_frame: 0.0,
                    end_frame: 10.0,
                    color: [255, 218, 158, 255],
                }),
            },
            ShotClip {
                id: "s2".into(),
                name: "Live2D Auto-DoF".into(),
                project_path: None,
                project: Some(shot2),
                transition_out: Some(TransitionClip {
                    kind: TransitionKind::LightLeak,
                    start_frame: 0.0,
                    end_frame: 10.0,
                    color: [255, 218, 158, 255],
                }),
            },
            ShotClip {
                id: "s3".into(),
                name: "VRM SpringBone".into(),
                project_path: None,
                project: Some(shot3),
                transition_out: None,
            },
        ],
        global_subtitle: None,
        audio_tracks,
    };

    let seq_qa_png = out_dir.join("anime_girl_pv_ergonomic_seq_qa.png");
    let seq_qa_labels = export_qa_sequence_sheet(&seq, &seq_qa_png, 480).expect("export seq qa sheet");
    println!("[auto-qa] 全片多镜 + 2× 细节放大 QA 接触表: {:?}", seq_qa_labels);

    let out_mp4 = out_dir.join("anime_girl_pv_ergonomic_10s.mp4");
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
    .expect("export ergonomic PV");
    println!(
        "新 API 全流程 PV 渲染完成: {} ({}ms)",
        out_mp4.display(),
        t0.elapsed().as_millis()
    );
}
