//! 升级版 12 秒日系黄昏少女 PV（将全部新引擎能力应用到真实原画角色上）：
//! - 镜 1（0.0–3.0s）：天桥实景 + 真实原画行走角色 + `LayerEffects::smear` 速度残影 + 地面投影 + `CelSparks` 夕阳光尘；
//! - 镜 2（3.0–6.0s）：落日铁丝网小巷 + 真实 3/4 原画 + 世界空间 `GoboShadow(ChainLinkFence)` + 赛璐璐硬边 `CelSmoke` + 节拍 2 帧 `ImpactFrame`；
//! - 镜 3（6.0–9.0s）：真实日落天桥 + Tier 2 `TrackKind::Npr3DClip` 三渲二 360° 转身露背包与离心百褶裙飞扬 + `LightLeak` 转场；
//! - 镜 4（9.0–12.0s）：完全静止虚化天桥背景 + 将真实双麻花辫少女原画解剖拆层为 9 层 `Puppet25D`：
//!   真实金色瞳孔右瞟（被眼白裁切）→ 真实眨眼回正 → 抬头露颈 → 歪头微笑 + 两条真实麻花辫独立摆锤物理甩动！

use std::path::PathBuf;

use yanshi_animation::{
    build_pv_camera, export_shot_sequence, AnimationProject, AudioClip, BlendMode, Camera2D,
    CastShadow, CelFxKind, CelFxParams, Easing, ExportFormat, ExportOptions, GoboPattern,
    ImpactFrameParams, ImpactFrameStyle, LayerEffects, Npr3DClipSpec, PaperLockMode, ParamBinding,
    ParamTarget, PartMesh, PartTexture, PostProcess, Puppet25D, PuppetParam, PuppetPart,
    PuppetPhysics, PvCameraPreset, RimLight, ShotClip, ShotSequence, SmearConfig, Track,
    TrackKind, Transform2D, TransitionClip, TransitionKind,
};

fn new_proj(title: &str, w: u32, h: u32, fps: u32, total_frames: u32) -> AnimationProject {
    AnimationProject {
        title: title.into(),
        width: w,
        height: h,
        fps,
        total_frames,
        background_rgba: [24, 18, 28, 255],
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
    let assets = "/tmp/pv_v2_assets";
    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).expect("create output dir");
    let bgm_path = "/tmp/pv_v2_bgm_120bpm.wav";
    generate_pv_bgm(bgm_path, 12.2);

    let w = 960u32;
    let h = 540u32;
    let fps = 24u32;
    let shot_frames = 72u32; // 每镜 3.0s，共 4 镜 12.0s

    // ================= 镜 1：天桥行走 + SmearFrame + CelSparks + 地面投影 =================
    let mut shot1 = new_proj("Shot 1 - Bridge Walk & Smear", w, h, fps, shot_frames);
    shot1.camera = build_pv_camera(
        w,
        h,
        shot_frames,
        PvCameraPreset::SlowPushIn {
            start_zoom: 1.0,
            end_zoom: 1.09,
        },
    );
    shot1.upsert_track(Track {
        id: "bg_bridge".into(),
        name: "Bridge BG".into(),
        z_index: 0,
        depth: -0.4,
        content: TrackKind::BitmapRgba {
            width: w,
            height: h,
            rgba_b64: String::new(),
            file_path: Some(format!("{assets}/bg_bridge.png")),
            source_layer_id: None,
        },
        ..Track::default()
    });
    let mut walk_char = Track {
        id: "char_walk".into(),
        name: "Walking Girl with Smear".into(),
        z_index: 10,
        content: TrackKind::BitmapRgba {
            width: 289,
            height: 687,
            rgba_b64: String::new(),
            file_path: Some(format!("{assets}/char_walk.png")),
            source_layer_id: None,
        },
        effects: LayerEffects {
            defringe_strength: 0.7,
            cast_shadow: Some(CastShadow {
                skew_x: 0.45,
                scale_y: 0.22,
                offset_y: -8.0,
                opacity: 0.48,
                blur_px: 5.0,
                color: [26, 18, 32, 255],
            }),
            rim_light: Some(RimLight {
                angle_deg: -32.0,
                follow_point_light: false,
                color: [255, 206, 134, 210],
                width_px: 3.0,
                intensity: 0.9,
            }),
            smear: Some(SmearConfig {
                velocity_threshold_px: 4.5,
                stretch_factor: 1.45,
                echo_count: 5,
                tint_rgba: Some([255, 214, 152, 255]),
                opacity: 0.58,
            }),
            ..LayerEffects::default()
        },
        ..Track::default()
    };
    // 慢步起跑 → 节拍加速冲步触发金橙 SmearFrame 残影！
    walk_char.transform.set_keyframe(0.0, Transform2D { tx: 220.0, ty: 148.0, sx: 0.54, sy: 0.54, ..Transform2D::default() }, Easing::EaseInQuad);
    walk_char.transform.set_keyframe(36.0, Transform2D { tx: 270.0, ty: 146.0, sx: 0.56, sy: 0.56, ..Transform2D::default() }, Easing::EaseInCubic);
    walk_char.transform.set_keyframe(56.0, Transform2D { tx: 465.0, ty: 142.0, sx: 0.58, sy: 0.58, ..Transform2D::default() }, Easing::EaseOutCubic);
    walk_char.transform.set_keyframe(71.0, Transform2D { tx: 492.0, ty: 142.0, sx: 0.58, sy: 0.58, ..Transform2D::default() }, Easing::Linear);
    shot1.upsert_track(walk_char);

    shot1.upsert_track(Track {
        id: "sun_sparks".into(),
        name: "Sunset CelSparks".into(),
        z_index: 16,
        blend_mode: BlendMode::Add,
        content: TrackKind::CelFx {
            params: CelFxParams {
                canvas_w: w,
                canvas_h: h,
                kind: CelFxKind::CelSparks,
                start_frame: 36,
                duration_frames: 34,
                origin_uv: [0.46, 0.55],
                lit_color: [255, 236, 162, 220],
                shade_color: [255, 168, 92, 180],
                outline_color: [96, 48, 28, 140],
                count: 24,
                scale: 1.15,
                seed: 101,
            },
        },
        ..Track::default()
    });

    // ================= 镜 2：落日小巷 + 世界空间铁丝网 GoboShadow + CelSmoke + 2帧 ImpactFrame =================
    let mut shot2 = new_proj("Shot 2 - Alley Gobo & Impact", w, h, fps, shot_frames);
    shot2.camera = build_pv_camera(
        w,
        h,
        shot_frames,
        PvCameraPreset::DutchTiltDrift {
            start_deg: -2.5,
            end_deg: 2.2,
            pan_x: 24.0,
            zoom: 1.06,
        },
    );
    shot2.upsert_track(Track {
        id: "bg_alley".into(),
        name: "Alley BG".into(),
        z_index: 0,
        content: TrackKind::BitmapRgba {
            width: w,
            height: h,
            rgba_b64: String::new(),
            file_path: Some(format!("{assets}/bg_alley.png")),
            source_layer_id: None,
        },
        ..Track::default()
    });
    let mut waist_char = Track {
        id: "char_waist".into(),
        name: "Waist 3/4 Girl".into(),
        z_index: 10,
        content: TrackKind::BitmapRgba {
            width: 334,
            height: 702,
            rgba_b64: String::new(),
            file_path: Some(format!("{assets}/char_waist.png")),
            source_layer_id: None,
        },
        effects: LayerEffects {
            defringe_strength: 0.7,
            rim_light: Some(RimLight {
                angle_deg: -22.0,
                follow_point_light: false,
                color: [255, 194, 118, 225],
                width_px: 3.5,
                intensity: 1.0,
            }),
            ..LayerEffects::default()
        },
        ..Track::default()
    };
    waist_char.transform.set_keyframe(0.0, Transform2D { tx: 460.0, ty: 28.0, sx: 0.78, sy: 0.78, ..Transform2D::default() }, Easing::EaseInOutQuad);
    waist_char.transform.set_keyframe(71.0, Transform2D { tx: 438.0, ty: 20.0, sx: 0.82, sy: 0.82, ..Transform2D::default() }, Easing::Linear);
    shot2.upsert_track(waist_char);

    // 铁丝网 Gobo 统一光影（Multiply 焊在人物与墙面上！）
    shot2.upsert_track(Track {
        id: "gobo_fence".into(),
        name: "ChainLink Gobo".into(),
        z_index: 14,
        blend_mode: BlendMode::Multiply,
        content: TrackKind::GoboShadow {
            canvas_w: w,
            canvas_h: h,
            pattern: GoboPattern::ChainLinkFence,
            angle_deg: 24.0,
            spacing_px: 44.0,
            bar_width_px: 5.5,
            softness_px: 3.2,
            shadow_color: [38, 22, 44, 54],
            drift_speed: 12.0,
        },
        ..Track::default()
    });
    shot2.upsert_track(Track {
        id: "alley_smoke".into(),
        name: "CelSmoke Breeze".into(),
        z_index: 16,
        content: TrackKind::CelFx {
            params: CelFxParams {
                canvas_w: w,
                canvas_h: h,
                kind: CelFxKind::CelSmoke,
                start_frame: 20,
                duration_frames: 48,
                origin_uv: [0.32, 0.78],
                lit_color: [255, 228, 194, 195],
                shade_color: [186, 134, 146, 180],
                outline_color: [68, 38, 52, 160],
                count: 14,
                scale: 1.1,
                seed: 202,
            },
        },
        ..Track::default()
    });
    // 镜尾节拍重音：2 帧黑白放射冲击帧切入镜 3！
    shot2.upsert_track(Track {
        id: "impact_cut".into(),
        name: "Beat ImpactFrame".into(),
        z_index: 40,
        content: TrackKind::ImpactFrame {
            params: ImpactFrameParams {
                canvas_w: w,
                canvas_h: h,
                trigger_frames: vec![69],
                duration_frames: 2,
                center_uv: [0.58, 0.45],
                style: ImpactFrameStyle::BlackWhiteRadial,
                ray_count: 48,
                opacity: 0.94,
                seed: 303,
            },
        },
        ..Track::default()
    });

    // ================= 镜 3：真实天桥 + Tier 2 3D MToon 360° 转身露背包与离心百褶裙 =================
    let mut shot3 = new_proj("Shot 3 - 3D MToon 360 Twirl on Bridge", w, h, fps, shot_frames);
    shot3.upsert_track(Track {
        id: "bg_bridge_3".into(),
        name: "Sunset Bridge BG".into(),
        z_index: 0,
        content: TrackKind::BitmapRgba {
            width: w,
            height: h,
            rgba_b64: String::new(),
            file_path: Some(format!("{assets}/bg_bridge.png")),
            source_layer_id: None,
        },
        ..Track::default()
    });
    let mut girl3d = Track {
        id: "npr3d_twirl".into(),
        name: "3D MToon 360 Twirl".into(),
        z_index: 12,
        content: TrackKind::Npr3DClip {
            spec: Npr3DClipSpec {
                canvas_w: w,
                canvas_h: h,
                vrm_path: None,
                action_preset: "bridge_walk_twirl_360".into(),
                light_dir: [-0.62, 0.44, -0.65],
                rim_color: [255, 198, 118],
                fov_deg: 34.0,
                duration_sec: 3.0,
            },
        },
        effects: LayerEffects {
            cast_shadow: Some(CastShadow {
                skew_x: 0.46,
                scale_y: 0.22,
                offset_y: -6.0,
                opacity: 0.50,
                blur_px: 5.0,
                color: [34, 20, 38, 255],
            }),
            ..LayerEffects::default()
        },
        ..Track::default()
    };
    girl3d.transform.set_keyframe(0.0, Transform2D { tx: -60.0, ty: 24.0, ..Transform2D::default() }, Easing::Linear);
    shot3.upsert_track(girl3d);

    shot3.upsert_track(Track {
        id: "twirl_sparks".into(),
        name: "Twirl CelSparks".into(),
        z_index: 18,
        blend_mode: BlendMode::Add,
        content: TrackKind::CelFx {
            params: CelFxParams {
                canvas_w: w,
                canvas_h: h,
                kind: CelFxKind::CelSparks,
                start_frame: 32,
                duration_frames: 36,
                origin_uv: [0.46, 0.58],
                lit_color: [255, 240, 178, 230],
                shade_color: [255, 176, 108, 190],
                outline_color: [86, 44, 24, 120],
                count: 28,
                scale: 1.25,
                seed: 404,
            },
        },
        ..Track::default()
    });

    // ================= 镜 4（压轴）：真实双麻花辫少女原画 9 层 Puppet25D 特写！=================
    // 背景 100% 锁死静止，零镜头作弊，全靠原画拆层 2.5D 眼球转动、眨眼、抬头露颈、歪头微笑、双麻花辫摆锤物理！
    let mut shot4 = new_proj("Shot 4 - Real Art 9-Layer Puppet25D", w, h, fps, shot_frames);
    shot4.upsert_track(Track {
        id: "bg_bokeh_static".into(),
        name: "Static Bokeh Sunset Bridge".into(),
        z_index: 0,
        content: TrackKind::BitmapRgba {
            width: w,
            height: h,
            rgba_b64: String::new(),
            file_path: Some(format!("{assets}/bg_bridge_bokeh.png")),
            source_layer_id: None,
        },
        ..Track::default()
    });

    let real_puppet = build_real_art_girl_puppet(&format!("{assets}/parts"), 460, 540);
    let mut puppet_track = Track {
        id: "real_girl_puppet25d".into(),
        name: "Real Art 9-Layer Puppet25D".into(),
        z_index: 10,
        content: TrackKind::Puppet25D {
            puppet: Box::new(real_puppet),
        },
        effects: LayerEffects {
            rim_light: Some(RimLight {
                angle_deg: -145.0,
                follow_point_light: false,
                color: [255, 212, 146, 195],
                width_px: 3.0,
                intensity: 0.85,
            }),
            ..LayerEffects::default()
        },
        ..Track::default()
    };
    puppet_track.transform.set_keyframe(
        0.0,
        Transform2D {
            tx: (w as f32 - 460.0) * 0.5,
            ty: 0.0,
            ..Transform2D::default()
        },
        Easing::Linear,
    );
    shot4.upsert_track(puppet_track);

    // 拼接 4 镜序列（带黄金漏光 LightLeak 转场 + 120 BPM 立体声 BGM）
    let seq = ShotSequence {
        title: "Golden-Hour Anime Girl PV Upgraded".into(),
        width: w,
        height: h,
        fps,
        shots: vec![
            ShotClip {
                id: "shot1".into(),
                name: "Shot 1 - Bridge Walk & Smear".into(),
                project: Some(shot1),
                project_path: None,
                transition_out: Some(TransitionClip {
                    start_frame: 0.0,
                    end_frame: 10.0,
                    kind: TransitionKind::LightLeak,
                    color: [255, 206, 138, 235],
                }),
            },
            ShotClip {
                id: "shot2".into(),
                name: "Shot 2 - Alley Gobo & Impact".into(),
                project: Some(shot2),
                project_path: None,
                transition_out: None, // 用镜尾 2 帧 ImpactFrame 硬切进镜 3！
            },
            ShotClip {
                id: "shot3".into(),
                name: "Shot 3 - 3D MToon 360 Twirl".into(),
                project: Some(shot3),
                project_path: None,
                transition_out: Some(TransitionClip {
                    start_frame: 0.0,
                    end_frame: 12.0,
                    kind: TransitionKind::LightLeak,
                    color: [255, 218, 156, 240],
                }),
            },
            ShotClip {
                id: "shot4".into(),
                name: "Shot 4 - Real Art Puppet25D".into(),
                project: Some(shot4),
                project_path: None,
                transition_out: None,
            },
        ],
        global_subtitle: None,
        audio_tracks: vec![AudioClip {
            path: bgm_path.to_string(),
            start_sec: 0.0,
            trim_in_sec: 0.0,
            duration_sec: Some(12.0),
            volume: 0.90,
            fade_in_sec: 0.3,
            fade_out_sec: 0.7,
            loop_audio: false,
        }],
    };

    let mp4_path = out_dir.join("anime_girl_pv_upgraded_12s.mp4");
    let report = export_shot_sequence(
        &seq,
        &mp4_path,
        ExportOptions {
            format: ExportFormat::Mp4H264,
            crf: 18,
            ..Default::default()
        },
        None,
    )
    .expect("export upgraded 12s anime girl PV");

    println!(
        "渲染完成: {} ({} shots, {} 帧, {}x{} @ {}fps, {}ms)",
        report.output_path,
        report.total_shots,
        report.total_frames,
        report.width,
        report.height,
        report.fps,
        report.elapsed_ms
    );
}

/// 将解剖拆层后的真实双麻花辫少女 PNG 部件组装为 9 层 `Puppet25D`（像素坐标精确对齐 367x685 原图）。
fn build_real_art_girl_puppet(parts_dir: &str, cw: u32, ch: u32) -> Puppet25D {
    let mut p = Puppet25D::new("RealAnimeGirl25D", cw, ch);
    // 整体缩放 0.88 让 367x685 原图在 460x540 画布中构图饱满（露出头顶、双辫与蝴蝶结）
    let sc = 0.88f32;
    // 原图中心 (183.5, 342.5) 映射到人偶画布坐标，把头顶 (y=0) 放在画布 y=16 处
    p.origin = [cw as f32 * 0.5, 16.0 + 342.5 * sc];

    let img_cx = 183.5f32;
    let img_cy = 342.5f32;
    let to_local = |px: f32, py: f32| -> [f32; 2] { [(px - img_cx) * sc, (py - img_cy) * sc] };

    // 1. 躯干 + 颈部底座（静止锚定，抬头时颈部自然露出）
    p.add_part(file_part("torso_neck", None, 1.0, &format!("{parts_dir}/torso_neck.png"), 367.0 * sc, 685.0 * sc, [0.0, 0.0], 2, 2, None));

    // 2. 头部主控节点（枢轴设在颈根 `(184, 290)`，歪头和抬头都绕真实脖颈转动！）
    let neck_pivot = to_local(184.0, 290.0);
    p.add_part(PuppetPart {
        id: "head_root".into(),
        name: "HeadRoot".into(),
        parent_id: None,
        z_sort: 2.0,
        texture: PartTexture::default(),
        mesh: PartMesh::default(),
        base_offset: neck_pivot,
        base_rotation_deg: 0.0,
        base_scale: [1.0, 1.0],
        opacity: 1.0,
        blend_mode: BlendMode::SrcOver,
        clip_by_part_id: None,
        visible: true,
    });

    // 相对 neck_pivot 的局部坐标换算
    let rel_head = |px: f32, py: f32| -> [f32; 2] {
        let lp = to_local(px, py);
        [lp[0] - neck_pivot[0], lp[1] - neck_pivot[1]]
    };

    // 3. 真实原画头部（367x306，中心在 (183.5, 153.0)）
    p.add_part(file_part("head_base", Some("head_root"), 3.0, &format!("{parts_dir}/head_base.png"), 367.0 * sc, 306.0 * sc, rel_head(183.5, 153.0), 4, 4, None));

    // 4. 左右眼白遮罩（54x36，中心在 (135, 187) 与 (233, 187)）
    p.add_part(file_part("sclera_L", Some("head_root"), 4.0, &format!("{parts_dir}/sclera_L.png"), 54.0 * sc, 36.0 * sc, rel_head(135.0, 187.0), 2, 2, None));
    p.add_part(file_part("sclera_R", Some("head_root"), 4.0, &format!("{parts_dir}/sclera_R.png"), 54.0 * sc, 36.0 * sc, rel_head(233.0, 187.0), 2, 2, None));

    // 5. 左右真实金色虹膜（36x36，严格裁切在对应眼白内部！）
    p.add_part(file_part("iris_L", Some("sclera_L"), 5.0, &format!("{parts_dir}/iris_L.png"), 36.0 * sc, 36.0 * sc, [0.0, 0.0], 2, 2, Some("sclera_L")));
    p.add_part(file_part("iris_R", Some("sclera_R"), 5.0, &format!("{parts_dir}/iris_R.png"), 36.0 * sc, 36.0 * sc, [0.0, 0.0], 2, 2, Some("sclera_R")));

    // 6. 左右上眼睑 + 深棕睫毛（66x44，静止时收在眼眶上方，闭眼时向下闭合！）
    p.add_part(file_part("eyelid_L", Some("sclera_L"), 6.0, &format!("{parts_dir}/eyelid_L.png"), 66.0 * sc, 44.0 * sc, [0.0, -34.0 * sc], 4, 2, None));
    p.add_part(file_part("eyelid_R", Some("sclera_R"), 6.0, &format!("{parts_dir}/eyelid_R.png"), 66.0 * sc, 44.0 * sc, [0.0, -34.0 * sc], 4, 2, None));

    // 7. 真实嘴部贴片（56x28，中心在 (184, 254)，4x2 网格支持 MouthSmile 嘴角上扬微笑！）
    p.add_part(file_part("mouth", Some("head_root"), 6.5, &format!("{parts_dir}/mouth.png"), 56.0 * sc, 28.0 * sc, rel_head(184.0, 254.0), 4, 2, None));

    // 8. 两条真实编织麻花辫（76x276，中心在 (88, 388) 与 (280, 388)，2x4 弯曲网格 + 独立摆锤物理！）
    p.add_part(file_part("braid_L", Some("head_root"), 8.0, &format!("{parts_dir}/braid_L.png"), 76.0 * sc, 276.0 * sc, rel_head(88.0, 388.0), 2, 4, None));
    p.add_part(file_part("braid_R", Some("head_root"), 8.0, &format!("{parts_dir}/braid_R.png"), 76.0 * sc, 276.0 * sc, rel_head(280.0, 388.0), 2, 4, None));

    // ================= 参数空间绑定 =================

    // EyeBallX（真实金色虹膜在眼白内平滑左右转动）
    let mut eye_x = PuppetParam::new_1d("EyeBallX", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    for id in ["iris_L", "iris_R"] {
        eye_x.bindings.push(scalar_bind(id, ParamTarget::TranslateX, vec![-8.5 * sc, 0.0, 8.5 * sc]));
    }
    p.add_param(eye_x);

    // EyeOpen（1.0 睁眼 -> 0.0 完整闭眼：肤色眼皮+睫毛向下闭合盖住瞳孔）
    let mut eye_open = PuppetParam::new_1d("EyeOpen", 0.0, 1.0, 1.0, vec![0.0, 1.0]);
    for id in ["eyelid_L", "eyelid_R"] {
        eye_open.bindings.push(scalar_bind(id, ParamTarget::TranslateY, vec![28.0 * sc, 0.0]));
        eye_open.bindings.push(scalar_bind(id, ParamTarget::Opacity, vec![0.0, -0.98]));
    }
    p.add_param(eye_open);

    // HeadPitch（抬头：头部整体上移露出颈部 + 五官额外前向视差上移！）
    let mut pitch = PuppetParam::new_1d("HeadPitch", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    pitch.bindings.push(scalar_bind("head_root", ParamTarget::TranslateY, vec![10.0, 0.0, -14.0]));
    for id in ["sclera_L", "sclera_R", "mouth"] {
        pitch.bindings.push(scalar_bind(id, ParamTarget::TranslateY, vec![5.0, 0.0, -6.5]));
    }
    p.add_param(pitch);

    // HeadRoll（绕真实脖颈歪头！）
    let mut roll = PuppetParam::new_1d("HeadRoll", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    roll.bindings.push(scalar_bind("head_root", ParamTarget::RotateDeg, vec![-12.0, 0.0, 12.0]));
    p.add_param(roll);

    // MouthSmile（真实原画嘴部 4x2 网格嘴角上扬微笑变形！）
    let mut smile = PuppetParam::new_1d("MouthSmile", 0.0, 1.0, 0.0, vec![0.0, 1.0]);
    let mut mouth_def = vec![[0.0f32, 0.0]; 15];
    for r in 0..3 {
        for c in 0..5 {
            let u = (c as f32 / 4.0) - 0.5;
            mouth_def[r * 5 + c] = [u * 7.0, -(u * u) * 24.0 + (1.0 - 4.0 * u * u) * 3.0];
        }
    }
    smile.bindings.push(ParamBinding {
        part_id: "mouth".into(),
        target: ParamTarget::DeformMesh,
        scalar_values: vec![],
        deform_values: vec![vec![[0.0, 0.0]; 15], mouth_def],
    });
    p.add_param(smile);

    // 两条真实麻花辫的独立弯曲形变 + 摆锤物理！
    for (param_id, part_id, amp_x, rot_amp) in [
        ("PhysBraidL", "braid_L", 34.0f32, 10.0f32),
        ("PhysBraidR", "braid_R", 34.0f32, 10.0f32),
    ] {
        let mut ph = PuppetParam::new_1d(param_id, -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
        ph.bindings.push(scalar_bind(part_id, ParamTarget::RotateDeg, vec![-rot_amp, 0.0, rot_amp]));
        let mut def_neg = vec![[0.0f32, 0.0]; 15];
        let mut def_pos = vec![[0.0f32, 0.0]; 15];
        for r in 0..5 {
            let wgt = (r as f32 / 4.0).powf(1.55); // 辫根固定在耳后，辫梢甩动最大！
            for c in 0..3 {
                def_neg[r * 3 + c] = [-amp_x * wgt, -wgt * 6.0];
                def_pos[r * 3 + c] = [amp_x * wgt, -wgt * 6.0];
            }
        }
        ph.bindings.push(ParamBinding {
            part_id: part_id.into(),
            target: ParamTarget::DeformMesh,
            scalar_values: vec![],
            deform_values: vec![def_neg, vec![[0.0, 0.0]; 15], def_pos],
        });
        p.add_param(ph);
    }

    p.add_physics(PuppetPhysics {
        id: "phys_braid_l".into(),
        driver_part_id: "head_root".into(),
        output_param_id: "PhysBraidL".into(),
        stiffness: 10.5,
        damping: 2.0,
        inertia_gain: 1.45,
        wind_strength: 0.36,
        wind_freq_hz: 1.15,
        wind_phase_rad: 0.0,
    });
    p.add_physics(PuppetPhysics {
        id: "phys_braid_r".into(),
        driver_part_id: "head_root".into(),
        output_param_id: "PhysBraidR".into(),
        stiffness: 10.0,
        damping: 1.9,
        inertia_gain: 1.45,
        wind_strength: 0.38,
        wind_freq_hz: 1.22,
        wind_phase_rad: 0.9,
    });

    // ================= 72 帧 (3.0s) 精准微表情时间轴 =================
    // 眼球右瞟 -> 眨眼回正 -> 抬头露颈 -> 歪头微笑 + 双麻花辫滞后甩开！
    p.set_param_keyframe("EyeBallX", 0, 0.90, Easing::EaseInOutQuad);
    p.set_param_keyframe("EyeBallX", 14, 0.90, Easing::EaseOutCubic);
    p.set_param_keyframe("EyeBallX", 20, 0.0, Easing::EaseInOutQuad);
    p.set_param_keyframe("EyeBallX", 71, 0.0, Easing::Linear);

    p.set_param_keyframe("EyeOpen", 0, 1.0, Easing::Linear);
    p.set_param_keyframe("EyeOpen", 15, 1.0, Easing::EaseInQuad);
    p.set_param_keyframe("EyeOpen", 18, 0.0, Easing::EaseOutQuad);
    p.set_param_keyframe("EyeOpen", 22, 1.0, Easing::Linear);
    p.set_param_keyframe("EyeOpen", 54, 1.0, Easing::EaseInQuad);
    p.set_param_keyframe("EyeOpen", 57, 0.05, Easing::EaseOutQuad);
    p.set_param_keyframe("EyeOpen", 61, 1.0, Easing::Linear);

    p.set_param_keyframe("HeadPitch", 0, -0.15, Easing::EaseInOutQuad);
    p.set_param_keyframe("HeadPitch", 20, -0.10, Easing::EaseInOutCubic);
    p.set_param_keyframe("HeadPitch", 40, 0.92, Easing::EaseInOutCubic);
    p.set_param_keyframe("HeadPitch", 60, 0.30, Easing::EaseOutQuad);
    p.set_param_keyframe("HeadPitch", 71, 0.32, Easing::Linear);

    p.set_param_keyframe("HeadRoll", 0, -0.18, Easing::EaseInOutQuad);
    p.set_param_keyframe("HeadRoll", 34, -0.12, Easing::EaseInOutCubic);
    p.set_param_keyframe("HeadRoll", 58, 0.92, Easing::EaseOutCubic);
    p.set_param_keyframe("HeadRoll", 71, 0.80, Easing::Linear);

    p.set_param_keyframe("MouthSmile", 0, 0.0, Easing::Linear);
    p.set_param_keyframe("MouthSmile", 36, 0.08, Easing::EaseInOutCubic);
    p.set_param_keyframe("MouthSmile", 56, 1.0, Easing::EaseOutQuad);
    p.set_param_keyframe("MouthSmile", 71, 1.0, Easing::Linear);

    p
}

fn scalar_bind(part_id: &str, target: ParamTarget, vals: Vec<f32>) -> ParamBinding {
    ParamBinding {
        part_id: part_id.into(),
        target,
        scalar_values: vals,
        deform_values: vec![],
    }
}

#[allow(clippy::too_many_arguments)]
fn file_part(
    id: &str,
    parent: Option<&str>,
    z: f32,
    path: &str,
    w: f32,
    h: f32,
    offset: [f32; 2],
    cols: u32,
    rows: u32,
    clip: Option<&str>,
) -> PuppetPart {
    PuppetPart {
        id: id.into(),
        name: id.into(),
        parent_id: parent.map(|s| s.into()),
        z_sort: z,
        texture: PartTexture {
            width: 0,
            height: 0,
            rgba_b64: String::new(),
            file_path: Some(path.into()),
        },
        mesh: PartMesh::grid(w, h, cols, rows),
        base_offset: offset,
        base_rotation_deg: 0.0,
        base_scale: [1.0, 1.0],
        opacity: 1.0,
        blend_mode: BlendMode::SrcOver,
        clip_by_part_id: clip.map(|s| s.into()),
        visible: true,
    }
}

fn generate_pv_bgm(path: &str, dur_sec: f32) {
    let sr = 44100u32;
    let samples = (sr as f32 * dur_sec) as usize;
    let chords: &[[f32; 3]] = &[
        [261.63, 329.63, 392.00], // C
        [220.00, 261.63, 329.63], // Am
        [174.61, 220.00, 261.63], // F
        [196.00, 246.94, 293.66], // G
    ];
    let mut pcm = Vec::with_capacity(samples * 4);
    for i in 0..samples {
        let t = i as f32 / sr as f32;
        let beat = t * 2.0; // 120 BPM
        let chord = chords[((beat as usize) / 4) % chords.len()];
        let bf = beat.fract();
        let env = (-bf * 4.5).exp();
        let mut s = 0.0f32;
        for &f in &chord {
            s += (t * std::f32::consts::TAU * f).sin() * 0.13 * (0.45 + 0.55 * env);
        }
        let arp_f = chord[(beat * 2.0) as usize % 3] * 2.0;
        s += (t * std::f32::consts::TAU * arp_f).sin() * 0.11 * (-(beat * 2.0).fract() * 8.0).exp();
        let kick = (-bf * 18.0).exp();
        s += (t * std::f32::consts::TAU * (52.0 + 68.0 * kick)).sin() * 0.22 * kick;
        // 5.875s (镜 2 ImpactFrame 节拍重音) 叠加轻击瞬态
        if t >= 5.85 && t < 6.4 {
            let dt = t - 5.85;
            s += (-dt * 9.0).exp() * (dt * std::f32::consts::TAU * 72.0).sin() * 0.35;
        }
        let val = (s.clamp(-0.95, 0.95) * 32767.0) as i16;
        pcm.extend_from_slice(&val.to_le_bytes());
        pcm.extend_from_slice(&val.to_le_bytes());
    }
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&sr.to_le_bytes());
    wav.extend_from_slice(&(sr * 4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(&pcm);
    std::fs::write(path, wav).expect("write bgm wav");
}
