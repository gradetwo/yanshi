//! 9 秒 3 镜头多角色双足生物力学步态追逐喜剧（《抢鱼干大作战》）。
//!
//! 压测目标子系统：
//! - `build_stylized_biped_rig` + `GaitStyle::CartoonSneak` / `CartoonRun` / `WilliamsBriskWalk`
//! - 双角色同台追逐 + 弹簧物理围巾 + `Transform2D` 横向奔跑位移动画
//! - `SpeechBubbleBuilder(Classic)` 双人喜剧漫画对话气泡
//! - `CelFxKind::DustPuff` 奔跑扬尘 + `PostProcessKeyframe` 喜剧急刹震动
//! - `GoboShadow(TreeCanopy)` 街角树影 + `TransitionKind::WipeLeft` / `BlurSlide`
//! - 纯 Rust `foley.rs`（`FootstepPatter` / `ComicPop` / `SpeechBlip` / `ComicBoing`）

use std::path::PathBuf;
use yanshi_animation::{
    audit_project_diagnostics, build_stylized_biped_rig, export_qa_sequence_sheet,
    export_shot_sequence, render_foley_wav, AnimTrack, AnimationProject, BipedPalette, CelFxKind,
    Easing, ExportFormat, ExportOptions, FoleyCue, FoleyKind, GaitStyle, GoboPattern, GradientKind,
    GradientStop, Keyframe, PostProcess, PostProcessKeyframe, ShotClip, ShotSequence,
    SpeechBubbleBuilder, SpeechBubbleStyle, SubtitleTrackBuilder, TextStaggerMode,
    TextTrackBuilder, Track, TrackKind, Transform2D, TransitionKind, VectorShape,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72;
const GROUND_Y: f32 = 595.0;

fn thief_palette() -> BipedPalette {
    BipedPalette {
        skin: [250, 216, 184, 255],
        coat: [46, 112, 210, 255],
        pants: [36, 44, 68, 255],
        shoe: [242, 186, 54, 255],
        scarf: [58, 214, 232, 255],
        hair: [34, 34, 42, 255],
    }
}

fn chef_palette() -> BipedPalette {
    BipedPalette {
        skin: [246, 206, 172, 255],
        coat: [216, 68, 58, 255],
        pants: [58, 42, 36, 255],
        shoe: [46, 38, 36, 255],
        scarf: [250, 236, 204, 255],
        hair: [92, 54, 34, 255],
    }
}

fn street_bg_tracks() -> Vec<Track> {
    vec![
        Track {
            id: "sky_bg".into(),
            name: "sky_bg".into(),
            z_index: 0,
            content: TrackKind::Gradient {
                canvas_w: W,
                canvas_h: H,
                gradient_kind: GradientKind::Linear,
                angle_deg: 90.0,
                center_x: 0.5,
                center_y: 0.5,
                radius: 0.7,
                stops: vec![
                    GradientStop { pos: 0.0, color: [112, 188, 246, 255] },
                    GradientStop { pos: 0.65, color: [204, 234, 252, 255] },
                    GradientStop { pos: 0.80, color: [246, 224, 182, 255] },
                    GradientStop { pos: 1.0, color: [168, 138, 108, 255] },
                ],
            },
            ..Default::default()
        },
        Track {
            id: "street_props".into(),
            name: "street_props".into(),
            z_index: 2,
            content: TrackKind::StaticShapes {
                canvas_w: W,
                canvas_h: H,
                shapes: vec![
                    // 远景暖色商店街剪影
                    VectorShape::RoundedRect {
                        x: 90.0,
                        y: 250.0,
                        w: 240.0,
                        h: 310.0,
                        rx: 12.0,
                        fill: [232, 198, 158, 255],
                        stroke: Some([124, 88, 62, 255]),
                        stroke_width: 3.0,
                    },
                    VectorShape::RoundedRect {
                        x: 920.0,
                        y: 220.0,
                        w: 280.0,
                        h: 340.0,
                        rx: 12.0,
                        fill: [222, 184, 146, 255],
                        stroke: Some([124, 88, 62, 255]),
                        stroke_width: 3.0,
                    },
                    // 遮阳棚条纹
                    VectorShape::RoundedRect {
                        x: 905.0,
                        y: 350.0,
                        w: 310.0,
                        h: 36.0,
                        rx: 8.0,
                        fill: [212, 68, 56, 255],
                        stroke: Some([78, 32, 26, 255]),
                        stroke_width: 3.0,
                    },
                    // 人行道地面
                    VectorShape::RoundedRect {
                        x: 0.0,
                        y: 560.0,
                        w: W as f32,
                        h: 160.0,
                        rx: 2.0,
                        fill: [184, 158, 132, 255],
                        stroke: Some([116, 92, 72, 255]),
                        stroke_width: 4.0,
                    },
                ],
            },
            ..Default::default()
        },
        Track::gobo_shadow("tree_gobo", 4, W, H, GoboPattern::TreeCanopy, -14.0, 96.0),
    ]
}

fn translate_x_track(x0: f32, x1: f32, f0: f32, f1: f32) -> AnimTrack<Transform2D> {
    let mk = |tx: f32| Transform2D {
        tx,
        ty: 0.0,
        sx: 1.0,
        sy: 1.0,
        rot_deg: 0.0,
        skew_x_deg: 0.0,
        skew_y_deg: 0.0,
        pivot_x: 0.0,
        pivot_y: 0.0,
        opacity: 1.0,
    };
    AnimTrack {
        default_value: mk(x0),
        extrapolation: Default::default(),
        keyframes: vec![
            Keyframe::new(f0, mk(x0), Easing::Linear),
            Keyframe::new(f1, mk(x1), Easing::Linear),
        ],
    }
}

fn build_shot1_sneak() -> AnimationProject {
    let mut tracks = street_bg_tracks();
    // 蓝衣小贼踮脚潜行（CartoonSneak）
    tracks.push(Track {
        id: "thief_sneak".into(),
        name: "thief_sneak".into(),
        z_index: 12,
        transform: translate_x_track(0.0, 220.0, 0.0, 71.0),
        content: TrackKind::Rigged {
            canvas_w: W,
            canvas_h: H,
            rig: build_stylized_biped_rig(360.0, GROUND_Y, 1.15, GaitStyle::CartoonSneak, 34.0, thief_palette()),
        },
        ..Default::default()
    });
    tracks.extend(
        SpeechBubbleBuilder::new(W, H, "嘿嘿，烤鱼干\n归我啦！", 545.0, 145.0, 290.0, 112.0)
            .style(SpeechBubbleStyle::Classic)
            .tail_at(495.0, 325.0)
            .font_size(28.0)
            .range(10, 66)
            .pop_in(7)
            .build_tracks("sneak_bubble", 24),
    );
    tracks.push(
        TextTrackBuilder::new(W, H, "抢鱼干大作战 · EP.01", 640.0, 52.0)
            .font_size(38.0)
            .color([42, 34, 28, 255])
            .stroke([255, 250, 238, 255], 5.0)
            .stagger(TextStaggerMode::PopScale, 2, 2.0)
            .build("ep_title", "ep_title", 28),
    );

    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.14;
    AnimationProject::new("chase_s1_sneak", W, H, FPS, SHOT_FRAMES)
        .with_background([180, 220, 248, 255])
        .with_tracks(tracks)
        .with_post_process(pp)
}

fn build_shot2_chase() -> AnimationProject {
    let mut tracks = street_bg_tracks();
    // 前方蓝衣小贼狂奔（CartoonRun）
    tracks.push(Track {
        id: "thief_run".into(),
        name: "thief_run".into(),
        z_index: 14,
        transform: translate_x_track(-80.0, 380.0, 0.0, 71.0),
        content: TrackKind::Rigged {
            canvas_w: W,
            canvas_h: H,
            rig: build_stylized_biped_rig(540.0, GROUND_Y, 1.15, GaitStyle::CartoonRun, 14.0, thief_palette()),
        },
        ..Default::default()
    });
    // 后方红衣店主猛追（CartoonRun）
    tracks.push(Track {
        id: "chef_run".into(),
        name: "chef_run".into(),
        z_index: 12,
        transform: translate_x_track(-120.0, 360.0, 0.0, 71.0),
        content: TrackKind::Rigged {
            canvas_w: W,
            canvas_h: H,
            rig: build_stylized_biped_rig(270.0, GROUND_Y, 1.22, GaitStyle::CartoonRun, 14.0, chef_palette()),
        },
        ..Default::default()
    });
    // 脚底奔跑扬尘（Track::cel_fx 快捷构造）
    tracks.push(Track::cel_fx("chase_dust", 16, W, H, CelFxKind::CelSmoke, 14, 28, [0.42, 0.81], 0.65));

    tracks.extend(
        SpeechBubbleBuilder::new(W, H, "站住！还我鱼干！", 145.0, 125.0, 310.0, 88.0)
            .style(SpeechBubbleStyle::Classic)
            .tail_at(320.0, 310.0)
            .font_size(28.0)
            .range(6, 38)
            .pop_in(6)
            .build_tracks("chef_shout", 24),
    );
    tracks.extend(
        SpeechBubbleBuilder::new(W, H, "略略略，追不上！", 745.0, 130.0, 310.0, 88.0)
            .style(SpeechBubbleStyle::Classic)
            .tail_at(790.0, 315.0)
            .font_size(28.0)
            .range(30, 68)
            .pop_in(6)
            .build_tracks("thief_taunt", 26),
    );

    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.16;
    AnimationProject::new("chase_s2_run", W, H, FPS, SHOT_FRAMES)
        .with_background([180, 220, 248, 255])
        .with_tracks(tracks)
        .with_post_process(pp)
}

fn build_shot3_victory() -> AnimationProject {
    let mut tracks = street_bg_tracks();
    // 店主拿回鱼干，得意轻快步行（WilliamsBriskWalk）
    tracks.push(Track {
        id: "chef_victory".into(),
        name: "chef_victory".into(),
        z_index: 12,
        transform: translate_x_track(-40.0, 210.0, 0.0, 71.0),
        content: TrackKind::Rigged {
            canvas_w: W,
            canvas_h: H,
            rig: build_stylized_biped_rig(540.0, GROUND_Y, 1.22, GaitStyle::WilliamsBriskWalk, 22.0, chef_palette()),
        },
        ..Default::default()
    });
    tracks.extend(
        SpeechBubbleBuilder::new(W, H, "哈哈，鱼干平安归队！", 690.0, 148.0, 360.0, 92.0)
            .style(SpeechBubbleStyle::Classic)
            .tail_at(640.0, 320.0)
            .font_size(28.0)
            .range(14, 66)
            .pop_in(7)
            .build_tracks("victory_bubble", 24),
    );
    tracks.push(
        SubtitleTrackBuilder::new(W, H)
            .add_line(
                0.2,
                2.8,
                "双足生物力学步态库 · 弹簧围巾 · 漫画追逐喜剧",
                Some("Biped Gait Library · Spring Scarf · Multi-Character Comedy"),
            )
            .font_size(24.0, 14.0)
            .build("s3_sub", "s3_sub", 30),
    );

    let mut pp_idle = PostProcess::default();
    pp_idle.vignette_strength = 0.16;
    let mut pp_shake = pp_idle.clone();
    pp_shake.shake_amplitude = 9.0;

    let mut proj = AnimationProject::new("chase_s3_victory", W, H, FPS, SHOT_FRAMES)
        .with_background([180, 220, 248, 255])
        .with_tracks(tracks)
        .with_post_process(pp_idle.clone());
    proj.post_process_keyframes = vec![
        PostProcessKeyframe { frame: 0.0, value: pp_idle.clone(), easing: Easing::Linear },
        PostProcessKeyframe { frame: 6.0, value: pp_shake, easing: Easing::EaseOutCubic },
        PostProcessKeyframe { frame: 16.0, value: pp_idle, easing: Easing::EaseOutCubic },
    ];
    proj
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = PathBuf::from("/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output");
    std::fs::create_dir_all(&out_dir)?;

    let s1 = build_shot1_sneak();
    let s2 = build_shot2_chase();
    let s3 = build_shot3_victory();

    for (label, proj) in [("Shot1", &s1), ("Shot2", &s2), ("Shot3", &s3)] {
        let diag = audit_project_diagnostics(proj);
        println!("[preflight] {label} warnings = {:?}", diag.layout_warnings);
    }

    let wav_path = PathBuf::from("/tmp/ik_chase_comedy_foley.wav");
    let cues = vec![
        FoleyCue::new(FoleyKind::FootstepPatter, 0.2).duration(2.2).gain(0.35).pitch(0.72),
        FoleyCue::new(FoleyKind::ComicPop, 0.42).gain(0.75).pitch(1.1),
        FoleyCue::new(FoleyKind::SpeechBlip, 0.48).duration(0.85).gain(0.58).pitch(1.25),
        FoleyCue::new(FoleyKind::WhooshTransition, 2.55).gain(0.68),
        // 疯狂追逐急促脚步 + 双气泡
        FoleyCue::new(FoleyKind::FootstepPatter, 2.8).duration(2.8).gain(0.65).pitch(1.35),
        FoleyCue::new(FoleyKind::ComicPop, 2.95).gain(0.78).pitch(0.85),
        FoleyCue::new(FoleyKind::SpeechBlip, 3.02).duration(0.8).gain(0.62).pitch(0.88),
        FoleyCue::new(FoleyKind::ComicPop, 3.95).gain(0.78).pitch(1.32),
        FoleyCue::new(FoleyKind::SpeechBlip, 4.02).duration(0.8).gain(0.62).pitch(1.38),
        // 喜剧急刹弹簧弹飞收尾
        FoleyCue::new(FoleyKind::ComicBoing, 5.65).gain(0.85).pitch(1.0),
        FoleyCue::new(FoleyKind::FootstepPatter, 6.2).duration(2.4).gain(0.42).pitch(0.92),
        FoleyCue::new(FoleyKind::ComicPop, 6.3).gain(0.72).pitch(1.05),
    ];
    let audio_clip = render_foley_wav(&cues, 9.0, &wav_path)?;

    let seq = ShotSequence::new("ik_chase_comedy_9s", W, H, FPS)
        .with_shot(ShotClip::new("s1_sneak", s1).with_transition(TransitionKind::WipeLeft, 10, [240, 224, 188, 255]))
        .with_shot(ShotClip::new("s2_chase", s2).with_transition(TransitionKind::BlurSlide, 10, [246, 226, 190, 255]))
        .with_shot(ShotClip::new("s3_victory", s3))
        .with_audio(audio_clip);

    let qa_path = out_dir.join("ik_chase_comedy_9s_seq_qa.png");
    let labels = export_qa_sequence_sheet(&seq, &qa_path, 480)?;
    println!("[auto-qa] 双足步态追逐喜剧 QA: {:?}", labels);

    let mp4_path = out_dir.join("ik_chase_comedy_9s.mp4");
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
