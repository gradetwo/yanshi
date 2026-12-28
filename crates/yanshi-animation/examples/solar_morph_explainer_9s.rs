//! 9 秒 3 镜头纯矢量形变 + 运动路径 + 遮罩揭示科普动画（《宇宙演化 · 矢量形变科普》）。
//!
//! 压测目标子系统：
//! - `VectorMorphBuilder` + `morph_circle` / `morph_star` / `morph_rounded_rect` / `morph_rocket`
//! - `MotionPath::orbit_ellipse`（卫星沿椭圆轨道公转自动朝向）+ `MotionPath::quadratic_curve`（火箭弧线发射）
//! - `RevealMask::wipe`（科普数据卡平滑擦除揭示）
//! - `TextStaggerMode::ClipSlideUp`（苹果发布会级基线遮罩文字动效）
//! - `ParticleTrackBuilder` 星空/尾焰 + `TransitionKind::GlowDissolve` / `ZoomBlur`
//! - 纯 Rust `foley.rs`（`SynthPad` / `SciFiChime` / `WhooshTransition`）

use std::path::PathBuf;
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence, morph_circle,
    morph_rocket, morph_rounded_rect, morph_star, render_foley_wav, AnimTrack, AnimationProject,
    ExportFormat, ExportOptions, FoleyCue, FoleyKind, GradientKind, GradientStop,
    MotionPath, ParticleKind, ParticleTrackBuilder, PostProcess, RevealKind, RevealMask,
    ShotClip, ShotSequence, SubtitleTrackBuilder, TextAlign, TextStaggerMode, TextTrackBuilder,
    Track, TrackKind, Transform2D, TransitionKind, VectorMorphBuilder, VectorShape,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72;

fn space_bg() -> Track {
    Track {
        id: "space_bg".into(),
        name: "space_bg".into(),
        z_index: 0,
        content: TrackKind::Gradient {
            canvas_w: W,
            canvas_h: H,
            gradient_kind: GradientKind::Radial,
            angle_deg: 0.0,
            center_x: 0.5,
            center_y: 0.48,
            radius: 0.85,
            stops: vec![
                GradientStop { pos: 0.0, color: [20, 32, 68, 255] },
                GradientStop { pos: 0.55, color: [10, 16, 38, 255] },
                GradientStop { pos: 1.0, color: [5, 8, 20, 255] },
            ],
        },
        ..Default::default()
    }
}

fn starfield_track() -> Track {
    ParticleTrackBuilder::new(W, H)
        .kind(ParticleKind::Bokeh)
        .count(64)
        .color([210, 232, 255, 190])
        .size(1.5, 4.5)
        .speed(10.0)
        .seed(2026)
        .build("starfield", "starfield", 2)
}

fn build_shot1_morph_genesis() -> AnimationProject {
    let tracks = vec![
        space_bg(),
        starfield_track(),
        // 核心矢量形变：星云圆球 -> 8角恒星 -> 空间站圆角模块
        VectorMorphBuilder::new(W, H)
            .keyframe(
                0.0,
                morph_circle(640.0, 370.0, 115.0, 24),
                [72, 196, 255, 245],
                Some([210, 248, 255, 255]),
                3.5,
            )
            .keyframe(
                28.0,
                morph_star(640.0, 370.0, 152.0, 62.0, 8),
                [255, 198, 72, 250],
                Some([255, 244, 192, 255]),
                4.0,
            )
            .keyframe(
                56.0,
                morph_rounded_rect(640.0, 370.0, 280.0, 170.0, 32.0, 6),
                [84, 148, 255, 245],
                Some([192, 236, 255, 255]),
                3.5,
            )
            .outer_glow([92, 212, 255, 210], 14.0, 0.95)
            .build("morph_core", "morph_core", 10),
        Track::point_light("core_glow", 14, W, H, 640.0, 370.0, 380.0, [255, 210, 118, 255], 0.42),
        TextTrackBuilder::new(W, H, "01 · 恒星与星际结构演化", 640.0, 92.0)
            .font_size(44.0)
            .color([240, 248, 255, 255])
            .stagger(TextStaggerMode::ClipSlideUp, 4, 2.0)
            .outer_glow([56, 216, 255, 180], 8.0, 0.8)
            .build("s1_title", "s1_title", 24),
        TextTrackBuilder::new(W, H, "NEBULA  →  STAR  →  ORBITAL HABITAT", 640.0, 595.0)
            .font_size(22.0)
            .color([168, 218, 255, 235])
            .letter_spacing(3.0)
            .stagger(TextStaggerMode::FadeUp, 14, 1.5)
            .build("s1_caption", "s1_caption", 24),
    ];
    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.24;
    pp.bloom_strength = 0.22;
    AnimationProject::new("cosmos_s1_morph", W, H, FPS, SHOT_FRAMES)
        .with_background([6, 10, 24, 255])
        .with_tracks(tracks)
        .with_post_process(pp)
}

fn build_shot2_orbit_reveal() -> AnimationProject {
    // 沿椭圆轨道公转的小行星（以自身局部坐标 [0..48, 0..48] 绘制，通过 MotionPath 驱动中心移动）
    let mut planet_track = Track {
        id: "orbit_planet".into(),
        name: "orbit_planet".into(),
        z_index: 12,
        transform: AnimTrack::constant(Transform2D {
            tx: 0.0,
            ty: 0.0,
            sx: 1.0,
            sy: 1.0,
            rot_deg: 0.0,
            skew_x_deg: 0.0,
            skew_y_deg: 0.0,
            pivot_x: 32.0,
            pivot_y: 32.0,
            opacity: 1.0,
        }),
        motion_path: Some(MotionPath::orbit_ellipse(460.0, 385.0, 260.0, 125.0, 36, 0.0, 71.0, true)),
        content: TrackKind::StaticShapes {
            canvas_w: 64,
            canvas_h: 64,
            shapes: vec![
                VectorShape::Circle {
                    cx: 32.0,
                    cy: 32.0,
                    radius: 22.0,
                    fill: [74, 212, 255, 255],
                    stroke: Some([225, 250, 255, 255]),
                    stroke_width: 2.5,
                },
                VectorShape::Polygon {
                    points: vec![[48.0, 24.0], [62.0, 32.0], [48.0, 40.0]],
                    fill: [255, 214, 92, 255],
                    stroke: None,
                    stroke_width: 0.0,
                },
            ],
        },
        ..Default::default()
    };
    planet_track.effects.glow = Some(yanshi_animation::OuterGlow {
        color: [68, 224, 255, 210],
        radius_px: 10.0,
        intensity: 0.9,
    });

    // 带 RevealMask::wipe 的右侧科普信息卡片
    let mut info_card = Track {
        id: "info_card".into(),
        name: "info_card".into(),
        z_index: 16,
        reveal_mask: Some(RevealMask::wipe(RevealKind::WipeRight, 10.0, 34.0, 18.0)),
        content: TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![
                VectorShape::RoundedRect {
                    x: 815.0,
                    y: 200.0,
                    w: 390.0,
                    h: 310.0,
                    rx: 18.0,
                    fill: [16, 28, 56, 232],
                    stroke: Some([78, 222, 255, 215]),
                    stroke_width: 2.5,
                },
                VectorShape::RoundedRect {
                    x: 845.0,
                    y: 230.0,
                    w: 330.0,
                    h: 44.0,
                    rx: 8.0,
                    fill: [32, 62, 114, 220],
                    stroke: None,
                    stroke_width: 0.0,
                },
            ],
        },
        ..Default::default()
    };
    info_card.effects.drop_shadow = Some(yanshi_animation::DropShadow {
        color: [4, 8, 18, 140],
        dx: 0.0,
        dy: 8.0,
        blur_px: 14.0,
    });

    let tracks = vec![
        space_bg(),
        starfield_track(),
        // 太阳与椭圆轨道线
        Track {
            id: "orbit_ring".into(),
            name: "orbit_ring".into(),
            z_index: 6,
            content: TrackKind::StaticShapes {
                canvas_w: W,
                canvas_h: H,
                shapes: vec![
                    VectorShape::Ellipse {
                        cx: 460.0,
                        cy: 385.0,
                        rx: 260.0,
                        ry: 125.0,
                        rot_deg: 0.0,
                        fill: [0, 0, 0, 0],
                        stroke: Some([92, 186, 255, 160]),
                        stroke_width: 3.0,
                    },
                    VectorShape::Circle {
                        cx: 460.0,
                        cy: 385.0,
                        radius: 56.0,
                        fill: [255, 198, 72, 255],
                        stroke: Some([255, 240, 178, 255]),
                        stroke_width: 4.0,
                    },
                ],
            },
            ..Default::default()
        },
        Track::point_light("sun_light", 9, W, H, 460.0, 385.0, 320.0, [255, 204, 102, 255], 0.65),
        planet_track,
        info_card,
        TextTrackBuilder::new(W, H, "02 · 开普勒椭圆轨道", 640.0, 72.0)
            .font_size(42.0)
            .color([240, 248, 255, 255])
            .stagger(TextStaggerMode::ClipSlideUp, 2, 2.0)
            .build("s2_title", "s2_title", 24),
        TextTrackBuilder::new(W, H, "ORBIT TELEMETRY", 1010.0, 239.0)
            .font_size(22.0)
            .color([132, 242, 255, 255])
            .align(TextAlign::Center)
            .range(16, 71)
            .build("card_h", "card_h", 26),
        TextTrackBuilder::new(
            W,
            H,
            "半长轴: 260 px\n偏心率: 0.87\n自动切线朝向: ON\n擦除遮罩揭示: OK",
            855.0,
            306.0,
        )
        .font_size(24.0)
        .color([232, 244, 255, 245])
        .align(TextAlign::Left)
        .stagger(TextStaggerMode::FadeUp, 20, 1.2)
        .build("card_body", "card_body", 26),
    ];
    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.22;
    pp.bloom_strength = 0.20;
    AnimationProject::new("cosmos_s2_orbit", W, H, FPS, SHOT_FRAMES)
        .with_background([6, 10, 24, 255])
        .with_tracks(tracks)
        .with_post_process(pp)
}

fn build_shot3_rocket_launch() -> AnimationProject {
    // 恒星 -> 火箭矢量形变，再沿贝塞尔曲线升空
    let mut rocket_morph = VectorMorphBuilder::new(260, 260)
        .keyframe(
            0.0,
            morph_star(130.0, 130.0, 74.0, 32.0, 6),
            [255, 204, 78, 250],
            Some([255, 248, 208, 255]),
            3.0,
        )
        .keyframe(
            24.0,
            morph_rocket(130.0, 130.0, 0.95),
            [244, 248, 255, 255],
            Some([78, 212, 255, 255]),
            3.5,
        )
        .outer_glow([72, 220, 255, 210], 12.0, 0.9)
        .build("rocket_morph", "rocket_morph", 14);

    rocket_morph.transform = AnimTrack::constant(Transform2D {
        tx: 0.0,
        ty: 0.0,
        sx: 1.0,
        sy: 1.0,
        rot_deg: 0.0,
        skew_x_deg: 0.0,
        skew_y_deg: 0.0,
        pivot_x: 130.0,
        pivot_y: 130.0,
        opacity: 1.0,
    });
    rocket_morph.motion_path = Some(MotionPath::quadratic_curve(
        [140.0, 360.0],
        [540.0, 200.0],
        [920.0, 70.0],
        24,
        18.0,
        70.0,
        false,
    ));

    let tracks = vec![
        space_bg(),
        starfield_track(),
        rocket_morph,
        Track::point_light("launch_glow", 16, W, H, 640.0, 350.0, 420.0, [78, 218, 255, 255], 0.36),
        TextTrackBuilder::new(W, H, "03 · 深空启航", 360.0, 128.0)
            .font_size(46.0)
            .color([244, 250, 255, 255])
            .stagger(TextStaggerMode::ClipSlideUp, 4, 2.5)
            .outer_glow([72, 216, 255, 190], 10.0, 0.85)
            .build("s3_title", "s3_title", 24),
        SubtitleTrackBuilder::new(W, H)
            .add_line(
                0.2,
                2.8,
                "矢量形变 · 运动路径 · 擦除遮罩一体化科普动画",
                Some("VectorMorph · MotionPath · RevealMask Science Explainer"),
            )
            .font_size(24.0, 14.0)
            .build("s3_sub", "s3_sub", 30),
    ];

    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.24;
    pp.bloom_strength = 0.22;
    AnimationProject::new("cosmos_s3_launch", W, H, FPS, SHOT_FRAMES)
        .with_background([6, 10, 24, 255])
        .with_tracks(tracks)
        .with_post_process(pp)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = PathBuf::from("/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output");
    std::fs::create_dir_all(&out_dir)?;

    let s1 = build_shot1_morph_genesis();
    let s2 = build_shot2_orbit_reveal();
    let s3 = build_shot3_rocket_launch();

    for (label, proj) in [("Shot1", &s1), ("Shot2", &s2), ("Shot3", &s3)] {
        let diag = audit_project_diagnostics(proj);
        println!("[preflight] {label} warnings = {:?}", diag.layout_warnings);
    }

    let wav_path = PathBuf::from("/tmp/solar_morph_explainer_foley.wav");
    let cues = vec![
        FoleyCue::new(FoleyKind::SynthPad, 0.0).duration(9.0).gain(0.42).pitch(1.12),
        FoleyCue::new(FoleyKind::SciFiChime, 0.3).gain(0.65).pitch(1.0),
        FoleyCue::new(FoleyKind::SciFiChime, 1.2).gain(0.65).pitch(1.25),
        FoleyCue::new(FoleyKind::WhooshTransition, 2.55).gain(0.70),
        FoleyCue::new(FoleyKind::SciFiChime, 3.3).gain(0.62).pitch(1.5),
        FoleyCue::new(FoleyKind::WhooshTransition, 5.45).gain(0.72).pitch(1.15),
        FoleyCue::new(FoleyKind::SciFiChime, 6.2).gain(0.70).pitch(1.33),
        FoleyCue::new(FoleyKind::SciFiChime, 7.3).gain(0.60).pitch(1.68),
    ];
    let audio_clip = render_foley_wav(&cues, 9.0, &wav_path)?;

    let seq = ShotSequence::new("solar_morph_explainer_9s", W, H, FPS)
        .with_shot(ShotClip::new("s1_morph", s1).with_transition(TransitionKind::GlowDissolve, 10, [14, 24, 52, 255]))
        .with_shot(ShotClip::new("s2_orbit", s2).with_transition(TransitionKind::ZoomBlur, 10, [10, 18, 42, 255]))
        .with_shot(ShotClip::new("s3_launch", s3))
        .with_audio(audio_clip);

    let qa_path = out_dir.join("solar_morph_explainer_9s_seq_qa.png");
    let labels = export_qa_sequence_sheet(&seq, &qa_path, 480)?;
    println!("[auto-qa] 宇宙矢量形变科普 QA: {:?}", labels);

    let mp4_path = out_dir.join("solar_morph_explainer_9s.mp4");
    let opts = ExportOptions {
        format: ExportFormat::Mp4H264,
        crf: 18,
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
