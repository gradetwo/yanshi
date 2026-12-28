//! 商业饮食/饮品广告级 9 秒 3 镜头（《一盏宇治 · KYOTO MATCHA CRAFT》 1280×720）。
//!
//! 压测商业级饮食/饮品广告引擎管线：
//! - 亮度门控 `LightSweep(luma_threshold = 0.24)`：高光扫光仅掠过玻璃冰块与翠绿茶沫，暗调影棚背景零白带
//! - `GoboPattern::TreeCanopy` 晨窗树叶斑驳光影 + `SmokeFlow` 温热茶雾升腾 + `screen_space: true` 锁屏排版
//! - `NotoSerifCJK-Regular` + `PlayfairDisplay-Italic` + `Inter-Light` 日式奢华饮品编辑排版 + `Track::vermilion_seal_tracks` 朱文茶印

use std::path::PathBuf;
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence, render_foley_wav,
    AnimTrack, AnimationProject, Camera2D, Easing, ExportFormat, ExportOptions, FoleyCue,
    FoleyKind, GoboPattern, Keyframe, LightSweep, ParticleKind, ParticleTrackBuilder, PostProcess,
    RevealKind, RevealMask, ShotClip, ShotSequence, TextAlign, TextStaggerMode, TextTrackBuilder,
    Track, TrackKind, Transform2D, TransitionKind, VectorShape,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72;

const IMG_WHISK: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_13135323095211178055.jpg";
const IMG_POUR: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_18030231407740688768.jpg";
const IMG_PACKSHOT: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_17364143789824937673.jpg";

const FONT_SERIF_CJK: &str = "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc";
const FONT_PLAYFAIR: &str = "/usr/share/fonts/truetype/remy-style-packs/PlayfairDisplay-Regular.ttf";
const FONT_PLAYFAIR_ITALIC: &str = "/usr/share/fonts/truetype/remy-style-packs/PlayfairDisplay-Italic.ttf";
const FONT_INTER_LIGHT: &str = "/usr/share/fonts/opentype/inter/Inter-Light.otf";

fn matcha_post_process() -> PostProcess {
    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.22;
    pp.bloom_strength = 0.14;
    pp.warmth = 0.04;
    pp.contrast = 1.05;
    pp.saturation = 1.06;
    pp.grain_strength = 0.018;
    pp
}

fn culinary_shot_bg(
    id: &str,
    img_path: &str,
    tx0: f32,
    tx1: f32,
    s0: f32,
    s1: f32,
    luma_sweep: Option<(f32, f32, f32)>,
) -> Track {
    let mk = |tx: f32, s: f32| Transform2D {
        tx,
        ty: 0.0,
        sx: s,
        sy: s,
        rot_deg: 0.0,
        skew_x_deg: 0.0,
        skew_y_deg: 0.0,
        pivot_x: W as f32 * 0.5,
        pivot_y: H as f32 * 0.5,
        opacity: 1.0,
    };
    let mut tr = Track {
        id: id.into(),
        name: id.into(),
        z_index: 0,
        transform: AnimTrack {
            default_value: mk(tx0, s0),
            keyframes: vec![
                Keyframe::new(0.0, mk(tx0, s0), Easing::EaseInOutCubic),
                Keyframe::new((SHOT_FRAMES - 1) as f32, mk(tx1, s1), Easing::EaseInOutCubic),
            ],
        },
        content: TrackKind::BitmapRgba {
            width: W,
            height: H,
            file_path: Some(img_path.into()),
            rgba_b64: String::new(),
            source_layer_id: None,
        },
        ..Default::default()
    };
    if let Some((start_f, end_f, luma_th)) = luma_sweep {
        tr.effects.light_sweep = Some(LightSweep {
            angle_deg: 30.0,
            width_px: 84.0,
            color: [248, 255, 232, 255],
            intensity: 0.48,
            start_frame: start_f,
            end_frame: end_f,
            repeat: false,
            luma_threshold: luma_th,
        });
    }
    tr
}

fn hairline_rule(id: &str, z: i32, x: f32, y: f32, w: f32, start_f: f32, end_f: f32) -> Track {
    let mut tr = Track {
        id: id.into(),
        name: id.into(),
        z_index: z,
        screen_space: true,
        content: TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![VectorShape::RoundedRect {
                x,
                y,
                w,
                h: 1.5,
                rx: 0.5,
                fill: [198, 214, 162, 210],
                stroke: None,
                stroke_width: 0.0,
            }],
        },
        ..Default::default()
    };
    tr.reveal_mask = Some(RevealMask::wipe(RevealKind::WipeRight, start_f, end_f, 4.0));
    tr
}

fn build_shot1_whisk_craft() -> AnimationProject {
    let mut cam = Camera2D::centered(W, H);
    cam.zoom = AnimTrack {
        default_value: 1.02,
        keyframes: vec![
            Keyframe::new(0.0, 1.01, Easing::EaseInOutCubic),
            Keyframe::new((SHOT_FRAMES - 1) as f32, 1.09, Easing::EaseInOutCubic),
        ],
    };

    let tracks = vec![
        culinary_shot_bg("matcha_whisk", IMG_WHISK, 10.0, -14.0, 1.02, 1.06, Some((12.0, 58.0, 0.26))),
        // 温热茶碗上方的柔和热气升腾
        Track::smoke_flow(
            "tea_steam",
            6,
            W,
            H,
            [248, 252, 240, 48],
            [220, 238, 210, 28],
            0.36,
            Some([180.0, 40.0, 620.0, 380.0]),
        ),
        // 晨窗树影摇曳（2-octave 有机树冠斑驳光影）
        Track::gobo_shadow("morning_canopy", 9, W, H, GoboPattern::TreeCanopy, 22.0, 0.22),
        // 锁屏编辑排版：即使 Camera2D 推镜也不偏移
        TextTrackBuilder::new(W, H, "UJI · FIRST HARVEST", 78.0, 84.0)
            .font_size(16.0)
            .font_path(FONT_INTER_LIGHT)
            .color([222, 234, 198, 235])
            .align(TextAlign::Left)
            .letter_spacing(5.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 10, 1.0)
            .drop_shadow([8, 12, 8, 160], 0.0, 2.0, 8.0)
            .build("s1_kicker", "s1_kicker", 16),
        hairline_rule("s1_rule", 16, 78.0, 114.0, 168.0, 10.0, 30.0),
        TextTrackBuilder::new(W, H, "一 盏 宇 治", 78.0, 134.0)
            .font_size(44.0)
            .font_path(FONT_SERIF_CJK)
            .color([250, 252, 244, 248])
            .align(TextAlign::Left)
            .letter_spacing(10.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 14, 3.0)
            .drop_shadow([8, 12, 8, 170], 0.0, 4.0, 12.0)
            .build("s1_title", "s1_title", 16),
    ];

    let mut proj = AnimationProject::new("matcha_s1_whisk", W, H, FPS, SHOT_FRAMES)
        .with_background([14, 16, 12, 255])
        .with_tracks(tracks)
        .with_post_process(matcha_post_process());
    proj.camera = cam;
    proj
}

fn build_shot2_iced_pour() -> AnimationProject {
    let tracks = vec![
        // 亮度门控扫光（0.24）仅在冰块与玻璃杯高光处闪耀，暗色咖啡吧台背景保持纯净深邃
        culinary_shot_bg("matcha_pour", IMG_POUR, -8.0, 12.0, 1.02, 1.10, Some((8.0, 56.0, 0.24))),
        Track::point_light("glass_rim_glow", 6, W, H, 640.0, 260.0, 380.0, [216, 255, 192, 255], 0.22),
        ParticleTrackBuilder::new(W, H)
            .kind(ParticleKind::Bokeh)
            .count(18)
            .color([226, 248, 206, 78])
            .secondary_color([255, 250, 234, 58])
            .size(2.0, 6.0)
            .speed(12.0)
            .drift(8.0, -14.0)
            .seed(204)
            .build("dew_motes", "dew_motes", 10),
        TextTrackBuilder::new(W, H, "STONE-MILLED CEREMONIAL", 82.0, 558.0)
            .font_size(16.0)
            .font_path(FONT_INTER_LIGHT)
            .color([216, 232, 192, 238])
            .align(TextAlign::Left)
            .letter_spacing(4.5)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 10, 0.9)
            .drop_shadow([6, 10, 6, 175], 0.0, 2.0, 8.0)
            .build("s2_kicker", "s2_kicker", 16),
        hairline_rule("s2_rule", 16, 82.0, 588.0, 210.0, 12.0, 32.0),
        TextTrackBuilder::new(W, H, "Velvet Emerald, Over Ice", 82.0, 604.0)
            .font_size(34.0)
            .font_path(FONT_PLAYFAIR_ITALIC)
            .color([248, 250, 242, 246])
            .align(TextAlign::Left)
            .letter_spacing(1.5)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 16, 1.4)
            .drop_shadow([6, 10, 6, 175], 0.0, 3.0, 10.0)
            .build("s2_headline", "s2_headline", 16),
    ];

    AnimationProject::new("matcha_s2_pour", W, H, FPS, SHOT_FRAMES)
        .with_background([12, 14, 12, 255])
        .with_tracks(tracks)
        .with_post_process(matcha_post_process())
}

fn build_shot3_zen_packshot() -> AnimationProject {
    let mut tracks = vec![
        culinary_shot_bg("matcha_packshot", IMG_PACKSHOT, 0.0, -8.0, 1.01, 1.06, Some((14.0, 62.0, 0.22))),
        Track::smoke_flow(
            "cup_wisp",
            6,
            W,
            H,
            [248, 252, 242, 42],
            [218, 236, 206, 24],
            0.28,
            Some([220.0, 140.0, 360.0, 260.0]),
        ),
        // 右侧大片深暖炭灰留白：奢华茶品牌定版锁字
        TextTrackBuilder::new(W, H, "KYOTO  ·  EST. 1860", 900.0, 218.0)
            .font_size(16.0)
            .font_path(FONT_INTER_LIGHT)
            .color([208, 224, 184, 230])
            .letter_spacing(5.5)
            .align(TextAlign::Center)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 10, 0.8)
            .build("s3_origin", "s3_origin", 16),
        TextTrackBuilder::new(W, H, "KYOTO MATCHA", 900.0, 256.0)
            .font_size(48.0)
            .font_path(FONT_PLAYFAIR)
            .color([248, 248, 240, 250])
            .letter_spacing(6.5)
            .align(TextAlign::Center)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 14, 1.8)
            .build("s3_brand", "s3_brand", 16),
        hairline_rule("s3_rule", 16, 760.0, 332.0, 280.0, 16.0, 38.0),
        TextTrackBuilder::new(W, H, "宇 治 初 摘  ·  石 臼 慢 磨", 900.0, 358.0)
            .font_size(22.0)
            .font_path(FONT_SERIF_CJK)
            .color([226, 232, 218, 232])
            .letter_spacing(6.0)
            .align(TextAlign::Center)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 22, 1.8)
            .build("s3_cn_tag", "s3_cn_tag", 16),
    ];
    tracks.extend(Track::vermilion_seal_tracks("matcha_seal", 18, W, H, 882.0, 424.0, 36.0, "茶", 30));

    AnimationProject::new("matcha_s3_packshot", W, H, FPS, SHOT_FRAMES)
        .with_background([14, 15, 13, 255])
        .with_tracks(tracks)
        .with_post_process(matcha_post_process())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = PathBuf::from("/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output");
    std::fs::create_dir_all(&out_dir)?;

    let s1 = build_shot1_whisk_craft();
    let s2 = build_shot2_iced_pour();
    let s3 = build_shot3_zen_packshot();

    for (label, proj) in [("Shot1", &s1), ("Shot2", &s2), ("Shot3", &s3)] {
        let diag = audit_project_diagnostics(proj);
        println!("[preflight] {label} warnings = {:?}", diag.layout_warnings);
    }

    let wav_path = PathBuf::from("/tmp/kyoto_matcha_craft_foley.wav");
    let cues = vec![
        FoleyCue::new(FoleyKind::BambooWind, 0.0).duration(9.0).gain(0.24),
        FoleyCue::new(FoleyKind::BambooClack, 0.35).gain(0.55).pitch(1.0),
        FoleyCue::new(FoleyKind::InkSplash, 1.2).gain(0.32).pitch(1.15),
        FoleyCue::new(FoleyKind::WhooshTransition, 2.75).gain(0.38).pitch(0.95),
        FoleyCue::new(FoleyKind::InkSplash, 3.2).gain(0.44).pitch(1.35),
        FoleyCue::new(FoleyKind::SciFiChime, 4.1).gain(0.30).pitch(1.12),
        FoleyCue::new(FoleyKind::WhooshTransition, 5.75).gain(0.36).pitch(0.90),
        FoleyCue::new(FoleyKind::BambooClack, 6.3).gain(0.58).pitch(0.92),
        FoleyCue::new(FoleyKind::HarborBell, 6.8).gain(0.34).pitch(1.25),
    ];
    let audio_clip = render_foley_wav(&cues, 9.0, &wav_path)?;

    let seq = ShotSequence::new("kyoto_matcha_craft_9s", W, H, FPS)
        .with_shot(ShotClip::new("s1_whisk", s1).with_transition(TransitionKind::GlowDissolve, 12, [20, 24, 16, 255]))
        .with_shot(ShotClip::new("s2_pour", s2).with_transition(TransitionKind::FilmBurn, 12, [232, 244, 206, 255]))
        .with_shot(ShotClip::new("s3_packshot", s3))
        .with_audio(audio_clip);

    let qa_path = out_dir.join("kyoto_matcha_craft_9s_seq_qa.png");
    let labels = export_qa_sequence_sheet(&seq, &qa_path, 480)?;
    println!("[auto-qa] 商业饮品广告 QA: {:?}", labels);

    let mp4_path = out_dir.join("kyoto_matcha_craft_9s.mp4");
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
