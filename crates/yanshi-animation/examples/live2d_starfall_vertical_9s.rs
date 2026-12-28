//! 商业发行级 9 秒 3 镜头 2.5D 竖屏 Live2D 番剧片段（《星降之夜 · STARFALL PROMISE》 720×1280）。
//!
//! 展示引擎商业级 2.5D 角色动画管线：
//! - `Rig2D::live2d_expression_mesh`（DQS 体积保持 2D Plastic 呼吸/风摆 + 像素锁定眨眼帧 & 口型帧精准切换）
//! - 竖屏 9:16 电影级运镜（全景建立 → 面部特写口型独白 → 星空拉远收尾）
//! - `NotoSerifCJK-Regular` 竖排宋体番剧标题 + `Inter-Light` 极简英文字标（克制高级，零廉价粗描边）
//! - `VolumetricRays` 暮色丁达尔光束 + 柔焦金色光斑粒子 + `LightLeak` / `CrossDissolve` 转场

use std::path::PathBuf;
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence, render_foley_wav,
    AnimTrack, AnimationProject, Camera2D, Easing, ExportFormat, ExportOptions, FoleyCue,
    FoleyKind, Keyframe, ParticleKind, ParticleTrackBuilder, PostProcess, Rig2D, ShotClip,
    ShotSequence, SubtitleTrackBuilder, TextAlign, TextStaggerMode, TextTrackBuilder, Track,
    TrackKind, Transform2D, TransitionKind, VectorShape,
};

const W: u32 = 720;
const H: u32 = 1280;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72;

const IMG_BASE: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_17594073326626105604.jpg";
const IMG_BLINK: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_12569855325717400620.jpg";
const IMG_SPEAK: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_3304757957091173149.jpg";

const FONT_SERIF_CJK: &str = "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc";
const FONT_INTER_LIGHT: &str = "/usr/share/fonts/opentype/inter/Inter-Light.otf";

fn anime_post_process() -> PostProcess {
    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.22;
    pp.bloom_strength = 0.20;
    pp.warmth = 0.05;
    pp.contrast = 1.04;
    pp.saturation = 1.05;
    pp.grain_strength = 0.022;
    pp
}

fn starlight_bokeh(z: i32, count: u32, seed: u64) -> Track {
    ParticleTrackBuilder::new(W, H)
        .kind(ParticleKind::Bokeh)
        .count(count)
        .color([255, 224, 168, 108])
        .secondary_color([176, 206, 255, 88])
        .size(2.5, 11.0)
        .speed(14.0)
        .drift(-14.0, -10.0)
        .seed(seed)
        .build("starlight_bokeh", "starlight_bokeh", z)
}

fn live2d_hero_track(
    blink_frames: &[u32],
    speak_ranges: &[(u32, u32)],
    sway_deg: f32,
    breath_px: f32,
) -> Track {
    // 源图 756x1344，略微超裁铺满 720x1280，确保 DQS 网格轻柔呼吸摇曳时边缘零露黑
    Track {
        id: "live2d_portrait".into(),
        name: "live2d_portrait".into(),
        z_index: 4,
        content: TrackKind::Rigged {
            canvas_w: W,
            canvas_h: H,
            rig: Rig2D::live2d_expression_mesh(
                IMG_BASE,
                IMG_BLINK,
                IMG_SPEAK,
                -18.0,
                -32.0,
                756.0,
                1344.0,
                SHOT_FRAMES,
                blink_frames,
                speak_ranges,
                sway_deg,
                breath_px,
            ),
        },
        ..Default::default()
    }
}

fn build_shot1_establishing() -> AnimationProject {
    let mut cam = Camera2D::centered(W, H);
    cam.zoom = AnimTrack {
        default_value: 1.02,
        keyframes: vec![
            Keyframe::new(0.0, 1.01, Easing::EaseInOutCubic),
            Keyframe::new((SHOT_FRAMES - 1) as f32, 1.09, Easing::EaseInOutCubic),
        ],
    };
    cam.y = AnimTrack {
        default_value: H as f32 * 0.5,
        keyframes: vec![
            Keyframe::new(0.0, H as f32 * 0.48, Easing::EaseInOutCubic),
            Keyframe::new((SHOT_FRAMES - 1) as f32, H as f32 * 0.51, Easing::EaseInOutCubic),
        ],
    };

    // 极简京阿尼风细竖线装饰
    let hairline = Track {
        id: "s1_hairline".into(),
        name: "s1_hairline".into(),
        z_index: 18,
        content: TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![VectorShape::RoundedRect {
                x: 618.0,
                y: 120.0,
                w: 1.5,
                h: 220.0,
                rx: 0.5,
                fill: [255, 242, 224, 150],
                stroke: None,
                stroke_width: 0.0,
            }],
        },
        ..Default::default()
    };

    let tracks = vec![
        // Shot 1：第 26 帧与第 58 帧自然眨眼，配合发丝呼吸轻摆
        live2d_hero_track(&[18, 35, 58], &[], 1.15, 3.2),
        Track::volumetric_rays("twilight_rays", 8, W, H, 660.0, 520.0, 158.0, [255, 206, 146, 130]),
        starlight_bokeh(12, 24, 101),
        hairline,
        TextTrackBuilder::new(W, H, "星降之夜", 650.0, 128.0)
            .font_size(42.0)
            .font_path(FONT_SERIF_CJK)
            .color([255, 249, 240, 246])
            .vertical(true)
            .letter_spacing(10.0)
            .stagger(TextStaggerMode::FadeUp, 10, 4.0)
            .drop_shadow([14, 18, 36, 150], 0.0, 4.0, 12.0)
            .build("s1_title_jp", "s1_title_jp", 20),
        TextTrackBuilder::new(W, H, "STARFALL  PROMISE", 52.0, 1188.0)
            .font_size(17.0)
            .font_path(FONT_INTER_LIGHT)
            .align(TextAlign::Left)
            .color([240, 232, 220, 215])
            .letter_spacing(5.5)
            .stagger(TextStaggerMode::FadeUp, 18, 1.0)
            .drop_shadow([10, 12, 24, 130], 0.0, 2.0, 6.0)
            .build("s1_sub_en", "s1_sub_en", 20),
    ];

    let mut proj = AnimationProject::new("live2d_s1_establish", W, H, FPS, SHOT_FRAMES)
        .with_background([14, 18, 34, 255])
        .with_tracks(tracks)
        .with_post_process(anime_post_process());
    proj.camera = cam;
    proj
}

fn build_shot2_closeup_lipsync() -> AnimationProject {
    // 通过主体图层推镜至面部特写，确保底部番剧台词字幕始终牢牢锁定在 720x1280 屏幕安全区
    let mk_close = |s: f32, ty: f32| Transform2D {
        tx: -16.0,
        ty,
        sx: s,
        sy: s,
        rot_deg: 0.0,
        skew_x_deg: 0.0,
        skew_y_deg: 0.0,
        pivot_x: W as f32 * 0.52,
        pivot_y: 550.0,
        opacity: 1.0,
    };
    let mut hero = live2d_hero_track(&[22, 58], &[(8, 64)], 0.85, 2.4);
    hero.transform = AnimTrack {
        default_value: mk_close(1.42, 42.0),
        keyframes: vec![
            Keyframe::new(0.0, mk_close(1.40, 48.0), Easing::EaseInOutCubic),
            Keyframe::new((SHOT_FRAMES - 1) as f32, mk_close(1.48, 28.0), Easing::EaseInOutCubic),
        ],
    };

    let tracks = vec![
        hero,
        Track::point_light("warm_cheek_glow", 9, W, H, 620.0, 540.0, 380.0, [255, 198, 136, 255], 0.28),
        starlight_bokeh(12, 18, 202),
        SubtitleTrackBuilder::new(W, H)
            .add_line(
                0.20,
                2.85,
                "「如果流星真的能实现愿望，今夜我想留住这阵风。」",
                Some("If a shooting star grants one wish, let tonight's breeze stay."),
            )
            .font_size(22.0, 13.0)
            .font_path(FONT_SERIF_CJK)
            .bottom_margin(68.0)
            .build("s2_dialogue", "s2_dialogue", 24),
    ];

    AnimationProject::new("live2d_s2_lipsync", W, H, FPS, SHOT_FRAMES)
        .with_background([14, 18, 34, 255])
        .with_tracks(tracks)
        .with_post_process(anime_post_process())
}

fn build_shot3_starry_finale() -> AnimationProject {
    let mut cam = Camera2D::centered(W, H);
    cam.zoom = AnimTrack {
        default_value: 1.12,
        keyframes: vec![
            Keyframe::new(0.0, 1.14, Easing::EaseOutCubic),
            Keyframe::new((SHOT_FRAMES - 1) as f32, 1.02, Easing::EaseOutCubic),
        ],
    };
    cam.y = AnimTrack {
        default_value: H as f32 * 0.46,
        keyframes: vec![
            Keyframe::new(0.0, H as f32 * 0.50, Easing::EaseOutCubic),
            Keyframe::new((SHOT_FRAMES - 1) as f32, H as f32 * 0.45, Easing::EaseOutCubic),
        ],
    };

    let tracks = vec![
        live2d_hero_track(&[20, 54], &[(6, 16)], 1.0, 2.8),
        Track::volumetric_rays("finale_rays", 8, W, H, 650.0, 500.0, 155.0, [255, 212, 154, 145]),
        starlight_bokeh(12, 30, 303),
        TextTrackBuilder::new(W, H, "星降之夜", W as f32 * 0.5, 165.0)
            .font_size(48.0)
            .font_path(FONT_SERIF_CJK)
            .color([255, 250, 242, 248])
            .letter_spacing(14.0)
            .align(TextAlign::Center)
            .stagger(TextStaggerMode::FadeUp, 12, 3.5)
            .drop_shadow([12, 16, 32, 150], 0.0, 4.0, 14.0)
            .build("s3_title", "s3_title", 20),
        TextTrackBuilder::new(W, H, "STARFALL PROMISE  ·  2026", W as f32 * 0.5, 238.0)
            .font_size(14.0)
            .font_path(FONT_INTER_LIGHT)
            .color([236, 228, 216, 215])
            .letter_spacing(5.5)
            .align(TextAlign::Center)
            .stagger(TextStaggerMode::FadeUp, 24, 1.0)
            .build("s3_meta", "s3_meta", 20),
    ];

    let mut proj = AnimationProject::new("live2d_s3_finale", W, H, FPS, SHOT_FRAMES)
        .with_background([14, 18, 34, 255])
        .with_tracks(tracks)
        .with_post_process(anime_post_process());
    proj.camera = cam;
    proj
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = PathBuf::from("/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output");
    std::fs::create_dir_all(&out_dir)?;

    let s1 = build_shot1_establishing();
    let s2 = build_shot2_closeup_lipsync();
    let s3 = build_shot3_starry_finale();

    for (label, proj) in [("Shot1", &s1), ("Shot2", &s2), ("Shot3", &s3)] {
        let diag = audit_project_diagnostics(proj);
        println!("[preflight] {label} warnings = {:?}", diag.layout_warnings);
    }

    let wav_path = PathBuf::from("/tmp/live2d_starfall_foley.wav");
    let cues = vec![
        FoleyCue::new(FoleyKind::BambooWind, 0.0).duration(9.0).gain(0.24),
        FoleyCue::new(FoleyKind::SynthPad, 0.0).duration(9.0).gain(0.36).pitch(1.0),
        FoleyCue::new(FoleyKind::SciFiChime, 0.4).gain(0.48).pitch(1.0),
        FoleyCue::new(FoleyKind::SciFiChime, 1.8).gain(0.44).pitch(1.122),
        FoleyCue::new(FoleyKind::SciFiChime, 3.2).gain(0.46).pitch(1.26),
        FoleyCue::new(FoleyKind::SciFiChime, 4.9).gain(0.42).pitch(1.498),
        FoleyCue::new(FoleyKind::SciFiChime, 6.4).gain(0.48).pitch(1.335),
        FoleyCue::new(FoleyKind::HarborBell, 7.2).gain(0.34).pitch(1.15),
    ];
    let audio_clip = render_foley_wav(&cues, 9.0, &wav_path)?;

    let seq = ShotSequence::new("live2d_starfall_vertical_9s", W, H, FPS)
        .with_shot(ShotClip::new("s1_establish", s1).with_transition(TransitionKind::GlowDissolve, 10, [20, 24, 42, 255]))
        .with_shot(ShotClip::new("s2_lipsync", s2).with_transition(TransitionKind::FilmBurn, 12, [255, 214, 158, 255]))
        .with_shot(ShotClip::new("s3_finale", s3))
        .with_audio(audio_clip);

    let qa_path = out_dir.join("live2d_starfall_vertical_9s_seq_qa.png");
    let labels = export_qa_sequence_sheet(&seq, &qa_path, 320)?;
    println!("[auto-qa] 2.5D 竖屏 Live2D QA: {:?}", labels);

    let mp4_path = out_dir.join("live2d_starfall_vertical_9s.mp4");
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
