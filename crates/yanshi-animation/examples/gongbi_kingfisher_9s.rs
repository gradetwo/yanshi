//! 宋代院体工笔花鸟工写结合 9 秒 3 镜头动态动画（《宋画翠羽 · GONGBI KINGFISHER》 1280×720）。
//!
//! 真动态花鸟动画（拒绝静态图 PPT）：
//! - 玉兰红梅花枝挂载 `WindWarp` 随春风自然摇曳 + 漫天飘落的白玉兰/粉梅花瓣 `ParticleKind::Petal`
//! - 宋代工笔翠鸟（`extract_clean_cutout` 保真提取，保留眼白与羽毛工笔细节）绑定 `Rig2D::textured_mesh_sway` 呼吸起伏，
//!   沿真实俯冲弧线 `MotionPath` 翩然飞落花枝，并在镜头 2 中双翠鸟呼应嬉戏
//! - 镜头 3 工写结合：工笔荷茎翠鸟下方融合 `extract_ink_wash_layer` + `Rig2D::swimming_tail_rig` 游动的朱砂纱尾金鱼与水波涟漪，
//!   搭配熟绢古金水面倒影 `Track::water_reflection_tinted` 与宋代玉磬古琴配乐

use std::path::PathBuf;
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence,
    extract_clean_cutout, extract_ink_wash_layer, flip_rgba_horizontal, load_image_rgba,
    render_foley_wav, AnimTrack, AnimationProject, BlendMode, Easing, ExportFormat, ExportOptions,
    ExposureMode, FoleyCue, FoleyKind, Keyframe, MotionPath, PaperLockMode, ParticleKind,
    ParticleTrackBuilder, PostProcess, Rig2D, ShotClip, ShotSequence, TextAlign, TextStaggerMode,
    TextTrackBuilder, Track, TrackKind, Transform2D, TransitionKind, VectorShape, WindWarp,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72;

const IMG_SILK_BRANCH: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_3896636866584748662.jpg";
const IMG_KINGFISHER_RAW: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_2470926629822016693.jpg";
const IMG_SILK_LOTUS_BIRD: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_5112708768635853698.jpg";
const IMG_GOLDFISH_RAW: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_8670736404110832404.jpg";

const FONT_SERIF_CJK: &str = "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc";
const FONT_PLAYFAIR_ITALIC: &str = "/usr/share/fonts/truetype/remy-style-packs/PlayfairDisplay-Italic.ttf";

struct GongbiAssets {
    bird_l: (u32, u32, String),
    bird_r: (u32, u32, String),
    goldfish_r: (u32, u32, String),
}

fn prepare_gongbi_assets() -> GongbiAssets {
    let dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/intermediate/gongbi_layers",
    );
    let _ = std::fs::create_dir_all(&dir);

    let bg_p = PathBuf::from(IMG_SILK_BRANCH);
    let l_path = dir.join("kingfisher_left.png");
    let bird_l = extract_clean_cutout(
        IMG_KINGFISHER_RAW,
        &l_path,
        242,
        false,
        16,
        240,
        Some(bg_p.as_path()),
        0.22,
    )
    .expect("extract kingfisher");

    let r_path = dir.join("kingfisher_right.png");
    let im = load_image_rgba(&bird_l.2).expect("load kingfisher");
    let mut pix = im.pixels.clone();
    flip_rgba_horizontal(&mut pix, im.width, im.height);
    let png = yanshi_render::png::encode_png(im.width, im.height, &pix).expect("encode flip");
    std::fs::write(&r_path, png).expect("write kingfisher_right");

    let goldfish_r = extract_ink_wash_layer(
        IMG_GOLDFISH_RAW,
        dir.join("gongbi_goldfish_right.png"),
        0.055,
        20,
        310,
        false,
    )
    .expect("extract goldfish ink wash");

    GongbiAssets {
        bird_r: (im.width, im.height, r_path.to_string_lossy().into_owned()),
        bird_l,
        goldfish_r,
    }
}

fn silk_post_process() -> PostProcess {
    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.16;
    pp.vignette_softness = 0.74;
    pp.warmth = 0.03;
    pp.contrast = 1.03;
    pp.saturation = 1.03;
    pp.grain_strength = 0.014;
    pp
}

fn swaying_silk_bg(id: &str, path: &str, tx0: f32, tx1: f32, s0: f32, s1: f32, wind_amp: f32) -> Track {
    let sw = 1344u32;
    let sh = 756u32;
    let mk = |tx: f32, s: f32| Transform2D {
        tx,
        ty: -18.0,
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
            default_value: mk(tx0, s0),
            keyframes: vec![
                Keyframe::new(0.0, mk(tx0, s0), Easing::EaseInOutCubic),
                Keyframe::new((SHOT_FRAMES - 1) as f32, mk(tx1, s1), Easing::EaseInOutCubic),
            ],
        },
        wind_warp: Some(WindWarp {
            amp_x: wind_amp,
            amp_y: wind_amp * 0.55,
            spatial_freq: 0.014,
            speed_hz: 0.65,
            ..Default::default()
        }),
        content: TrackKind::BitmapRgba {
            width: sw,
            height: sh,
            file_path: Some(path.into()),
            rgba_b64: String::new(),
            source_layer_id: None,
        },
        ..Default::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn animated_bird_track(
    id: &str,
    z_index: i32,
    asset: &(u32, u32, String),
    scale: f32,
    sway_deg: f32,
    breath_px: f32,
    path_points: Vec<[f32; 2]>,
    start_f: f32,
    end_f: f32,
) -> Track {
    let (aw, ah, ref fpath) = *asset;
    let rig = Rig2D::textured_mesh_sway(
        fpath.clone(),
        0.0,
        0.0,
        aw as f32,
        ah as f32,
        SHOT_FRAMES,
        sway_deg,
        breath_px,
    );
    Track {
        id: id.into(),
        name: id.into(),
        z_index,
        blend_mode: BlendMode::SrcOver,
        transform: AnimTrack::constant(Transform2D {
            sx: scale,
            sy: scale,
            pivot_x: aw as f32 * 0.5,
            pivot_y: ah as f32 * 0.5,
            ..Default::default()
        }),
        motion_path: Some(MotionPath {
            points: path_points,
            start_frame: start_f,
            end_frame: end_f,
            easing: Easing::EaseOutCubic,
            auto_orient: false,
            orient_offset_deg: 0.0,
            loop_path: false,
        }),
        content: TrackKind::Rigged {
            canvas_w: W,
            canvas_h: H,
            rig,
        },
        ..Default::default()
    }
}

fn silk_petals(id: &str, z: i32, seed: u64) -> Track {
    ParticleTrackBuilder::new(W, H)
        .kind(ParticleKind::Petal)
        .count(26)
        .color([250, 242, 232, 200])
        .secondary_color([236, 186, 184, 180])
        .size(3.5, 8.0)
        .speed(18.0)
        .drift(26.0, 16.0)
        .seed(seed)
        .build(id, id, z)
}

fn build_shot1_branch_landing(assets: &GongbiAssets) -> AnimationProject {
    let mut tracks = vec![
        // 玉兰梅枝随春风轻柔摇曳
        swaying_silk_bg("s1_silk_bg", IMG_SILK_BRANCH, -26.0, -38.0, 1.02, 1.05, 4.0),
        // 工笔翠鸟自右上晴空沿优美弧线飞落至枝头，落枝后随胸脯轻呼吸与微风点头
        animated_bird_track(
            "s1_bird_land",
            12,
            &assets.bird_l,
            0.86,
            4.5,
            4.0,
            vec![[1060.0, 72.0], [820.0, 148.0], [665.0, 178.0]],
            0.0,
            42.0,
        ),
        silk_petals("s1_petals", 16, 801),
        // 右侧熟绢留白竖排瘦劲宋体题跋
        TextTrackBuilder::new(W, H, "宋画翠羽", 1152.0, 86.0)
            .font_size(50.0)
            .font_path(FONT_SERIF_CJK)
            .color([48, 42, 34, 236])
            .vertical(true)
            .letter_spacing(12.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 10, 4.0)
            .build("s1_title", "s1_title", 20),
        TextTrackBuilder::new(W, H, "玉兰晴雪 · 工写相生", 1088.0, 122.0)
            .font_size(20.0)
            .font_path(FONT_SERIF_CJK)
            .color([82, 72, 56, 214])
            .vertical(true)
            .letter_spacing(6.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 22, 2.2)
            .build("s1_sub", "s1_sub", 20),
    ];
    tracks.extend(Track::vermilion_seal_tracks(
        "s1_seal", 22, W, H, 1070.0, 386.0, 34.0, "宋", 30,
    ));

    let mut proj = AnimationProject::new("gongbi_s1", W, H, FPS, SHOT_FRAMES)
        .with_background([206, 186, 144, 255])
        .with_tracks(tracks)
        .with_post_process(silk_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.08;
    proj
}

fn build_shot2_twin_kingfishers(assets: &GongbiAssets) -> AnimationProject {
    let tracks = vec![
        // 近景轻推 + 花枝随风摇曳
        swaying_silk_bg("s2_silk_bg", IMG_SILK_BRANCH, -14.0, -30.0, 1.12, 1.18, 4.8),
        // 枝头已栖息的翠鸟轻盈呼吸点头
        animated_bird_track(
            "s2_bird_perch",
            11,
            &assets.bird_l,
            0.96,
            5.0,
            4.5,
            vec![[680.0, 182.0], [674.0, 178.0], [680.0, 182.0]],
            0.0,
            71.0,
        ),
        // 第二只翠鸟自左下掠过玉兰花丛翩然起舞呼应
        animated_bird_track(
            "s2_bird_mate",
            13,
            &assets.bird_r,
            0.82,
            6.5,
            5.5,
            vec![[110.0, 520.0], [320.0, 365.0], [455.0, 295.0]],
            4.0,
            64.0,
        ),
        silk_petals("s2_petals", 16, 811),
        TextTrackBuilder::new(
            W,
            H,
            "“翠羽栖香枝，微风动玉兰”",
            W as f32 * 0.5,
            658.0,
        )
        .font_path(FONT_SERIF_CJK)
        .font_size(22.0)
        .color([52, 44, 34, 232])
        .align(TextAlign::Center)
        .letter_spacing(3.5)
        .screen_space(true)
        .stagger(TextStaggerMode::FadeUp, 8, 1.5)
        .build("s2_sub", "s2_sub", 20),
    ];

    let mut proj = AnimationProject::new("gongbi_s2", W, H, FPS, SHOT_FRAMES)
        .with_background([206, 186, 144, 255])
        .with_tracks(tracks)
        .with_post_process(silk_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.08;
    proj
}

fn build_shot3_lotus_gongxie_finale(assets: &GongbiAssets) -> AnimationProject {
    let (gw, gh, ref gpath) = assets.goldfish_r;
    let fish_rig = Rig2D::swimming_tail_rig(
        gpath.clone(),
        0.0,
        0.0,
        gw as f32,
        gh as f32,
        SHOT_FRAMES,
        true,
        16.0,
        2.2,
        0.5,
    );
    let goldfish_track = Track {
        id: "s3_goldfish".into(),
        name: "s3_goldfish".into(),
        z_index: 10,
        blend_mode: BlendMode::SrcOver,
        exposure: ExposureMode::OnTwos,
        transform: AnimTrack::constant(Transform2D {
            sx: 0.78,
            sy: 0.78,
            pivot_x: gw as f32 * 0.5,
            pivot_y: gh as f32 * 0.5,
            opacity: 0.88,
            ..Default::default()
        }),
        motion_path: Some(MotionPath {
            points: vec![[50.0, 520.0], [270.0, 495.0], [490.0, 515.0]],
            start_frame: 0.0,
            end_frame: 71.0,
            easing: Easing::EaseInOutCubic,
            auto_orient: true,
            orient_offset_deg: 0.0,
            loop_path: false,
        }),
        content: TrackKind::Rigged {
            canvas_w: W,
            canvas_h: H,
            rig: fish_rig,
        },
        ..Default::default()
    };

    // 淡墨水波涟漪
    let ripple_mk = |s: f32, op: f32| Transform2D {
        sx: s,
        sy: s * 0.48,
        pivot_x: 360.0,
        pivot_y: 575.0,
        opacity: op,
        ..Default::default()
    };
    let ripple = Track {
        id: "s3_ripple".into(),
        name: "s3_ripple".into(),
        z_index: 8,
        transform: AnimTrack {
            default_value: ripple_mk(0.3, 0.0),
            keyframes: vec![
                Keyframe::new(8.0, ripple_mk(0.35, 0.0), Easing::EaseOutCubic),
                Keyframe::new(24.0, ripple_mk(0.85, 0.36), Easing::EaseOutCubic),
                Keyframe::new(58.0, ripple_mk(1.65, 0.0), Easing::EaseOutCubic),
            ],
        },
        content: TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![VectorShape::Ring {
                cx: 360.0,
                cy: 575.0,
                radius: 58.0,
                thickness: 2.0,
                start_deg: 0.0,
                end_deg: 360.0,
                fill: [110, 96, 74, 150],
            }],
        },
        ..Default::default()
    };

    let mut tracks = vec![
        // 工笔荷花翠鸟微风轻摇
        swaying_silk_bg("s3_lotus_bg", IMG_SILK_LOTUS_BIRD, -36.0, -24.0, 1.04, 1.01, 3.2),
        // 熟绢古金色水波倒影（直接使用比例 0.84，由新引擎自动换算像素！）
        Track::water_reflection_tinted(
            "s3_silk_water",
            6,
            W,
            H,
            0.84,
            0.22,
            [206, 186, 144, 255],
            2.0,
            0.04,
        ),
        ripple,
        // 工写结合亮点：水墨写意金鱼在工笔荷茎下方摆尾游过，翠鸟俯首凝视！
        goldfish_track,
        silk_petals("s3_petals", 16, 821),
        // 左侧大片熟绢留白处雅致落版
        TextTrackBuilder::new(W, H, "荷 塘 翠 影", 265.0, 162.0)
            .font_size(46.0)
            .font_path(FONT_SERIF_CJK)
            .color([46, 40, 32, 240])
            .letter_spacing(10.0)
            .align(TextAlign::Center)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 10, 4.0)
            .build("s3_title", "s3_title", 20),
        TextTrackBuilder::new(W, H, "Song Imperial Gongbi · Silk Painting", 265.0, 230.0)
            .font_size(18.0)
            .font_path(FONT_PLAYFAIR_ITALIC)
            .color([90, 78, 58, 218])
            .letter_spacing(1.8)
            .align(TextAlign::Center)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 22, 1.2)
            .build("s3_en", "s3_en", 20),
    ];
    tracks.extend(Track::vermilion_seal_tracks(
        "s3_seal", 22, W, H, 424.0, 168.0, 36.0, "韵", 28,
    ));

    let mut proj = AnimationProject::new("gongbi_s3", W, H, FPS, SHOT_FRAMES)
        .with_background([206, 186, 144, 255])
        .with_tracks(tracks)
        .with_post_process(silk_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.08;
    proj
}

fn main() {
    let assets = prepare_gongbi_assets();
    let s1 = build_shot1_branch_landing(&assets);
    let s2 = build_shot2_twin_kingfishers(&assets);
    let s3 = build_shot3_lotus_gongxie_finale(&assets);

    for p in [&s1, &s2, &s3] {
        let diag = audit_project_diagnostics(p);
        println!("[diag] {}: warnings={}", p.title, diag.layout_warnings.len());
        for w in &diag.layout_warnings {
            println!("  WARN: {w}");
        }
    }

    let audio_path = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/intermediate/gongbi_kingfisher_foley.wav",
    );
    let cues = vec![
        FoleyCue::new(FoleyKind::BambooWind, 0.0).duration(9.0).gain(0.18),
        FoleyCue::new(FoleyKind::JadeChime, 0.25).pitch(1.0).gain(0.42),
        FoleyCue::new(FoleyKind::GuqinPluck, 0.65).pitch(1.125).gain(0.52).pan(-0.15),
        FoleyCue::new(FoleyKind::GuqinPluck, 1.60).pitch(1.333).gain(0.48).pan(0.15),
        FoleyCue::new(FoleyKind::JadeChime, 2.55).pitch(1.25).gain(0.38),
        FoleyCue::new(FoleyKind::GuqinPluck, 3.30).pitch(1.50).gain(0.52).pan(0.1),
        FoleyCue::new(FoleyKind::GuqinPluck, 4.35).pitch(1.333).gain(0.48).pan(-0.12),
        FoleyCue::new(FoleyKind::GuqinPluck, 5.30).pitch(1.125).gain(0.48),
        FoleyCue::new(FoleyKind::WaterRipple, 6.20).pitch(1.05).gain(0.42).pan(-0.2),
        FoleyCue::new(FoleyKind::GuqinPluck, 6.50).pitch(1.50).gain(0.54).pan(0.12),
        FoleyCue::new(FoleyKind::JadeChime, 7.45).pitch(1.00).gain(0.50).duration(2.2),
    ];
    let audio_clip = render_foley_wav(&cues, 9.2, &audio_path).expect("render foley wav");

    let seq = ShotSequence::new("gongbi_kingfisher_9s", W, H, FPS)
        .with_shot(ShotClip::new("s1_branch_landing", s1).with_transition(TransitionKind::InkWashWipe, 14, [210, 190, 148, 255]))
        .with_shot(ShotClip::new("s2_twin_kingfishers", s2).with_transition(TransitionKind::InkWashWipe, 14, [210, 190, 148, 255]))
        .with_shot(ShotClip::new("s3_lotus_gongxie", s3))
        .with_audio(audio_clip);

    let out_mp4 = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output/gongbi_kingfisher_9s.mp4",
    );
    let out_qa = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output/gongbi_kingfisher_9s_seq_qa.png",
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
    .expect("export gongbi_kingfisher_9s.mp4");
    println!(
        "Exported {} ({}x{}, {} frames, {}ms)",
        out_mp4.display(),
        rep.width,
        rep.height,
        rep.total_frames,
        rep.elapsed_ms
    );
}
