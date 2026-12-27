//! 纯净番剧/Live2D 质感 10 秒黄昏少女 PV（零缝合打斗特效、零低模占位）：
//! - 镜 1（0.0–4.0s）：夕阳天桥真分帧 4 关键帧步态循环（实画迈腿/摆臂/裙摆/双辫起伏 + 落地接触阴影 + 逆光勾边 + 缓推镜头）；
//! - 镜 2（4.0–10.0s）：6 秒 Live2D 级 11 层真实原画 `Puppet25D` 特写（肩颈呼吸 + 独立前刘海视差与微风物理 + 真 2.5D 转头/抬头五官视差 + 双眼裁切微动与两次自然眨眼 + 微笑嘴型 + 双麻花辫独立摆锤惯性甩动）。

use std::path::PathBuf;

use yanshi_animation::{
    build_pv_camera, export_shot_sequence, AnimationProject, AudioClip, BlendMode, Camera2D,
    CastShadow, Easing, ExportFormat, ExportOptions, LayerEffects, LoopMode, PaperLockMode,
    ParamBinding, ParamTarget, PartMesh, PartTexture, PostProcess, Puppet25D, PuppetParam,
    PuppetPart, PuppetPhysics, PvCameraPreset, RimLight, ShotClip, ShotSequence, Track, TrackKind,
    Transform2D, TransitionClip, TransitionKind,
};

fn new_proj(title: &str, w: u32, h: u32, fps: u32, total_frames: u32) -> AnimationProject {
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
    let bg_dir = "/tmp/pv_v2_assets";
    let clean_dir = "/tmp/pv_clean_assets";
    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).expect("mkdir out_dir");

    let bgm_path = "/tmp/pv_clean_sunset_bgm.wav";
    generate_gentle_sunset_bgm(bgm_path, 10.5);

    // ================= 镜 1（0.0–4.0s，96 帧）：夕阳天桥真分帧步态行走 =================
    let s1_frames = 96u32;
    let mut shot1 = new_proj("Shot 1 - True Multi-Frame Bridge Walk", w, h, fps, s1_frames);
    shot1.camera = build_pv_camera(
        w,
        h,
        s1_frames,
        PvCameraPreset::SlowPushIn {
            start_zoom: 1.00,
            end_zoom: 1.07,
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
            file_path: Some(format!("{bg_dir}/bg_bridge.png")),
            source_layer_id: None,
        },
        ..Track::default()
    });

    // 真分帧 4 帧步态序列（一拍四 = 6 步态帧/秒，自然迈步不滑冰！）
    let mut walk_seq = Track {
        id: "girl_walk_cycle".into(),
        name: "True 4-Frame Walk Cycle".into(),
        z_index: 10,
        content: TrackKind::BitmapSequence {
            canvas_w: 340,
            canvas_h: 720,
            frames_dir: None,
            frame_paths: vec![
                format!("{clean_dir}/walk_frames/walk_0001.png"),
                format!("{clean_dir}/walk_frames/walk_0002.png"),
                format!("{clean_dir}/walk_frames/walk_0003.png"),
                format!("{clean_dir}/walk_frames/walk_0004.png"),
            ],
            hold: 4,
            loop_mode: LoopMode::Loop,
            start_frame_offset: 0,
            time_remap: None,
        },
        effects: LayerEffects {
            defringe_strength: 0.72,
            cast_shadow: Some(CastShadow {
                skew_x: 0.44,
                scale_y: 0.21,
                offset_y: -8.0,
                opacity: 0.44,
                blur_px: 5.5,
                color: [30, 18, 36, 255],
            }),
            rim_light: Some(RimLight {
                angle_deg: -30.0,
                follow_point_light: false,
                color: [255, 208, 142, 185],
                width_px: 2.8,
                intensity: 0.85,
            }),
            ..LayerEffects::default()
        },
        ..Track::default()
    };
    // 人物面朝左前方，沿桥面向左缓步前行（速度与迈步幅度匹配，无滑冰感）
    walk_seq.transform.set_keyframe(
        0.0,
        Transform2D {
            tx: 255.0,
            ty: 156.0,
            sx: 0.52,
            sy: 0.52,
            ..Transform2D::default()
        },
        Easing::Linear,
    );
    walk_seq.transform.set_keyframe(
        95.0,
        Transform2D {
            tx: 95.0,
            ty: 164.0,
            sx: 0.55,
            sy: 0.55,
            ..Transform2D::default()
        },
        Easing::Linear,
    );
    shot1.upsert_track(walk_seq);

    // ================= 镜 2（4.0–10.0s，144 帧）：6 秒 Live2D 级 11 层真实原画特写 =================
    let s2_frames = 144u32;
    let mut shot2 = new_proj("Shot 2 - Live2D 11-Layer Hero Portrait", w, h, fps, s2_frames);
    shot2.upsert_track(Track {
        id: "bg_bokeh".into(),
        name: "Static Bokeh Sunset Bridge".into(),
        z_index: 0,
        content: TrackKind::BitmapRgba {
            width: w,
            height: h,
            rgba_b64: String::new(),
            file_path: Some(format!("{bg_dir}/bg_bridge_bokeh.png")),
            source_layer_id: None,
        },
        ..Track::default()
    });

    let puppet = build_live2d_hero_puppet(w, h, &format!("{clean_dir}/puppet"));
    shot2.upsert_track(Track {
        id: "hero_puppet".into(),
        name: "Live2D 11-Layer Anime Girl".into(),
        z_index: 10,
        content: TrackKind::Puppet25D { puppet: Box::new(puppet) },
        effects: LayerEffects {
            defringe_strength: 0.45,
            rim_light: Some(RimLight {
                angle_deg: -24.0,
                follow_point_light: false,
                color: [255, 214, 154, 165],
                width_px: 2.4,
                intensity: 0.72,
            }),
            ..LayerEffects::default()
        },
        ..Track::default()
    });

    let seq = ShotSequence {
        title: "Clean Anime & Live2D Golden-Hour PV (10s)".into(),
        width: w,
        height: h,
        fps,
        shots: vec![
            ShotClip {
                id: "shot1_walk".into(),
                name: "Bridge Walk".into(),
                project_path: None,
                project: Some(shot1),
                transition_out: Some(TransitionClip {
                    kind: TransitionKind::LightLeak,
                    start_frame: 0.0,
                    end_frame: 12.0,
                    color: [255, 220, 165, 255],
                }),
            },
            ShotClip {
                id: "shot2_live2d".into(),
                name: "Live2D Hero".into(),
                project_path: None,
                project: Some(shot2),
                transition_out: None,
            },
        ],
        global_subtitle: None,
        audio_tracks: vec![AudioClip {
            path: bgm_path.into(),
            start_sec: 0.0,
            trim_in_sec: 0.0,
            duration_sec: None,
            volume: 0.65,
            fade_in_sec: 0.5,
            fade_out_sec: 0.8,
            loop_audio: false,
        }],
    };

    let out_mp4 = out_dir.join("anime_girl_pv_clean_10s.mp4");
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
    .expect("export clean anime PV");
    println!(
        "纯净番剧版渲染完成: {} ({}ms)",
        out_mp4.display(),
        t0.elapsed().as_millis()
    );
}

/// 11 层 Live2D 级真实原画 `Puppet25D`：
/// - 肩颈呼吸（Breath）+ 转头连带微倾肩
/// - 真 2.5D 转头（HeadYaw）与抬头（HeadPitch）五官视差错位
/// - 独立前刘海层（bangs_front）带前向 2.5D 视差 + 独立微风物理（PhysBangs）
/// - 双眼裁切微动 + 两次自然眨眼 + 微笑嘴型
/// - 双麻花辫独立摆锤物理（PhysBraidL/R）
fn build_live2d_hero_puppet(w: u32, h: u32, parts_dir: &str) -> Puppet25D {
    let mut p = Puppet25D::new("TwinBraids_Live2D_11Layer", w, h);
    let sc = 0.88f32;
    p.origin = [w as f32 * 0.5, 16.0 + 342.5 * sc];

    let img_cx = 183.5f32;
    let img_cy = 342.5f32;
    let to_local = |px: f32, py: f32| -> [f32; 2] { [(px - img_cx) * sc, (py - img_cy) * sc] };

    // 1. 躯干 + 颈部底座（随呼吸微抬、随歪头微倾肩）
    p.add_part(file_part(
        "torso_neck",
        None,
        1.0,
        &format!("{parts_dir}/torso_neck.png"),
        367.0 * sc,
        685.0 * sc,
        [0.0, 0.0],
        2,
        2,
        None,
    ));

    // 2. 头部主控枢轴（位于颈根 (184, 290)）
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

    let rel_head = |px: f32, py: f32| -> [f32; 2] {
        let lp = to_local(px, py);
        [lp[0] - neck_pivot[0], lp[1] - neck_pivot[1]]
    };

    // 3. 头部面具层（带精准眼眶镂空，z=6.5 盖在眼白/瞳孔/眼睑之上，天然遮罩眼眶边缘与上眼睑！）
    p.add_part(file_part(
        "head_base",
        Some("head_root"),
        3.0,
        &format!("{parts_dir}/head_base.png"),
        367.0 * sc,
        306.0 * sc,
        rel_head(183.5, 153.0),
        4,
        4,
        None,
    ));

    // 4. 左右眼白遮罩（54×36，精确对齐 (135, 187) 与 (233, 187)）
    p.add_part(file_part(
        "sclera_L",
        Some("head_root"),
        4.0,
        &format!("{parts_dir}/sclera_L.png"),
        54.0 * sc,
        36.0 * sc,
        rel_head(135.0, 187.0),
        2,
        2,
        None,
    ));
    p.add_part(file_part(
        "sclera_R",
        Some("head_root"),
        4.0,
        &format!("{parts_dir}/sclera_R.png"),
        54.0 * sc,
        36.0 * sc,
        rel_head(233.0, 187.0),
        2,
        2,
        None,
    ));

    // 5. 左右真实金色瞳孔（36×36，严格裁切在对应眼白内部）
    p.add_part(file_part(
        "iris_L",
        Some("sclera_L"),
        5.0,
        &format!("{parts_dir}/iris_L.png"),
        36.0 * sc,
        36.0 * sc,
        [0.0, 0.0],
        2,
        2,
        Some("sclera_L"),
    ));
    p.add_part(file_part(
        "iris_R",
        Some("sclera_R"),
        5.0,
        &format!("{parts_dir}/iris_R.png"),
        36.0 * sc,
        36.0 * sc,
        [0.0, 0.0],
        2,
        2,
        Some("sclera_R"),
    ));

    // 6. 左右上眼睑 + 深棕睫毛（66×44，静止收于眼眶上方，闭眼时向下闭合）
    p.add_part(file_part(
        "eyelid_L",
        Some("sclera_L"),
        6.0,
        &format!("{parts_dir}/eyelid_L.png"),
        66.0 * sc,
        44.0 * sc,
        [0.0, -34.0 * sc],
        4,
        2,
        Some("sclera_L"),
    ));
    p.add_part(file_part(
        "eyelid_R",
        Some("sclera_R"),
        6.0,
        &format!("{parts_dir}/eyelid_R.png"),
        66.0 * sc,
        44.0 * sc,
        [0.0, -34.0 * sc],
        4,
        2,
        Some("sclera_R"),
    ));

    // 7. 可形变嘴部（56×28，中心 (184, 254)）
    p.add_part(file_part(
        "mouth",
        Some("head_root"),
        6.6,
        &format!("{parts_dir}/mouth.png"),
        56.0 * sc,
        28.0 * sc,
        rel_head(184.0, 254.0),
        3,
        2,
        None,
    ));

    // 8. 独立前刘海层（176×120，中心 (184, 128)）——前向 2.5D 视差 + 独立微风飘动
    p.add_part(file_part(
        "bangs_front",
        Some("head_root"),
        6.8,
        &format!("{parts_dir}/bangs_front.png"),
        176.0 * sc,
        120.0 * sc,
        rel_head(184.0, 128.0),
        3,
        3,
        None,
    ));

    // 9. 左右真实双麻花辫（76×276，中心 (88, 388) 与 (280, 388)）——独立摆锤物理
    p.add_part(file_part(
        "braid_L",
        Some("head_root"),
        7.5,
        &format!("{parts_dir}/braid_L.png"),
        76.0 * sc,
        276.0 * sc,
        rel_head(88.0, 388.0),
        2,
        4,
        None,
    ));
    p.add_part(file_part(
        "braid_R",
        Some("head_root"),
        7.5,
        &format!("{parts_dir}/braid_R.png"),
        76.0 * sc,
        276.0 * sc,
        rel_head(280.0, 388.0),
        2,
        4,
        None,
    ));

    // ================= 参数绑定：真实 2.5D 立体视差 + 呼吸生命感 =================

    // (1) Breath（0..1）：胸肩柔和呼吸起伏
    let mut p_breath = PuppetParam::new_1d("Breath", 0.0, 1.0, 0.0, vec![0.0, 1.0]);
    p_breath.bindings.push(scalar_bind("torso_neck", ParamTarget::TranslateY, vec![0.0, -3.5 * sc]));
    p_breath.bindings.push(scalar_bind("torso_neck", ParamTarget::ScaleY, vec![1.0, 1.012]));
    p_breath.bindings.push(scalar_bind("head_root", ParamTarget::TranslateY, vec![0.0, -2.6 * sc]));
    p.add_param(p_breath);

    // (2) HeadYaw（-1..1）：真 2.5D 转头五官与前刘海视差错位 + 远近眼透视缩放
    let mut p_yaw = PuppetParam::new_1d("HeadYaw", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    p_yaw.bindings.push(scalar_bind("head_base", ParamTarget::TranslateX, vec![-4.0 * sc, 0.0, 4.0 * sc]));
    p_yaw.bindings.push(scalar_bind("sclera_L", ParamTarget::TranslateX, vec![-4.0 * sc, 0.0, 4.0 * sc]));
    p_yaw.bindings.push(scalar_bind("sclera_R", ParamTarget::TranslateX, vec![-4.0 * sc, 0.0, 4.0 * sc]));
    p_yaw.bindings.push(scalar_bind("mouth", ParamTarget::TranslateX, vec![-6.5 * sc, 0.0, 6.5 * sc]));
    p_yaw.bindings.push(scalar_bind("bangs_front", ParamTarget::TranslateX, vec![-6.0 * sc, 0.0, 6.0 * sc]));
    p_yaw.bindings.push(scalar_bind("braid_L", ParamTarget::TranslateX, vec![-2.5 * sc, 0.0, 5.5 * sc]));
    p_yaw.bindings.push(scalar_bind("braid_R", ParamTarget::TranslateX, vec![-5.5 * sc, 0.0, 2.5 * sc]));
    p.add_param(p_yaw);

    // (3) HeadPitch（-1..1）：抬头/微低头（五官与前刘海纵向视差大于脸底，自然露出颈部）
    let mut p_pitch = PuppetParam::new_1d("HeadPitch", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    p_pitch.bindings.push(scalar_bind("head_root", ParamTarget::TranslateY, vec![5.0 * sc, 0.0, -9.5 * sc]));
    p_pitch.bindings.push(scalar_bind("mouth", ParamTarget::TranslateY, vec![2.5 * sc, 0.0, -3.5 * sc]));
    p_pitch.bindings.push(scalar_bind("bangs_front", ParamTarget::TranslateY, vec![2.0 * sc, 0.0, -2.5 * sc]));
    p.add_param(p_pitch);

    // (4) HeadRoll（-1..1）：自然歪头 + 肩膀轻微联动倾斜
    let mut p_roll = PuppetParam::new_1d("HeadRoll", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    p_roll.bindings.push(scalar_bind("head_root", ParamTarget::RotateDeg, vec![-8.5, 0.0, 8.5]));
    p_roll.bindings.push(scalar_bind("torso_neck", ParamTarget::RotateDeg, vec![-1.5, 0.0, 1.5]));
    p.add_param(p_roll);

    // (5) EyeBallX / EyeBallY（瞳孔在眼白内平滑扫视）
    let mut p_ex = PuppetParam::new_1d("EyeBallX", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    p_ex.bindings.push(scalar_bind("iris_L", ParamTarget::TranslateX, vec![-7.0 * sc, 0.0, 7.0 * sc]));
    p_ex.bindings.push(scalar_bind("iris_R", ParamTarget::TranslateX, vec![-7.0 * sc, 0.0, 7.0 * sc]));
    p.add_param(p_ex);

    let mut p_ey = PuppetParam::new_1d("EyeBallY", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    p_ey.bindings.push(scalar_bind("iris_L", ParamTarget::TranslateY, vec![3.2 * sc, 0.0, -3.2 * sc]));
    p_ey.bindings.push(scalar_bind("iris_R", ParamTarget::TranslateY, vec![3.2 * sc, 0.0, -3.2 * sc]));
    p.add_param(p_ey);

    // (6) EyeOpen（0..1）：干净自然的弯弧上眼睑闭合（不压扁眼白，只下落眼睑！）
    let mut p_eo = PuppetParam::new_1d("EyeOpen", 0.0, 1.0, 1.0, vec![0.0, 1.0]);
    p_eo.bindings.push(scalar_bind("eyelid_L", ParamTarget::TranslateY, vec![28.0 * sc, 0.0]));
    p_eo.bindings.push(scalar_bind("eyelid_R", ParamTarget::TranslateY, vec![28.0 * sc, 0.0]));
    p.add_param(p_eo);

    // (7) MouthSmile（0..1）：柔和嘴角上扬微笑变形
    let mut p_sm = PuppetParam::new_1d("MouthSmile", 0.0, 1.0, 0.0, vec![0.0, 1.0]);
    let neutral = vec![[0.0f32, 0.0]; 12];
    let mut smile = vec![[0.0f32, 0.0]; 12];
    for r in 0..3 {
        smile[r * 4] = [-2.5 * sc, -3.4 * sc];
        smile[r * 4 + 3] = [2.5 * sc, -3.4 * sc];
    }
    smile[1] = [0.0, 0.8 * sc];
    smile[2] = [0.0, 0.8 * sc];
    smile[9] = [0.0, 2.2 * sc];
    smile[10] = [0.0, 2.2 * sc];
    p_sm.bindings.push(ParamBinding {
        part_id: "mouth".into(),
        target: ParamTarget::DeformMesh,
        scalar_values: vec![],
        deform_values: vec![neutral, smile],
    });
    p.add_param(p_sm);

    // (8) PhysBangs：独立前刘海微风摇曳
    let mut p_bangs = PuppetParam::new_1d("PhysBangs", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    let mut b_neg = vec![[0.0f32, 0.0]; 16];
    let mut b_pos = vec![[0.0f32, 0.0]; 16];
    for r in 0..4 {
        let wgt = (r as f32 / 3.0).powf(1.8);
        for c in 0..4 {
            b_neg[r * 4 + c] = [-3.5 * sc * wgt, -0.6 * sc * wgt];
            b_pos[r * 4 + c] = [3.5 * sc * wgt, -0.6 * sc * wgt];
        }
    }
    p_bangs.bindings.push(ParamBinding {
        part_id: "bangs_front".into(),
        target: ParamTarget::DeformMesh,
        scalar_values: vec![],
        deform_values: vec![b_neg, vec![[0.0, 0.0]; 16], b_pos],
    });
    p.add_param(p_bangs);
    p.add_physics(PuppetPhysics {
        id: "phys_bangs".into(),
        driver_part_id: "head_root".into(),
        output_param_id: "PhysBangs".into(),
        stiffness: 14.0,
        damping: 2.6,
        inertia_gain: 1.1,
        wind_strength: 0.42,
        wind_freq_hz: 0.95,
        wind_phase_rad: 0.3,
    });

    // (9) PhysBraidL / PhysBraidR：双麻花辫独立柔性摆锤
    for (param_id, part_id, rot_amp, amp_x) in [
        ("PhysBraidL", "braid_L", 9.5f32, 22.0f32 * sc),
        ("PhysBraidR", "braid_R", 9.5f32, 22.0f32 * sc),
    ] {
        let mut ph = PuppetParam::new_1d(param_id, -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
        ph.bindings.push(scalar_bind(part_id, ParamTarget::RotateDeg, vec![-rot_amp, 0.0, rot_amp]));
        let mut def_neg = vec![[0.0f32, 0.0]; 15];
        let mut def_pos = vec![[0.0f32, 0.0]; 15];
        for r in 0..5 {
            let wgt = (r as f32 / 4.0).powf(1.55);
            for c in 0..3 {
                def_neg[r * 3 + c] = [-amp_x * wgt, -wgt * 5.0 * sc];
                def_pos[r * 3 + c] = [amp_x * wgt, -wgt * 5.0 * sc];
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
        stiffness: 9.5,
        damping: 1.85,
        inertia_gain: 1.45,
        wind_strength: 0.34,
        wind_freq_hz: 0.85,
        wind_phase_rad: 0.0,
    });
    p.add_physics(PuppetPhysics {
        id: "phys_braid_r".into(),
        driver_part_id: "head_root".into(),
        output_param_id: "PhysBraidR".into(),
        stiffness: 9.0,
        damping: 1.80,
        inertia_gain: 1.45,
        wind_strength: 0.36,
        wind_freq_hz: 0.92,
        wind_phase_rad: 1.1,
    });

    // ================= 144 帧 (6.0s) 细腻番剧演技时间轴 =================
    p.set_param_keyframe("Breath", 0, 0.15, Easing::EaseInOutQuad);
    p.set_param_keyframe("Breath", 36, 0.95, Easing::EaseInOutQuad);
    p.set_param_keyframe("Breath", 72, 0.10, Easing::EaseInOutQuad);
    p.set_param_keyframe("Breath", 108, 0.92, Easing::EaseInOutQuad);
    p.set_param_keyframe("Breath", 143, 0.25, Easing::EaseInOutQuad);

    p.set_param_keyframe("HeadYaw", 0, 0.65, Easing::EaseInOutQuad);
    p.set_param_keyframe("HeadYaw", 26, 0.72, Easing::EaseInOutCubic);
    p.set_param_keyframe("HeadYaw", 60, -0.18, Easing::EaseInOutCubic);
    p.set_param_keyframe("HeadYaw", 108, -0.35, Easing::EaseInOutQuad);
    p.set_param_keyframe("HeadYaw", 143, -0.12, Easing::EaseOutQuad);

    p.set_param_keyframe("HeadPitch", 0, -0.22, Easing::EaseInOutQuad);
    p.set_param_keyframe("HeadPitch", 32, -0.18, Easing::EaseInOutCubic);
    p.set_param_keyframe("HeadPitch", 76, 0.68, Easing::EaseInOutCubic);
    p.set_param_keyframe("HeadPitch", 118, 0.28, Easing::EaseOutQuad);
    p.set_param_keyframe("HeadPitch", 143, 0.32, Easing::Linear);

    p.set_param_keyframe("HeadRoll", 0, -0.25, Easing::EaseInOutQuad);
    p.set_param_keyframe("HeadRoll", 48, -0.10, Easing::EaseInOutCubic);
    p.set_param_keyframe("HeadRoll", 96, 0.88, Easing::EaseInOutCubic);
    p.set_param_keyframe("HeadRoll", 143, 0.74, Easing::EaseOutQuad);

    p.set_param_keyframe("EyeBallX", 0, 0.85, Easing::EaseInOutQuad);
    p.set_param_keyframe("EyeBallX", 20, 0.85, Easing::EaseOutCubic);
    p.set_param_keyframe("EyeBallX", 30, 0.0, Easing::EaseInOutQuad);
    p.set_param_keyframe("EyeBallX", 143, 0.0, Easing::Linear);

    p.set_param_keyframe("EyeBallY", 0, -0.15, Easing::EaseInOutQuad);
    p.set_param_keyframe("EyeBallY", 58, 0.35, Easing::EaseInOutQuad);
    p.set_param_keyframe("EyeBallY", 98, 0.05, Easing::EaseOutQuad);
    p.set_param_keyframe("EyeBallY", 143, 0.05, Easing::Linear);

    p.set_param_keyframe("EyeOpen", 0, 1.0, Easing::Linear);
    p.set_param_keyframe("EyeOpen", 21, 1.0, Easing::EaseInQuad);
    p.set_param_keyframe("EyeOpen", 24, 0.0, Easing::EaseOutQuad);
    p.set_param_keyframe("EyeOpen", 28, 1.0, Easing::Linear);
    p.set_param_keyframe("EyeOpen", 88, 1.0, Easing::EaseInQuad);
    p.set_param_keyframe("EyeOpen", 92, 0.0, Easing::EaseOutQuad);
    p.set_param_keyframe("EyeOpen", 97, 1.0, Easing::Linear);
    p.set_param_keyframe("EyeOpen", 143, 1.0, Easing::Linear);

    p.set_param_keyframe("MouthSmile", 0, 0.0, Easing::Linear);
    p.set_param_keyframe("MouthSmile", 68, 0.12, Easing::EaseInOutCubic);
    p.set_param_keyframe("MouthSmile", 104, 1.0, Easing::EaseOutQuad);
    p.set_param_keyframe("MouthSmile", 143, 1.0, Easing::Linear);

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

fn generate_gentle_sunset_bgm(path: &str, dur_sec: f32) {
    let sr = 44100u32;
    let samples = (sr as f32 * dur_sec) as usize;
    let chords: &[[f32; 4]] = &[
        [261.63, 329.63, 392.00, 493.88], // Cmaj7
        [220.00, 261.63, 329.63, 392.00], // Am7
        [174.61, 220.00, 261.63, 329.63], // Fmaj7
        [196.00, 246.94, 293.66, 392.00], // G6
    ];
    let mut pcm = Vec::with_capacity(samples * 4);
    for i in 0..samples {
        let t = i as f32 / sr as f32;
        let beat = t * 1.5; // 90 BPM 温柔黄昏钢琴琶音
        let chord = chords[((beat as usize) / 4) % chords.len()];
        let bf = beat.fract();
        let pad_env = (-bf * 1.8).exp();
        let mut s = 0.0f32;
        for &f in &chord {
            s += (t * std::f32::consts::TAU * f).sin() * 0.095 * (0.55 + 0.45 * pad_env);
        }
        let arp_f = chord[(beat * 2.0) as usize % 4] * 2.0;
        let arp_env = (-(beat * 2.0).fract() * 5.2).exp();
        s += ((t * std::f32::consts::TAU * arp_f).sin()
            + 0.25 * (t * std::f32::consts::TAU * arp_f * 2.0).sin())
            * 0.11
            * arp_env;
        let val = (s.clamp(-0.92, 0.92) * 32767.0) as i16;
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
    std::fs::write(path, wav).expect("write gentle bgm");
}
