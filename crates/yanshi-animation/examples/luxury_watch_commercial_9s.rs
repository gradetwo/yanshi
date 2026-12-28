//! 奢华商业级 9 秒 3 镜头瑞士机械腕表广告片（《CHRONO NOIR · CALIBRE 01》 1280×720）。
//!
//! 展示引擎高端 3D 质感商业产品广告管线：
//! - 暗黑影棚棚拍三机位剪辑（悬浮主视觉 → 陀飞轮机芯微距 → 湿暗石定版）
//! - `LightSweep` 金属表圈/蓝宝石玻璃动态斜向扫光 + 移动香槟金点光源镜面高光
//! - `PlayfairDisplay-Regular` + `Inter-Light` 瑞士奢华排版（大字距细体 + 1px 香槟金分割线 `RevealMask::wipe` 划入，零廉价霓虹描边）
//! - 极细影棚漂浮微尘粒子 + `CrossDissolve` / `LightLeak` 电影转场 + 机械表滴答与低频重音音效

use std::path::PathBuf;
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence, render_foley_wav,
    AnimTrack, AnimationProject, Easing, ExportFormat, ExportOptions, FoleyCue, FoleyKind,
    Keyframe, LightSweep, ParticleKind, ParticleTrackBuilder, PostProcess, RevealKind, RevealMask, ShotClip,
    ShotSequence, TextAlign, TextStaggerMode, TextTrackBuilder, Track, TrackKind, Transform2D,
    TransitionKind, VectorShape,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72;

const IMG_HERO: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_6634036493514924863.jpg";
const IMG_MACRO: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_13753896055169331385.jpg";
const IMG_PACKSHOT: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_12629222340654840914.jpg";

const FONT_PLAYFAIR: &str = "/usr/share/fonts/truetype/remy-style-packs/PlayfairDisplay-Regular.ttf";
const FONT_PLAYFAIR_ITALIC: &str = "/usr/share/fonts/truetype/remy-style-packs/PlayfairDisplay-Italic.ttf";
const FONT_INTER_LIGHT: &str = "/usr/share/fonts/opentype/inter/Inter-Light.otf";

fn luxury_post_process() -> PostProcess {
    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.28;
    pp.bloom_strength = 0.14;
    pp.contrast = 1.07;
    pp.saturation = 1.03;
    pp.warmth = 0.02;
    pp.grain_strength = 0.016;
    pp
}

fn studio_dust_motes(z: i32, seed: u64) -> Track {
    ParticleTrackBuilder::new(W, H)
        .kind(ParticleKind::Bokeh)
        .count(16)
        .color([238, 214, 176, 62])
        .secondary_color([200, 194, 184, 42])
        .size(1.5, 4.5)
        .speed(8.0)
        .drift(10.0, -6.0)
        .seed(seed)
        .build("studio_dust", "studio_dust", z)
}

fn studio_product_track(
    id: &str,
    img_path: &str,
    tx0: f32,
    tx1: f32,
    s0: f32,
    s1: f32,
    sweep_start: f32,
    sweep_end: f32,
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
        z_index: 2,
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
    tr.effects.light_sweep = Some(LightSweep {
        angle_deg: 32.0,
        width_px: 88.0,
        color: [255, 232, 194, 255],
        intensity: 0.52,
        start_frame: sweep_start,
        end_frame: sweep_end,
        repeat: false,
        luma_threshold: 0.20,
    });
    tr
}

fn champagne_hairline(id: &str, z: i32, x: f32, y: f32, w: f32, start_f: f32, end_f: f32) -> Track {
    let mut tr = Track {
        id: id.into(),
        name: id.into(),
        z_index: z,
        content: TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![VectorShape::RoundedRect {
                x,
                y,
                w,
                h: 1.5,
                rx: 0.5,
                fill: [216, 184, 138, 220],
                stroke: None,
                stroke_width: 0.0,
            }],
        },
        ..Default::default()
    };
    tr.reveal_mask = Some(RevealMask::wipe(RevealKind::WipeRight, start_f, end_f, 4.0));
    tr
}

fn build_shot1_hero_reveal() -> AnimationProject {
    let tracks = vec![
        studio_product_track("watch_hero", IMG_HERO, 0.0, -14.0, 1.02, 1.11, 10.0, 56.0),
        Track::point_light("champagne_rim", 6, W, H, 820.0, 210.0, 420.0, [255, 216, 162, 255], 0.24),
        studio_dust_motes(10, 101),
        TextTrackBuilder::new(W, H, "GRADE 5 TITANIUM", 84.0, 92.0)
            .font_size(17.0)
            .font_path(FONT_INTER_LIGHT)
            .color([232, 202, 158, 240])
            .align(TextAlign::Left)
            .letter_spacing(5.0)
            .stagger(TextStaggerMode::FadeUp, 12, 1.0)
            .build("s1_kicker", "s1_kicker", 16),
        champagne_hairline("s1_rule", 16, 84.0, 124.0, 148.0, 10.0, 32.0),
        TextTrackBuilder::new(W, H, "Sculpted in Shadow", 84.0, 142.0)
            .font_size(36.0)
            .font_path(FONT_PLAYFAIR_ITALIC)
            .color([248, 242, 232, 248])
            .align(TextAlign::Left)
            .letter_spacing(1.5)
            .stagger(TextStaggerMode::FadeUp, 16, 1.5)
            .build("s1_headline", "s1_headline", 16),
    ];

    AnimationProject::new("watch_s1_hero", W, H, FPS, SHOT_FRAMES)
        .with_background([8, 9, 12, 255])
        .with_tracks(tracks)
        .with_post_process(luxury_post_process())
}

fn build_shot2_tourbillon_macro() -> AnimationProject {
    let tracks = vec![
        studio_product_track("watch_macro", IMG_MACRO, 18.0, -24.0, 1.04, 1.12, 8.0, 54.0),
        Track::point_light("ruby_glint", 6, W, H, 520.0, 260.0, 360.0, [255, 204, 142, 255], 0.22),
        studio_dust_motes(10, 202),
        TextTrackBuilder::new(W, H, "CALIBRE 01", 86.0, 554.0)
            .font_size(38.0)
            .font_path(FONT_PLAYFAIR)
            .color([250, 244, 234, 250])
            .align(TextAlign::Left)
            .letter_spacing(6.0)
            .stagger(TextStaggerMode::FadeUp, 8, 1.8)
            .drop_shadow([0, 0, 0, 180], 0.0, 3.0, 10.0)
            .build("s2_calibre", "s2_calibre", 16),
        champagne_hairline("s2_rule", 16, 86.0, 610.0, 240.0, 10.0, 30.0),
        TextTrackBuilder::new(W, H, "FLYING TOURBILLON  ·  28,800 VPH  ·  72H RESERVE", 86.0, 626.0)
            .font_size(16.0)
            .font_path(FONT_INTER_LIGHT)
            .color([232, 214, 184, 240])
            .align(TextAlign::Left)
            .letter_spacing(3.8)
            .stagger(TextStaggerMode::FadeUp, 18, 0.8)
            .drop_shadow([0, 0, 0, 180], 0.0, 2.0, 8.0)
            .build("s2_specs", "s2_specs", 16),
    ];

    AnimationProject::new("watch_s2_macro", W, H, FPS, SHOT_FRAMES)
        .with_background([8, 9, 12, 255])
        .with_tracks(tracks)
        .with_post_process(luxury_post_process())
}

fn build_shot3_packshot_finale() -> AnimationProject {
    let tracks = vec![
        studio_product_track("watch_packshot", IMG_PACKSHOT, 0.0, -8.0, 1.01, 1.06, 12.0, 60.0),
        Track::point_light("softbox_key", 6, W, H, 380.0, 180.0, 440.0, [255, 224, 180, 255], 0.20),
        studio_dust_motes(10, 303),
        // 右侧大片深黑留白区：瑞士奢华品牌定版锁字
        TextTrackBuilder::new(W, H, "GENÈVE  ·  SWISS MADE", 880.0, 238.0)
            .font_size(16.0)
            .font_path(FONT_INTER_LIGHT)
            .color([232, 202, 158, 240])
            .letter_spacing(5.5)
            .align(TextAlign::Center)
            .stagger(TextStaggerMode::FadeUp, 10, 0.8)
            .build("s3_origin", "s3_origin", 16),
        TextTrackBuilder::new(W, H, "CHRONO NOIR", 880.0, 282.0)
            .font_size(54.0)
            .font_path(FONT_PLAYFAIR)
            .color([246, 240, 230, 250])
            .letter_spacing(8.0)
            .align(TextAlign::Center)
            .stagger(TextStaggerMode::FadeUp, 14, 2.0)
            .build("s3_brand", "s3_brand", 16),
        champagne_hairline("s3_rule", 16, 740.0, 366.0, 280.0, 16.0, 38.0),
        TextTrackBuilder::new(W, H, "TIME, SCULPTED IN TITANIUM", 880.0, 390.0)
            .font_size(17.0)
            .font_path(FONT_INTER_LIGHT)
            .color([218, 212, 202, 235])
            .letter_spacing(4.5)
            .align(TextAlign::Center)
            .stagger(TextStaggerMode::FadeUp, 24, 0.9)
            .build("s3_tagline", "s3_tagline", 16),
    ];

    AnimationProject::new("watch_s3_packshot", W, H, FPS, SHOT_FRAMES)
        .with_background([8, 9, 12, 255])
        .with_tracks(tracks)
        .with_post_process(luxury_post_process())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = PathBuf::from("/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output");
    std::fs::create_dir_all(&out_dir)?;

    let s1 = build_shot1_hero_reveal();
    let s2 = build_shot2_tourbillon_macro();
    let s3 = build_shot3_packshot_finale();

    for (label, proj) in [("Shot1", &s1), ("Shot2", &s2), ("Shot3", &s3)] {
        let diag = audit_project_diagnostics(proj);
        println!("[preflight] {label} warnings = {:?}", diag.layout_warnings);
    }

    let wav_path = PathBuf::from("/tmp/luxury_watch_commercial_foley.wav");
    let mut cues = vec![
        FoleyCue::new(FoleyKind::SynthPad, 0.0).duration(9.0).gain(0.32).pitch(0.75),
        FoleyCue::new(FoleyKind::ImpactBoom, 0.15).gain(0.55).pitch(0.68),
        FoleyCue::new(FoleyKind::WhooshTransition, 2.7).gain(0.45).pitch(0.85),
        FoleyCue::new(FoleyKind::ImpactBoom, 3.05).gain(0.58).pitch(0.72),
        FoleyCue::new(FoleyKind::WhooshTransition, 5.7).gain(0.45).pitch(0.90),
        FoleyCue::new(FoleyKind::ImpactBoom, 6.05).gain(0.62).pitch(0.70),
        FoleyCue::new(FoleyKind::SciFiChime, 6.4).gain(0.30).pitch(1.25),
    ];
    // 精密机械擒纵滴答脉冲（每秒 4 拍）
    for i in 0..34 {
        let t = 0.25 + i as f32 * 0.25;
        let pitch = if i % 2 == 0 { 1.8 } else { 1.55 };
        cues.push(FoleyCue::new(FoleyKind::UiBeep, t).gain(0.14).pitch(pitch));
    }
    let audio_clip = render_foley_wav(&cues, 9.0, &wav_path)?;

    let seq = ShotSequence::new("luxury_watch_commercial_9s", W, H, FPS)
        .with_shot(ShotClip::new("s1_hero", s1).with_transition(TransitionKind::GlowDissolve, 12, [10, 10, 14, 255]))
        .with_shot(ShotClip::new("s2_macro", s2).with_transition(TransitionKind::FilmBurn, 12, [255, 224, 178, 255]))
        .with_shot(ShotClip::new("s3_packshot", s3))
        .with_audio(audio_clip);

    let qa_path = out_dir.join("luxury_watch_commercial_9s_seq_qa.png");
    let labels = export_qa_sequence_sheet(&seq, &qa_path, 480)?;
    println!("[auto-qa] 商业机械腕表广告 QA: {:?}", labels);

    let mp4_path = out_dir.join("luxury_watch_commercial_9s.mp4");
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
