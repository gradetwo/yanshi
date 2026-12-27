//! 真实角色运动双层级实测演示（彻底告别“纸片人”）：
//! - Shot 1 (0.0s–3.5s, Tier 1): 16 层解剖拆分的 `Puppet25D` 参数化 2.5D 人偶（完全静止黄昏街景背景），
//!   精准复刻 ref2 镜头 1：眼球右瞟 → 眨眼回正 → 抬头 2.5D 视差（露颈/耳下沉） → 歪头微笑 + 独立刘海/侧发/红耳标摆锤物理！
//!   同时现场验证 Inochi2D `.inp` 二进制导出与导入闭环。
//! - Shot 2 (3.5s–7.5s, Tier 2): `TrackKind::Npr3DClip` 三渲二 MToon 3D 角色（日落大桥平移背景 + 地面投影），
//!   精准复刻 ref1 镜头 9：侧身迈步 → 180° 转身露双肩包 → 360° 旋转面向镜头 + 百褶裙离心飞扬 + 双麻花辫甩动！

use std::path::PathBuf;

use yanshi_animation::{
    encode_base64, export_inochi2d_inp_bytes, export_shot_sequence, import_inochi2d_inp_bytes,
    AnimationProject, AudioClip, Camera2D, PaperLockMode, PostProcess, BlendMode, CastShadow, Easing, ExportFormat, ExportOptions,
    LayerEffects, Npr3DClipSpec, ParamBinding, ParamTarget, PartMesh, PartTexture,
    Puppet25D, PuppetParam, PuppetPart, PuppetPhysics, RimLight, ShotClip, ShotSequence, Track,
    TrackKind, Transform2D, TransitionClip, TransitionKind,
};

fn new_proj(title: &str, w: u32, h: u32, fps: u32, total_frames: u32) -> AnimationProject {
    AnimationProject {
        title: title.into(),
        width: w,
        height: h,
        fps,
        total_frames,
        background_rgba: [0, 0, 0, 255],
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
    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).expect("create output dir");
    let bgm_path = "/tmp/anime_real_motion_bgm.wav";
    generate_upbeat_anime_bgm(bgm_path, 7.6);

    let w = 960u32;
    let h = 540u32;
    let fps = 24u32;

    // --- Shot 1: 16-layer Puppet25D replicating ref2 Shot 1 ---
    let puppet = build_16layer_elf_maid_puppet(520, 520);

    // 验证 Inochi2D .inp 二进制导出与再解析闭环
    let inp_bytes = export_inochi2d_inp_bytes(&puppet).expect("export Inochi2D .inp");
    let roundtrip = import_inochi2d_inp_bytes(&inp_bytes, 520, 520).expect("import Inochi2D .inp");
    println!(
        "[Inochi2D .inp 闭环验证] 导出 {} 字节，回读 {} 个部件 / {} 个参数 / {} 张贴图",
        inp_bytes.len(),
        roundtrip.puppet.parts.len(),
        roundtrip.puppet.parameters.len(),
        roundtrip.texture_count
    );

    let mut shot1 = new_proj("Shot 1 - 2.5D Puppet", w, h, fps, 84);
    let bg1_rgba = paint_dusk_street_bokeh_bg(w, h);
    shot1.upsert_track(Track {
        id: "bg_dusk_static".into(),
        name: "Static Dusk Street".into(),
        z_index: 0,
        content: TrackKind::BitmapRgba {
            width: w,
            height: h,
            rgba_b64: encode_base64(&bg1_rgba),
            file_path: None,
            source_layer_id: None,
        },
        ..Track::default()
    });
    let mut puppet_track = Track {
        id: "elf_maid_puppet".into(),
        name: "16-Layer 2.5D Puppet".into(),
        z_index: 10,
        content: TrackKind::Puppet25D {
            puppet: Box::new(puppet),
        },
        ..Track::default()
    };
    // 居中放置人偶画布（背景 100% 锁死静止，零镜头作弊）
    puppet_track.transform.set_keyframe(
        0.0,
        Transform2D {
            tx: (w as f32 - 520.0) * 0.5,
            ty: h as f32 - 500.0,
            ..Transform2D::default()
        },
        Easing::Linear,
    );
    puppet_track.effects = LayerEffects {
        rim_light: Some(RimLight {
            angle_deg: -145.0,
            follow_point_light: false,
            color: [255, 206, 152, 165],
            width_px: 2.5,
            intensity: 0.72,
        }),
        ..LayerEffects::default()
    };
    shot1.upsert_track(puppet_track);

    // --- Shot 2: Tier 2 3D MToon NPR 360° Bridge Walk & Twirl replicating ref1 Shot 9 ---
    let mut shot2 = new_proj("Shot 2 - 3D MToon 360 Twirl", w, h, fps, 96);
    let bg2_w = 1320u32;
    let bg2_rgba = paint_sunset_bridge_pan_bg(bg2_w, h);
    let mut bg2_track = Track {
        id: "bg_sunset_bridge".into(),
        name: "Sunset River Bridge".into(),
        z_index: 0,
        content: TrackKind::BitmapRgba {
            width: bg2_w,
            height: h,
            rgba_b64: encode_base64(&bg2_rgba),
            file_path: None,
            source_layer_id: None,
        },
        ..Track::default()
    };
    bg2_track.transform.set_keyframe(
        0.0,
        Transform2D { tx: 0.0, ty: 0.0, ..Transform2D::default() },
        Easing::EaseInOutQuad,
    );
    bg2_track.transform.set_keyframe(
        95.0,
        Transform2D { tx: -(bg2_w as f32 - w as f32), ty: 0.0, ..Transform2D::default() },
        Easing::Linear,
    );
    shot2.upsert_track(bg2_track);

    let mut girl3d_track = Track {
        id: "npr3d_girl_360".into(),
        name: "3D MToon Schoolgirl 360 Twirl".into(),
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
                duration_sec: 4.0,
            },
        },
        effects: LayerEffects {
            cast_shadow: Some(CastShadow {
                skew_x: 0.48,
                scale_y: 0.22,
                offset_y: -8.0,
                opacity: 0.50,
                blur_px: 5.0,
                color: [34, 20, 38, 255],
            }),
            ..LayerEffects::default()
        },
        ..Track::default()
    };
    girl3d_track.transform.set_keyframe(
        0.0,
        Transform2D { tx: 0.0, ty: 18.0, ..Transform2D::default() },
        Easing::Linear,
    );
    shot2.upsert_track(girl3d_track);

    // --- 拼接多镜头序列并混入立体声 BGM ---
    let seq = ShotSequence {
        title: "Anime Real Motion Showcase".into(),
        width: w,
        height: h,
        fps,
        shots: vec![
            ShotClip {
                id: "shot1_puppet25d".into(),
                name: "Shot 1 - 16-Layer 2.5D Puppet".into(),
                project: Some(shot1),
                project_path: None,
                transition_out: Some(TransitionClip {
                    start_frame: 0.0,
                    end_frame: 10.0,
                    kind: TransitionKind::LightLeak,
                    color: [255, 214, 152, 230],
                }),
            },
            ShotClip {
                id: "shot2_npr3d_360".into(),
                name: "Shot 2 - 3D MToon 360 Twirl".into(),
                project: Some(shot2),
                project_path: None,
                transition_out: None,
            },
        ],
        global_subtitle: None,
        audio_tracks: vec![AudioClip {
            path: bgm_path.to_string(),
            start_sec: 0.0,
            trim_in_sec: 0.0,
            duration_sec: Some(7.5),
            volume: 0.85,
            fade_in_sec: 0.25,
            fade_out_sec: 0.45,
            loop_audio: false,
        }],
    };

    let mp4_path = out_dir.join("anime_real_motion_showcase.mp4");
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
    .expect("export real motion showcase");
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

/// 构建 16 层解剖拆分 2.5D 蓝发精灵女仆人偶，复刻 ref2 镜头 1 完整微表情与物理表演。
fn build_16layer_elf_maid_puppet(cw: u32, ch: u32) -> Puppet25D {
    let mut p = Puppet25D::new("ElfMaid25D", cw, ch);
    p.origin = [cw as f32 * 0.5, ch as f32 * 0.54];

    // 1. 躯干/衣领（静止底座，仅随呼吸微动）
    let torso_tex = paint_torso_maid(320, 220);
    p.add_part(make_part("torso", None, 2.0, torso_tex, 320.0, 220.0, [0.0, 155.0], 2, 2, None));

    // 2. 颈部（挂在 torso 下，抬头时因头部上移而自然露出下巴阴影与脖颈！）
    let neck_tex = paint_neck(96, 120);
    p.add_part(make_part("neck", Some("torso"), 3.0, neck_tex, 96.0, 120.0, [0.0, -78.0], 2, 2, None));

    // 3. 头部主控空节点（承载 HeadRoll 与 HeadPitch 整体微倾）
    p.add_part(PuppetPart {
        id: "head_root".into(),
        name: "HeadRoot".into(),
        parent_id: None,
        z_sort: 4.0,
        texture: PartTexture::default(),
        mesh: PartMesh::default(),
        base_offset: [0.0, -18.0],
        base_rotation_deg: 0.0,
        base_scale: [1.0, 1.0],
        opacity: 1.0,
        blend_mode: BlendMode::SrcOver,
        clip_by_part_id: None,
        visible: true,
    });

    // 4. 后发（深度最靠后，视差与头部转动反向！）
    let back_hair_tex = paint_back_hair(320, 340);
    p.add_part(make_part("back_hair", Some("head_root"), 1.0, back_hair_tex, 320.0, 340.0, [0.0, 14.0], 4, 4, None));

    // 5. 左右精灵尖耳（抬头时反向微微下沉，强化 3D 仰视错觉）
    let ear_l = paint_elf_ear(92, 68, true);
    let ear_r = paint_elf_ear(92, 68, false);
    p.add_part(make_part("elf_ear_L", Some("head_root"), 5.0, ear_l, 92.0, 68.0, [-106.0, 12.0], 2, 2, None));
    p.add_part(make_part("elf_ear_R", Some("head_root"), 5.0, ear_r, 92.0, 68.0, [106.0, 12.0], 2, 2, None));

    // 6. 挂在左精灵耳上的红色长耳标（独立摆锤物理！）
    let tag_tex = paint_red_ear_tag(36, 94);
    p.add_part(make_part("red_ear_tag", Some("elf_ear_L"), 5.5, tag_tex, 36.0, 94.0, [-26.0, 48.0], 2, 4, None));

    // 7. 脸部底型（4x4 可形变网格，抬头时下巴轮廓上收）
    let face_tex = paint_face_base(210, 236);
    p.add_part(make_part("face_base", Some("head_root"), 6.0, face_tex, 210.0, 236.0, [0.0, 6.0], 4, 4, None));

    // 8. 腮红（裁切在 face_base 内部）
    let blush_tex = paint_blush(170, 44);
    p.add_part(make_part("blush", Some("head_root"), 6.5, blush_tex, 170.0, 44.0, [0.0, 32.0], 2, 2, Some("face_base")));

    // 9. 左右眼白（作为瞳孔的裁切遮罩！）
    let sclera_l = paint_sclera(64, 46, true);
    let sclera_r = paint_sclera(64, 46, false);
    p.add_part(make_part("sclera_L", Some("head_root"), 7.0, sclera_l, 64.0, 46.0, [-43.0, 6.0], 2, 2, None));
    p.add_part(make_part("sclera_R", Some("head_root"), 7.0, sclera_r, 64.0, 46.0, [43.0, 6.0], 2, 2, None));

    // 10. 左右蓝宝石瞳孔（严格裁切在对应眼白内部！EyeBallX/Y 移动绝不溢出眼眶）
    let iris_tex = paint_anime_iris(44, 44);
    p.add_part(make_part("iris_L", Some("sclera_L"), 8.0, iris_tex.clone(), 44.0, 44.0, [0.0, 2.0], 2, 2, Some("sclera_L")));
    p.add_part(make_part("iris_R", Some("sclera_R"), 8.0, iris_tex, 44.0, 44.0, [0.0, 2.0], 2, 2, Some("sclera_R")));

    // 11. 左右上眼睑+浓密睫毛（4x3 可形变网格，实现真实闭眼眨眼 & 弯眼笑）
    let lid_l = paint_upper_eyelid(76, 52, true);
    let lid_r = paint_upper_eyelid(76, 52, false);
    p.add_part(make_part("eyelid_L", Some("sclera_L"), 9.0, lid_l, 76.0, 52.0, [0.0, -8.0], 4, 2, None));
    p.add_part(make_part("eyelid_R", Some("sclera_R"), 9.0, lid_r, 76.0, 52.0, [0.0, -8.0], 4, 2, None));

    // 12. 左右眉毛
    let brow_l = paint_brow(58, 20, true);
    let brow_r = paint_brow(58, 20, false);
    p.add_part(make_part("brow_L", Some("head_root"), 10.0, brow_l, 58.0, 20.0, [-44.0, -28.0], 2, 2, None));
    p.add_part(make_part("brow_R", Some("head_root"), 10.0, brow_r, 58.0, 20.0, [44.0, -28.0], 2, 2, None));

    // 13. 鼻子（最高前向视差）
    let nose_tex = paint_nose(20, 22);
    p.add_part(make_part("nose", Some("head_root"), 10.2, nose_tex, 20.0, 22.0, [0.0, 32.0], 2, 2, None));

    // 14. 可变形嘴部（4x2 网格：MouthSmile 驱动嘴角上扬弯成甜美微笑！）
    let mouth_tex = paint_mouth(64, 28);
    p.add_part(make_part("mouth", Some("head_root"), 10.5, mouth_tex, 64.0, 28.0, [0.0, 62.0], 4, 2, None));

    // 15. 左右长侧发（独立摆锤物理 + 4行弯曲变形网格）
    let side_l = paint_side_hair_lock(88, 240, true);
    let side_r = paint_side_hair_lock(88, 240, false);
    p.add_part(make_part("side_hair_L", Some("head_root"), 12.0, side_l, 88.0, 240.0, [-94.0, 44.0], 2, 4, None));
    p.add_part(make_part("side_hair_R", Some("head_root"), 12.0, side_r, 88.0, 240.0, [94.0, 44.0], 2, 4, None));

    // 16. 三缕独立额前刘海 + 顶发（错峰风场吹动分缕！）
    let bangs_l = paint_bang_strand(104, 150, -1);
    let bangs_c = paint_bang_strand(116, 158, 0);
    let bangs_r = paint_bang_strand(104, 150, 1);
    p.add_part(make_part("bangs_L", Some("head_root"), 13.0, bangs_l, 104.0, 150.0, [-54.0, -80.0], 2, 4, None));
    p.add_part(make_part("bangs_C", Some("head_root"), 13.5, bangs_c, 116.0, 158.0, [0.0, -84.0], 2, 4, None));
    p.add_part(make_part("bangs_R", Some("head_root"), 13.0, bangs_r, 104.0, 150.0, [54.0, -80.0], 2, 4, None));

    // ================= 参数空间绑定（真 2.5D 视差 + 逐顶点网格形变）=================

    // A. EyeBallX（瞳孔左右转动，被眼白精确裁切）
    let mut eye_x = PuppetParam::new_1d("EyeBallX", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    for id in ["iris_L", "iris_R"] {
        eye_x.bindings.push(scalar_bind(id, ParamTarget::TranslateX, vec![-13.0, 0.0, 13.0]));
    }
    p.add_param(eye_x);

    // B. EyeOpen（0.0 = 紧闭，1.0 = 睁眼；使用 DeformMesh 压下上眼睑+缩小眼白纵向）
    let mut eye_open = PuppetParam::new_1d("EyeOpen", 0.0, 1.0, 1.0, vec![0.0, 1.0]);
    for id in ["sclera_L", "sclera_R"] {
        eye_open.bindings.push(scalar_bind(id, ParamTarget::ScaleY, vec![-0.88, 0.0]));
    }
    for id in ["eyelid_L", "eyelid_R"] {
        // 4x2 grid => 5x3 = 15 vertices; closed state pushes top/mid rows downward into a clean lash curve
        let mut closed_deform = vec![[0.0f32, 0.0]; 15];
        for r in 0..3 {
            for c in 0..5 {
                let u = (c as f32 / 4.0) - 0.5;
                let arch = (1.0 - 4.0 * u * u) * 5.0;
                closed_deform[r * 5 + c] = [0.0, 18.0 + arch - r as f32 * 4.5];
            }
        }
        eye_open.bindings.push(ParamBinding {
            part_id: id.into(),
            target: ParamTarget::DeformMesh,
            scalar_values: vec![],
            deform_values: vec![closed_deform, vec![[0.0, 0.0]; 15]],
        });
    }
    p.add_param(eye_open);

    // C. HeadPitch（-1 低头 .. +1 抬头：五官大幅上移、下巴轮廓上收、耳朵与后发反向下降、露出脖颈！）
    let mut pitch = PuppetParam::new_1d("HeadPitch", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    pitch.bindings.push(scalar_bind("head_root", ParamTarget::TranslateY, vec![16.0, 0.0, -22.0]));
    for id in ["bangs_L", "bangs_C", "bangs_R"] {
        pitch.bindings.push(scalar_bind(id, ParamTarget::TranslateY, vec![12.0, 0.0, -22.0]));
    }
    for id in ["sclera_L", "sclera_R", "brow_L", "brow_R"] {
        pitch.bindings.push(scalar_bind(id, ParamTarget::TranslateY, vec![15.0, 0.0, -20.0]));
        pitch.bindings.push(scalar_bind(id, ParamTarget::ScaleY, vec![-0.08, 0.0, -0.06]));
    }
    pitch.bindings.push(scalar_bind("nose", ParamTarget::TranslateY, vec![18.0, 0.0, -24.0]));
    pitch.bindings.push(scalar_bind("mouth", ParamTarget::TranslateY, vec![14.0, 0.0, -18.0]));
    pitch.bindings.push(scalar_bind("blush", ParamTarget::TranslateY, vec![14.0, 0.0, -18.0]));
    // 精灵耳与后发反向移动（抬头时耳朵下沉、后发显露更多下方轮廓）
    for id in ["elf_ear_L", "elf_ear_R"] {
        pitch.bindings.push(scalar_bind(id, ParamTarget::TranslateY, vec![-12.0, 0.0, 18.0]));
    }
    pitch.bindings.push(scalar_bind("back_hair", ParamTarget::TranslateY, vec![-14.0, 0.0, 22.0]));
    // 脸底 4x4 (25 vertices)：抬头时底部下巴顶点上抬收窄，低头时下巴下拉
    let mut face_down = vec![[0.0f32, 0.0]; 25];
    let mut face_up = vec![[0.0f32, 0.0]; 25];
    for r in 0..5 {
        let v = r as f32 / 4.0;
        for c in 0..5 {
            let u = (c as f32 / 4.0) - 0.5;
            if r >= 3 {
                face_up[r * 5 + c] = [-u * 8.0 * (v - 0.5), -16.0 * (v - 0.5)];
                face_down[r * 5 + c] = [u * 5.0 * (v - 0.5), 14.0 * (v - 0.5)];
            }
        }
    }
    pitch.bindings.push(ParamBinding {
        part_id: "face_base".into(),
        target: ParamTarget::DeformMesh,
        scalar_values: vec![],
        deform_values: vec![face_down, vec![[0.0, 0.0]; 25], face_up],
    });
    p.add_param(pitch);

    // D. HeadYaw（左右转头 2.5D 视差）
    let mut yaw = PuppetParam::new_1d("HeadYaw", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    for id in ["sclera_L", "sclera_R", "brow_L", "brow_R", "blush"] {
        yaw.bindings.push(scalar_bind(id, ParamTarget::TranslateX, vec![-18.0, 0.0, 18.0]));
    }
    yaw.bindings.push(scalar_bind("nose", ParamTarget::TranslateX, vec![-23.0, 0.0, 23.0]));
    yaw.bindings.push(scalar_bind("mouth", ParamTarget::TranslateX, vec![-17.0, 0.0, 17.0]));
    yaw.bindings.push(scalar_bind("face_base", ParamTarget::TranslateX, vec![-7.0, 0.0, 7.0]));
    yaw.bindings.push(scalar_bind("back_hair", ParamTarget::TranslateX, vec![12.0, 0.0, -12.0]));
    yaw.bindings.push(scalar_bind("elf_ear_L", ParamTarget::TranslateX, vec![10.0, 0.0, -6.0]));
    yaw.bindings.push(scalar_bind("elf_ear_R", ParamTarget::TranslateX, vec![6.0, 0.0, -10.0]));
    p.add_param(yaw);

    // E. HeadRoll（歪头旋转 + 整体轻微前倾缩放）
    let mut roll = PuppetParam::new_1d("HeadRoll", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    roll.bindings.push(scalar_bind("head_root", ParamTarget::RotateDeg, vec![-16.0, 0.0, 16.0]));
    roll.bindings.push(scalar_bind("head_root", ParamTarget::TranslateX, vec![-12.0, 0.0, 12.0]));
    p.add_param(roll);

    // F. MouthSmile（4x2 网格 = 15 顶点：嘴角两侧大幅上扬、中间微下沉形成甜美弧线，同时微抬下眼睑柔和笑眼）
    let mut smile = PuppetParam::new_1d("MouthSmile", 0.0, 1.0, 0.0, vec![0.0, 1.0]);
    let mut mouth_smile_def = vec![[0.0f32, 0.0]; 15];
    for r in 0..3 {
        for c in 0..5 {
            let u = (c as f32 / 4.0) - 0.5; // -0.5..+0.5
            let corner_lift = -(u * u) * 34.0;
            let mid_drop = (1.0 - 4.0 * u * u) * 4.5;
            let widen = u * 10.0;
            mouth_smile_def[r * 5 + c] = [widen, corner_lift + mid_drop];
        }
    }
    smile.bindings.push(ParamBinding {
        part_id: "mouth".into(),
        target: ParamTarget::DeformMesh,
        scalar_values: vec![],
        deform_values: vec![vec![[0.0, 0.0]; 15], mouth_smile_def],
    });
    smile.bindings.push(scalar_bind("blush", ParamTarget::Opacity, vec![-0.25, 0.25]));
    for id in ["brow_L", "brow_R"] {
        smile.bindings.push(scalar_bind(id, ParamTarget::TranslateY, vec![0.0, -5.0]));
    }
    p.add_param(smile);

    // G. 独立发丝 & 耳标物理参数（2x4 网格 = 15 顶点：越靠近发梢弯曲位移越大！）
    for (param_id, part_id, amp_x, rot_amp) in [
        ("PhysSideL", "side_hair_L", 28.0f32, 12.0f32),
        ("PhysSideR", "side_hair_R", 28.0f32, 12.0f32),
        ("PhysBangL", "bangs_L", 22.0f32, 8.0f32),
        ("PhysBangC", "bangs_C", 24.0f32, 9.0f32),
        ("PhysBangR", "bangs_R", 22.0f32, 8.0f32),
        ("PhysEarTag", "red_ear_tag", 26.0f32, 22.0f32),
    ] {
        let mut ph = PuppetParam::new_1d(param_id, -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
        ph.bindings.push(scalar_bind(part_id, ParamTarget::RotateDeg, vec![-rot_amp, 0.0, rot_amp]));
        let mut def_neg = vec![[0.0f32, 0.0]; 15];
        let mut def_pos = vec![[0.0f32, 0.0]; 15];
        for r in 0..5 {
            let weight = (r as f32 / 4.0).powf(1.65); // 发根固定，发梢甩动最大！
            for c in 0..3 {
                def_neg[r * 3 + c] = [-amp_x * weight, -weight * 4.0];
                def_pos[r * 3 + c] = [amp_x * weight, -weight * 4.0];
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

    // 挂载 6 条错峰阻尼摆锤物理链（头一动，侧发、三缕刘海、红耳标各自滞后甩动 + 微风飘扬！）
    for (id, out_param, stiff, damp, gain, wind, freq, phase) in [
        ("phys_side_l", "PhysSideL", 11.0, 2.2, 1.35, 0.28, 1.10, 0.0),
        ("phys_side_r", "PhysSideR", 10.5, 2.1, 1.35, 0.30, 1.15, 0.8),
        ("phys_bang_l", "PhysBangL", 15.0, 2.6, 1.15, 0.42, 1.55, 0.4),
        ("phys_bang_c", "PhysBangC", 14.0, 2.5, 1.20, 0.48, 1.40, 1.5),
        ("phys_bang_r", "PhysBangR", 15.5, 2.7, 1.15, 0.42, 1.60, 2.4),
        ("phys_eartag", "PhysEarTag", 9.0, 1.7, 1.85, 0.35, 1.25, 0.5),
    ] {
        p.add_physics(PuppetPhysics {
            id: id.into(),
            driver_part_id: "head_root".into(),
            output_param_id: out_param.into(),
            stiffness: stiff,
            damping: damp,
            inertia_gain: gain,
            wind_strength: wind,
            wind_freq_hz: freq,
            wind_phase_rad: phase,
        });
    }

    // ================= 精准复刻 ref2 镜头 1 表演时间轴 (84 帧 / 3.5s) =================
    // 1) 眼球：0..15 右瞟 → 18 瞬切回正盯镜头
    p.set_param_keyframe("EyeBallX", 0, 0.88, Easing::EaseInOutQuad);
    p.set_param_keyframe("EyeBallX", 14, 0.88, Easing::EaseOutCubic);
    p.set_param_keyframe("EyeBallX", 20, 0.0, Easing::EaseInOutQuad);
    p.set_param_keyframe("EyeBallX", 83, 0.0, Easing::Linear);

    // 2) 眨眼：16..23 干净利落一拍闭眼+睁眼，62..68 第二次柔和眨眼
    p.set_param_keyframe("EyeOpen", 0, 1.0, Easing::Linear);
    p.set_param_keyframe("EyeOpen", 16, 1.0, Easing::EaseInQuad);
    p.set_param_keyframe("EyeOpen", 19, 0.0, Easing::EaseOutQuad);
    p.set_param_keyframe("EyeOpen", 23, 1.0, Easing::Linear);
    p.set_param_keyframe("EyeOpen", 62, 1.0, Easing::EaseInQuad);
    p.set_param_keyframe("EyeOpen", 65, 0.05, Easing::EaseOutQuad);
    p.set_param_keyframe("EyeOpen", 69, 1.0, Easing::Linear);

    // 3) 抬头 2.5D 仰视（24..46 抬头 +0.92，随后 46..72 微回落至 +0.28）
    p.set_param_keyframe("HeadPitch", 0, -0.15, Easing::EaseInOutQuad);
    p.set_param_keyframe("HeadPitch", 22, -0.12, Easing::EaseInOutCubic);
    p.set_param_keyframe("HeadPitch", 44, 0.95, Easing::EaseInOutCubic);
    p.set_param_keyframe("HeadPitch", 68, 0.25, Easing::EaseOutQuad);
    p.set_param_keyframe("HeadPitch", 83, 0.30, Easing::Linear);

    // 4) 歪头 + 轻转（44..72 向右歪头 +0.85 并微左转 -0.35，激发出明显的头发与红耳标摆动！）
    p.set_param_keyframe("HeadRoll", 0, -0.15, Easing::EaseInOutQuad);
    p.set_param_keyframe("HeadRoll", 40, -0.10, Easing::EaseInOutCubic);
    p.set_param_keyframe("HeadRoll", 66, 0.88, Easing::EaseOutCubic);
    p.set_param_keyframe("HeadRoll", 83, 0.78, Easing::Linear);

    p.set_param_keyframe("HeadYaw", 0, 0.22, Easing::EaseInOutQuad);
    p.set_param_keyframe("HeadYaw", 38, 0.12, Easing::EaseInOutCubic);
    p.set_param_keyframe("HeadYaw", 66, -0.42, Easing::EaseOutCubic);
    p.set_param_keyframe("HeadYaw", 83, -0.35, Easing::Linear);

    // 5) 微笑（44 帧后嘴角自然上扬成甜美笑容）
    p.set_param_keyframe("MouthSmile", 0, 0.0, Easing::Linear);
    p.set_param_keyframe("MouthSmile", 42, 0.05, Easing::EaseInOutCubic);
    p.set_param_keyframe("MouthSmile", 64, 1.0, Easing::EaseOutQuad);
    p.set_param_keyframe("MouthSmile", 83, 1.0, Easing::Linear);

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
fn make_part(
    id: &str,
    parent: Option<&str>,
    z: f32,
    tex: (u32, u32, Vec<u8>),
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
            width: tex.0,
            height: tex.1,
            rgba_b64: encode_base64(&tex.2),
            file_path: None,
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

// ================= 高品质二次元赛璐璐部件绘制器（平滑抗锯齿 + 渐变 + 墨线）=================

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn blend_px(buf: &mut [u8], w: u32, x: u32, y: u32, r: u8, g: u8, b: u8, a: f32) {
    if a <= 1e-4 {
        return;
    }
    let idx = ((y * w + x) * 4) as usize;
    let sa = a.clamp(0.0, 1.0);
    let da = buf[idx + 3] as f32 / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 1e-5 {
        return;
    }
    let inv = 1.0 / out_a;
    buf[idx] = ((r as f32 * sa + buf[idx] as f32 * da * (1.0 - sa)) * inv).clamp(0.0, 255.0) as u8;
    buf[idx + 1] = ((g as f32 * sa + buf[idx + 1] as f32 * da * (1.0 - sa)) * inv).clamp(0.0, 255.0) as u8;
    buf[idx + 2] = ((b as f32 * sa + buf[idx + 2] as f32 * da * (1.0 - sa)) * inv).clamp(0.0, 255.0) as u8;
    buf[idx + 3] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
}

fn paint_torso_maid(w: u32, h: u32) -> (u32, u32, Vec<u8>) {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let nx = (x as f32 / w as f32 - 0.5) * 2.0;
            let ny = y as f32 / h as f32;
            // 柔和肩线弧度
            let shoulder_y = 0.14 + (nx * nx) * 0.24;
            let body_w = 0.62 + ny * 0.34;
            let d = (ny - shoulder_y).min(body_w - nx.abs());
            if ny >= shoulder_y - 0.02 && nx.abs() <= body_w + 0.02 {
                let alpha = smoothstep(-0.02, 0.015, d);
                // 深蓝女仆裙 + 白色花边围裙 + 领口蝴蝶结
                let is_apron = nx.abs() < 0.34 && ny > 0.22;
                let is_collar = nx.abs() < 0.26 && ny < 0.34 && ny > shoulder_y + 0.02;
                let is_ribbon = (nx * nx / 0.018 + (ny - 0.32).powi(2) / 0.009) < 1.0;
                let (r, g, b) = if is_ribbon {
                    (214, 58, 72)
                } else if is_collar || is_apron {
                    (246, 244, 250)
                } else {
                    (46, 54, 88)
                };
                let edge = smoothstep(0.0, 0.03, d);
                let cr = (r as f32 * (0.35 + 0.65 * edge)) as u8;
                let cg = (g as f32 * (0.35 + 0.65 * edge)) as u8;
                let cb = (b as f32 * (0.40 + 0.60 * edge)) as u8;
                blend_px(&mut buf, w, x, y, cr, cg, cb, alpha);
            }
        }
    }
    (w, h, buf)
}

fn paint_neck(w: u32, h: u32) -> (u32, u32, Vec<u8>) {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let ny = y as f32 / h as f32;
        for x in 0..w {
            let nx = (x as f32 / w as f32 - 0.5) * 2.0;
            let half_w = 0.54 + ny * 0.14;
            let d = half_w - nx.abs();
            if d > -0.05 {
                let a = smoothstep(-0.05, 0.04, d) * smoothstep(0.0, 0.08, ny);
                let chin_shadow = smoothstep(0.55, 0.15, ny);
                let r = (255.0 - chin_shadow * 36.0) as u8;
                let g = (224.0 - chin_shadow * 48.0) as u8;
                let b = (208.0 - chin_shadow * 42.0) as u8;
                let line = smoothstep(0.0, 0.09, d);
                blend_px(&mut buf, w, x, y, (r as f32 * (0.55 + 0.45 * line)) as u8, (g as f32 * (0.50 + 0.50 * line)) as u8, (b as f32 * (0.52 + 0.48 * line)) as u8, a);
            }
        }
    }
    (w, h, buf)
}

fn paint_back_hair(w: u32, h: u32) -> (u32, u32, Vec<u8>) {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let ny = (y as f32 / h as f32 - 0.48) * 2.0;
        for x in 0..w {
            let nx = (x as f32 / w as f32 - 0.5) * 2.0;
            let wave = (ny * 4.5 + nx * 2.0).sin() * 0.04;
            let rx = 0.78 + ny.max(0.0) * 0.18 + wave;
            let ry = 0.92;
            let dist = (nx / rx).powi(2) + (ny / ry).powi(2);
            if dist < 1.06 {
                let a = 1.0 - smoothstep(0.94, 1.04, dist);
                let grad = (y as f32 / h as f32).clamp(0.0, 1.0);
                let r = (56.0 + (1.0 - grad) * 28.0) as u8;
                let g = (104.0 + (1.0 - grad) * 44.0) as u8;
                let b = (168.0 + (1.0 - grad) * 46.0) as u8;
                blend_px(&mut buf, w, x, y, r, g, b, a);
            }
        }
    }
    (w, h, buf)
}

fn paint_elf_ear(w: u32, h: u32, left: bool) -> (u32, u32, Vec<u8>) {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let ny = (y as f32 / h as f32 - 0.52) * 2.0;
        for x in 0..w {
            let mut nx = x as f32 / w as f32;
            if !left {
                nx = 1.0 - nx;
            }
            // nx=0 是耳尖，nx=1 是耳根
            let tip_y = -0.35 * (1.0 - nx);
            let half_h = (nx.powf(0.65)) * 0.68;
            let d = half_h - (ny - tip_y).abs();
            if d > -0.06 && nx > 0.04 {
                let a = smoothstep(-0.06, 0.05, d) * smoothstep(0.04, 0.12, nx);
                let edge = smoothstep(0.0, 0.14, d);
                let r = (254.0 * (0.62 + 0.38 * edge)) as u8;
                let g = (218.0 * (0.52 + 0.48 * edge)) as u8;
                let b = (202.0 * (0.54 + 0.46 * edge)) as u8;
                blend_px(&mut buf, w, x, y, r, g, b, a);
            }
        }
    }
    (w, h, buf)
}

fn paint_red_ear_tag(w: u32, h: u32) -> (u32, u32, Vec<u8>) {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let ny = y as f32 / h as f32;
        for x in 0..w {
            let nx = (x as f32 / w as f32 - 0.5) * 2.0;
            // 顶部挂环 + 长方形红签（带金色小圆点，复刻 ref2 标志性红耳标）
            let in_rect = nx.abs() < 0.58 && ny > 0.10 && ny < 0.94;
            if in_rect {
                let edge = (0.58 - nx.abs()).min((ny - 0.10).min(0.94 - ny));
                let a = smoothstep(0.0, 0.06, edge);
                let is_dot = nx * nx + (ny - 0.78).powi(2) * 4.0 < 0.05;
                let (r, g, b) = if is_dot { (255, 224, 138) } else { (222, 46, 58) };
                blend_px(&mut buf, w, x, y, r, g, b, a);
            }
        }
    }
    (w, h, buf)
}

fn paint_face_base(w: u32, h: u32) -> (u32, u32, Vec<u8>) {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let ny = (y as f32 / h as f32 - 0.45) * 2.0;
        for x in 0..w {
            let nx = (x as f32 / w as f32 - 0.5) * 2.0;
            // 精致二次元瓜子脸轮廓：上半圆润，下半柔和收尖至下巴
            let rx = if ny > 0.1 {
                (0.84 - (ny - 0.1) * 0.44).max(0.18)
            } else {
                0.84
            };
            let dist = (nx / rx).powi(2) + (ny / 0.92).powi(2);
            if dist < 1.05 {
                let a = 1.0 - smoothstep(0.95, 1.03, dist);
                let outline = 1.0 - smoothstep(0.88, 0.96, dist);
                let warm_bot = (ny * 0.5 + 0.5).clamp(0.0, 1.0);
                let r = (255.0 - warm_bot * 4.0) * (0.42 + 0.58 * outline);
                let g = (232.0 - warm_bot * 10.0) * (0.34 + 0.66 * outline);
                let b = (218.0 - warm_bot * 12.0) * (0.36 + 0.64 * outline);
                blend_px(&mut buf, w, x, y, r as u8, g as u8, b as u8, a);
            }
        }
    }
    (w, h, buf)
}

fn paint_blush(w: u32, h: u32) -> (u32, u32, Vec<u8>) {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let ny = (y as f32 / h as f32 - 0.5) * 2.0;
        for x in 0..w {
            let nx = (x as f32 / w as f32 - 0.5) * 2.0;
            let d1 = ((nx + 0.62) / 0.28).powi(2) + (ny / 0.65).powi(2);
            let d2 = ((nx - 0.62) / 0.28).powi(2) + (ny / 0.65).powi(2);
            let d = d1.min(d2);
            if d < 1.0 {
                let a = (1.0 - d).powf(1.5) * 0.46;
                blend_px(&mut buf, w, x, y, 246, 134, 152, a);
            }
        }
    }
    (w, h, buf)
}

fn paint_sclera(w: u32, h: u32, _left: bool) -> (u32, u32, Vec<u8>) {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let ny = (y as f32 / h as f32 - 0.5) * 2.0;
        for x in 0..w {
            let nx = (x as f32 / w as f32 - 0.5) * 2.0;
            let dist = (nx / 0.86).powi(2) + (ny / 0.78).powi(2);
            if dist < 1.0 {
                let a = 1.0 - smoothstep(0.86, 1.0, dist);
                // 眼白上部带轻微淡紫眼睑阴影
                let top_sh = smoothstep(-0.1, -0.75, ny);
                let r = (252.0 - top_sh * 24.0) as u8;
                let g = (250.0 - top_sh * 26.0) as u8;
                let b = (255.0 - top_sh * 12.0) as u8;
                blend_px(&mut buf, w, x, y, r, g, b, a);
            }
        }
    }
    (w, h, buf)
}

fn paint_anime_iris(w: u32, h: u32) -> (u32, u32, Vec<u8>) {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let ny = (y as f32 / h as f32 - 0.5) * 2.0;
        for x in 0..w {
            let nx = (x as f32 / w as f32 - 0.5) * 2.0;
            let r2 = (nx / 0.80).powi(2) + (ny / 0.92).powi(2);
            if r2 < 1.0 {
                let a = 1.0 - smoothstep(0.88, 1.0, r2);
                let dist = r2.sqrt();
                // 蓝宝石渐变虹膜 + 深蓝瞳孔 + 下缘湖蓝高光环 + 双白点眼神光
                let (mut r, mut g, mut b) = if dist < 0.34 {
                    (24.0f32, 34.0, 68.0)
                } else {
                    let bot = (ny * 0.5 + 0.5).clamp(0.0, 1.0);
                    (
                        48.0 + bot * 64.0,
                        116.0 + bot * 98.0,
                        204.0 + bot * 46.0,
                    )
                };
                // 深色虹膜外圈
                if dist > 0.78 {
                    r *= 0.45;
                    g *= 0.45;
                    b *= 0.55;
                }
                // 主高光点 & 次高光点
                let h1 = (nx + 0.28).powi(2) + (ny + 0.30).powi(2);
                let h2 = (nx - 0.24).powi(2) + (ny - 0.28).powi(2);
                if h1 < 0.055 || h2 < 0.020 {
                    r = 255.0;
                    g = 255.0;
                    b = 255.0;
                }
                blend_px(&mut buf, w, x, y, r as u8, g as u8, b as u8, a);
            }
        }
    }
    (w, h, buf)
}

fn paint_upper_eyelid(w: u32, h: u32, left: bool) -> (u32, u32, Vec<u8>) {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let ny = (y as f32 / h as f32 - 0.5) * 2.0;
        for x in 0..w {
            let mut nx = (x as f32 / w as f32 - 0.5) * 2.0;
            if !left {
                nx = -nx;
            }
            // 上睫毛浓密弯弧（外眼角微翘）
            let curve_y = -0.22 + nx * nx * 0.42 - nx * 0.08;
            let dist = (ny - curve_y).abs();
            let thick = 0.20 * (1.0 - nx * nx * 0.45);
            if dist < thick && nx.abs() < 0.92 {
                let a = (1.0 - smoothstep(thick * 0.55, thick, dist)) * (1.0 - smoothstep(0.78, 0.92, nx.abs()));
                blend_px(&mut buf, w, x, y, 36, 32, 54, a);
            }
        }
    }
    (w, h, buf)
}

fn paint_brow(w: u32, h: u32, left: bool) -> (u32, u32, Vec<u8>) {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let ny = (y as f32 / h as f32 - 0.5) * 2.0;
        for x in 0..w {
            let mut nx = (x as f32 / w as f32 - 0.5) * 2.0;
            if !left {
                nx = -nx;
            }
            let cy = -0.1 + nx * nx * 0.35 + nx * 0.12;
            let d = (ny - cy).abs();
            if d < 0.28 && nx.abs() < 0.88 {
                let a = (1.0 - smoothstep(0.14, 0.28, d)) * (1.0 - smoothstep(0.72, 0.88, nx.abs()));
                blend_px(&mut buf, w, x, y, 52, 92, 148, a);
            }
        }
    }
    (w, h, buf)
}

fn paint_nose(w: u32, h: u32) -> (u32, u32, Vec<u8>) {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let ny = (y as f32 / h as f32 - 0.5) * 2.0;
        for x in 0..w {
            let nx = (x as f32 / w as f32 - 0.5) * 2.0;
            let d = (nx / 0.22).powi(2) + (ny / 0.45).powi(2);
            if d < 1.0 {
                let a = (1.0 - d) * 0.65;
                blend_px(&mut buf, w, x, y, 186, 126, 118, a);
            }
        }
    }
    (w, h, buf)
}

fn paint_mouth(w: u32, h: u32) -> (u32, u32, Vec<u8>) {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let ny = (y as f32 / h as f32 - 0.5) * 2.0;
        for x in 0..w {
            let nx = (x as f32 / w as f32 - 0.5) * 2.0;
            let d = (ny - 0.05 * nx * nx).abs();
            if d < 0.18 && nx.abs() < 0.72 {
                let a = (1.0 - smoothstep(0.08, 0.18, d)) * (1.0 - smoothstep(0.55, 0.72, nx.abs()));
                blend_px(&mut buf, w, x, y, 168, 72, 82, a);
            }
        }
    }
    (w, h, buf)
}

fn paint_side_hair_lock(w: u32, h: u32, left: bool) -> (u32, u32, Vec<u8>) {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let ny = y as f32 / h as f32;
        for x in 0..w {
            let mut nx = (x as f32 / w as f32 - 0.5) * 2.0;
            if !left {
                nx = -nx;
            }
            let cx = -0.15 * (ny * std::f32::consts::PI).sin();
            let half_w = (0.72 * (1.0 - ny * 0.72)).max(0.04);
            let d = half_w - (nx - cx).abs();
            if d > -0.06 {
                let a = smoothstep(-0.06, 0.05, d) * smoothstep(0.0, 0.08, ny) * smoothstep(1.0, 0.90, ny);
                let hi = (1.0 - ((ny - 0.28) / 0.14).powi(2)).max(0.0);
                let r = (74.0 + hi * 58.0) as u8;
                let g = (146.0 + hi * 66.0) as u8;
                let b = (218.0 + hi * 34.0) as u8;
                blend_px(&mut buf, w, x, y, r, g, b, a);
            }
        }
    }
    (w, h, buf)
}

fn paint_bang_strand(w: u32, h: u32, idx: i32) -> (u32, u32, Vec<u8>) {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let ny = y as f32 / h as f32;
        for x in 0..w {
            let nx = (x as f32 / w as f32 - 0.5) * 2.0;
            let curve = (idx as f32) * 0.16 * ny * ny;
            // 锯齿状分缕刘海发尖
            let tips = (nx * 4.2 + idx as f32 * 1.1).cos() * 0.12;
            let max_y = 0.82 + tips;
            let half_w = 0.88 - ny * 0.35;
            let top_dome = (nx * 0.85).powi(2) * 0.28 + 0.04;
            let d = (half_w - (nx - curve).abs()).min((max_y - ny) * 1.8).min((ny - top_dome) * 2.5);
            if d > -0.05 {
                let a = smoothstep(-0.05, 0.04, d);
                // 天使光环高光带
                let halo = (1.0 - ((ny - 0.42) / 0.11).powi(2)).max(0.0);
                let r = (82.0 + halo * 78.0) as u8;
                let g = (158.0 + halo * 72.0) as u8;
                let b = (226.0 + halo * 28.0) as u8;
                blend_px(&mut buf, w, x, y, r, g, b, a);
            }
        }
    }
    (w, h, buf)
}

fn paint_dusk_street_bokeh_bg(w: u32, h: u32) -> Vec<u8> {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    let bokehs: &[(f32, f32, f32, [u8; 3])] = &[
        (0.14, 0.28, 42.0, [255, 198, 128]),
        (0.24, 0.52, 28.0, [255, 152, 114]),
        (0.82, 0.24, 48.0, [255, 214, 146]),
        (0.88, 0.48, 34.0, [142, 198, 255]),
        (0.10, 0.68, 30.0, [255, 178, 134]),
        (0.76, 0.66, 26.0, [255, 168, 122]),
    ];
    for y in 0..h {
        let v = y as f32 / h as f32;
        for x in 0..w {
            let u = x as f32 / w as f32;
            // 黄昏紫橙渐变天际 + 虚化街景
            let mut r = 68.0 + v * 124.0 - (v - 0.55).max(0.0) * 145.0;
            let mut g = 64.0 + v * 72.0 - (v - 0.55).max(0.0) * 95.0;
            let mut b = 112.0 + (1.0 - v) * 48.0 - (v - 0.55).max(0.0) * 75.0;

            // 远景建筑剪影（柔和虚化）
            let bldg_h = 0.42 + ((u * 11.0).floor().sin() * 0.08).abs();
            if v > bldg_h && v < 0.72 {
                r *= 0.68;
                g *= 0.66;
                b *= 0.76;
            }
            // 散景光斑
            for &(bx, by, br, bc) in bokehs {
                let dx = x as f32 - bx * w as f32;
                let dy = y as f32 - by * h as f32;
                let d = (dx * dx + dy * dy).sqrt() / br;
                if d < 1.0 {
                    let s = (1.0 - d * d) * 0.42;
                    r = r * (1.0 - s) + bc[0] as f32 * s;
                    g = g * (1.0 - s) + bc[1] as f32 * s;
                    b = b * (1.0 - s) + bc[2] as f32 * s;
                }
            }
            let idx = ((y * w + x) * 4) as usize;
            buf[idx] = r.clamp(0.0, 255.0) as u8;
            buf[idx + 1] = g.clamp(0.0, 255.0) as u8;
            buf[idx + 2] = b.clamp(0.0, 255.0) as u8;
            buf[idx + 3] = 255;
        }
    }
    buf
}

fn paint_sunset_bridge_pan_bg(w: u32, h: u32) -> Vec<u8> {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let v = y as f32 / h as f32;
        for x in 0..w {
            let u = x as f32 / w as f32;
            // 夕阳橙金天空 -> 河面金色波光 -> 桥面与栏杆
            let (mut r, mut g, mut b) = if v < 0.48 {
                let t = v / 0.48;
                (
                    118.0 + t * 134.0,
                    82.0 + t * 94.0,
                    136.0 - t * 38.0,
                )
            } else if v < 0.74 {
                let t = (v - 0.48) / 0.26;
                let shimmer = ((u * 85.0 + v * 28.0).sin() * 0.5 + 0.5).powf(5.0) * 62.0;
                (
                    214.0 - t * 72.0 + shimmer,
                    128.0 - t * 44.0 + shimmer * 0.75,
                    112.0 - t * 24.0 + shimmer * 0.3,
                )
            } else {
                // 桥面人行道（暖灰地砖透视）
                let t = (v - 0.74) / 0.26;
                let tile = if ((x as i32 / 64) + (y as i32 / 26)) % 2 == 0 { 8.0 } else { 0.0 };
                (86.0 - t * 26.0 + tile, 74.0 - t * 22.0 + tile, 88.0 - t * 20.0 + tile)
            };

            // 夕阳太阳盘
            let sun_dx = (x as f32 - w as f32 * 0.26) / 68.0;
            let sun_dy = (y as f32 - h as f32 * 0.34) / 68.0;
            let sun_d = (sun_dx * sun_dx + sun_dy * sun_dy).sqrt();
            if sun_d < 2.2 {
                let glow = (1.0 - sun_d / 2.2).powf(2.4);
                r = (r + glow * 140.0).min(255.0);
                g = (g + glow * 110.0).min(255.0);
                b = (b + glow * 55.0).min(255.0);
            }

            // 大桥白色/深灰金属栏杆（让平移速度感清晰可见！）
            let is_top_rail = (v - 0.56).abs() < 0.012;
            let is_mid_rail = (v - 0.65).abs() < 0.008;
            let is_post = v >= 0.56 && v <= 0.75 && (x % 96) < 10;
            if is_top_rail || is_mid_rail || is_post {
                r = 68.0;
                g = 56.0;
                b = 76.0;
            }

            let idx = ((y * w + x) * 4) as usize;
            buf[idx] = r.clamp(0.0, 255.0) as u8;
            buf[idx + 1] = g.clamp(0.0, 255.0) as u8;
            buf[idx + 2] = b.clamp(0.0, 255.0) as u8;
            buf[idx + 3] = 255;
        }
    }
    buf
}

fn generate_upbeat_anime_bgm(path: &str, dur_sec: f32) {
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
        let beat_frac = beat.fract();
        let env = (-beat_frac * 5.0).exp();
        let mut s = 0.0f32;
        for &f in &chord {
            s += (t * std::f32::consts::TAU * f).sin() * 0.14 * (0.45 + 0.55 * env);
        }
        // 轻快电钢琴分解琶音
        let arp_f = chord[(beat * 2.0) as usize % 3] * 2.0;
        let arp_env = (-(beat * 2.0).fract() * 8.0).exp();
        s += (t * std::f32::consts::TAU * arp_f).sin() * 0.12 * arp_env;
        // 柔和底鼓脉冲
        let kick_env = (-beat_frac * 18.0).exp();
        s += (t * std::f32::consts::TAU * (52.0 + 70.0 * kick_env)).sin() * 0.22 * kick_env;

        let val = (s.clamp(-0.95, 0.95) * 32767.0) as i16;
        pcm.extend_from_slice(&val.to_le_bytes());
        pcm.extend_from_slice(&val.to_le_bytes());
    }
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&2u16.to_le_bytes()); // Stereo
    wav.extend_from_slice(&sr.to_le_bytes());
    wav.extend_from_slice(&(sr * 4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(&pcm);
    std::fs::write(path, wav).expect("write bgm wav");
}
