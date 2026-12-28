//! 商业级 9 秒 3 镜头赛博动态漫画与破框分格动作片（《霓虹猎手 · NEON RONIN》）。
//!
//! 压测商业级子系统：
//! - `ComicPanelBuilder`（Spider-Verse / 番剧 OP 斜切分格遮罩 + 霓虹分格边框 + 人物破框 3D 景深）
//! - `extract_clean_cutout`（赛博霓虹武士立绘高清抠图 + 封闭白洞清理 + 雨夜街巷环境光融合）
//! - `add_sakuga_impact_beat`（帧锁死冲击帧 + 闪电 + 镜头震动 + 色散爆发）
//! - `TextTrackBuilder`（斜体 `skew_x` + 赛博青粉渐变填色 + 双描边 + 霓虹辉光）
//! - `RainGlass` + `SmokeFlow` + `SpeechBubbleBuilder(CyberHud)` + `TransitionKind::FlashCut` / `ZoomBlur`

use std::path::{Path, PathBuf};
use yanshi_animation::{
    add_sakuga_impact_beat, audit_project_diagnostics, export_qa_sequence_sheet,
    export_shot_sequence, extract_clean_cutout, render_foley_wav, AnimTrack, AnimationProject,
    CelFxKind, ComicPanelBuilder, DropShadow, Easing, ExportFormat, ExportOptions, FoleyCue,
    FoleyKind, GradientStop, ImpactFrameStyle, Keyframe, PostProcess, RimLight, ShotClip, ShotSequence,
    SpeechBubbleBuilder, SpeechBubbleStyle, SubtitleTrackBuilder, TextAlign, TextStaggerMode,
    TextTrackBuilder, Track, TrackKind, Transform2D, TransitionKind,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72;

const BG_ALLEY: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_4961804180183463835.jpg";
const RAW_HERO: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_4580090480886802938.jpg";

fn alley_pan_track(id: &str, z: i32, tx0: f32, tx1: f32, s0: f32, s1: f32) -> Track {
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
    Track {
        id: id.into(),
        name: id.into(),
        z_index: z,
        transform: AnimTrack {
            default_value: mk(tx0, s0),
            keyframes: vec![
                Keyframe::new(0.0, mk(tx0, s0), Easing::EaseOutCubic),
                Keyframe::new((SHOT_FRAMES - 1) as f32, mk(tx1, s1), Easing::EaseInOutCubic),
            ],
        },
        content: TrackKind::BitmapRgba {
            width: W,
            height: H,
            file_path: Some(BG_ALLEY.into()),
            rgba_b64: String::new(),
            source_layer_id: None,
        },
        ..Default::default()
    }
}

fn cyber_post_process() -> PostProcess {
    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.28;
    pp.bloom_strength = 0.25;
    pp.contrast = 1.08;
    pp.saturation = 1.10;
    pp.chromatic_aberration = 1.3;
    pp.grain_strength = 0.03;
    pp
}

fn build_shot1_split_panels() -> AnimationProject {
    let mut tracks = Vec::new();

    // 左侧斜切漫画分格（雨夜街景推近）
    tracks.extend(
        ComicPanelBuilder::new(
            W,
            H,
            vec![[36.0, 44.0], [670.0, 44.0], [565.0, 676.0], [36.0, 676.0]],
        )
        .border([52, 236, 255, 255], 6.0)
        .outer_glow([42, 224, 255, 200], 10.0, 0.9)
        .wrap_track("panel_left", alley_pan_track("alley_l", 6, -40.0, 20.0, 1.08, 1.18), 10),
    );

    // 右侧斜切漫画分格（霓虹招牌特写）
    tracks.extend(
        ComicPanelBuilder::new(
            W,
            H,
            vec![[706.0, 44.0], [1244.0, 44.0], [1244.0, 676.0], [602.0, 676.0]],
        )
        .border([255, 68, 186, 255], 6.0)
        .outer_glow([255, 58, 178, 200], 10.0, 0.9)
        .wrap_track("panel_right", alley_pan_track("alley_r", 14, 55.0, -25.0, 1.24, 1.34), 18),
    );

    tracks.push(Track::rain_glass("s1_rain", 22, W, H, 54, 0.42));
    tracks.push(
        TextTrackBuilder::new(W, H, "NEON RONIN", W as f32 * 0.5, 240.0)
            .font_size(86.0)
            .color([245, 252, 255, 255])
            .fill_gradient(
                vec![
                    GradientStop { pos: 0.0, color: [88, 244, 255, 255] },
                    GradientStop { pos: 0.52, color: [255, 255, 255, 255] },
                    GradientStop { pos: 1.0, color: [255, 86, 198, 255] },
                ],
                105.0,
            )
            .stroke([10, 12, 22, 255], 7.0)
            .outer_stroke([56, 236, 255, 190], 12.0)
            .align(TextAlign::Center)
            .skew_x(-10.0)
            .letter_spacing(6.0)
            .stagger(TextStaggerMode::PopScale, 4, 2.0)
            .build("comic_logo", "comic_logo", 28),
    );
    tracks.push(
        TextTrackBuilder::new(W, H, "NEO-TOKYO 2099  //  MOTION COMIC", W as f32 * 0.5, 355.0)
            .font_size(24.0)
            .color([255, 232, 132, 255])
            .align(TextAlign::Center)
            .stroke([10, 12, 22, 255], 5.5)
            .letter_spacing(4.0)
            .stagger(TextStaggerMode::FadeUp, 18, 1.0)
            .build("comic_tag", "comic_tag", 28),
    );

    AnimationProject::new("neon_s1_panels", W, H, FPS, SHOT_FRAMES)
        .with_background([8, 10, 18, 255])
        .with_tracks(tracks)
        .with_post_process(cyber_post_process())
}

fn build_shot2_popout_action(hero_png: &str, hero_w: u32, hero_h: u32) -> AnimationProject {
    let mut tracks = Vec::new();

    // 居中大斜切漫画分格（背景雨夜街巷）
    tracks.extend(
        ComicPanelBuilder::new(
            W,
            H,
            vec![[110.0, 58.0], [1190.0, 38.0], [1140.0, 662.0], [64.0, 682.0]],
        )
        .border([248, 252, 255, 255], 7.0)
        .outer_glow([52, 232, 255, 210], 12.0, 0.95)
        .wrap_track("action_panel", alley_pan_track("alley_act", 6, 0.0, -35.0, 1.10, 1.24), 12),
    );

    // 赛博霓虹武士立绘：z_index = 20 破框跃出漫画边框之外，形成 Spider-Verse 3D 破框张力！
    let hx = (W as f32 - hero_w as f32) * 0.5 - 30.0;
    let hy = (H as f32 - hero_h as f32) * 0.5 + 16.0;
    let mk_hero = |tx_off: f32, ty_off: f32, s: f32, rot: f32| Transform2D {
        tx: hx + tx_off,
        ty: hy + ty_off,
        sx: s,
        sy: s,
        rot_deg: rot,
        skew_x_deg: 0.0,
        skew_y_deg: 0.0,
        pivot_x: hero_w as f32 * 0.5,
        pivot_y: hero_h as f32 * 0.5,
        opacity: 1.0,
    };

    let mut hero_track = Track {
        id: "cyber_hero_popout".into(),
        name: "cyber_hero_popout".into(),
        z_index: 20,
        transform: AnimTrack {
            default_value: mk_hero(-90.0, 30.0, 0.84, -3.5),
            keyframes: vec![
                Keyframe::new(0.0, mk_hero(-90.0, 30.0, 0.84, -3.5), Easing::EaseOutCubic),
                Keyframe::new(26.0, mk_hero(-18.0, 8.0, 0.98, -1.0), Easing::EaseInOutCubic),
                Keyframe::new(32.0, mk_hero(28.0, -10.0, 1.12, 2.2), Easing::EaseOutCubic),
                Keyframe::new((SHOT_FRAMES - 1) as f32, mk_hero(44.0, -14.0, 1.16, 1.5), Easing::EaseOutCubic),
            ],
        },
        content: TrackKind::BitmapRgba {
            width: hero_w,
            height: hero_h,
            file_path: Some(hero_png.into()),
            rgba_b64: String::new(),
            source_layer_id: None,
        },
        ..Default::default()
    };
    hero_track.effects.drop_shadow = Some(DropShadow {
        color: [6, 8, 18, 190],
        dx: 14.0,
        dy: 18.0,
        blur_px: 18.0,
    });
    hero_track.effects.rim_light = Some(RimLight {
        color: [56, 238, 255, 240],
        angle_deg: -35.0,
        width_px: 3.5,
        intensity: 0.85,
        follow_point_light: false,
    });
    tracks.push(hero_track);

    // 围绕能量太刀的赛璐璐电弧闪电
    tracks.push(Track::cel_fx("katana_lightning", 24, W, H, CelFxKind::CelLightning, 28, 20, [0.41, 0.56], 0.72));
    tracks.push(Track::point_light("blade_flash", 25, W, H, 620.0, 380.0, 360.0, [52, 236, 255, 255], 0.55));

    // CyberHud 对话气泡
    tracks.extend(
        SpeechBubbleBuilder::new(W, H, "目标锁定 // 斩断黑夜！", 795.0, 84.0, 385.0, 88.0)
            .style(SpeechBubbleStyle::CyberHud)
            .tail_at(735.0, 225.0)
            .font_size(27.0)
            .range(10, 68)
            .pop_in(6)
            .build_tracks("hero_shout", 28),
    );

    let mut proj = AnimationProject::new("neon_s2_action", W, H, FPS, SHOT_FRAMES)
        .with_background([8, 10, 18, 255])
        .with_tracks(tracks)
        .with_post_process(cyber_post_process());

    // 在第 32 帧一键锁死 Sakuga 冲击帧 + 火花 + 镜头震动 + 色散爆发！
    add_sakuga_impact_beat(&mut proj, "neon_slash", 32, [0.50, 0.52], ImpactFrameStyle::InvertedFlash, 22.0, 32);
    proj
}

fn build_shot3_hero_finale(hero_png: &str, hero_w: u32, hero_h: u32) -> AnimationProject {
    let mk_hero = |s: f32| Transform2D {
        tx: 640.0 - hero_w as f32 * 0.5 + 190.0,
        ty: 360.0 - hero_h as f32 * 0.5 + 15.0,
        sx: s,
        sy: s,
        rot_deg: 0.0,
        skew_x_deg: 0.0,
        skew_y_deg: 0.0,
        pivot_x: hero_w as f32 * 0.5,
        pivot_y: hero_h as f32 * 0.5,
        opacity: 1.0,
    };
    let mut hero_fg = Track {
        id: "hero_finale".into(),
        name: "hero_finale".into(),
        z_index: 12,
        transform: AnimTrack {
            default_value: mk_hero(0.96),
            keyframes: vec![
                Keyframe::new(0.0, mk_hero(0.94), Easing::EaseOutCubic),
                Keyframe::new((SHOT_FRAMES - 1) as f32, mk_hero(1.04), Easing::EaseInOutCubic),
            ],
        },
        content: TrackKind::BitmapRgba {
            width: hero_w,
            height: hero_h,
            file_path: Some(hero_png.into()),
            rgba_b64: String::new(),
            source_layer_id: None,
        },
        ..Default::default()
    };
    hero_fg.effects.rim_light = Some(RimLight {
        color: [255, 72, 190, 235],
        angle_deg: 145.0,
        width_px: 3.5,
        intensity: 0.80,
        follow_point_light: false,
    });

    let tracks = vec![
        alley_pan_track("alley_finale", 0, 0.0, 20.0, 1.06, 1.14),
        Track::smoke_flow("alley_mist", 5, W, H, [48, 226, 255, 68], [255, 64, 186, 56], 0.52, Some([0.0, 320.0, W as f32, 400.0])),
        hero_fg,
        Track::point_light("neon_l", 16, W, H, 260.0, 320.0, 420.0, [48, 232, 255, 255], 0.44),
        Track::rain_glass("finale_rain", 20, W, H, 62, 0.45),
        TextTrackBuilder::new(W, H, "霓 虹 猎 手", 345.0, 220.0)
            .font_size(72.0)
            .color([245, 252, 255, 255])
            .fill_gradient(
                vec![
                    GradientStop { pos: 0.0, color: [84, 242, 255, 255] },
                    GradientStop { pos: 1.0, color: [255, 86, 198, 255] },
                ],
                95.0,
            )
            .stroke([10, 12, 24, 255], 6.0)
            .outer_stroke([56, 236, 255, 180], 10.0)
            .skew_x(-8.0)
            .align(TextAlign::Center)
            .stagger(TextStaggerMode::ClipSlideUp, 6, 3.0)
            .build("finale_logo", "finale_logo", 26),
        SubtitleTrackBuilder::new(W, H)
            .add_line(
                0.2,
                2.8,
                "斜切漫画分格 · 破框立体景深 · 帧锁死作画冲击",
                Some("Motion Comic Panels · 3D Pop-Out Depth · Sakuga Impact"),
            )
            .font_size(24.0, 14.0)
            .build("finale_sub", "finale_sub", 30),
    ];

    AnimationProject::new("neon_s3_finale", W, H, FPS, SHOT_FRAMES)
        .with_background([8, 10, 18, 255])
        .with_tracks(tracks)
        .with_post_process(cyber_post_process())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = PathBuf::from("/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output");
    let prep_dir = PathBuf::from("/tmp/yanshi_neon_comic_prep");
    std::fs::create_dir_all(&out_dir)?;
    std::fs::create_dir_all(&prep_dir)?;

    let (hero_w, hero_h, hero_png) = extract_clean_cutout(
        RAW_HERO,
        prep_dir.join("cyber_hero_clean.png"),
        238,
        true,
        14,
        620,
        Some(Path::new(BG_ALLEY)),
        0.22,
    )?;
    println!("[asset_prep] 赛博霓虹武士立绘透明抠图完成: {hero_w}x{hero_h}");

    let s1 = build_shot1_split_panels();
    let s2 = build_shot2_popout_action(&hero_png, hero_w, hero_h);
    let s3 = build_shot3_hero_finale(&hero_png, hero_w, hero_h);

    for (label, proj) in [("Shot1", &s1), ("Shot2", &s2), ("Shot3", &s3)] {
        let diag = audit_project_diagnostics(proj);
        println!("[preflight] {label} warnings = {:?}", diag.layout_warnings);
    }

    let wav_path = PathBuf::from("/tmp/neon_comic_panels_foley.wav");
    let cues = vec![
        FoleyCue::new(FoleyKind::RainAmbience, 0.0).duration(9.0).gain(0.28),
        FoleyCue::new(FoleyKind::SynthPad, 0.0).duration(9.0).gain(0.42).pitch(0.92),
        FoleyCue::new(FoleyKind::SynthBassPulse, 0.2).duration(8.5).gain(0.58).pitch(1.0),
        FoleyCue::new(FoleyKind::UiBeep, 0.5).gain(0.62).pitch(1.2),
        FoleyCue::new(FoleyKind::WhooshTransition, 2.55).gain(0.72),
        FoleyCue::new(FoleyKind::SwordUnsheathe, 3.3).gain(0.68).pitch(1.15),
        // 精准对齐 Shot2 第 32 帧高潮冲击
        FoleyCue::new(FoleyKind::SwordSlash, 3.85).gain(0.85).pitch(1.18),
        FoleyCue::new(FoleyKind::ImpactBoom, 3.92).gain(0.95).pitch(0.95),
        FoleyCue::new(FoleyKind::WhooshTransition, 5.5).gain(0.72).pitch(1.1),
        FoleyCue::new(FoleyKind::SciFiChime, 6.25).gain(0.55).pitch(1.35),
    ];
    let audio_clip = render_foley_wav(&cues, 9.0, &wav_path)?;

    let seq = ShotSequence::new("neon_comic_panels_9s", W, H, FPS)
        .with_shot(ShotClip::new("s1_panels", s1).with_transition(TransitionKind::FlashCut, 6, [255, 255, 255, 255]))
        .with_shot(ShotClip::new("s2_action", s2).with_transition(TransitionKind::ZoomBlur, 10, [14, 16, 32, 255]))
        .with_shot(ShotClip::new("s3_finale", s3))
        .with_audio(audio_clip);

    let qa_path = out_dir.join("neon_comic_panels_9s_seq_qa.png");
    let labels = export_qa_sequence_sheet(&seq, &qa_path, 480)?;
    println!("[auto-qa] 赛博动态漫画 QA: {:?}", labels);

    let mp4_path = out_dir.join("neon_comic_panels_9s.mp4");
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
