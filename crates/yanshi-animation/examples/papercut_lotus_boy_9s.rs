//! 1959 上美影传统民间剪纸 9 秒 3 镜头动态动画（《剪纸渔童 · PAPER-CUT FISHERBOY》 1280×720）。
//!
//! 真动态多层剪纸动画（拒绝静态图 PPT）：
//! - `CutoutOptions` 干净分离镂空剪纸渔童骑锦鲤与伴游朱砂金鱼（保留锐利剪纸边缘），叠加实体纸层投影 `DropShadow` 营造真实剪纸立体厚度
//! - 宣纸与靛蓝浪花底图叠加微幅 `WindWarp`，使层叠剪纸荷叶与水纹轻盈起伏
//! - 渔童骑锦鲤与伴游群鱼绑定 `Rig2D::swimming_tail_rig`（24×16 体积保持尾鳍摆动）+ 跃浪弧线 `MotionPath` + 经典剪纸 `ExposureMode::OnTwos` 拍二逐格韵律
//! - 民俗打击乐与水韵配乐：`ClapperWood`（欢快檀板）+ `GuqinPluck` + `WaterRipple` + `JadeChime`

use std::path::PathBuf;
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence,
    extract_clean_cutout_opts, render_foley_wav, AnimTrack, AnimationProject, BlendMode,
    CutoutOptions, DropShadow, Easing, ExportFormat, ExportOptions, ExposureMode, FoleyCue,
    FoleyKind, Keyframe, LayerEffects, MotionPath, PaperLockMode, ParticleKind, ParticleTrackBuilder,
    PostProcess, Rig2D, ShotClip, ShotSequence, TextAlign, TextStaggerMode, TextTrackBuilder,
    Track, TrackKind, Transform2D, TransitionKind, WindWarp,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72;

const IMG_PAPER_BG: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_14194541222478705480.jpg";
const IMG_FISHERBOY_RAW: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_4795003370716407568.jpg";
const IMG_KOI_COMPANION_RAW: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_8670736404110832404.jpg";

const FONT_SERIF_CJK: &str = "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc";
const FONT_PLAYFAIR_ITALIC: &str = "/usr/share/fonts/truetype/remy-style-packs/PlayfairDisplay-Italic.ttf";

struct PapercutAssets {
    fisherboy_r: (u32, u32, String),
    koi_r: (u32, u32, String),
    koi_l: (u32, u32, String),
}

fn prepare_papercut_assets() -> PapercutAssets {
    let dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/intermediate/papercut_layers",
    );
    let _ = std::fs::create_dir_all(&dir);

    let bg = PathBuf::from(IMG_PAPER_BG);
    let fisherboy_r = extract_clean_cutout_opts(
        IMG_FISHERBOY_RAW,
        dir.join("fisherboy_koi_right.png"),
        &CutoutOptions::new()
            .white_threshold(240)
            .clean_enclosed_holes(true)
            .pad_px(20)
            .max_height(395)
            .color_match(&bg, 0.10),
    )
    .expect("extract papercut fisherboy");

    let koi_r = extract_clean_cutout_opts(
        IMG_KOI_COMPANION_RAW,
        dir.join("companion_koi_right.png"),
        &CutoutOptions::new()
            .white_threshold(238)
            .clean_enclosed_holes(false)
            .pad_px(14)
            .max_height(210)
            .color_match(&bg, 0.14),
    )
    .expect("extract companion koi right");

    let koi_l = extract_clean_cutout_opts(
        IMG_KOI_COMPANION_RAW,
        dir.join("companion_koi_left.png"),
        &CutoutOptions::new()
            .white_threshold(238)
            .clean_enclosed_holes(false)
            .pad_px(14)
            .max_height(210)
            .flip_horizontal(true)
            .color_match(&bg, 0.14),
    )
    .expect("extract companion koi left");

    PapercutAssets {
        fisherboy_r,
        koi_r,
        koi_l,
    }
}

fn papercut_post_process() -> PostProcess {
    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.16;
    pp.vignette_softness = 0.78;
    pp.warmth = 0.03;
    pp.contrast = 1.04;
    pp.saturation = 1.06;
    pp.bloom_strength = 0.05;
    pp.bloom_threshold = 0.84;
    pp.grain_strength = 0.016;
    pp
}

fn paper_bg_track(id: &str, tx0: f32, tx1: f32, s0: f32, s1: f32) -> Track {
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
            amp_x: 3.0,
            amp_y: 2.0,
            spatial_freq: 0.012,
            speed_hz: 0.55,
            ..Default::default()
        }),
        content: TrackKind::BitmapRgba {
            width: sw,
            height: sh,
            file_path: Some(IMG_PAPER_BG.into()),
            rgba_b64: String::new(),
            source_layer_id: None,
        },
        ..Default::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn swimming_papercut_track(
    id: &str,
    z_index: i32,
    asset: &(u32, u32, String),
    head_on_right: bool,
    scale: f32,
    wave_deg: f32,
    cycles: f32,
    phase: f32,
    path_points: Vec<[f32; 2]>,
    exposure: ExposureMode,
    shadow_dx: f32,
    shadow_dy: f32,
) -> Track {
    let (aw, ah, ref fpath) = *asset;
    let rig = Rig2D::swimming_tail_rig(
        fpath.clone(),
        0.0,
        0.0,
        aw as f32,
        ah as f32,
        SHOT_FRAMES,
        head_on_right,
        wave_deg,
        cycles,
        phase,
    );
    let tf = Transform2D {
        tx: 0.0,
        ty: 0.0,
        sx: scale,
        sy: scale,
        rot_deg: 0.0,
        skew_x_deg: 0.0,
        skew_y_deg: 0.0,
        pivot_x: aw as f32 * 0.5,
        pivot_y: ah as f32 * 0.5,
        opacity: 1.0,
    };
    Track {
        id: id.into(),
        name: id.into(),
        z_index,
        blend_mode: BlendMode::SrcOver,
        exposure,
        transform: AnimTrack::constant(tf),
        motion_path: Some(MotionPath {
            points: path_points,
            start_frame: 0.0,
            end_frame: (SHOT_FRAMES - 1) as f32,
            easing: Easing::EaseInOutCubic,
            auto_orient: false,
            orient_offset_deg: 0.0,
            loop_path: false,
        }),
        effects: LayerEffects {
            drop_shadow: Some(DropShadow {
                dx: shadow_dx,
                dy: shadow_dy,
                blur_px: 5.0,
                color: [48, 38, 30, 95],
            }),
            ..Default::default()
        },
        content: TrackKind::Rigged {
            canvas_w: W,
            canvas_h: H,
            rig,
        },
        ..Default::default()
    }
}

fn paper_petals_track(id: &str, z: i32, seed: u64) -> Track {
    ParticleTrackBuilder::new(W, H)
        .kind(ParticleKind::Petal)
        .count(22)
        .color([216, 68, 52, 190])
        .secondary_color([238, 178, 72, 175])
        .size(4.0, 9.0)
        .speed(20.0)
        .drift(32.0, 14.0)
        .seed(seed)
        .build(id, id, z)
}

fn water_glint_track(id: &str, z: i32, seed: u64) -> Track {
    ParticleTrackBuilder::new(W, H)
        .kind(ParticleKind::Bokeh)
        .count(18)
        .color([246, 206, 118, 130])
        .secondary_color([108, 168, 186, 105])
        .size(2.5, 6.0)
        .speed(14.0)
        .drift(16.0, -8.0)
        .seed(seed)
        .build(id, id, z)
}

fn build_shot1_wave_leap(assets: &PapercutAssets) -> AnimationProject {
    let mut tracks = vec![
        paper_bg_track("s1_paper_bg", -12.0, -48.0, 1.02, 1.06),
        // 远景伴游小红鱼（自右向左穿过靛蓝水波）
        swimming_papercut_track(
            "s1_koi_bg1",
            7,
            &assets.koi_l,
            false,
            0.58,
            18.0,
            3.2,
            0.8,
            vec![[960.0, 445.0], [640.0, 405.0], [320.0, 438.0]],
            ExposureMode::OnTwos,
            4.0,
            6.0,
        ),
        swimming_papercut_track(
            "s1_koi_bg2",
            8,
            &assets.koi_r,
            true,
            0.50,
            16.0,
            2.8,
            2.1,
            vec![[180.0, 488.0], [490.0, 452.0], [820.0, 476.0]],
            ExposureMode::OnTwos,
            3.5,
            5.0,
        ),
        // 主角剪纸渔童骑朱砂锦鲤欢快跃出水面（拍二逐格 + 实体纸层阴影）
        swimming_papercut_track(
            "s1_fisherboy",
            12,
            &assets.fisherboy_r,
            true,
            0.94,
            14.0,
            2.6,
            0.0,
            vec![[85.0, 275.0], [355.0, 148.0], [615.0, 222.0]],
            ExposureMode::OnTwos,
            7.0,
            10.0,
        ),
        paper_petals_track("s1_petals", 15, 911),
        water_glint_track("s1_glint", 16, 912),
        // 右侧宣纸空白处竖排民俗题字
        TextTrackBuilder::new(W, H, "剪纸渔童", 1046.0, 88.0)
            .font_size(50.0)
            .font_path(FONT_SERIF_CJK)
            .color([176, 36, 28, 240])
            .vertical(true)
            .letter_spacing(12.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 6, 3.8)
            .build("s1_title", "s1_title", 22),
        TextTrackBuilder::new(W, H, "镂空民俗 · 锦鲤戏波", 984.0, 118.0)
            .font_size(20.0)
            .font_path(FONT_SERIF_CJK)
            .color([38, 66, 94, 220])
            .vertical(true)
            .letter_spacing(6.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 18, 2.2)
            .build("s1_sub", "s1_sub", 22),
    ];
    tracks.extend(Track::vermilion_seal_tracks(
        "s1_seal", 24, W, H, 968.0, 392.0, 34.0, "剪", 28,
    ));

    let mut proj = AnimationProject::new("papercut_s1", W, H, FPS, SHOT_FRAMES)
        .with_background([242, 232, 210, 255])
        .with_tracks(tracks)
        .with_post_process(papercut_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.10;
    proj
}

fn build_shot2_koi_chase(assets: &PapercutAssets) -> AnimationProject {
    let tracks = vec![
        paper_bg_track("s2_paper_bg", -28.0, -58.0, 1.05, 1.11),
        // 群鱼伴游（不同层级、速度与阴影高度增强立体剪纸景深）
        swimming_papercut_track(
            "s2_koi_1",
            7,
            &assets.koi_l,
            false,
            0.66,
            20.0,
            3.4,
            0.4,
            vec![[980.0, 210.0], [640.0, 178.0], [280.0, 224.0]],
            ExposureMode::OnTwos,
            4.5,
            6.5,
        ),
        swimming_papercut_track(
            "s2_koi_2",
            9,
            &assets.koi_r,
            true,
            0.58,
            19.0,
            3.0,
            1.6,
            vec![[120.0, 445.0], [480.0, 412.0], [860.0, 448.0]],
            ExposureMode::OnTwos,
            5.0,
            7.5,
        ),
        // 渔童骑大锦鲤中景疾驰逐浪
        swimming_papercut_track(
            "s2_fisherboy",
            12,
            &assets.fisherboy_r,
            true,
            1.06,
            16.0,
            3.0,
            0.2,
            vec![[110.0, 225.0], [370.0, 172.0], [625.0, 208.0]],
            ExposureMode::OnTwos,
            8.0,
            12.0,
        ),
        paper_petals_track("s2_petals", 15, 921),
        water_glint_track("s2_glint", 16, 922),
        TextTrackBuilder::new(W, H, "锦鲤逐浪 · 戏水穿莲", 640.0, 62.0)
            .font_size(26.0)
            .font_path(FONT_SERIF_CJK)
            .color([36, 64, 92, 235])
            .align(TextAlign::Center)
            .letter_spacing(6.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 8, 2.0)
            .build("s2_caption", "s2_caption", 22),
    ];

    let mut proj = AnimationProject::new("papercut_s2", W, H, FPS, SHOT_FRAMES)
        .with_background([242, 232, 210, 255])
        .with_tracks(tracks)
        .with_post_process(papercut_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.10;
    proj
}

fn build_shot3_abundant_endcard(assets: &PapercutAssets) -> AnimationProject {
    let mut tracks = vec![
        paper_bg_track("s3_paper_bg", -46.0, -16.0, 1.06, 1.02),
        // 下方伴游红鲤欢跃穿波
        swimming_papercut_track(
            "s3_koi_sub",
            8,
            &assets.koi_l,
            false,
            0.62,
            18.0,
            2.9,
            1.2,
            vec![[620.0, 415.0], [400.0, 378.0], [185.0, 410.0]],
            ExposureMode::OnTwos,
            4.5,
            6.5,
        ),
        // 渔童骑锦鲤在画面左中区欢腾高跃，与右侧题字左右呼应
        swimming_papercut_track(
            "s3_fisherboy",
            12,
            &assets.fisherboy_r,
            true,
            0.98,
            15.0,
            2.6,
            0.0,
            vec![[85.0, 285.0], [248.0, 132.0], [395.0, 192.0]],
            ExposureMode::OnTwos,
            7.5,
            11.0,
        ),
        paper_petals_track("s3_petals", 15, 931),
        water_glint_track("s3_glint", 16, 932),
        // 右侧素雅宣纸区定版题字
        TextTrackBuilder::new(W, H, "年 年 有 余", 940.0, 192.0)
            .font_size(58.0)
            .font_path(FONT_SERIF_CJK)
            .color([176, 36, 28, 242])
            .align(TextAlign::Center)
            .letter_spacing(10.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 8, 3.0)
            .build("s3_title", "s3_title", 22),
        TextTrackBuilder::new(W, H, "Chinese Folk Paper-Cut Animation", 940.0, 276.0)
            .font_size(21.0)
            .font_path(FONT_PLAYFAIR_ITALIC)
            .color([42, 68, 96, 224])
            .align(TextAlign::Center)
            .letter_spacing(1.5)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 20, 1.5)
            .build("s3_en", "s3_en", 22),
    ];
    tracks.extend(Track::vermilion_seal_tracks(
        "s3_seal", 24, W, H, 922.0, 338.0, 36.0, "福", 30,
    ));

    let mut proj = AnimationProject::new("papercut_s3", W, H, FPS, SHOT_FRAMES)
        .with_background([242, 232, 210, 255])
        .with_tracks(tracks)
        .with_post_process(papercut_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.10;
    proj
}

fn build_folk_audio() -> yanshi_animation::AudioClip {
    let wav = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/intermediate/papercut_lotus_boy_9s.wav",
    );
    let cues = vec![
        // Shot 1: 轻快檀板节拍 + 古琴水韵 + 锦鲤跃波水花
        FoleyCue::new(FoleyKind::ClapperWood, 0.12).gain(0.45),
        FoleyCue::new(FoleyKind::WaterRipple, 0.40).gain(0.44),
        FoleyCue::new(FoleyKind::GuqinPluck, 0.75).pitch(1.00).gain(0.46),
        FoleyCue::new(FoleyKind::ClapperWood, 1.25).gain(0.42),
        FoleyCue::new(FoleyKind::GuqinPluck, 1.55).pitch(1.12).gain(0.44),
        FoleyCue::new(FoleyKind::WaterRipple, 2.25).gain(0.40),
        // Shot 2: 群鱼追逐清脆玉磬与琵琶欢快弹拨
        FoleyCue::new(FoleyKind::ClapperWood, 3.05).gain(0.46),
        FoleyCue::new(FoleyKind::PipaPluck, 3.30).pitch(1.18).gain(0.40),
        FoleyCue::new(FoleyKind::WaterRipple, 3.85).gain(0.46),
        FoleyCue::new(FoleyKind::JadeChime, 4.35).pitch(1.08).gain(0.34),
        FoleyCue::new(FoleyKind::ClapperWood, 4.95).gain(0.44),
        FoleyCue::new(FoleyKind::PipaPluck, 5.25).pitch(1.33).gain(0.38),
        // Shot 3: 年年有余喜庆收尾（轻锣 + 玉磬余韵）
        FoleyCue::new(FoleyKind::WaterRipple, 6.10).gain(0.42),
        FoleyCue::new(FoleyKind::PekingGong, 6.50).pitch(1.15).gain(0.34),
        FoleyCue::new(FoleyKind::GuqinPluck, 7.15).pitch(1.25).gain(0.42),
        FoleyCue::new(FoleyKind::JadeChime, 7.80).pitch(1.00).gain(0.38),
    ];
    render_foley_wav(&cues, 9.0, &wav).expect("render folk paper-cut audio")
}

fn main() {
    let assets = prepare_papercut_assets();
    let s1 = build_shot1_wave_leap(&assets);
    let s2 = build_shot2_koi_chase(&assets);
    let s3 = build_shot3_abundant_endcard(&assets);

    for (name, p) in [("s1", &s1), ("s2", &s2), ("s3", &s3)] {
        let diag = audit_project_diagnostics(p);
        if !diag.layout_warnings.is_empty() {
            eprintln!("[papercut_lotus_boy {name}] diagnostics: {:?}", diag.layout_warnings);
        }
    }

    let audio = build_folk_audio();
    let seq = ShotSequence::new("剪纸渔童 · Paper-Cut Fisherboy", W, H, FPS)
        .with_shot(ShotClip::new("渔童戏波", s1))
        .with_shot(ShotClip::new("锦鲤逐浪", s2).with_transition(
            TransitionKind::InkWashWipe,
            10,
            [242, 232, 210, 255],
        ))
        .with_shot(ShotClip::new("年年有余·剪纸定版", s3).with_transition(
            TransitionKind::InkWashWipe,
            10,
            [242, 232, 210, 255],
        ))
        .with_audio(audio);

    let out_dir = PathBuf::from("/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output");
    let _ = std::fs::create_dir_all(&out_dir);
    let out_mp4 = out_dir.join("papercut_lotus_boy_9s.mp4");
    let out_qa = out_dir.join("papercut_lotus_boy_9s_seq_qa.png");

    export_qa_sequence_sheet(&seq, &out_qa, 480).expect("export papercut QA sheet");
    export_shot_sequence(
        &seq,
        &out_mp4,
        ExportOptions {
            format: ExportFormat::Mp4H264,
            crf: 17,
            ..Default::default()
        },
        None,
    )
    .expect("export papercut MP4");

    println!("Rendered Paper-Cut Fisherboy: {}", out_mp4.display());
    println!("Rendered QA contact sheet: {}", out_qa.display());
}
