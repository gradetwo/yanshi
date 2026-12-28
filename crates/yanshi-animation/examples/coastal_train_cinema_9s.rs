//! 商业电影级 9 秒 3 镜头新海诚/吉卜力质感多层视差动画（《海风电车 · COASTAL EXPRESS》）。
//!
//! 压测商业级子系统：
//! - `extract_clean_cutout`（商业白底高精插画一键抠图 + 去白边 + 背景环境光色温融合）
//! - `Rig2D::textured_mesh_sway`（双四元数体积保持 2D Plastic 网格蒙皮呼吸/风摆）
//! - `WaterReflection`（海面动态倒影反射驶过的电车与黄昏云霞）+ `VolumetricRays`（落日丁达尔光束）
//! - `TextTrackBuilder`（商业电影渐变填色 + 双描边 + 外发光 + `ClipSlideUp` 错峰排版）
//! - `PostProcess` 电影宽银幕遮幅 + 暖色辉光 + 胶片颗粒 + `TransitionKind::LightLeak`

use std::path::{Path, PathBuf};
use yanshi_animation::{
    audit_project_diagnostics, build_pv_camera, export_qa_sequence_sheet, export_shot_sequence,
    extract_clean_cutout, render_foley_wav, AnimTrack, AnimationProject, Easing, ExportFormat,
    ExportOptions, FoleyCue, FoleyKind, GradientStop, Keyframe, ParticleKind,
    ParticleTrackBuilder, PostProcess, PvCameraPreset, Rig2D, RimLight, ShotClip, ShotSequence,
    SubtitleTrackBuilder, TextAlign, TextStaggerMode, TextTrackBuilder, Track, TrackKind,
    Transform2D, TransitionKind, VectorShape,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72;

const BG_SKY_SEA: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_15399697440490305192.jpg";
const RAW_TRAIN: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_10421067254624364280.jpg";
const RAW_GIRL: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_3828827945991757874.jpg";

fn bg_sky_track(scale_start: f32, scale_end: f32, ty_offset: f32) -> Track {
    let mk = |s: f32| Transform2D {
        tx: 0.0,
        ty: ty_offset,
        sx: s,
        sy: s,
        rot_deg: 0.0,
        skew_x_deg: 0.0,
        skew_y_deg: 0.0,
        pivot_x: W as f32 * 0.5,
        pivot_y: H as f32 * 0.5,
        opacity: 1.0,
    };
    Track {
        id: "sky_sea_bg".into(),
        name: "sky_sea_bg".into(),
        z_index: 0,
        depth: -0.6,
        parallax_factor: 0.55,
        transform: AnimTrack {
            default_value: mk(scale_start),
            keyframes: vec![
                Keyframe::new(0.0, mk(scale_start), Easing::EaseInOutCubic),
                Keyframe::new((SHOT_FRAMES - 1) as f32, mk(scale_end), Easing::EaseInOutCubic),
            ],
        },
        content: TrackKind::BitmapRgba {
            width: W,
            height: H,
            file_path: Some(BG_SKY_SEA.into()),
            rgba_b64: String::new(),
            source_layer_id: None,
        },
        ..Default::default()
    }
}

fn golden_bokeh_track(z: i32, count: u32, seed: u64) -> Track {
    ParticleTrackBuilder::new(W, H)
        .kind(ParticleKind::Bokeh)
        .count(count)
        .color([255, 218, 146, 118])
        .secondary_color([255, 168, 108, 92])
        .size(3.5, 13.0)
        .speed(18.0)
        .drift(22.0, -8.0)
        .seed(seed)
        .build("golden_bokeh", "golden_bokeh", z)
}

fn cinema_post_process() -> PostProcess {
    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.24;
    pp.bloom_strength = 0.22;
    pp.warmth = 0.08;
    pp.contrast = 1.05;
    pp.saturation = 1.06;
    pp.grain_strength = 0.025;
    pp.letterbox_ratio = 2.15;
    pp
}

fn build_shot1_viaduct_train(train_png: &str, train_w: u32, train_h: u32) -> AnimationProject {
    let viaduct_y = 516.0;
    let train_y = viaduct_y - train_h as f32 + 12.0;

    let mk_train_tf = |tx: f32| Transform2D {
        tx,
        ty: train_y,
        sx: 1.0,
        sy: 1.0,
        rot_deg: 0.0,
        skew_x_deg: 0.0,
        skew_y_deg: 0.0,
        pivot_x: train_w as f32 * 0.5,
        pivot_y: train_h as f32 * 0.5,
        opacity: 1.0,
    };

    let mut train_track = Track {
        id: "coastal_train".into(),
        name: "coastal_train".into(),
        z_index: 8,
        transform: AnimTrack {
            default_value: mk_train_tf(-240.0),
            keyframes: vec![
                Keyframe::new(0.0, mk_train_tf(-160.0), Easing::Linear),
                Keyframe::new((SHOT_FRAMES - 1) as f32, mk_train_tf(780.0), Easing::Linear),
            ],
        },
        content: TrackKind::BitmapRgba {
            width: train_w,
            height: train_h,
            file_path: Some(train_png.into()),
            rgba_b64: String::new(),
            source_layer_id: None,
        },
        ..Default::default()
    };
    train_track.effects.rim_light = Some(RimLight {
        color: [255, 206, 128, 220],
        angle_deg: -28.0,
        width_px: 3.0,
        intensity: 0.65,
        follow_point_light: false,
    });

    // 海上复古高架桥剪影 + 电线杆
    let viaduct = Track {
        id: "sea_viaduct".into(),
        name: "sea_viaduct".into(),
        z_index: 7,
        content: TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![
                // 高架桥横梁
                VectorShape::RoundedRect {
                    x: 0.0,
                    y: viaduct_y,
                    w: W as f32,
                    h: 18.0,
                    rx: 1.0,
                    fill: [28, 32, 48, 245],
                    stroke: None,
                    stroke_width: 0.0,
                },
                // 桥墩
                VectorShape::RoundedRect { x: 160.0, y: viaduct_y + 14.0, w: 28.0, h: 68.0, rx: 2.0, fill: [24, 28, 44, 235], stroke: None, stroke_width: 0.0 },
                VectorShape::RoundedRect { x: 460.0, y: viaduct_y + 14.0, w: 28.0, h: 68.0, rx: 2.0, fill: [24, 28, 44, 235], stroke: None, stroke_width: 0.0 },
                VectorShape::RoundedRect { x: 760.0, y: viaduct_y + 14.0, w: 28.0, h: 68.0, rx: 2.0, fill: [24, 28, 44, 235], stroke: None, stroke_width: 0.0 },
                VectorShape::RoundedRect { x: 1060.0, y: viaduct_y + 14.0, w: 28.0, h: 68.0, rx: 2.0, fill: [24, 28, 44, 235], stroke: None, stroke_width: 0.0 },
                // 接触网架空线
                VectorShape::Polyline {
                    points: vec![[0.0, viaduct_y - 204.0], [W as f32, viaduct_y - 204.0]],
                    width_start: 2.0,
                    width_end: 2.0,
                    color: [42, 46, 66, 175],
                },
            ],
        },
        ..Default::default()
    };

    let tracks = vec![
        bg_sky_track(1.02, 1.08, 0.0),
        viaduct,
        train_track,
        // 屏幕空间海面倒影（实时反射驶过的复古电车与落日云霞！）
        Track::water_reflection("sea_reflection", 12, W, H, 548.0, 0.72),
        Track::volumetric_rays("sunset_rays", 15, W, H, 1020.0, 290.0, 154.0, [255, 212, 138, 175]),
        Track::point_light("sun_halo", 16, W, H, 1020.0, 360.0, 380.0, [255, 198, 118, 255], 0.42),
        golden_bokeh_track(18, 26, 101),
        // 商业级渐变填色 + 双描边电影标题
        TextTrackBuilder::new(W, H, "海 风 电 车", 280.0, 132.0)
            .font_size(64.0)
            .color([255, 248, 234, 255])
            .fill_gradient(
                vec![
                    GradientStop { pos: 0.0, color: [255, 252, 244, 255] },
                    GradientStop { pos: 0.65, color: [255, 224, 168, 255] },
                    GradientStop { pos: 1.0, color: [242, 168, 118, 255] },
                ],
                90.0,
            )
            .stroke([28, 34, 54, 235], 4.5)
            .outer_stroke([255, 214, 148, 110], 8.5)
            .align(TextAlign::Center)
            .stagger(TextStaggerMode::ClipSlideUp, 6, 3.5)
            .drop_shadow([16, 20, 36, 140], 0.0, 6.0, 12.0)
            .build("cinema_title", "cinema_title", 26),
        TextTrackBuilder::new(W, H, "COASTAL EXPRESS  ·  TWILIGHT LINE", 280.0, 214.0)
            .font_size(18.0)
            .color([255, 236, 202, 235])
            .letter_spacing(3.5)
            .align(TextAlign::Center)
            .stagger(TextStaggerMode::FadeUp, 16, 1.2)
            .build("cinema_sub", "cinema_sub", 26),
    ];

    let mut proj = AnimationProject::new("coastal_s1_train", W, H, FPS, SHOT_FRAMES)
        .with_background([18, 24, 42, 255])
        .with_tracks(tracks)
        .with_post_process(cinema_post_process());
    proj.camera = build_pv_camera(W, H, SHOT_FRAMES, PvCameraPreset::SlowPushIn { start_zoom: 1.0, end_zoom: 1.06 });
    proj
}

fn build_shot2_girl_plastic_rig(girl_png: &str, girl_w: u32, girl_h: u32) -> AnimationProject {
    let gx = 430.0;
    let gy = 92.0;
    // 双四元数体积保持 2D Plastic 网格蒙皮：整幅高精立绘在海风中自然呼吸与轻柔摇曳！
    let mut girl_rig_track = Track {
        id: "girl_plastic_rig".into(),
        name: "girl_plastic_rig".into(),
        z_index: 10,
        content: TrackKind::Rigged {
            canvas_w: W,
            canvas_h: H,
            rig: Rig2D::textured_mesh_sway(
                girl_png,
                gx,
                gy,
                girl_w as f32,
                girl_h as f32,
                SHOT_FRAMES,
                2.6,
                5.5,
            ),
        },
        ..Default::default()
    };
    girl_rig_track.effects.rim_light = Some(RimLight {
        color: [255, 208, 134, 235],
        angle_deg: -24.0,
        width_px: 3.5,
        intensity: 0.72,
        follow_point_light: false,
    });

    let tracks = vec![
        bg_sky_track(1.14, 1.20, -18.0),
        Track::volumetric_rays("breeze_rays", 6, W, H, 1080.0, 220.0, 152.0, [255, 214, 146, 165]),
        girl_rig_track,
        Track::point_light("sunset_rim_glow", 14, W, H, 920.0, 260.0, 460.0, [255, 194, 116, 255], 0.36),
        golden_bokeh_track(18, 34, 202),
        TextTrackBuilder::new(W, H, "海风吹过站台的那一刻", 940.0, 220.0)
            .font_size(34.0)
            .color([255, 248, 236, 255])
            .vertical(true)
            .stroke([24, 30, 50, 210], 3.5)
            .stagger(TextStaggerMode::FadeUp, 8, 2.5)
            .drop_shadow([12, 16, 30, 130], 0.0, 4.0, 10.0)
            .build("s2_poem", "s2_poem", 24),
    ];

    let mut proj = AnimationProject::new("coastal_s2_girl", W, H, FPS, SHOT_FRAMES)
        .with_background([18, 24, 42, 255])
        .with_tracks(tracks)
        .with_post_process(cinema_post_process());
    proj.camera = build_pv_camera(W, H, SHOT_FRAMES, PvCameraPreset::SlowPushIn { start_zoom: 1.0, end_zoom: 1.06 });
    proj
}

fn build_shot3_finale(
    train_png: &str,
    train_w: u32,
    train_h: u32,
    girl_png: &str,
    girl_w: u32,
    girl_h: u32,
) -> AnimationProject {
    let viaduct_y = 516.0;
    let train_scale = 0.68;
    let train_y = viaduct_y - (train_h as f32 * train_scale) + 8.0;
    let mk_train = |tx: f32| Transform2D {
        tx,
        ty: train_y,
        sx: train_scale,
        sy: train_scale,
        rot_deg: 0.0,
        skew_x_deg: 0.0,
        skew_y_deg: 0.0,
        pivot_x: 0.0,
        pivot_y: 0.0,
        opacity: 0.94,
    };

    let mut girl_fg = Track {
        id: "girl_finale_rig".into(),
        name: "girl_finale_rig".into(),
        z_index: 16,
        content: TrackKind::Rigged {
            canvas_w: W,
            canvas_h: H,
            rig: Rig2D::textured_mesh_sway(
                girl_png,
                845.0,
                148.0,
                girl_w as f32 * 0.88,
                girl_h as f32 * 0.88,
                SHOT_FRAMES,
                2.0,
                4.0,
            ),
        },
        ..Default::default()
    };
    girl_fg.effects.rim_light = Some(RimLight {
        color: [255, 206, 130, 230],
        angle_deg: -25.0,
        width_px: 3.0,
        intensity: 0.68,
        follow_point_light: false,
    });

    let tracks = vec![
        bg_sky_track(1.06, 1.02, 0.0),
        Track {
            id: "far_viaduct".into(),
            name: "far_viaduct".into(),
            z_index: 6,
            content: TrackKind::StaticShapes {
                canvas_w: W,
                canvas_h: H,
                shapes: vec![VectorShape::RoundedRect {
                    x: 0.0,
                    y: viaduct_y,
                    w: W as f32,
                    h: 12.0,
                    rx: 1.0,
                    fill: [28, 34, 52, 235],
                    stroke: None,
                    stroke_width: 0.0,
                }],
            },
            ..Default::default()
        },
        Track {
            id: "far_train".into(),
            name: "far_train".into(),
            z_index: 8,
            transform: AnimTrack {
                default_value: mk_train(60.0),
                keyframes: vec![
                    Keyframe::new(0.0, mk_train(40.0), Easing::EaseOutCubic),
                    Keyframe::new((SHOT_FRAMES - 1) as f32, mk_train(520.0), Easing::EaseOutCubic),
                ],
            },
            content: TrackKind::BitmapRgba {
                width: train_w,
                height: train_h,
                file_path: Some(train_png.into()),
                rgba_b64: String::new(),
            source_layer_id: None,
            },
            ..Default::default()
        },
        Track::water_reflection("finale_water", 11, W, H, 535.0, 0.70),
        Track::volumetric_rays("finale_rays", 13, W, H, 1020.0, 280.0, 154.0, [255, 214, 144, 165]),
        girl_fg,
        golden_bokeh_track(20, 30, 303),
        TextTrackBuilder::new(W, H, "COASTAL EXPRESS", 370.0, 210.0)
            .font_size(52.0)
            .color([255, 250, 240, 255])
            .fill_gradient(
                vec![
                    GradientStop { pos: 0.0, color: [255, 252, 244, 255] },
                    GradientStop { pos: 1.0, color: [255, 210, 142, 255] },
                ],
                90.0,
            )
            .stroke([24, 30, 48, 225], 3.5)
            .letter_spacing(5.0)
            .stagger(TextStaggerMode::ClipSlideUp, 8, 2.0)
            .build("finale_title", "finale_title", 26),
        SubtitleTrackBuilder::new(W, H)
            .add_line(
                0.2,
                2.8,
                "那年夏天的海边电车，驶向橘色黄昏。",
                Some("The Coastal Express Into the Golden Twilight"),
            )
            .font_size(24.0, 14.0)
            .bottom_margin(74.0)
            .build("finale_sub", "finale_sub", 30),
    ];

    AnimationProject::new("coastal_s3_finale", W, H, FPS, SHOT_FRAMES)
        .with_background([18, 24, 42, 255])
        .with_tracks(tracks)
        .with_post_process(cinema_post_process())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = PathBuf::from("/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output");
    let prep_dir = PathBuf::from("/tmp/yanshi_coastal_prep");
    std::fs::create_dir_all(&out_dir)?;
    std::fs::create_dir_all(&prep_dir)?;

    let (train_w, train_h, train_png) = extract_clean_cutout(
        RAW_TRAIN,
        prep_dir.join("train_clean.png"),
        236,
        true,
        12,
        240,
        Some(Path::new(BG_SKY_SEA)),
        0.24,
    )?;
    println!("[asset_prep] 复古海滨电车透明抠图完成: {train_w}x{train_h}");

    let (girl_w, girl_h, girl_png) = extract_clean_cutout(
        RAW_GIRL,
        prep_dir.join("girl_clean.png"),
        242,
        false, // 保留少女白色夏裙内部，不误伤白裙！
        14,
        590,
        Some(Path::new(BG_SKY_SEA)),
        0.22,
    )?;
    println!("[asset_prep] 海风草帽少女透明抠图完成: {girl_w}x{girl_h}");

    let s1 = build_shot1_viaduct_train(&train_png, train_w, train_h);
    let s2 = build_shot2_girl_plastic_rig(&girl_png, girl_w, girl_h);
    let s3 = build_shot3_finale(&train_png, train_w, train_h, &girl_png, girl_w, girl_h);

    for (label, proj) in [("Shot1", &s1), ("Shot2", &s2), ("Shot3", &s3)] {
        let diag = audit_project_diagnostics(proj);
        println!("[preflight] {label} warnings = {:?}", diag.layout_warnings);
    }

    let wav_path = PathBuf::from("/tmp/coastal_train_cinema_foley.wav");
    let cues = vec![
        FoleyCue::new(FoleyKind::BambooWind, 0.0).duration(9.0).gain(0.28).pitch(0.85),
        FoleyCue::new(FoleyKind::SynthPad, 0.0).duration(9.0).gain(0.42).pitch(1.18),
        FoleyCue::new(FoleyKind::HarborBell, 0.4).duration(2.4).gain(0.38).pitch(1.33),
        FoleyCue::new(FoleyKind::WhooshTransition, 2.55).gain(0.45).pitch(0.85),
        FoleyCue::new(FoleyKind::SciFiChime, 3.2).gain(0.32).pitch(1.25),
        FoleyCue::new(FoleyKind::WhooshTransition, 5.45).gain(0.45).pitch(0.92),
        FoleyCue::new(FoleyKind::HarborBell, 6.4).duration(2.5).gain(0.42).pitch(1.5),
    ];
    let audio_clip = render_foley_wav(&cues, 9.0, &wav_path)?;

    let seq = ShotSequence::new("coastal_train_cinema_9s", W, H, FPS)
        .with_shot(ShotClip::new("s1_train", s1).with_transition(TransitionKind::LightLeak, 12, [255, 206, 132, 255]))
        .with_shot(ShotClip::new("s2_girl", s2).with_transition(TransitionKind::LightLeak, 12, [255, 214, 148, 255]))
        .with_shot(ShotClip::new("s3_finale", s3))
        .with_audio(audio_clip);

    let qa_path = out_dir.join("coastal_train_cinema_9s_seq_qa.png");
    let labels = export_qa_sequence_sheet(&seq, &qa_path, 480)?;
    println!("[auto-qa] 海风电车电影预告 QA: {:?}", labels);

    let mp4_path = out_dir.join("coastal_train_cinema_9s.mp4");
    let opts = ExportOptions {
        format: ExportFormat::Mp4H264,
        crf: 17,
        ..Default::default()
    };
    let report = export_shot_sequence(&seq, &mp4_path, opts, None)?;
    println!(
        "[done] {} ({}x{}, {} frames, {}ms)",
        mp4_path.display(),
        report.width,
        report.height,
        report.total_frames,
        report.elapsed_ms
    );
    Ok(())
}
