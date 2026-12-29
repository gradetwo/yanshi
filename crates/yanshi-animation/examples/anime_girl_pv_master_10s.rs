//! 迭代优化大师版 10 秒黄昏番剧 / Live2D 少女 PV：
//! - 镜 1（0.0–4.0s）：8 帧一拍二（12fps）夕阳融合调色步态序列 + 天桥纵深透视行进 + 紧贴鞋底接触阴影 + 柔和暖金光斑；
//! - 镜 2（4.0–10.0s）：14 层 Live2D 级 `Puppet25D` 特写：
//!   ① 100% 彻底闭合弯弧眨眼（无半闭犯困眼）；
//!   ② 独立可动双眉（随眨眼微沉、随回眸微扬）；
//!   ③ 真 2.5D 脸颊网格透视形变（`DeformMesh`）+ 独立后发反视差层；
//!   ④ 零重影独立前刘海微风物理 + 可见胸肩呼吸 + 夕阳柔光包裹与景深光斑 + 呼吸感缓推镜头。

use std::path::PathBuf;

use yanshi_animation::{
    build_pv_camera, export_shot_sequence, AnimationProject, AudioClip, BlendMode, Camera2D,
    CastShadow, Easing, ExportFormat, ExportOptions, LayerEffects, LoopMode, PaperLockMode,
    ParamBinding, ParamTarget, PartMesh, PartTexture, ParticleKind, PostProcess,
    Puppet25D, PuppetParam, PuppetPart, PuppetPhysics, PvCameraPreset, RimLight, ShotClip,
    ShotSequence, Track, TrackKind, Transform2D, TransitionClip, TransitionKind,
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
    let master_dir = "/tmp/pv_master_assets";
    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).expect("mkdir out_dir");

    let bgm_path = "/tmp/pv_master_sunset_bgm.wav";
    generate_gentle_sunset_bgm(bgm_path, 10.5);

    // ================= 镜 1（0.0–4.0s，96 帧）：8 帧一拍二夕阳融合步态行走 =================
    let s1_frames = 96u32;
    let mut shot1 = new_proj("Shot 1 - 8-Frame Sunset Walk", w, h, fps, s1_frames);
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

    let mut walk_seq = Track {
        id: "girl_walk8".into(),
        name: "8-Frame On-Twos Sunset Walk".into(),
        z_index: 10,
        content: TrackKind::BitmapSequence {
            canvas_w: 440,
            canvas_h: 720,
            frames_dir: None,
            frame_paths: (1..=8)
                .map(|i| format!("{master_dir}/walk8/walk_{i:04}.png"))
                .collect(),
            hold: 2, // 一拍二（12fps）丝滑番剧步态
            loop_mode: LoopMode::Loop,
            start_frame_offset: 0,
            time_remap: None,
        },
        effects: LayerEffects {
            defringe_strength: 0.72,
            cast_shadow: Some(CastShadow {
                skew_x: 0.42,
                scale_y: 0.19,
                offset_y: -6.0,
                opacity: 0.46,
                blur_px: 4.5,
                color: [34, 18, 38, 255],
            }),
            rim_light: Some(RimLight {
                angle_deg: -28.0,
                follow_point_light: false,
                color: [255, 204, 134, 210],
                width_px: 3.0,
                intensity: 0.92,
            }),
            ..LayerEffects::default()
        },
        ..Track::default()
    };
    // 沿桥面阳光水泥道自然向前左行进（透视尺度随靠近缓慢放大，贴合地面无滑冰）
    walk_seq.transform.set_keyframe(
        0.0,
        Transform2D {
            tx: 235.0,
            ty: 150.0,
            sx: 0.50,
            sy: 0.50,
            ..Transform2D::default()
        },
        Easing::Linear,
    );
    walk_seq.transform.set_keyframe(
        95.0,
        Transform2D {
            tx: 65.0,
            ty: 148.0,
            sx: 0.55,
            sy: 0.55,
            ..Transform2D::default()
        },
        Easing::Linear,
    );
    shot1.upsert_track(walk_seq);

    // 柔和夕阳景深微尘光斑（极轻透明，融入空气感）
    shot1.upsert_track(Track {
        id: "sunset_motes_1".into(),
        name: "Soft Golden Motes".into(),
        z_index: 16,
        blend_mode: BlendMode::Add,
        content: TrackKind::Particles {
            canvas_w: w,
            canvas_h: h,
            particle_kind: ParticleKind::Bokeh,
            seed: 2026,
            count: 22,
            color: [255, 218, 152, 72],
            secondary_color: Some([255, 190, 120, 48]),
            min_size: 2.5,
            max_size: 7.5,
            speed_px_per_sec: 16.0,
            drift_x: -14.0,
            drift_y: -8.0,
            region: None,
            sprite_path: None,
            sprite_b64: None,
            spin_deg_per_sec: 0.0,
            gravity_y: 0.0,
            turbulence_amp: 0.0,
            turbulence_freq: 0.0,
        },
        ..Track::default()
    });

    // ================= 镜 2（4.0–10.0s，144 帧）：14 层 Live2D 大师版特写 =================
    let s2_frames = 144u32;
    let mut shot2 = new_proj("Shot 2 - Live2D 14-Layer Master Portrait", w, h, fps, s2_frames);
    // 极轻呼吸感缓推镜头（打破“死静止壁纸感”）
    shot2.camera = build_pv_camera(
        w,
        h,
        s2_frames,
        PvCameraPreset::SlowPushIn {
            start_zoom: 1.00,
            end_zoom: 1.045,
        },
    );
    shot2.upsert_track(Track {
        id: "bg_bokeh".into(),
        name: "Bokeh Sunset Bridge".into(),
        z_index: 0,
        depth: -0.45,
        content: TrackKind::BitmapRgba {
            width: w,
            height: h,
            rgba_b64: String::new(),
            file_path: Some(format!("{bg_dir}/bg_bridge_bokeh.png")),
            source_layer_id: None,
        },
        ..Track::default()
    });

    // 后景柔和金橙虚化光斑（位于人物身后，增加景深层次）
    shot2.upsert_track(Track {
        id: "bg_motes".into(),
        name: "Background Bokeh Motes".into(),
        z_index: 4,
        blend_mode: BlendMode::Add,
        content: TrackKind::Particles {
            canvas_w: w,
            canvas_h: h,
            particle_kind: ParticleKind::Bokeh,
            seed: 707,
            count: 20,
            color: [255, 206, 138, 65],
            secondary_color: Some([255, 178, 112, 42]),
            min_size: 5.0,
            max_size: 14.0,
            speed_px_per_sec: 12.0,
            drift_x: -10.0,
            drift_y: -6.0,
            region: None,
            sprite_path: None,
            sprite_b64: None,
            spin_deg_per_sec: 0.0,
            gravity_y: 0.0,
            turbulence_amp: 0.0,
            turbulence_freq: 0.0,
        },
        ..Track::default()
    });

    let puppet = build_live2d_master_puppet(w, h, &format!("{master_dir}/puppet"));
    shot2.upsert_track(Track {
        id: "hero_puppet".into(),
        name: "Live2D 14-Layer Anime Girl".into(),
        z_index: 10,
        content: TrackKind::Puppet25D {
            puppet: Box::new(puppet),
        },
        effects: LayerEffects {
            defringe_strength: 0.45,
            rim_light: Some(RimLight {
                angle_deg: -24.0,
                follow_point_light: false,
                color: [255, 212, 148, 195],
                width_px: 2.8,
                intensity: 0.88,
            }),
            ..LayerEffects::default()
        },
        ..Track::default()
    });

    // 前景轻盈浮尘光点（从镜头前缓缓飘过，把人物真正“包”进黄昏空气里）
    shot2.upsert_track(Track {
        id: "fg_motes".into(),
        name: "Foreground Sunset Dust".into(),
        z_index: 16,
        blend_mode: BlendMode::Add,
        content: TrackKind::Particles {
            canvas_w: w,
            canvas_h: h,
            particle_kind: ParticleKind::Bokeh,
            seed: 909,
            count: 12,
            color: [255, 226, 168, 52],
            secondary_color: Some([255, 208, 142, 36]),
            min_size: 2.5,
            max_size: 8.5,
            speed_px_per_sec: 22.0,
            drift_x: -20.0,
            drift_y: -9.0,
            region: None,
            sprite_path: None,
            sprite_b64: None,
            spin_deg_per_sec: 0.0,
            gravity_y: 0.0,
            turbulence_amp: 0.0,
            turbulence_freq: 0.0,
        },
        ..Track::default()
    });

    let seq = ShotSequence {
        title: "Master Live2D & 8-Frame Anime Golden-Hour PV (10s)".into(),
        width: w,
        height: h,
        fps,
        shots: vec![
            ShotClip {
                id: "shot1_walk8".into(),
                name: "Bridge 8-Frame Walk".into(),
                project_path: None,
                project: Some(shot1),
                transition_out: Some(TransitionClip {
                    kind: TransitionKind::LightLeak,
                    start_frame: 0.0,
                    end_frame: 12.0,
                    color: [255, 218, 158, 255],
                }),
            },
            ShotClip {
                id: "shot2_live2d".into(),
                name: "Live2D 14-Layer Hero".into(),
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

    let out_mp4 = out_dir.join("anime_girl_pv_master_10s.mp4");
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
    .expect("export master anime PV");
    println!(
        "大师优化版渲染完成: {} ({}ms)",
        out_mp4.display(),
        t0.elapsed().as_millis()
    );
}

/// 14 层 Live2D 大师级 `Puppet25D`：
/// - 100% 彻底闭眼弯弧眨眼（无半闭犯困眼）
/// - 独立可动双眉（随眨眼下沉、随回眸扬起）
/// - 真 2.5D 脸颊网格透视形变（DeformMesh）+ 独立后发反视差层
/// - 零重影独立前刘海微风物理 + 可见胸肩呼吸 + 双麻花辫独立摆锤
fn build_live2d_master_puppet(w: u32, h: u32, parts_dir: &str) -> Puppet25D {
    let mut p = Puppet25D::new("TwinBraids_Live2D_14Layer_Master", w, h);
    let sc = 0.88f32;
    p.origin = [w as f32 * 0.5, 16.0 + 342.5 * sc];

    let img_cx = 183.5f32;
    let img_cy = 342.5f32;
    let to_local = |px: f32, py: f32| -> [f32; 2] { [(px - img_cx) * sc, (py - img_cy) * sc] };

    let neck_pivot = to_local(184.0, 290.0);
    let rel_head = |px: f32, py: f32| -> [f32; 2] {
        let lp = to_local(px, py);
        [lp[0] - neck_pivot[0], lp[1] - neck_pivot[1]]
    };

    // 0. 头部主控枢轴（位于颈根 (184, 290)）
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

    // 1. 独立后发体积层（位于躯干与头底之后，转头时做反向 2.5D 视差！）
    p.add_part(file_part(
        "back_hair",
        Some("head_root"),
        0.5,
        &format!("{parts_dir}/back_hair.png"),
        280.0 * sc,
        260.0 * sc,
        rel_head(184.0, 172.0),
        2,
        2,
        None,
    ));

    // 2. 躯干 + 颈部（已清除肩部辫影，带可见胸肩呼吸与歪头微倾肩）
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

    // 3. 头部底图（额头已干净补肤无重影，4×4 网格用于真 2.5D 转头脸颊透视挤压！）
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

    // 4. 左右眼白（56×38，裁切容器）
    p.add_part(file_part(
        "sclera_L",
        Some("head_root"),
        4.0,
        &format!("{parts_dir}/sclera_L.png"),
        56.0 * sc,
        38.0 * sc,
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
        56.0 * sc,
        38.0 * sc,
        rel_head(233.0, 187.0),
        2,
        2,
        None,
    ));

    // 5. 左右真实金色瞳孔（36×36，严格裁切在眼白内）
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

    // 6. 100% 彻底闭合上眼睑（68×52，严格裁切在眼白内，睁眼藏于上方 -43px，闭眼下落 +41px 彻底盖满整眼留下干净弯弧睫毛！）
    p.add_part(file_part(
        "eyelid_L",
        Some("sclera_L"),
        6.0,
        &format!("{parts_dir}/eyelid_L.png"),
        68.0 * sc,
        52.0 * sc,
        [0.0, -43.0 * sc],
        4,
        2,
        Some("sclera_L"),
    ));
    p.add_part(file_part(
        "eyelid_R",
        Some("sclera_R"),
        6.0,
        &format!("{parts_dir}/eyelid_R.png"),
        68.0 * sc,
        52.0 * sc,
        [0.0, -43.0 * sc],
        4,
        2,
        Some("sclera_R"),
    ));

    // 7. 独立可动双眉（48×18，位于眼眶上方 (135, 155) 与 (233, 155)）
    p.add_part(file_part(
        "brow_L",
        Some("head_root"),
        6.4,
        &format!("{parts_dir}/brow_L.png"),
        48.0 * sc,
        18.0 * sc,
        rel_head(135.0, 155.0),
        2,
        1,
        None,
    ));
    p.add_part(file_part(
        "brow_R",
        Some("head_root"),
        6.4,
        &format!("{parts_dir}/brow_R.png"),
        48.0 * sc,
        18.0 * sc,
        rel_head(233.0, 155.0),
        2,
        1,
        None,
    ));

    // 8. 可形变嘴部（56×28，中心 (184, 254)）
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

    // 9. 零重影独立前刘海（176×120，中心 (184, 128)，盖在已补肤的额头上自由微风飘动！）
    p.add_part(file_part(
        "bangs_front",
        Some("head_root"),
        6.9,
        &format!("{parts_dir}/bangs_front.png"),
        176.0 * sc,
        120.0 * sc,
        rel_head(184.0, 128.0),
        3,
        3,
        None,
    ));

    // 10. 左右双麻花辫（独立摆锤物理）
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

    // ================= Live2D 级 2.5D 参数绑定 =================

    // (1) Breath（0..1）：清晰可见的自然胸肩呼吸起伏
    let mut p_breath = PuppetParam::new_1d("Breath", 0.0, 1.0, 0.0, vec![0.0, 1.0]);
    p_breath.bindings.push(scalar_bind("torso_neck", ParamTarget::TranslateY, vec![0.0, -5.5 * sc]));
    p_breath.bindings.push(scalar_bind("torso_neck", ParamTarget::ScaleY, vec![0.0, 0.018]));
    p_breath.bindings.push(scalar_bind("head_root", ParamTarget::TranslateY, vec![0.0, -4.0 * sc]));
    p.add_param(p_breath);

    // (2) HeadYaw（-1..1）：真 2.5D 脸颊网格透视形变 + 后发反视差 + 五官与刘海前向视差！
    let mut p_yaw = PuppetParam::new_1d("HeadYaw", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    // 4×4 网格（5×5 = 25 顶点）：右转时右脸颊向内收窄、左脸颊微扩、下颌随动形成真实立体感
    let mut head_left = vec![[0.0f32, 0.0]; 25];
    let mut head_right = vec![[0.0f32, 0.0]; 25];
    for r in 0..5 {
        let vr = r as f32 / 4.0; // 0=头顶, 1=下颌
        let cheek_w = (vr * std::f32::consts::PI).sin(); // 中下脸颊形变最强
        for c in 0..5 {
            let vc = (c as f32 / 4.0) * 2.0 - 1.0; // -1=左缘, 0=中线, +1=右缘
            // 向右转头 (+1)：中线右移 +7px，右缘向内压缩 -5px（透视变窄），左缘微展
            let dx_r = (7.5 * (1.0 - vc.abs() * 0.65) - vc * 4.5 * cheek_w) * sc;
            let dy_r = (vc * 2.5 * cheek_w) * sc;
            head_right[r * 5 + c] = [dx_r, dy_r];
            head_left[r * 5 + c] = [-dx_r, -dy_r];
        }
    }
    p_yaw.bindings.push(ParamBinding {
        part_id: "head_base".into(),
        target: ParamTarget::DeformMesh,
        scalar_values: vec![],
        deform_values: vec![head_left, vec![[0.0, 0.0]; 25], head_right],
    });
    // 后发反方向视差（转头右看时，后发向左露出！）
    p_yaw.bindings.push(scalar_bind("back_hair", ParamTarget::TranslateX, vec![8.5 * sc, 0.0, -8.5 * sc]));
    // 五官与前刘海按深度分层前向视差
    p_yaw.bindings.push(scalar_bind("sclera_L", ParamTarget::TranslateX, vec![-9.5 * sc, 0.0, 9.0 * sc]));
    p_yaw.bindings.push(scalar_bind("sclera_R", ParamTarget::TranslateX, vec![-9.0 * sc, 0.0, 9.5 * sc]));
    p_yaw.bindings.push(scalar_bind("sclera_L", ParamTarget::ScaleX, vec![-0.08, 0.0, 0.04]));
    p_yaw.bindings.push(scalar_bind("sclera_R", ParamTarget::ScaleX, vec![0.04, 0.0, -0.08]));
    p_yaw.bindings.push(scalar_bind("brow_L", ParamTarget::TranslateX, vec![-9.5 * sc, 0.0, 9.0 * sc]));
    p_yaw.bindings.push(scalar_bind("brow_R", ParamTarget::TranslateX, vec![-9.0 * sc, 0.0, 9.5 * sc]));
    p_yaw.bindings.push(scalar_bind("mouth", ParamTarget::TranslateX, vec![-10.5 * sc, 0.0, 10.5 * sc]));
    p_yaw.bindings.push(scalar_bind("bangs_front", ParamTarget::TranslateX, vec![-12.5 * sc, 0.0, 12.5 * sc]));
    p_yaw.bindings.push(scalar_bind("braid_L", ParamTarget::TranslateX, vec![-2.5 * sc, 0.0, 7.0 * sc]));
    p_yaw.bindings.push(scalar_bind("braid_R", ParamTarget::TranslateX, vec![-7.0 * sc, 0.0, 2.5 * sc]));
    p.add_param(p_yaw);

    // (3) HeadPitch（-1..1）：抬头/微低头（五官与刘海纵向视差 + 眉毛微抬）
    let mut p_pitch = PuppetParam::new_1d("HeadPitch", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    p_pitch.bindings.push(scalar_bind("head_root", ParamTarget::TranslateY, vec![5.5 * sc, 0.0, -9.5 * sc]));
    p_pitch.bindings.push(scalar_bind("sclera_L", ParamTarget::TranslateY, vec![3.5 * sc, 0.0, -5.0 * sc]));
    p_pitch.bindings.push(scalar_bind("sclera_R", ParamTarget::TranslateY, vec![3.5 * sc, 0.0, -5.0 * sc]));
    p_pitch.bindings.push(scalar_bind("brow_L", ParamTarget::TranslateY, vec![3.0 * sc, 0.0, -6.5 * sc]));
    p_pitch.bindings.push(scalar_bind("brow_R", ParamTarget::TranslateY, vec![3.0 * sc, 0.0, -6.5 * sc]));
    p_pitch.bindings.push(scalar_bind("mouth", ParamTarget::TranslateY, vec![3.0 * sc, 0.0, -4.5 * sc]));
    p_pitch.bindings.push(scalar_bind("bangs_front", ParamTarget::TranslateY, vec![4.0 * sc, 0.0, -6.0 * sc]));
    p.add_param(p_pitch);

    // (4) HeadRoll（-1..1）：自然歪头 + 躯干肩部联动微倾
    let mut p_roll = PuppetParam::new_1d("HeadRoll", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    p_roll.bindings.push(scalar_bind("head_root", ParamTarget::RotateDeg, vec![-9.0, 0.0, 9.0]));
    p_roll.bindings.push(scalar_bind("torso_neck", ParamTarget::RotateDeg, vec![-2.6, 0.0, 2.6]));
    p.add_param(p_roll);

    // (5) EyeBallX / EyeBallY
    let mut p_ex = PuppetParam::new_1d("EyeBallX", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    p_ex.bindings.push(scalar_bind("iris_L", ParamTarget::TranslateX, vec![-7.0 * sc, 0.0, 7.0 * sc]));
    p_ex.bindings.push(scalar_bind("iris_R", ParamTarget::TranslateX, vec![-7.0 * sc, 0.0, 7.0 * sc]));
    p.add_param(p_ex);

    let mut p_ey = PuppetParam::new_1d("EyeBallY", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    p_ey.bindings.push(scalar_bind("iris_L", ParamTarget::TranslateY, vec![3.2 * sc, 0.0, -3.2 * sc]));
    p_ey.bindings.push(scalar_bind("iris_R", ParamTarget::TranslateY, vec![3.2 * sc, 0.0, -3.2 * sc]));
    p.add_param(p_ey);

    // (6) EyeOpen（0..1）：100% 彻底闭合弯弧眨眼 + 同步眉毛轻沉！
    let mut p_eo = PuppetParam::new_1d("EyeOpen", 0.0, 1.0, 1.0, vec![0.0, 1.0]);
    p_eo.bindings.push(scalar_bind("eyelid_L", ParamTarget::TranslateY, vec![42.0 * sc, 0.0]));
    p_eo.bindings.push(scalar_bind("eyelid_R", ParamTarget::TranslateY, vec![42.0 * sc, 0.0]));
    p_eo.bindings.push(scalar_bind("brow_L", ParamTarget::TranslateY, vec![4.2 * sc, 0.0]));
    p_eo.bindings.push(scalar_bind("brow_R", ParamTarget::TranslateY, vec![4.2 * sc, 0.0]));
    p.add_param(p_eo);

    // (7) MouthSmile（0..1）：嘴角柔和上扬 + 眉毛柔和微扬
    let mut p_sm = PuppetParam::new_1d("MouthSmile", 0.0, 1.0, 0.0, vec![0.0, 1.0]);
    let neutral = vec![[0.0f32, 0.0]; 12];
    let mut smile = vec![[0.0f32, 0.0]; 12];
    for r in 0..3 {
        smile[r * 4] = [-2.8 * sc, -3.8 * sc];
        smile[r * 4 + 3] = [2.8 * sc, -3.8 * sc];
    }
    smile[1] = [0.0, 0.9 * sc];
    smile[2] = [0.0, 0.9 * sc];
    smile[9] = [0.0, 2.4 * sc];
    smile[10] = [0.0, 2.4 * sc];
    p_sm.bindings.push(ParamBinding {
        part_id: "mouth".into(),
        target: ParamTarget::DeformMesh,
        scalar_values: vec![],
        deform_values: vec![neutral, smile],
    });
    p_sm.bindings.push(scalar_bind("brow_L", ParamTarget::TranslateY, vec![0.0, -2.5 * sc]));
    p_sm.bindings.push(scalar_bind("brow_R", ParamTarget::TranslateY, vec![0.0, -2.5 * sc]));
    p.add_param(p_sm);

    // (8) PhysBangs：零重影独立前刘海微风飘动
    let mut p_bangs = PuppetParam::new_1d("PhysBangs", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    let mut b_neg = vec![[0.0f32, 0.0]; 16];
    let mut b_pos = vec![[0.0f32, 0.0]; 16];
    for r in 0..4 {
        let wgt = (r as f32 / 3.0).powf(1.8);
        for c in 0..4 {
            b_neg[r * 4 + c] = [-6.5 * sc * wgt, -1.2 * sc * wgt];
            b_pos[r * 4 + c] = [6.5 * sc * wgt, -1.2 * sc * wgt];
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
        stiffness: 13.5,
        damping: 2.4,
        inertia_gain: 1.2,
        wind_strength: 0.48,
        wind_freq_hz: 0.92,
        wind_phase_rad: 0.2,
    });

    // (9) PhysBraidL / PhysBraidR：双麻花辫独立摆锤物理
    for (param_id, part_id, rot_amp, amp_x) in [
        ("PhysBraidL", "braid_L", 10.5f32, 24.0f32 * sc),
        ("PhysBraidR", "braid_R", 10.5f32, 24.0f32 * sc),
    ] {
        let mut ph = PuppetParam::new_1d(param_id, -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
        ph.bindings.push(scalar_bind(part_id, ParamTarget::RotateDeg, vec![-rot_amp, 0.0, rot_amp]));
        let mut def_neg = vec![[0.0f32, 0.0]; 15];
        let mut def_pos = vec![[0.0f32, 0.0]; 15];
        for r in 0..5 {
            let wgt = (r as f32 / 4.0).powf(1.55);
            for c in 0..3 {
                def_neg[r * 3 + c] = [-amp_x * wgt, -wgt * 5.5 * sc];
                def_pos[r * 3 + c] = [amp_x * wgt, -wgt * 5.5 * sc];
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
        stiffness: 9.2,
        damping: 1.8,
        inertia_gain: 1.5,
        wind_strength: 0.36,
        wind_freq_hz: 0.85,
        wind_phase_rad: 0.0,
    });
    p.add_physics(PuppetPhysics {
        id: "phys_braid_r".into(),
        driver_part_id: "head_root".into(),
        output_param_id: "PhysBraidR".into(),
        stiffness: 8.8,
        damping: 1.75,
        inertia_gain: 1.5,
        wind_strength: 0.38,
        wind_freq_hz: 0.92,
        wind_phase_rad: 1.1,
    });

    // ================= 144 帧 (6.0s) 细腻番剧演技时间轴 =================
    p.set_param_keyframe("Breath", 0, 0.12, Easing::EaseInOutQuad);
    p.set_param_keyframe("Breath", 36, 0.98, Easing::EaseInOutQuad);
    p.set_param_keyframe("Breath", 72, 0.10, Easing::EaseInOutQuad);
    p.set_param_keyframe("Breath", 108, 0.95, Easing::EaseInOutQuad);
    p.set_param_keyframe("Breath", 143, 0.22, Easing::EaseInOutQuad);

    p.set_param_keyframe("HeadYaw", 0, 0.78, Easing::EaseInOutQuad);
    p.set_param_keyframe("HeadYaw", 26, 0.82, Easing::EaseInOutCubic);
    p.set_param_keyframe("HeadYaw", 62, -0.22, Easing::EaseInOutCubic);
    p.set_param_keyframe("HeadYaw", 108, -0.45, Easing::EaseInOutQuad);
    p.set_param_keyframe("HeadYaw", 143, -0.15, Easing::EaseOutQuad);

    p.set_param_keyframe("HeadPitch", 0, -0.25, Easing::EaseInOutQuad);
    p.set_param_keyframe("HeadPitch", 32, -0.18, Easing::EaseInOutCubic);
    p.set_param_keyframe("HeadPitch", 76, 0.72, Easing::EaseInOutCubic);
    p.set_param_keyframe("HeadPitch", 118, 0.30, Easing::EaseOutQuad);
    p.set_param_keyframe("HeadPitch", 143, 0.34, Easing::Linear);

    p.set_param_keyframe("HeadRoll", 0, -0.28, Easing::EaseInOutQuad);
    p.set_param_keyframe("HeadRoll", 48, -0.10, Easing::EaseInOutCubic);
    p.set_param_keyframe("HeadRoll", 96, 0.92, Easing::EaseInOutCubic);
    p.set_param_keyframe("HeadRoll", 143, 0.78, Easing::EaseOutQuad);

    p.set_param_keyframe("EyeBallX", 0, 0.85, Easing::EaseInOutQuad);
    p.set_param_keyframe("EyeBallX", 20, 0.85, Easing::EaseOutCubic);
    p.set_param_keyframe("EyeBallX", 30, 0.0, Easing::EaseInOutQuad);
    p.set_param_keyframe("EyeBallX", 143, 0.0, Easing::Linear);

    p.set_param_keyframe("EyeBallY", 0, -0.15, Easing::EaseInOutQuad);
    p.set_param_keyframe("EyeBallY", 58, 0.35, Easing::EaseInOutQuad);
    p.set_param_keyframe("EyeBallY", 98, 0.05, Easing::EaseOutQuad);
    p.set_param_keyframe("EyeBallY", 143, 0.05, Easing::Linear);

    // 两次 100% 彻底闭合弯弧眨眼（第 24 帧 & 第 92 帧）
    p.set_param_keyframe("EyeOpen", 0, 1.0, Easing::Linear);
    p.set_param_keyframe("EyeOpen", 21, 1.0, Easing::EaseInQuad);
    p.set_param_keyframe("EyeOpen", 24, 0.0, Easing::EaseOutQuad);
    p.set_param_keyframe("EyeOpen", 28, 1.0, Easing::Linear);
    p.set_param_keyframe("EyeOpen", 88, 1.0, Easing::EaseInQuad);
    p.set_param_keyframe("EyeOpen", 92, 0.0, Easing::EaseOutQuad);
    p.set_param_keyframe("EyeOpen", 97, 1.0, Easing::Linear);
    p.set_param_keyframe("EyeOpen", 143, 1.0, Easing::Linear);

    p.set_param_keyframe("MouthSmile", 0, 0.0, Easing::Linear);
    p.set_param_keyframe("MouthSmile", 68, 0.14, Easing::EaseInOutCubic);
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
        [261.63, 329.63, 392.00, 493.88],
        [220.00, 261.63, 329.63, 392.00],
        [174.61, 220.00, 261.63, 329.63],
        [196.00, 246.94, 293.66, 392.00],
    ];
    let mut pcm = Vec::with_capacity(samples * 4);
    for i in 0..samples {
        let t = i as f32 / sr as f32;
        let beat = t * 1.5;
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
