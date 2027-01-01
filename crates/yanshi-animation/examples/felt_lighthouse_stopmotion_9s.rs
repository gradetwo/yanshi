//! Laika / Apple 假日广告级 9 秒 3 镜头微缩定格动画（《羊毛灯塔 · THE FELT LIGHTHOUSE》 1280×720）。
//!
//! 压测微缩定格动画管线：
//! - `ExposureMode::OnTwos`（真实 12fps 一拍二定格步进质感）
//! - `Rig2D::live2d_expression_mesh` 驱动手工羊毛毡小狐狸守塔人自然闭眼眨眼 + 提灯微呼吸
//! - `VolumetricRays` 灯塔暖金探照光束 + `PointLight` 提灯暖光闪烁 + `ParticleKind::Snow` 飘雪
//! - `screen_space: true` 锁屏电影字幕与 `PlayfairDisplay-Italic` / `NotoSerifCJK-Regular` 绘本排版

use std::path::PathBuf;
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence, render_foley_wav,
    AnimTrack, AnimationProject, Camera2D, Easing, ExportFormat, ExportOptions, ExposureMode,
    FoleyCue, FoleyKind, Keyframe, ParticleKind, ParticleTrackBuilder, PostProcess, Rig2D,
    ShotClip, ShotSequence, SubtitleTrackBuilder, TextAlign, TextStaggerMode, TextTrackBuilder,
    Track, TrackKind, Transform2D, TransitionKind,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72;

const IMG_LIGHTHOUSE: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_14886754126741797615.jpg";
const IMG_FOX_OPEN: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_7083148317229095594.jpg";
const IMG_FOX_BLINK: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_3079355399026349917.jpg";

const FONT_SERIF_CJK: &str = "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc";
const FONT_PLAYFAIR_ITALIC: &str = "/usr/share/fonts/truetype/remy-style-packs/PlayfairDisplay-Italic.ttf";
const FONT_INTER_LIGHT: &str = "/usr/share/fonts/opentype/inter/Inter-Light.otf";

fn stopmotion_post_process() -> PostProcess {
    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.24;
    pp.bloom_strength = 0.18;
    pp.warmth = 0.03;
    pp.contrast = 1.04;
    pp.saturation = 1.05;
    pp.grain_strength = 0.026; // 真实胶片定格颗粒感
    pp
}

fn falling_snow(z: i32, count: u32, seed: u64) -> Track {
    let mut tr = ParticleTrackBuilder::new(W, H)
        .kind(ParticleKind::Snow)
        .count(count)
        .color([244, 248, 255, 195])
        .secondary_color([216, 228, 246, 130])
        .size(2.0, 5.8)
        .speed(28.0)
        .drift(-26.0, 42.0)
        .seed(seed)
        .build("winter_snow", "winter_snow", z);
    tr.exposure = ExposureMode::OnTwos;
    tr
}

fn build_shot1_diorama_establish() -> AnimationProject {
    let mut cam = Camera2D::centered(W, H);
    cam.zoom = AnimTrack {
        extrapolation: Default::default(),
        default_value: 1.02,
        keyframes: vec![
            Keyframe::new(0.0, 1.02, Easing::EaseInOutCubic),
            Keyframe::new((SHOT_FRAMES - 1) as f32, 1.10, Easing::EaseInOutCubic),
        ],
    };

    let mut bg = Track {
        id: "felt_lighthouse_bg".into(),
        name: "felt_lighthouse_bg".into(),
        z_index: 0,
        exposure: ExposureMode::OnTwos,
        content: TrackKind::BitmapRgba {
            width: W,
            height: H,
            file_path: Some(IMG_LIGHTHOUSE.into()),
            rgba_b64: String::new(),
            source_layer_id: None,
        },
        ..Default::default()
    };
    bg.transform = AnimTrack::constant(Transform2D {
        tx: 0.0,
        ty: 0.0,
        sx: 1.02,
        sy: 1.02,
        pivot_x: W as f32 * 0.5,
        pivot_y: H as f32 * 0.5,
        ..Default::default()
    });

    // 灯塔温暖探照光束与提灯辉光（12fps 一拍二微闪）
    let mut beam = Track::volumetric_rays("lighthouse_beam", 6, W, H, 814.0, 134.0, 196.0, [255, 214, 136, 155]);
    beam.exposure = ExposureMode::OnTwos;
    let mut lantern_glow = Track::point_light("lantern_beacon", 8, W, H, 814.0, 134.0, 290.0, [255, 206, 120, 255], 0.42);
    lantern_glow.exposure = ExposureMode::OnTwos;

    let tracks = vec![
        bg,
        beam,
        lantern_glow,
        falling_snow(12, 42, 108),
        TextTrackBuilder::new(W, H, "A STOP-MOTION MINIATURE SHORT", 82.0, 88.0)
            .font_size(14.0)
            .font_path(FONT_INTER_LIGHT)
            .color([226, 232, 244, 225])
            .align(TextAlign::Left)
            .letter_spacing(4.5)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 8, 0.9)
            .drop_shadow([8, 12, 24, 160], 0.0, 2.0, 6.0)
            .build("s1_kicker", "s1_kicker", 18),
        TextTrackBuilder::new(W, H, "The Felt Lighthouse", 82.0, 118.0)
            .font_size(46.0)
            .font_path(FONT_PLAYFAIR_ITALIC)
            .color([255, 248, 234, 248])
            .align(TextAlign::Left)
            .letter_spacing(1.5)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 14, 1.8)
            .drop_shadow([8, 12, 24, 180], 0.0, 4.0, 12.0)
            .build("s1_title", "s1_title", 18),
    ];

    let mut proj = AnimationProject::new("felt_s1_lighthouse", W, H, FPS, SHOT_FRAMES)
        .with_background([16, 22, 36, 255])
        .with_tracks(tracks)
        .with_post_process(stopmotion_post_process());
    proj.camera = cam;
    proj
}

fn build_shot2_fox_keeper_blink() -> AnimationProject {
    let mut cam = Camera2D::centered(W, H);
    cam.zoom = AnimTrack {
        extrapolation: Default::default(),
        default_value: 1.03,
        keyframes: vec![
            Keyframe::new(0.0, 1.02, Easing::EaseInOutCubic),
            Keyframe::new((SHOT_FRAMES - 1) as f32, 1.08, Easing::EaseInOutCubic),
        ],
    };

    // 手工羊毛毡小狐狸守塔人：一拍二定格步进 + DQS 轻柔呼吸 + 第 35..38 帧温暖闭眼眨眼！
    let mut fox_rig = Track {
        id: "felt_fox_keeper".into(),
        name: "felt_fox_keeper".into(),
        z_index: 2,
        exposure: ExposureMode::OnTwos,
        content: TrackKind::Rigged {
            canvas_w: W,
            canvas_h: H,
            rig: Rig2D::live2d_expression_mesh(
                IMG_FOX_OPEN,
                IMG_FOX_BLINK,
                IMG_FOX_OPEN,
                -32.0,
                -18.0,
                1344.0,
                756.0,
                SHOT_FRAMES,
                &[16, 35, 58],
                &[],
                0.75,
                2.5,
            ),
        },
        ..Default::default()
    };
    fox_rig.transform = AnimTrack::constant(Transform2D::default());

    let mut lantern = Track::point_light("fox_lantern_glow", 8, W, H, 876.0, 446.0, 260.0, [255, 198, 108, 255], 0.44);
    lantern.exposure = ExposureMode::OnTwos;

    let tracks = vec![
        fox_rig,
        lantern,
        falling_snow(12, 36, 209),
        // 锁屏字幕（bg_box(None) 去掉灰底，纯电影白字+深蓝描边，即使 Camera2D 缩放也纹丝不动！）
        SubtitleTrackBuilder::new(W, H)
            .add_line(
                0.20,
                2.85,
                "雪夜再冷，灯塔的火光也总会等归航的船。",
                Some("No matter how cold the winter sea, the lantern stays lit."),
            )
            .font_size(24.0, 14.0)
            .font_path(FONT_SERIF_CJK)
            .bg_box(None)
            .bottom_margin(34.0)
            .build("s2_story_sub", "s2_story_sub", 20),
    ];

    let mut proj = AnimationProject::new("felt_s2_fox", W, H, FPS, SHOT_FRAMES)
        .with_background([16, 22, 36, 255])
        .with_tracks(tracks)
        .with_post_process(stopmotion_post_process());
    proj.camera = cam;
    proj
}

fn build_shot3_snowy_finale() -> AnimationProject {
    let mut cam = Camera2D::centered(W, H);
    cam.zoom = AnimTrack {
        extrapolation: Default::default(),
        default_value: 1.12,
        keyframes: vec![
            Keyframe::new(0.0, 1.14, Easing::EaseOutCubic),
            Keyframe::new((SHOT_FRAMES - 1) as f32, 1.02, Easing::EaseOutCubic),
        ],
    };

    let bg = Track {
        id: "felt_finale_bg".into(),
        name: "felt_finale_bg".into(),
        z_index: 0,
        exposure: ExposureMode::OnTwos,
        content: TrackKind::BitmapRgba {
            width: W,
            height: H,
            file_path: Some(IMG_LIGHTHOUSE.into()),
            rgba_b64: String::new(),
            source_layer_id: None,
        },
        ..Default::default()
    };

    let mut beam = Track::volumetric_rays("finale_beam", 6, W, H, 814.0, 134.0, 198.0, [255, 218, 144, 165]);
    beam.exposure = ExposureMode::OnTwos;

    let tracks = vec![
        bg,
        beam,
        Track::point_light("finale_beacon", 8, W, H, 814.0, 134.0, 320.0, [255, 208, 124, 255], 0.48),
        falling_snow(12, 48, 310),
        TextTrackBuilder::new(W, H, "羊 毛 灯 塔", 275.0, 196.0)
            .font_size(52.0)
            .font_path(FONT_SERIF_CJK)
            .color([255, 248, 236, 248])
            .letter_spacing(12.0)
            .align(TextAlign::Center)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 10, 3.5)
            .drop_shadow([10, 14, 28, 185], 0.0, 4.0, 14.0)
            .build("s3_cn_title", "s3_cn_title", 18),
        TextTrackBuilder::new(W, H, "The Felt Lighthouse  ·  Winter Tale", 275.0, 272.0)
            .font_size(20.0)
            .font_path(FONT_PLAYFAIR_ITALIC)
            .color([236, 224, 200, 232])
            .letter_spacing(1.5)
            .align(TextAlign::Center)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 20, 1.2)
            .drop_shadow([10, 14, 28, 175], 0.0, 3.0, 10.0)
            .build("s3_en_sub", "s3_en_sub", 18),
    ];

    let mut proj = AnimationProject::new("felt_s3_finale", W, H, FPS, SHOT_FRAMES)
        .with_background([16, 22, 36, 255])
        .with_tracks(tracks)
        .with_post_process(stopmotion_post_process());
    proj.camera = cam;
    proj
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = PathBuf::from("/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output");
    std::fs::create_dir_all(&out_dir)?;

    let s1 = build_shot1_diorama_establish();
    let s2 = build_shot2_fox_keeper_blink();
    let s3 = build_shot3_snowy_finale();

    for (label, proj) in [("Shot1", &s1), ("Shot2", &s2), ("Shot3", &s3)] {
        let diag = audit_project_diagnostics(proj);
        println!("[preflight] {label} warnings = {:?}", diag.layout_warnings);
    }

    let wav_path = PathBuf::from("/tmp/felt_lighthouse_stopmotion_foley.wav");
    let cues = vec![
        FoleyCue::new(FoleyKind::BambooWind, 0.0).duration(9.0).gain(0.28),
        FoleyCue::new(FoleyKind::HarborBell, 0.3).gain(0.55).pitch(0.92),
        FoleyCue::new(FoleyKind::SynthPad, 0.2).duration(8.6).gain(0.30).pitch(0.88),
        FoleyCue::new(FoleyKind::SciFiChime, 3.3).gain(0.34).pitch(1.05),
        FoleyCue::new(FoleyKind::HarborBell, 6.2).gain(0.52).pitch(1.0),
        FoleyCue::new(FoleyKind::SciFiChime, 7.2).gain(0.32).pitch(1.25),
    ];
    let audio_clip = render_foley_wav(&cues, 9.0, &wav_path)?;

    let seq = ShotSequence::new("felt_lighthouse_stopmotion_9s", W, H, FPS)
        .with_shot(ShotClip::new("s1_lighthouse", s1).with_transition(TransitionKind::GlowDissolve, 12, [20, 28, 46, 255]))
        .with_shot(ShotClip::new("s2_fox", s2).with_transition(TransitionKind::FilmBurn, 12, [255, 212, 146, 255]))
        .with_shot(ShotClip::new("s3_finale", s3))
        .with_audio(audio_clip);

    let qa_path = out_dir.join("felt_lighthouse_stopmotion_9s_seq_qa.png");
    let labels = export_qa_sequence_sheet(&seq, &qa_path, 480)?;
    println!("[auto-qa] 羊毛毡微缩定格动画 QA: {:?}", labels);

    let mp4_path = out_dir.join("felt_lighthouse_stopmotion_9s.mp4");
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
