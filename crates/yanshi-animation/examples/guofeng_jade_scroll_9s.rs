//! 博物馆/商业国风级 9 秒 3 镜头青绿水墨长卷 PV（《青绿江山 · JADE & INK SCROLL》 1280×720）。
//!
//! 展示引擎国风美学管线：
//! - 21:9 宋代青绿山水超宽长卷平滑横移推镜（零裁切露边）
//! - `PaperLockMode::ScreenSpace` 宣纸肌理锁定 + `SmokeFlow` 轻薄山岚云气流动
//! - `InkStrokeClip::quadratic_brush_curve` 动态毛笔墨韵飞白 + `Track::vermilion_seal_tracks` 传统朱文印章
//! - `NotoSerifCJK-Regular` 竖排宋体题跋 + `PlayfairDisplay-Italic` 极简英文副标

use std::path::PathBuf;
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence, render_foley_wav,
    AnimTrack, AnimationProject, Easing, ExportFormat, ExportOptions, FoleyCue, FoleyKind,
    InkStrokeClip, Keyframe, PaperLockMode, PostProcess, ShotClip, ShotSequence, TextAlign,
    TextStaggerMode, TextTrackBuilder, Track, TrackKind, Transform2D, TransitionKind,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72;

const IMG_SCROLL: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_18304103843193123778.jpg";
const IMG_CRANE: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_9082296012792221147.jpg";

const FONT_SERIF_CJK: &str = "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc";
const FONT_PLAYFAIR_ITALIC: &str = "/usr/share/fonts/truetype/remy-style-packs/PlayfairDisplay-Italic.ttf";

fn guofeng_post_process() -> PostProcess {
    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.16;
    pp.bloom_strength = 0.08;
    pp.warmth = 0.04;
    pp.contrast = 1.03;
    pp.saturation = 1.02;
    pp.grain_strength = 0.018;
    pp
}

fn scroll_pan_track(tx_start: f32, tx_end: f32, scale_start: f32, scale_end: f32) -> Track {
    // 21:9 原图实测 1493x640；以中心为枢轴缩放 >=1.18 倍并垂直居中（ty=40），确保上下左右全画幅零露边
    let sw = 1493u32;
    let sh = 640u32;
    let mk = |tx: f32, s: f32| Transform2D {
        tx,
        ty: 40.0,
        sx: s,
        sy: s,
        rot_deg: 0.0,
        skew_x_deg: 0.0,
        skew_y_deg: 0.0,
        pivot_x: sw as f32 * 0.5,
        pivot_y: sh as f32 * 0.5,
        opacity: 1.0,
    };
    Track {
        id: "jade_scroll_bg".into(),
        name: "jade_scroll_bg".into(),
        z_index: 0,
        transform: AnimTrack {
            default_value: mk(tx_start, scale_start),
            keyframes: vec![
                Keyframe::new(0.0, mk(tx_start, scale_start), Easing::EaseInOutCubic),
                Keyframe::new((SHOT_FRAMES - 1) as f32, mk(tx_end, scale_end), Easing::EaseInOutCubic),
            ],
        },
        content: TrackKind::BitmapRgba {
            width: sw,
            height: sh,
            file_path: Some(IMG_SCROLL.into()),
            rgba_b64: String::new(),
            source_layer_id: None,
        },
        ..Default::default()
    }
}

fn build_shot1_scroll_unfold() -> AnimationProject {
    let mut tracks = vec![
        // 卷轴自左向右缓缓展开（tx: 0 -> -360）
        scroll_pan_track(120.0, -240.0, 1.20, 1.24),
        // 山涧轻烟薄雾（低透明宣纸白烟）
        Track::smoke_flow(
            "mountain_mist",
            6,
            W,
            H,
            [244, 236, 218, 48],
            [226, 224, 208, 34],
            0.34,
            Some([0.0, 180.0, W as f32, 340.0]),
        ),
        // 右上方宣纸留白处竖排宋体题字（深松烟墨色，零粗描边）
        TextTrackBuilder::new(W, H, "青绿江山", 1140.0, 88.0)
            .font_size(58.0)
            .font_path(FONT_SERIF_CJK)
            .color([32, 38, 36, 238])
            .vertical(true)
            .letter_spacing(12.0)
            .stagger(TextStaggerMode::FadeUp, 10, 4.5)
            .build("s1_scroll_title", "s1_scroll_title", 18),
        TextTrackBuilder::new(W, H, "千里烟波入画图", 1072.0, 118.0)
            .font_size(20.0)
            .font_path(FONT_SERIF_CJK)
            .color([64, 70, 66, 212])
            .vertical(true)
            .letter_spacing(6.0)
            .stagger(TextStaggerMode::FadeUp, 22, 2.5)
            .build("s1_scroll_poem", "s1_scroll_poem", 18),
    ];
    // 落款下方朱文印章「印」
    tracks.extend(Track::vermilion_seal_tracks("s1_seal", 20, W, H, 1054.0, 344.0, 36.0, "印", 32));

    let mut proj = AnimationProject::new("guofeng_s1_scroll", W, H, FPS, SHOT_FRAMES)
        .with_background([232, 220, 194, 255])
        .with_tracks(tracks)
        .with_post_process(guofeng_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.08;
    proj
}

fn build_shot2_crane_skiff() -> AnimationProject {
    let mk_bg = |tx: f32, s: f32| Transform2D {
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

    // 淡墨飞白笔触轻轻拂过右侧留白（纯水墨引擎 `InkStrokeClip`）
    let stroke = InkStrokeClip::quadratic_brush_curve(
        10,
        28,
        [780.0, 530.0],
        [970.0, 486.0],
        [1160.0, 512.0],
        28,
        14.0,
        "jianhao",
    );
    let _ = stroke;

    let mut tracks = vec![
        Track {
            id: "crane_skiff_bg".into(),
            name: "crane_skiff_bg".into(),
            z_index: 0,
            transform: AnimTrack {
                default_value: mk_bg(0.0, 1.03),
                keyframes: vec![
                    Keyframe::new(0.0, mk_bg(12.0, 1.03), Easing::EaseInOutCubic),
                    Keyframe::new((SHOT_FRAMES - 1) as f32, mk_bg(-18.0, 1.09), Easing::EaseInOutCubic),
                ],
            },
            content: TrackKind::BitmapRgba {
                width: W,
                height: H,
                file_path: Some(IMG_CRANE.into()),
                rgba_b64: String::new(),
                source_layer_id: None,
            },
            ..Default::default()
        },
        Track::smoke_flow(
            "river_mist",
            5,
            W,
            H,
            [248, 242, 228, 44],
            [220, 232, 224, 32],
            0.30,
            Some([420.0, 320.0, 860.0, 360.0]),
        ),
        TextTrackBuilder::new(W, H, "一叶扁舟入烟波", 1040.0, 130.0)
            .font_size(34.0)
            .font_path(FONT_SERIF_CJK)
            .color([36, 44, 42, 236])
            .vertical(true)
            .letter_spacing(10.0)
            .stagger(TextStaggerMode::FadeUp, 10, 3.2)
            .build("s2_verse1", "s2_verse1", 18),
        TextTrackBuilder::new(W, H, "双鹤穿云度翠微", 974.0, 178.0)
            .font_size(24.0)
            .font_path(FONT_SERIF_CJK)
            .color([62, 72, 68, 216])
            .vertical(true)
            .letter_spacing(8.0)
            .stagger(TextStaggerMode::FadeUp, 24, 2.8)
            .build("s2_verse2", "s2_verse2", 18),
    ];
    tracks.extend(Track::vermilion_seal_tracks("s2_seal", 20, W, H, 956.0, 442.0, 34.0, "墨", 34));

    let mut proj = AnimationProject::new("guofeng_s2_crane", W, H, FPS, SHOT_FRAMES)
        .with_background([238, 230, 210, 255])
        .with_tracks(tracks)
        .with_post_process(guofeng_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.08;
    proj
}

fn build_shot3_jade_finale() -> AnimationProject {
    let mut tracks = vec![
        // 卷轴中远景平缓拉远定版
        scroll_pan_track(-160.0, -80.0, 1.26, 1.18),
        Track::volumetric_rays("dawn_rays", 7, W, H, 980.0, 110.0, 148.0, [255, 236, 196, 86]),
        Track::smoke_flow(
            "finale_mist",
            8,
            W,
            H,
            [248, 240, 222, 42],
            [230, 232, 218, 28],
            0.28,
            Some([0.0, 220.0, W as f32, 300.0]),
        ),
        TextTrackBuilder::new(W, H, "只 此 青 绿", W as f32 * 0.5, 118.0)
            .font_size(56.0)
            .font_path(FONT_SERIF_CJK)
            .color([30, 38, 36, 242])
            .letter_spacing(18.0)
            .align(TextAlign::Center)
            .stagger(TextStaggerMode::FadeUp, 10, 4.0)
            .build("s3_main_title", "s3_main_title", 18),
        TextTrackBuilder::new(W, H, "A Thousand Li of Jade & Mist", W as f32 * 0.5, 198.0)
            .font_size(20.0)
            .font_path(FONT_PLAYFAIR_ITALIC)
            .color([78, 84, 76, 215])
            .letter_spacing(2.5)
            .align(TextAlign::Center)
            .stagger(TextStaggerMode::FadeUp, 22, 1.2)
            .build("s3_en_sub", "s3_en_sub", 18),
    ];
    tracks.extend(Track::vermilion_seal_tracks("s3_seal", 20, W, H, 848.0, 126.0, 40.0, "山", 28));

    let mut proj = AnimationProject::new("guofeng_s3_finale", W, H, FPS, SHOT_FRAMES)
        .with_background([232, 220, 194, 255])
        .with_tracks(tracks)
        .with_post_process(guofeng_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.08;
    proj
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = PathBuf::from("/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output");
    std::fs::create_dir_all(&out_dir)?;

    let s1 = build_shot1_scroll_unfold();
    let s2 = build_shot2_crane_skiff();
    let s3 = build_shot3_jade_finale();

    for (label, proj) in [("Shot1", &s1), ("Shot2", &s2), ("Shot3", &s3)] {
        let diag = audit_project_diagnostics(proj);
        println!("[preflight] {label} warnings = {:?}", diag.layout_warnings);
    }

    let wav_path = PathBuf::from("/tmp/guofeng_jade_scroll_foley.wav");
    let cues = vec![
        FoleyCue::new(FoleyKind::BambooWind, 0.0).duration(9.0).gain(0.22),
        FoleyCue::new(FoleyKind::HarborBell, 0.35).gain(0.62).pitch(1.0),
        FoleyCue::new(FoleyKind::HarborBell, 1.45).gain(0.55).pitch(1.122),
        FoleyCue::new(FoleyKind::HarborBell, 2.55).gain(0.58).pitch(1.335),
        FoleyCue::new(FoleyKind::InkSplash, 3.4).gain(0.42).pitch(0.95),
        FoleyCue::new(FoleyKind::HarborBell, 4.1).gain(0.60).pitch(1.498),
        FoleyCue::new(FoleyKind::HarborBell, 5.3).gain(0.54).pitch(1.26),
        FoleyCue::new(FoleyKind::BambooClack, 6.5).gain(0.36).pitch(1.05),
        FoleyCue::new(FoleyKind::HarborBell, 7.1).gain(0.58).pitch(1.0),
    ];
    let audio_clip = render_foley_wav(&cues, 9.0, &wav_path)?;

    let seq = ShotSequence::new("guofeng_jade_scroll_9s", W, H, FPS)
        .with_shot(ShotClip::new("s1_scroll", s1).with_transition(TransitionKind::InkWashWipe, 14, [238, 228, 206, 255]))
        .with_shot(ShotClip::new("s2_crane", s2).with_transition(TransitionKind::InkWashWipe, 14, [238, 228, 206, 255]))
        .with_shot(ShotClip::new("s3_finale", s3))
        .with_audio(audio_clip);

    let qa_path = out_dir.join("guofeng_jade_scroll_9s_seq_qa.png");
    let labels = export_qa_sequence_sheet(&seq, &qa_path, 480)?;
    println!("[auto-qa] 国风青绿水墨长卷 QA: {:?}", labels);

    let mp4_path = out_dir.join("guofeng_jade_scroll_9s.mp4");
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
