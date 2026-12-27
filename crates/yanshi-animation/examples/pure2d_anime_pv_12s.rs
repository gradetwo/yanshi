//! 偃师纯 2D 日系黄昏多镜头动画 PV 实测（12s · 960x540 · 24fps · 120 BPM 踩点配乐）
//!
//! 端到端验证 5 大 PV 核心引擎能力（100% 纯 2D/2.5D 引擎，零视频生成模型）：
//! 1. **音轨混音与节拍剪辑（`AudioClip` + `BeatGrid` + `ShotSequence.audio_tracks`）**：
//!    120 BPM 4 镜 6 拍严格踩点切镜（4×72 帧 = 288 帧 = 12.0s），自动混音封装 AAC 立体声配乐；
//! 2. **多平面视差与光学景深变焦拉焦（`Camera2D` DOF + `PvCameraPreset::RackFocusPull`）**：
//!    镜 1 焦点由黄昏东京天桥远景平滑拉至前景少女，镜 4 远景自动焦外虚化衬托特写人物；
//! 3. **世界空间统一光影遮罩（`TrackKind::GoboShadow` + `GoboPattern::ChainLinkFence` + `BlendMode::Multiply`）**：
//!    镜 2 铁丝网菱形阴影同时投射在混凝土墙面与少女发丝/毛衣上，角色与环境彻底焊入同一套光影；
//! 4. **2.5D 发丝与衣摆次级波动 + 地面双层 Contact AO（`build_hair_sway_mesh_warp` + `defringe_strength` + `RimLight`）**：
//!    白底抠图自动去白边，暖阳色温统一，左上逆光轮廓高光与微风发丝起伏自然呼吸；
//! 5. **日系 PV 动感转场（`TransitionKind::LightLeak` / `BlurSlide` / `ZoomBlur`）**：
//!    黄昏暖色漏光、横甩动感模糊与变焦冲击无缝串联 4 个不同机位镜头。

use std::path::PathBuf;

use yanshi_animation::{
    build_hair_sway_mesh_warp, build_pv_camera, export_shot_sequence, AnimTrack, AnimationProject,
    AudioClip, BeatGrid, BlendMode, CastShadow, Easing, ExportFormat, ExportOptions, GoboPattern,
    Keyframe, LayerEffects, PaperLockMode, PostProcess, PvCameraPreset, Reflection, RimLight,
    ShotClip, ShotSequence, Track, TrackColorAdjust, TrackKind, Transform2D, TransitionClip,
    TransitionKind,
};

fn main() {
    let w = 960u32;
    let h = 540u32;
    let fps = 24u32;
    let grid = BeatGrid::new(120.0, 0.0, 4);
    let shot_frames = grid.beats_to_frames(6.0, fps); // 6 beats @ 120 BPM = 3.0s = 72 frames per shot

    let assets = "/tmp/pv_assets";
    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).expect("create output dir");
    let mp4_path = out_dir.join("pure2d_anime_pv_12s.mp4");

    // -------------------------------------------------------------------------
    // Shot 1 (0..72 帧): 黄昏天桥远景 → 景深变焦拉焦到漫步少女 + LightLeak 漏光切镜
    // -------------------------------------------------------------------------
    let s1_bg = Track {
        id: "s1_bg_bridge".into(),
        name: "黄昏天桥远景".into(),
        z_index: 0,
        depth: -1.0,
        parallax_factor: 0.65,
        content: TrackKind::BitmapRgba {
            source_layer_id: None,
            file_path: Some(format!("{assets}/pv_bg_bridge.png")),
            rgba_b64: String::new(),
            width: 960,
            height: 540,
        },
        ..Default::default()
    };

    // char_full_walk.png = 297x695 @ scale 0.56 ≈ 166x389; 立足天桥人行道 (tx: 295 -> 332, ty: 145)
    let mut s1_char = Track {
        id: "s1_girl_walk".into(),
        name: "天桥黄昏少女".into(),
        z_index: 15,
        depth: 0.0,
        parallax_factor: 1.0,
        transform: AnimTrack::from_keyframes(
            Transform2D::default(),
            vec![
                Keyframe {
                    frame: 0.0,
                    value: Transform2D {
                        tx: 288.0,
                        ty: 146.0,
                        sx: 0.54,
                        sy: 0.54,
                        opacity: 1.0,
                        ..Default::default()
                    },
                    easing: Easing::EaseInOutQuad,
                },
                Keyframe {
                    frame: (shot_frames - 1) as f32,
                    value: Transform2D {
                        tx: 326.0,
                        ty: 142.0,
                        sx: 0.56,
                        sy: 0.56,
                        opacity: 1.0,
                        ..Default::default()
                    },
                    easing: Easing::Linear,
                },
            ],
        ),
        content: TrackKind::BitmapRgba {
            source_layer_id: None,
            file_path: Some(format!("{assets}/char_full_walk.png")),
            rgba_b64: String::new(),
            width: 297,
            height: 695,
        },
        ..Default::default()
    };
    s1_char.effects = LayerEffects {
        defringe_strength: 0.88,
        color_adjust: Some(TrackColorAdjust {
            brightness: -0.02,
            contrast: 1.04,
            saturation: 1.05,
            hue_shift_deg: 0.0,
        }),
        tint_color: Some([255, 206, 152, 26]),
        rim_light: Some(RimLight {
            angle_deg: -40.0, // 右上落日强烈逆光轮廓
            follow_point_light: false,
            color: [255, 226, 160, 255],
            width_px: 6.0,
            intensity: 0.72,
        }),
        cast_shadow: Some(CastShadow {
            skew_x: -0.45, // 落日在右上方，阴影向左下投射匹配天桥栏杆影向！
            scale_y: 0.16,
            offset_y: -4.0,
            opacity: 0.46,
            blur_px: 5.5,
            color: [44, 28, 22, 255],
        }),
        reflection: Some(Reflection {
            gap_px: 0.0,
            height_ratio: 0.14,
            opacity: 0.08,
            blur_px: 3.0,
        }),
        mesh_warp: Some(build_hair_sway_mesh_warp(shot_frames, 7.5, 2.5, 1.5)),
        ..Default::default()
    };

    let s1_rays = Track {
        id: "s1_sunset_rays".into(),
        name: "天桥落日丁达尔光束".into(),
        z_index: 30,
        blend_mode: BlendMode::Screen,
        transform: AnimTrack::constant(Transform2D {
            opacity: 0.22,
            ..Default::default()
        }),
        content: TrackKind::VolumetricRays {
            canvas_w: w,
            canvas_h: h,
            origin_x: 640.0,
            origin_y: 120.0,
            angle_deg: 138.0,
            spread_deg: 46.0,
            ray_count: 7,
            length: 760.0,
            color: [255, 214, 146, 220],
            intensity: 0.85,
            shimmer_hz: 0.35,
            dust_strength: 0.55,
            seed: 202601,
        },
        ..Default::default()
    };

    let shot1 = AnimationProject {
        title: "PV Shot 1: Golden-Hour Overpass Rack Focus".into(),
        width: w,
        height: h,
        fps,
        total_frames: shot_frames,
        background_rgba: [248, 214, 172, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: build_pv_camera(
            w,
            h,
            shot_frames,
            PvCameraPreset::RackFocusPull {
                start_focus: -1.0,
                end_focus: 0.0,
                dof_strength: 6.5,
                start_zoom: 1.04,
                end_zoom: 1.12,
            },
        ),
        tracks: vec![s1_bg, s1_char, s1_rays],
        markers: grid.generate_markers(shot_frames, fps),
        post_process: PostProcess {
            vignette_strength: 0.18,
            warmth: 0.08,
            bloom_strength: 0.10,
            ..Default::default()
        },
        post_process_keyframes: Vec::new(),
        transitions: Vec::new(),
        variables: std::collections::HashMap::new(),
    };

    // -------------------------------------------------------------------------
    // Shot 2 (72..144 帧): 巷口铁丝网半身特写 + 世界空间 GoboShadow 同时落在墙与人物身上 + 荷兰角漂移
    // -------------------------------------------------------------------------
    let s2_bg = Track {
        id: "s2_bg_alley".into(),
        name: "巷口混凝土墙背景".into(),
        z_index: 0,
        depth: -0.7,
        parallax_factor: 0.78,
        content: TrackKind::BitmapRgba {
            source_layer_id: None,
            file_path: Some(format!("{assets}/pv_bg_alley.png")),
            rgba_b64: String::new(),
            width: 960,
            height: 540,
        },
        ..Default::default()
    };

    // char_waist_34.png = 342x706 @ scale 0.82 ≈ 280x579; 半身大特写靠右构图
    let mut s2_char = Track {
        id: "s2_girl_waist".into(),
        name: "巷口黄昏少女半身".into(),
        z_index: 16,
        depth: 0.0,
        parallax_factor: 1.0,
        transform: AnimTrack::from_keyframes(
            Transform2D::default(),
            vec![
                Keyframe {
                    frame: 0.0,
                    value: Transform2D {
                        tx: 342.0,
                        ty: 28.0,
                        sx: 0.82,
                        sy: 0.82,
                        opacity: 1.0,
                        ..Default::default()
                    },
                    easing: Easing::EaseInOutQuad,
                },
                Keyframe {
                    frame: (shot_frames - 1) as f32,
                    value: Transform2D {
                        tx: 358.0,
                        ty: 22.0,
                        sx: 0.84,
                        sy: 0.84,
                        opacity: 1.0,
                        ..Default::default()
                    },
                    easing: Easing::Linear,
                },
            ],
        ),
        content: TrackKind::BitmapRgba {
            source_layer_id: None,
            file_path: Some(format!("{assets}/char_waist_34.png")),
            rgba_b64: String::new(),
            width: 342,
            height: 706,
        },
        ..Default::default()
    };
    s2_char.effects = LayerEffects {
        defringe_strength: 0.88,
        color_adjust: Some(TrackColorAdjust {
            brightness: -0.02,
            contrast: 1.05,
            saturation: 1.05,
            hue_shift_deg: 0.0,
        }),
        tint_color: Some([255, 204, 146, 28]),
        rim_light: Some(RimLight {
            angle_deg: -35.0,
            follow_point_light: false,
            color: [255, 224, 152, 255],
            width_px: 7.0,
            intensity: 0.78,
        }),
        mesh_warp: Some(build_hair_sway_mesh_warp(shot_frames, 9.0, 2.8, 1.25)),
        ..Default::default()
    };

    // 世界空间铁丝网 GoboShadow（z_index=32, Multiply）：同时斜切落在墙面与少女发丝/肩膀上！
    let s2_gobo = Track {
        id: "s2_gobo_fence".into(),
        name: "世界空间铁丝网投影遮罩".into(),
        z_index: 32,
        depth: 0.0,
        parallax_factor: 1.0,
        blend_mode: BlendMode::Multiply,
        transform: AnimTrack::constant(Transform2D {
            opacity: 0.34,
            ..Default::default()
        }),
        content: TrackKind::GoboShadow {
            canvas_w: w,
            canvas_h: h,
            pattern: GoboPattern::ChainLinkFence,
            angle_deg: 36.0,
            spacing_px: 48.0,
            bar_width_px: 5.5,
            softness_px: 6.0,
            shadow_color: [68, 48, 56, 220],
            drift_speed: 6.0,
        },
        ..Default::default()
    };

    let mut s2_cam = build_pv_camera(
        w,
        h,
        shot_frames,
        PvCameraPreset::DutchTiltDrift {
            start_deg: -3.2,
            end_deg: 1.6,
            pan_x: 24.0,
            zoom: 1.12,
        },
    );
    s2_cam.focus_depth = AnimTrack::constant(0.0);
    s2_cam.dof_strength = AnimTrack::constant(4.5);

    let shot2 = AnimationProject {
        title: "PV Shot 2: Alley Chain-Link Gobo & Dutch Tilt".into(),
        width: w,
        height: h,
        fps,
        total_frames: shot_frames,
        background_rgba: [244, 206, 162, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: s2_cam,
        tracks: vec![s2_bg, s2_char, s2_gobo],
        markers: grid.generate_markers(shot_frames, fps),
        post_process: PostProcess {
            vignette_strength: 0.22,
            warmth: 0.09,
            bloom_strength: 0.08,
            ..Default::default()
        },
        post_process_keyframes: Vec::new(),
        transitions: Vec::new(),
        variables: std::collections::HashMap::new(),
    };

    // -------------------------------------------------------------------------
    // Shot 3 (144..216 帧): 高空顶拍俯视大透视镜头 + 节拍冲击变焦 + 斜射微尘光束
    // -------------------------------------------------------------------------
    let s3_plate = Track {
        id: "s3_topdown_plate".into(),
        name: "高空顶拍黄昏街角画面".into(),
        z_index: 0,
        depth: 0.0,
        parallax_factor: 1.0,
        content: TrackKind::BitmapRgba {
            source_layer_id: None,
            file_path: Some(format!("{assets}/pv_shot_topdown.png")),
            rgba_b64: String::new(),
            width: 960,
            height: 540,
        },
        ..Default::default()
    };

    let s3_rays = Track {
        id: "s3_topdown_rays".into(),
        name: "顶拍斜阳尘埃光束".into(),
        z_index: 25,
        blend_mode: BlendMode::Screen,
        transform: AnimTrack::constant(Transform2D {
            opacity: 0.20,
            ..Default::default()
        }),
        content: TrackKind::VolumetricRays {
            canvas_w: w,
            canvas_h: h,
            origin_x: 840.0,
            origin_y: -30.0,
            angle_deg: 145.0,
            spread_deg: 44.0,
            ray_count: 6,
            length: 840.0,
            color: [255, 222, 156, 215],
            intensity: 0.9,
            shimmer_hz: 0.45,
            dust_strength: 0.65,
            seed: 202603,
        },
        ..Default::default()
    };

    let mut s3_cam = build_pv_camera(
        w,
        h,
        shot_frames,
        PvCameraPreset::WhipZoomBeat {
            start_zoom: 1.02,
            peak_zoom: 1.18,
            settle_zoom: 1.14,
        },
    );
    s3_cam.rotation_deg = AnimTrack::from_keyframes(
        -2.5,
        vec![
            Keyframe { frame: 0.0, value: -2.5, easing: Easing::EaseOutCubic },
            Keyframe { frame: (shot_frames - 1) as f32, value: 2.2, easing: Easing::Linear },
        ],
    );

    let shot3 = AnimationProject {
        title: "PV Shot 3: Bird's-Eye Top-Down Whip Zoom".into(),
        width: w,
        height: h,
        fps,
        total_frames: shot_frames,
        background_rgba: [240, 200, 155, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: s3_cam,
        tracks: vec![s3_plate, s3_rays],
        markers: grid.generate_markers(shot_frames, fps),
        post_process: PostProcess {
            vignette_strength: 0.24,
            warmth: 0.07,
            bloom_strength: 0.10,
            ..Default::default()
        },
        post_process_keyframes: Vec::new(),
        transitions: Vec::new(),
        variables: std::collections::HashMap::new(),
    };

    // -------------------------------------------------------------------------
    // Shot 4 (216..288 帧): 落日光学虚化正面大特写 + 2.5D 发丝轻拂 + 手持呼吸运镜 + 落日收尾
    // -------------------------------------------------------------------------
    let s4_bg = Track {
        id: "s4_bg_bokeh".into(),
        name: "落日焦外虚化背景".into(),
        z_index: 0,
        depth: -1.4,
        parallax_factor: 0.55,
        content: TrackKind::BitmapRgba {
            source_layer_id: None,
            file_path: Some(format!("{assets}/pv_bg_bridge.png")),
            rgba_b64: String::new(),
            width: 960,
            height: 540,
        },
        ..Default::default()
    };

    // char_closeup.png = 375x689 @ scale 0.86 ≈ 322x592; 居中大特写
    let mut s4_char = Track {
        id: "s4_girl_closeup".into(),
        name: "正面特写少女".into(),
        z_index: 16,
        depth: 0.0,
        parallax_factor: 1.0,
        transform: AnimTrack::from_keyframes(
            Transform2D::default(),
            vec![
                Keyframe {
                    frame: 0.0,
                    value: Transform2D {
                        tx: 318.0,
                        ty: 24.0,
                        sx: 0.86,
                        sy: 0.86,
                        opacity: 1.0,
                        ..Default::default()
                    },
                    easing: Easing::EaseInOutQuad,
                },
                Keyframe {
                    frame: (shot_frames - 1) as f32,
                    value: Transform2D {
                        tx: 314.0,
                        ty: 18.0,
                        sx: 0.88,
                        sy: 0.88,
                        opacity: 1.0,
                        ..Default::default()
                    },
                    easing: Easing::Linear,
                },
            ],
        ),
        content: TrackKind::BitmapRgba {
            source_layer_id: None,
            file_path: Some(format!("{assets}/char_closeup.png")),
            rgba_b64: String::new(),
            width: 375,
            height: 689,
        },
        ..Default::default()
    };
    s4_char.effects = LayerEffects {
        defringe_strength: 0.90,
        color_adjust: Some(TrackColorAdjust {
            brightness: -0.01,
            contrast: 1.05,
            saturation: 1.06,
            hue_shift_deg: 0.0,
        }),
        tint_color: Some([255, 208, 158, 24]),
        rim_light: Some(RimLight {
            angle_deg: -90.0, // 顶部黄昏逆光发丝金边
            follow_point_light: false,
            color: [255, 232, 174, 255],
            width_px: 8.0,
            intensity: 0.82,
        }),
        mesh_warp: Some(build_hair_sway_mesh_warp(shot_frames, 8.5, 2.2, 1.5)),
        ..Default::default()
    };

    let s4_rays = Track {
        id: "s4_golden_haze".into(),
        name: "落日逆光氛围光晕".into(),
        z_index: 30,
        blend_mode: BlendMode::Screen,
        transform: AnimTrack::constant(Transform2D {
            opacity: 0.24,
            ..Default::default()
        }),
        content: TrackKind::VolumetricRays {
            canvas_w: w,
            canvas_h: h,
            origin_x: 480.0,
            origin_y: -20.0,
            angle_deg: 90.0,
            spread_deg: 68.0,
            ray_count: 7,
            length: 620.0,
            color: [255, 212, 148, 215],
            intensity: 0.88,
            shimmer_hz: 0.40,
            dust_strength: 0.60,
            seed: 202604,
        },
        ..Default::default()
    };

    let mut s4_cam = build_pv_camera(
        w,
        h,
        shot_frames,
        PvCameraPreset::HandheldBreath {
            zoom: 1.08,
            amp_px: 5.5,
            rot_amp_deg: 0.85,
        },
    );
    s4_cam.focus_depth = AnimTrack::constant(0.0);
    s4_cam.dof_strength = AnimTrack::constant(6.5); // 背景深度 -1.4 -> ~9px 电影焦外散景！

    let shot4 = AnimationProject {
        title: "PV Shot 4: Sunset Portrait Bokeh & Hair Breeze".into(),
        width: w,
        height: h,
        fps,
        total_frames: shot_frames,
        background_rgba: [248, 212, 172, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: s4_cam,
        tracks: vec![s4_bg, s4_char, s4_rays],
        markers: grid.generate_markers(shot_frames, fps),
        post_process: PostProcess {
            vignette_strength: 0.22,
            warmth: 0.10,
            bloom_strength: 0.12,
            ..Default::default()
        },
        post_process_keyframes: Vec::new(),
        transitions: Vec::new(),
        variables: std::collections::HashMap::new(),
    };

    // -------------------------------------------------------------------------
    // 组装 4 镜头 12 秒踩点 PV 串片工程 + 混入 120 BPM 立体声 BGM！
    // -------------------------------------------------------------------------
    let sequence = ShotSequence {
        title: "Golden-Hour Anime PV (Pure 2D Multi-Shot Showcase)".into(),
        width: w,
        height: h,
        fps,
        shots: vec![
            ShotClip {
                id: "shot1_bridge_dof".into(),
                name: "镜1：黄昏天桥拉焦".into(),
                project: Some(shot1),
                project_path: None,
                transition_out: Some(TransitionClip {
                    start_frame: 0.0,
                    end_frame: 14.0,
                    kind: TransitionKind::LightLeak,
                    color: [255, 198, 118, 235],
                }),
            },
            ShotClip {
                id: "shot2_alley_gobo".into(),
                name: "镜2：巷口铁丝网光影遮罩".into(),
                project: Some(shot2),
                project_path: None,
                transition_out: Some(TransitionClip {
                    start_frame: 0.0,
                    end_frame: 10.0,
                    kind: TransitionKind::BlurSlide,
                    color: [255, 224, 176, 220],
                }),
            },
            ShotClip {
                id: "shot3_topdown_whip".into(),
                name: "镜3：高空顶拍节拍冲击".into(),
                project: Some(shot3),
                project_path: None,
                transition_out: Some(TransitionClip {
                    start_frame: 0.0,
                    end_frame: 12.0,
                    kind: TransitionKind::ZoomBlur,
                    color: [255, 210, 150, 220],
                }),
            },
            ShotClip {
                id: "shot4_closeup_bokeh".into(),
                name: "镜4：落日焦外正面特写".into(),
                project: Some(shot4),
                project_path: None,
                transition_out: None,
            },
        ],
        global_subtitle: None,
        audio_tracks: vec![AudioClip {
            path: format!("{assets}/pv_bgm_120bpm.wav"),
            start_sec: 0.0,
            trim_in_sec: 0.0,
            duration_sec: Some(12.0),
            volume: 0.92,
            fade_in_sec: 0.4,
            fade_out_sec: 1.0,
            loop_audio: false,
        }],
    };

    let report = export_shot_sequence(
        &sequence,
        &mp4_path,
        ExportOptions {
            format: ExportFormat::Mp4H264,
            crf: 18,
            ..Default::default()
        },
        None,
    )
    .expect("export pure2d_anime_pv_12s");

    println!(
        "Exported 12s Golden-Hour Anime PV: {} ({} shots, {} frames, {}x{} @ {}fps, {}ms)",
        report.output_path,
        report.total_shots,
        report.total_frames,
        report.width,
        report.height,
        report.fps,
        report.elapsed_ms
    );
}
