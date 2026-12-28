//! 1963 上美影《牧笛》/ 李可染泼墨山水级 9 秒 3 镜头水墨动画（《牧笛清音 · THE INK FLUTE》 1280×720）。
//!
//! 展示偃师泼墨山水诗意动画管线：
//! - 李可染式浓淡破墨水牛与横笛牧童全画幅长卷推拉运镜 + `PaperLockMode::ScreenSpace` 宣纸肌理锁屏
//! - `Track::water_reflection` 溪水倒影波动 + `Track::smoke_flow` 山岚薄雾飘拂
//! - `InkStrokeClip::quadratic_brush_curve` 真实水墨物理笔触渐进书写 + `Track::vermilion_seal_tracks` 朱文印章
//! - `ExposureMode::OnTwos` 1拍2 传统国画韵律 + `FoleyKind::BambooWind` / `GuqinPluck` / `WaterRipple` 音画交融

use std::path::PathBuf;
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence, render_foley_wav,
    AnimTrack, AnimationProject, Easing, ExportFormat, ExportOptions, ExposureMode, FoleyCue,
    FoleyKind, InkStrokeClip, Keyframe, PaperLockMode, PostProcess, ShotClip, ShotSequence,
    TextAlign, TextStaggerMode, TextTrackBuilder, Track, TrackKind,
    Transform2D, TransitionKind,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72;

const IMG_SHEPHERD: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_2233767958646779150.jpg";
const FONT_SERIF_CJK: &str = "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc";
const FONT_PLAYFAIR_ITALIC: &str = "/usr/share/fonts/truetype/remy-style-packs/PlayfairDisplay-Italic.ttf";

fn pastoral_ink_post_process() -> PostProcess {
    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.16;
    pp.vignette_softness = 0.74;
    pp.warmth = 0.03;
    pp.contrast = 1.04;
    pp.saturation = 0.98;
    pp.grain_strength = 0.016;
    pp
}

fn painting_camera_track(
    id: &str,
    tx0: f32,
    ty0: f32,
    s0: f32,
    tx1: f32,
    ty1: f32,
    s1: f32,
) -> Track {
    // 1344×756 原图居中基线 (-32, -18)
    let sw = 1344u32;
    let sh = 756u32;
    let mk = |tx: f32, ty: f32, s: f32| Transform2D {
        tx,
        ty,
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
        id: id.into(),
        name: id.into(),
        z_index: 0,
        transform: AnimTrack {
            default_value: mk(tx0, ty0, s0),
            keyframes: vec![
                Keyframe::new(0.0, mk(tx0, ty0, s0), Easing::EaseInOutCubic),
                Keyframe::new((SHOT_FRAMES - 1) as f32, mk(tx1, ty1, s1), Easing::EaseInOutCubic),
            ],
        },
        content: TrackKind::BitmapRgba {
            width: sw,
            height: sh,
            file_path: Some(IMG_SHEPHERD.into()),
            rgba_b64: String::new(),
            source_layer_id: None,
        },
        ..Default::default()
    }
}

fn build_shot1_willow_scroll() -> AnimationProject {
    let mut tracks = vec![
        // 缓推横移：从柳荫溪岸徐徐展开至远山留白
        painting_camera_track("s1_shepherd_bg", -4.0, -18.0, 1.05, -42.0, -20.0, 1.09),
        // 溪面轻雾山岚
        Track::smoke_flow(
            "s1_river_mist",
            6,
            W,
            H,
            [244, 238, 224, 46],
            [222, 220, 208, 30],
            0.26,
            Some([0.0, 290.0, W as f32, 280.0]),
        ),
        // 右侧宣纸留白竖排宋体题字
        TextTrackBuilder::new(W, H, "牧笛清音", 1138.0, 84.0)
            .font_size(54.0)
            .font_path(FONT_SERIF_CJK)
            .color([34, 34, 32, 238])
            .vertical(true)
            .letter_spacing(12.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 8, 4.2)
            .build("s1_title", "s1_title", 20),
        TextTrackBuilder::new(W, H, "烟柳横笛归晚渡", 1072.0, 124.0)
            .font_size(20.0)
            .font_path(FONT_SERIF_CJK)
            .color([72, 70, 66, 214])
            .vertical(true)
            .letter_spacing(6.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 20, 2.5)
            .build("s1_verse", "s1_verse", 20),
    ];
    tracks.extend(Track::vermilion_seal_tracks(
        "s1_seal", 22, W, H, 1054.0, 356.0, 34.0, "笛", 30,
    ));

    let mut proj = AnimationProject::new("ink_flute_s1", W, H, FPS, SHOT_FRAMES)
        .with_background([238, 231, 214, 255])
        .with_tracks(tracks)
        .with_post_process(pastoral_ink_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.12;
    proj
}

fn build_shot2_flute_closeup() -> AnimationProject {
    let tracks = vec![
        // 聚焦左侧水牛与吹笛牧童的近景缓慢推镜（向右偏移将画面左半主体居中呈现）
        painting_camera_track("s2_closeup_bg", 125.0, -34.0, 1.32, 148.0, -42.0, 1.42),
        // 溪面浅波倒影微漾
        Track {
            id: "s2_water_refl".into(),
            name: "s2_water_refl".into(),
            z_index: 5,
            content: TrackKind::WaterReflection {
                canvas_w: W,
                canvas_h: H,
                horizon_y: 626.0,
                ripple_amp: 2.2,
                ripple_freq: 0.08,
                ripple_speed: 0.7,
                tint: [236, 229, 212, 255],
                reflection_strength: 0.24,
                sheen_strength: 0.04,
            },
            ..Default::default()
        },
        // 远山薄雾轻拂
        Track::smoke_flow(
            "s2_mist",
            7,
            W,
            H,
            [246, 240, 226, 38],
            [226, 224, 212, 24],
            0.22,
            Some([340.0, 160.0, 940.0, 320.0]),
        ),
        // 极简无框诗句字幕（宣纸深墨色，锁屏防抖）
        TextTrackBuilder::new(W, H, "“一曲竹笛穿烟柳，水墨江南入画来”", W as f32 * 0.5, 654.0)
            .font_path(FONT_SERIF_CJK)
            .font_size(23.0)
            .color([42, 40, 36, 228])
            .align(TextAlign::Center)
            .letter_spacing(3.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 8, 1.4)
            .build("s2_sub", "s2_sub", 20),
    ];

    let mut proj = AnimationProject::new("ink_flute_s2", W, H, FPS, SHOT_FRAMES)
        .with_background([238, 231, 214, 255])
        .with_tracks(tracks)
        .with_post_process(pastoral_ink_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.12;
    proj
}

fn build_shot3_misty_finale() -> AnimationProject {
    // 右侧水面渐进书写的一抹淡墨水波飞白（真实 `yanshi-ink-physics` 笔触演化）
    let wave_stroke = InkStrokeClip::quadratic_brush_curve(
        8,
        36,
        [770.0, 565.0],
        [940.0, 548.0],
        [1135.0, 562.0],
        32,
        11.0,
        "jianhao",
    );
    let mut ink_wave_track = Track {
        id: "s3_ink_wave".into(),
        name: "s3_ink_wave".into(),
        z_index: 9,
        exposure: ExposureMode::OnTwos,
        transform: AnimTrack::constant(Transform2D {
            opacity: 0.42,
            ..Default::default()
        }),
        content: TrackKind::InkPhysics {
            canvas_w: W,
            canvas_h: H,
            seed: 1963,
            paper_kind: "xuan_semi_sized".into(),
            live_wet_bloom: true,
            bloom_substeps_per_frame: 2,
            advection_px_per_frame: [0.35, 0.0],
            strokes: vec![wave_stroke],
        },
        ..Default::default()
    };
    ink_wave_track.in_frame = Some(6);

    let mut tracks = vec![
        // 诗意缓拉定版，全幅尽收眼底
        painting_camera_track("s3_finale_bg", -18.0, -24.0, 1.12, -32.0, -18.0, 1.01),
        Track {
            id: "s3_water_refl".into(),
            name: "s3_water_refl".into(),
            z_index: 5,
            content: TrackKind::WaterReflection {
                canvas_w: W,
                canvas_h: H,
                horizon_y: 604.0,
                ripple_amp: 2.0,
                ripple_freq: 0.08,
                ripple_speed: 0.65,
                tint: [236, 229, 212, 255],
                reflection_strength: 0.22,
                sheen_strength: 0.04,
            },
            ..Default::default()
        },
        Track::smoke_flow(
            "s3_finale_mist",
            7,
            W,
            H,
            [246, 240, 226, 40],
            [228, 226, 214, 26],
            0.24,
            Some([480.0, 250.0, 800.0, 280.0]),
        ),
        ink_wave_track,
        // 右侧宣纸大留白落版主标题与极简英文副标
        TextTrackBuilder::new(W, H, "水 墨 牧 笛", 980.0, 168.0)
            .font_size(48.0)
            .font_path(FONT_SERIF_CJK)
            .color([32, 34, 32, 240])
            .letter_spacing(10.0)
            .align(TextAlign::Center)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 10, 4.0)
            .build("s3_main_title", "s3_main_title", 20),
        TextTrackBuilder::new(W, H, "The Ink Flute · Pastoral Sumi-e", 980.0, 236.0)
            .font_size(19.0)
            .font_path(FONT_PLAYFAIR_ITALIC)
            .color([82, 80, 74, 215])
            .letter_spacing(2.0)
            .align(TextAlign::Center)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 22, 1.2)
            .build("s3_en_sub", "s3_en_sub", 20),
    ];
    tracks.extend(Track::vermilion_seal_tracks(
        "s3_seal", 22, W, H, 1146.0, 174.0, 38.0, "墨", 28,
    ));

    let mut proj = AnimationProject::new("ink_flute_s3", W, H, FPS, SHOT_FRAMES)
        .with_background([238, 231, 214, 255])
        .with_tracks(tracks)
        .with_post_process(pastoral_ink_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.12;
    proj
}

fn main() {
    let s1 = build_shot1_willow_scroll();
    let s2 = build_shot2_flute_closeup();
    let s3 = build_shot3_misty_finale();

    for p in [&s1, &s2, &s3] {
        let diag = audit_project_diagnostics(p);
        println!("[diag] {}: warnings={}", p.title, diag.layout_warnings.len());
        for w in &diag.layout_warnings {
            println!("  WARN: {w}");
        }
    }

    let audio_path = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/intermediate/ink_shepherd_flute_foley.wav",
    );
    let foley_cues = vec![
        // 竹林远笛风声贯通全片
        FoleyCue::new(FoleyKind::BambooWind, 0.0).duration(9.0).pitch(1.0).gain(0.42),
        FoleyCue::new(FoleyKind::GuqinPluck, 0.35).pitch(0.75).gain(0.50).pan(-0.20),
        FoleyCue::new(FoleyKind::WaterRipple, 1.15).pitch(0.88).gain(0.32).pan(0.25),
        FoleyCue::new(FoleyKind::GuqinPluck, 1.95).pitch(1.00).gain(0.52).pan(0.10),
        FoleyCue::new(FoleyKind::InkSplash, 2.85).gain(0.22),
        FoleyCue::new(FoleyKind::GuqinPluck, 3.25).pitch(1.125).gain(0.48).pan(-0.15),
        FoleyCue::new(FoleyKind::WaterRipple, 4.30).pitch(0.96).gain(0.34).pan(-0.25),
        FoleyCue::new(FoleyKind::GuqinPluck, 4.85).pitch(1.333).gain(0.50).pan(0.18),
        FoleyCue::new(FoleyKind::InkSplash, 5.85).gain(0.22),
        FoleyCue::new(FoleyKind::GuqinPluck, 6.30).pitch(1.50).gain(0.54).pan(0.05),
        FoleyCue::new(FoleyKind::WaterRipple, 7.15).pitch(1.04).gain(0.32).pan(0.20),
        FoleyCue::new(FoleyKind::GuqinPluck, 7.50).pitch(1.00).gain(0.58).duration(2.2),
    ];
    let audio_clip = render_foley_wav(&foley_cues, 9.2, &audio_path).expect("render foley wav");

    let seq = ShotSequence::new("ink_shepherd_flute_9s", W, H, FPS)
        .with_shot(ShotClip::new("s1_willow_scroll", s1).with_transition(TransitionKind::InkWashWipe, 14, [238, 231, 214, 255]))
        .with_shot(ShotClip::new("s2_flute_closeup", s2).with_transition(TransitionKind::InkWashWipe, 14, [238, 231, 214, 255]))
        .with_shot(ShotClip::new("s3_misty_finale", s3))
        .with_audio(audio_clip);

    let out_mp4 = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output/ink_shepherd_flute_9s.mp4",
    );
    let out_qa = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output/ink_shepherd_flute_9s_seq_qa.png",
    );

    let labels = export_qa_sequence_sheet(&seq, &out_qa, 480).expect("export qa sheet");
    println!("Exported QA sheet: {} ({:?})", out_qa.display(), labels);

    let rep = export_shot_sequence(
        &seq,
        &out_mp4,
        ExportOptions {
            format: ExportFormat::Mp4H264,
            crf: 17,
            ..Default::default()
        },
        None,
    )
    .expect("export ink_shepherd_flute_9s.mp4");
    println!(
        "Exported {} ({}x{}, {} frames, {}ms)",
        out_mp4.display(),
        rep.width,
        rep.height,
        rep.total_frames,
        rep.elapsed_ms
    );
}
