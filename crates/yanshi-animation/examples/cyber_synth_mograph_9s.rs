//! 9 秒 3 镜头纯程序化赛博复古合成器 Motion Graphics（《NEON ANALOG LAB》）。
//!
//! 压测目标子系统：
//! - `ProceduralGauge`（`VuMeter` / `RotaryKnob` / `Oscilloscope` / `ProgressBar`）
//! - `Cable` 物理垂挂跳线 + `PointLight` 霓虹脉冲点光源
//! - `RainGlass` 雨夜玻璃折射 + `GoboShadow` 百叶窗光影 + `SmokeFlow` 霓虹薄雾
//! - `TextTrackBuilder`（动效错峰排版 + `OuterGlow`）+ `SpeechBubbleBuilder(CyberHud)` + `SubtitleTrackBuilder`
//! - `TransitionKind::BlurSlide` / `ZoomBlur` + 纯 Rust `foley.rs` 电子合成器音轨（零外部音频/零图片素材）

use std::path::PathBuf;
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence, render_foley_wav,
    AnimTrack, AnimationProject, Easing, ExportFormat, ExportOptions, FoleyCue,
    FoleyKind, GaugeKind, GoboPattern, GradientKind, GradientStop, Keyframe, PostProcess,
    ShotClip, ShotSequence, SpeechBubbleBuilder, SpeechBubbleStyle, SubtitleTrackBuilder,
    TextAlign, TextStaggerMode, TextTrackBuilder, Track, TrackKind, TransitionKind, VectorShape,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72; // 3s per shot

fn base_project(name: &str, tracks: Vec<Track>, pp: PostProcess) -> AnimationProject {
    AnimationProject::new(name, W, H, FPS, SHOT_FRAMES)
        .with_background([10, 12, 22, 255])
        .with_tracks(tracks)
        .with_post_process(pp)
}

fn neon_bg_track() -> Track {
    Track {
        id: "bg_grad".into(),
        name: "bg_grad".into(),
        z_index: 0,
        content: TrackKind::Gradient {
            canvas_w: W,
            canvas_h: H,
            gradient_kind: GradientKind::Radial,
            angle_deg: 0.0,
            center_x: 0.5,
            center_y: 0.45,
            radius: 0.85,
            stops: vec![
                GradientStop { pos: 0.0, color: [24, 28, 54, 255] },
                GradientStop { pos: 0.55, color: [13, 16, 32, 255] },
                GradientStop { pos: 1.0, color: [6, 8, 16, 255] },
            ],
        },
        ..Default::default()
    }
}

fn make_pulse_track(low: f32, high: f32) -> AnimTrack<f32> {
    let mut kfs = Vec::new();
    for step in 0..=12 {
        let f = step as f32 * 6.0;
        let v = if step % 2 == 0 { low } else { high };
        kfs.push(Keyframe::new(f, v, Easing::EaseInOutCubic));
    }
    AnimTrack { default_value: low, keyframes: kfs }
}

fn build_shot1_startup() -> AnimationProject {
    let tracks = vec![
        neon_bg_track(),
        Track::gobo_shadow("blinds", 2, W, H, GoboPattern::WindowBlinds, -18.0, 56.0),
        Track::smoke_flow(
            "studio_haze",
            4,
            W,
            H,
            [32, 210, 255, 72],
            [240, 56, 180, 58],
            0.55,
            Some([0.0, 220.0, W as f32, 500.0]),
        ),
        // 机架面板底框
        Track {
            id: "rack_panel".into(),
            name: "rack_panel".into(),
            z_index: 6,
            content: TrackKind::StaticShapes {
                canvas_w: W,
                canvas_h: H,
                shapes: vec![
                    VectorShape::RoundedRect {
                        x: 110.0,
                        y: 120.0,
                        w: 1060.0,
                        h: 480.0,
                        rx: 20.0,
                        fill: [18, 22, 38, 232],
                        stroke: Some([56, 232, 255, 190]),
                        stroke_width: 2.5,
                    },
                    VectorShape::RoundedRect {
                        x: 140.0,
                        y: 150.0,
                        w: 1000.0,
                        h: 54.0,
                        rx: 10.0,
                        fill: [12, 16, 28, 240],
                        stroke: Some([255, 64, 180, 150]),
                        stroke_width: 1.5,
                    },
                ],
            },
            ..Default::default()
        },
        // 顶部加载进度条（0 -> 1.0）
        Track::procedural_gauge(
            "boot_progress",
            10,
            W,
            H,
            GaugeKind::ProgressBar,
            170.0,
            515.0,
            940.0,
            42.0,
            AnimTrack {
                default_value: 0.05,
                keyframes: vec![
                    Keyframe::new(0.0, 0.05, Easing::EaseOutCubic),
                    Keyframe::new(42.0, 0.78, Easing::EaseInOutCubic),
                    Keyframe::new(62.0, 1.0, Easing::EaseOutCubic),
                ],
            },
        )
        .with_gauge_colors([46, 236, 255, 255], [255, 72, 184, 255], [12, 18, 32, 245], [56, 232, 255, 220]),
        // 中央 CRT 示波器
        Track::procedural_gauge(
            "main_scope",
            10,
            W,
            H,
            GaugeKind::Oscilloscope,
            170.0,
            235.0,
            600.0,
            245.0,
            make_pulse_track(0.32, 0.92),
        )
        .with_gauge_colors([56, 242, 255, 255], [255, 72, 188, 255], [10, 16, 28, 248], [52, 228, 255, 210]),
        // 右侧两个复古合成器旋钮
        Track::procedural_gauge(
            "knob_cutoff",
            10,
            W,
            H,
            GaugeKind::RotaryKnob,
            820.0,
            245.0,
            140.0,
            140.0,
            AnimTrack {
                default_value: 0.15,
                keyframes: vec![
                    Keyframe::new(0.0, 0.15, Easing::EaseInOutCubic),
                    Keyframe::new(36.0, 0.85, Easing::EaseInOutCubic),
                    Keyframe::new(71.0, 0.58, Easing::EaseOutCubic),
                ],
            },
        )
        .with_gauge_colors([42, 54, 82, 255], [52, 238, 255, 255], [14, 20, 36, 240], [160, 228, 255, 235]),
        Track::procedural_gauge(
            "knob_res",
            10,
            W,
            H,
            GaugeKind::RotaryKnob,
            980.0,
            245.0,
            140.0,
            140.0,
            AnimTrack {
                default_value: 0.72,
                keyframes: vec![
                    Keyframe::new(0.0, 0.72, Easing::EaseInOutCubic),
                    Keyframe::new(40.0, 0.28, Easing::EaseInOutCubic),
                    Keyframe::new(71.0, 0.76, Easing::EaseOutCubic),
                ],
            },
        )
        .with_gauge_colors([48, 42, 78, 255], [255, 76, 188, 255], [14, 20, 36, 240], [255, 168, 226, 235]),
        // 垂挂霓虹跳线
        Track::cable("cable_cyan", 14, W, H, 165.0, 200.0, 825.0, 415.0, 95.0, [48, 232, 255, 235]),
        Track::cable("cable_mag", 15, W, H, 220.0, 200.0, 1020.0, 425.0, 125.0, [255, 72, 184, 235]),
        // 霓虹点光源 + 雨夜前景玻璃
        Track::point_light("led_cyan", 18, W, H, 260.0, 260.0, 340.0, [40, 225, 255, 255], 0.52),
        Track::point_light("led_pink", 19, W, H, 980.0, 310.0, 320.0, [255, 64, 178, 255], 0.45),
        Track::rain_glass("rain_glass", 22, W, H, 52, 0.42),
        // 动效错峰大标题
        TextTrackBuilder::new(W, H, "NEON ANALOG LAB", W as f32 * 0.5, 158.0)
            .font_size(34.0)
            .color([225, 252, 255, 255])
            .letter_spacing(6.0)
            .stagger(TextStaggerMode::FadeUp, 2, 2.0)
            .outer_glow([42, 228, 255, 210], 8.0, 0.9)
            .build("title_s1", "title_s1", 26),
        TextTrackBuilder::new(W, H, "SYSTEM BOOT · 120 BPM", 965.0, 448.0)
            .font_size(20.0)
            .color([255, 168, 228, 255])
            .align(TextAlign::Center)
            .build("sub_s1", "sub_s1", 26),
    ];

    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.28;
    pp.bloom_strength = 0.22;
    pp.scanline_strength = 0.10;
    base_project("cyber_s1_startup", tracks, pp)
}

fn build_shot2_console() -> AnimationProject {
    let mut tracks = vec![
        neon_bg_track(),
        Track::gobo_shadow("blinds_s2", 2, W, H, GoboPattern::WindowBlinds, 15.0, 48.0),
        Track {
            id: "console_deck".into(),
            name: "console_deck".into(),
            z_index: 5,
            content: TrackKind::StaticShapes {
                canvas_w: W,
                canvas_h: H,
                shapes: vec![
                    VectorShape::RoundedRect {
                        x: 80.0,
                        y: 110.0,
                        w: 1120.0,
                        h: 510.0,
                        rx: 22.0,
                        fill: [16, 20, 34, 240],
                        stroke: Some([255, 76, 186, 200]),
                        stroke_width: 2.5,
                    },
                ],
            },
            ..Default::default()
        },
        // 双声道复古 VU 表
        Track::procedural_gauge(
            "vu_left",
            10,
            W,
            H,
            GaugeKind::VuMeter,
            125.0,
            155.0,
            340.0,
            210.0,
            make_pulse_track(0.28, 0.94),
        ),
        Track::procedural_gauge(
            "vu_right",
            10,
            W,
            H,
            GaugeKind::VuMeter,
            495.0,
            155.0,
            340.0,
            210.0,
            make_pulse_track(0.36, 0.88),
        ),
        // 下方宽幅示波器
        Track::procedural_gauge(
            "console_scope",
            10,
            W,
            H,
            GaugeKind::Oscilloscope,
            125.0,
            395.0,
            710.0,
            185.0,
            make_pulse_track(0.45, 0.98),
        )
        .with_gauge_colors([56, 242, 255, 255], [255, 76, 188, 255], [10, 16, 28, 248], [52, 228, 255, 210]),
        // 右侧三联旋钮
        Track::procedural_gauge(
            "knob_drive",
            10,
            W,
            H,
            GaugeKind::RotaryKnob,
            920.0,
            165.0,
            125.0,
            125.0,
            make_pulse_track(0.25, 0.82),
        )
        .with_gauge_colors([44, 56, 86, 255], [52, 238, 255, 255], [14, 20, 36, 240], [160, 228, 255, 235]),
        Track::procedural_gauge(
            "knob_warmth",
            10,
            W,
            H,
            GaugeKind::RotaryKnob,
            920.0,
            310.0,
            125.0,
            125.0,
            make_pulse_track(0.75, 0.35),
        )
        .with_gauge_colors([54, 42, 78, 255], [255, 76, 188, 255], [14, 20, 36, 240], [255, 168, 226, 235]),
        Track::procedural_gauge(
            "knob_mix",
            10,
            W,
            H,
            GaugeKind::RotaryKnob,
            920.0,
            455.0,
            125.0,
            125.0,
            AnimTrack::constant(0.66),
        )
        .with_gauge_colors([44, 56, 86, 255], [255, 206, 62, 255], [14, 20, 36, 240], [255, 226, 148, 235]),
        Track::cable("patch_1", 14, W, H, 855.0, 210.0, 1135.0, 520.0, 88.0, [255, 200, 52, 235]),
        Track::cable("patch_2", 15, W, H, 130.0, 385.0, 910.0, 515.0, 110.0, [56, 240, 255, 230]),
        Track::point_light("glow_vu", 18, W, H, 480.0, 250.0, 420.0, [255, 168, 72, 255], 0.35),
        Track::point_light("glow_scope", 19, W, H, 460.0, 490.0, 360.0, [48, 236, 255, 255], 0.44),
    ];

    // CyberHud 对话框气泡指向示波器
    tracks.extend(
        SpeechBubbleBuilder::new(
            W,
            H,
            "SIGNAL LOCKED\n120 BPM · ANALOG WARMTH",
            420.0,
            24.0,
            440.0,
            84.0,
        )
        .style(SpeechBubbleStyle::CyberHud)
        .tail_at(580.0, 148.0)
        .font_size(22.0)
        .range(10, 68)
        .pop_in(8)
        .build_tracks("hud_bubble", 28),
    );

    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.25;
    pp.bloom_strength = 0.24;
    pp.scanline_strength = 0.12;
    pp.chromatic_aberration = 1.2;
    base_project("cyber_s2_console", tracks, pp)
}

fn build_shot3_outro() -> AnimationProject {
    let tracks = vec![
        neon_bg_track(),
        Track::smoke_flow(
            "outro_haze",
            3,
            W,
            H,
            [255, 68, 184, 75],
            [42, 224, 255, 75],
            0.65,
            Some([0.0, 160.0, W as f32, 560.0]),
        ),
        Track::procedural_gauge(
            "outro_scope",
            8,
            W,
            H,
            GaugeKind::Oscilloscope,
            140.0,
            240.0,
            1000.0,
            250.0,
            make_pulse_track(0.35, 0.96),
        )
        .with_gauge_colors([56, 242, 255, 255], [255, 76, 188, 255], [10, 16, 28, 248], [52, 228, 255, 210]),
        Track::cable("outro_c1", 12, W, H, 90.0, 140.0, 420.0, 560.0, 110.0, [48, 236, 255, 225]),
        Track::cable("outro_c2", 13, W, H, 1190.0, 140.0, 860.0, 560.0, 110.0, [255, 72, 184, 225]),
        Track::point_light("outro_l1", 16, W, H, 380.0, 360.0, 420.0, [48, 230, 255, 255], 0.48),
        Track::point_light("outro_l2", 17, W, H, 900.0, 360.0, 420.0, [255, 70, 188, 255], 0.46),
        Track::rain_glass("outro_rain", 20, W, H, 64, 0.48),
        TextTrackBuilder::new(W, H, "YANSHI MOGRAPH", W as f32 * 0.5, 168.0)
            .font_size(58.0)
            .color([240, 252, 255, 255])
            .letter_spacing(8.0)
            .stagger(TextStaggerMode::PopScale, 4, 2.0)
            .outer_glow([52, 232, 255, 225], 12.0, 1.0)
            .build("outro_title", "outro_title", 26),
        SubtitleTrackBuilder::new(W, H)
            .add_line(0.2, 2.8, "纯 Rust 程序化动态图形 · 模拟仪表与雨夜光影", Some("Pure Rust Procedural Motion Graphics"))
            .font_size(24.0, 14.0)
            .build("outro_sub", "outro_sub", 30),
    ];

    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.30;
    pp.bloom_strength = 0.26;
    pp.scanline_strength = 0.12;
    pp.chromatic_aberration = 1.4;
    base_project("cyber_s3_outro", tracks, pp)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = PathBuf::from("/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output");
    std::fs::create_dir_all(&out_dir)?;

    let s1 = build_shot1_startup();
    let s2 = build_shot2_console();
    let s3 = build_shot3_outro();

    for (label, proj) in [("Shot1", &s1), ("Shot2", &s2), ("Shot3", &s3)] {
        let diag = audit_project_diagnostics(proj);
        println!("[preflight] {label} warnings = {:?}", diag.layout_warnings);
    }

    let wav_path = PathBuf::from("/tmp/cyber_synth_mograph_foley.wav");
    let cues = vec![
        FoleyCue::new(FoleyKind::RainAmbience, 0.0).duration(9.0).gain(0.26),
        FoleyCue::new(FoleyKind::SynthPad, 0.0).duration(9.0).gain(0.45).pitch(1.0),
        FoleyCue::new(FoleyKind::SynthBassPulse, 0.4).duration(8.2).gain(0.55).pitch(1.0),
        FoleyCue::new(FoleyKind::UiBeep, 0.6).gain(0.65),
        FoleyCue::new(FoleyKind::WhooshTransition, 2.55).gain(0.75),
        FoleyCue::new(FoleyKind::UiBeep, 3.35).gain(0.72).pitch(1.25),
        FoleyCue::new(FoleyKind::WhooshTransition, 5.45).gain(0.75).pitch(1.1),
        FoleyCue::new(FoleyKind::UiBeep, 6.2).gain(0.65).pitch(1.5),
    ];
    let audio_clip = render_foley_wav(&cues, 9.0, &wav_path)?;

    let seq = ShotSequence::new("cyber_synth_mograph_9s", W, H, FPS)
        .with_shot(ShotClip::new("s1_startup", s1).with_transition(TransitionKind::BlurSlide, 10, [10, 16, 32, 255]))
        .with_shot(ShotClip::new("s2_console", s2).with_transition(TransitionKind::ZoomBlur, 10, [16, 12, 32, 255]))
        .with_shot(ShotClip::new("s3_outro", s3))
        .with_audio(audio_clip);

    let qa_path = out_dir.join("cyber_synth_mograph_9s_seq_qa.png");
    let labels = export_qa_sequence_sheet(&seq, &qa_path, 4)?;
    println!("[auto-qa] 赛博合成器 Motion Graphics QA: {:?}", labels);

    let mp4_path = out_dir.join("cyber_synth_mograph_9s.mp4");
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
