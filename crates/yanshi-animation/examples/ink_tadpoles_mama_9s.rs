//! 1960 上美影《小蝌蚪找妈妈》/ 齐白石写意水墨级 9 秒 3 镜头动画（《小蝌蚪寻母 · INK TADPOLES》 1280×720）。
//!
//! 展示偃师水墨动画专项引擎管线：
//! - `extract_ink_wash_layer`：宣纸吸光度反演去底（保留连续淡墨晕染与朱砂纱尾羽化，零白边、零矩形晕框）
//! - `Rig2D::swimming_tail_rig`：3 节水平脊椎 DQS 体积保持 S 形游动摆尾网格蒙皮（蝌蚪/河虾/金鱼真实游动）
//! - `ExposureMode::OnTwos` 1拍2 传统手绘逐帧韵律 + `PaperLockMode::ScreenSpace` 宣纸肌理锁屏防闪烁
//! - `TransitionKind::InkWashWipe` 湿墨洇散转场 + `FoleyKind::GuqinPluck` 五声古琴与 `WaterRipple` 池塘水波拟音

use std::path::PathBuf;
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence,
    extract_ink_wash_layer, render_foley_wav, AnimTrack, AnimationProject, BlendMode, Easing,
    ExportFormat, ExportOptions, ExposureMode, FoleyCue, FoleyKind, Keyframe, MotionPath,
    PaperLockMode, PostProcess, Rig2D, ShotClip, ShotSequence, TextAlign, TextStaggerMode, TextTrackBuilder, Track, TrackKind, Transform2D, TransitionKind, VectorShape,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72;

const IMG_POND_BG: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_15502823593407236171.jpg";
const IMG_TADPOLE_RAW: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_16372900778079891955.jpg";
const IMG_SHRIMP_RAW: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_5243888289432042423.jpg";
const IMG_GOLDFISH_RAW: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_8670736404110832404.jpg";
const IMG_FROG_LOTUS: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_3776689017676715273.jpg";

const FONT_SERIF_CJK: &str = "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc";

struct InkAssets {
    tadpole_r: (u32, u32, String),
    shrimp_l: (u32, u32, String),
    goldfish_l: (u32, u32, String),
}

fn prepare_ink_assets() -> InkAssets {
    let dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/intermediate/ink_tadpoles_layers",
    );
    let _ = std::fs::create_dir_all(&dir);

    let tadpole_r = extract_ink_wash_layer(
        IMG_TADPOLE_RAW,
        dir.join("tadpole_right.png"),
        0.065,
        16,
        148,
        false,
    )
    .expect("extract tadpole ink wash");

    let shrimp_l = extract_ink_wash_layer(
        IMG_SHRIMP_RAW,
        dir.join("shrimp_left.png"),
        0.055,
        20,
        340,
        false,
    )
    .expect("extract shrimp ink wash");

    // 水平镜像金鱼使其朝左游动，与从左向右游来的小蝌蚪形成面对面互动构图
    let goldfish_l = extract_ink_wash_layer(
        IMG_GOLDFISH_RAW,
        dir.join("goldfish_left.png"),
        0.055,
        22,
        400,
        true,
    )
    .expect("extract goldfish ink wash");

    InkAssets {
        tadpole_r,
        shrimp_l,
        goldfish_l,
    }
}

fn ink_post_process() -> PostProcess {
    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.14;
    pp.vignette_softness = 0.72;
    pp.warmth = 0.03;
    pp.contrast = 1.03;
    pp.saturation = 1.02;
    pp.grain_strength = 0.015;
    pp
}

fn xuan_bg_track(
    id: &str,
    path: &str,
    tx0: f32,
    tx1: f32,
    s0: f32,
    s1: f32,
) -> Track {
    // 原图 1344×756 覆盖 1280×720（默认居中偏移 -32, -18）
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

/// 生成一条带 S 形真实摆尾网格与曲线游动路径的水墨生物轨道（1拍2传统上美影韵律）。
#[allow(clippy::too_many_arguments)]
fn swimming_creature_track(
    id: &str,
    z_index: i32,
    asset: &(u32, u32, String),
    head_on_right: bool,
    scale: f32,
    wave_deg: f32,
    cycles: f32,
    phase: f32,
    path_points: Vec<[f32; 2]>,
    start_frame: f32,
    end_frame: f32,
    auto_orient: bool,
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
        exposure: ExposureMode::OnTwos,
        transform: AnimTrack::constant(tf),
        motion_path: Some(MotionPath {
            points: path_points,
            start_frame,
            end_frame,
            easing: Easing::EaseInOutCubic,
            auto_orient,
            orient_offset_deg: if head_on_right { 0.0 } else { 180.0 },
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

/// 淡墨同心水波涟漪（低饱和松烟淡灰，不抢主体）。
fn water_ripple_track(id: &str, z: i32, cx: f32, cy: f32, start_f: f32, dur_f: f32) -> Track {
    let mk = |s: f32, op: f32| Transform2D {
        tx: 0.0,
        ty: 0.0,
        sx: s,
        sy: s * 0.52,
        rot_deg: 0.0,
        skew_x_deg: 0.0,
        skew_y_deg: 0.0,
        pivot_x: cx,
        pivot_y: cy,
        opacity: op,
    };
    Track {
        id: id.into(),
        name: id.into(),
        z_index: z,
        exposure: ExposureMode::OnTwos,
        in_frame: Some(start_f as u32),
        out_frame: Some((start_f + dur_f) as u32),
        transform: AnimTrack {
            default_value: mk(0.25, 0.0),
            keyframes: vec![
                Keyframe::new(start_f, mk(0.28, 0.0), Easing::EaseOutCubic),
                Keyframe::new(start_f + dur_f * 0.25, mk(0.68, 0.42), Easing::EaseOutCubic),
                Keyframe::new(start_f + dur_f, mk(1.55, 0.0), Easing::EaseOutCubic),
            ],
        },
        content: TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![
                VectorShape::Ring {
                    cx,
                    cy,
                    radius: 56.0,
                    thickness: 2.2,
                    start_deg: 0.0,
                    end_deg: 360.0,
                    fill: [112, 114, 106, 155],
                },
                VectorShape::Ring {
                    cx,
                    cy,
                    radius: 36.0,
                    thickness: 1.5,
                    start_deg: 0.0,
                    end_deg: 360.0,
                    fill: [128, 128, 118, 110],
                },
            ],
        },
        ..Default::default()
    }
}

fn build_shot1_pond_awakening(assets: &InkAssets) -> AnimationProject {
    let mut tracks = vec![
        xuan_bg_track("s1_pond_bg", IMG_POND_BG, -22.0, -44.0, 1.00, 1.03),
        water_ripple_track("s1_rip1", 4, 410.0, 395.0, 4.0, 42.0),
        water_ripple_track("s1_rip2", 4, 710.0, 315.0, 22.0, 44.0),
        // 五只水墨小蝌蚪成群结队在暖宣荷塘中摆尾游弋（头朝右，沿弧线轻快游动）
        swimming_creature_track(
            "s1_tad1",
            10,
            &assets.tadpole_r,
            true,
            0.96,
            24.0,
            3.2,
            0.0,
            vec![[120.0, 395.0], [380.0, 345.0], [670.0, 370.0], [880.0, 325.0]],
            0.0,
            71.0,
            true,
        ),
        swimming_creature_track(
            "s1_tad2",
            11,
            &assets.tadpole_r,
            true,
            0.84,
            26.0,
            3.5,
            1.3,
            vec![[60.0, 455.0], [310.0, 425.0], [590.0, 440.0], [810.0, 395.0]],
            0.0,
            71.0,
            true,
        ),
        swimming_creature_track(
            "s1_tad3",
            12,
            &assets.tadpole_r,
            true,
            0.78,
            28.0,
            3.8,
            2.5,
            vec![[165.0, 325.0], [420.0, 290.0], [660.0, 310.0], [840.0, 278.0]],
            0.0,
            71.0,
            true,
        ),
        swimming_creature_track(
            "s1_tad4",
            9,
            &assets.tadpole_r,
            true,
            0.70,
            25.0,
            3.4,
            4.0,
            vec![[85.0, 515.0], [320.0, 490.0], [550.0, 485.0], [740.0, 455.0]],
            0.0,
            71.0,
            true,
        ),
        swimming_creature_track(
            "s1_tad5",
            8,
            &assets.tadpole_r,
            true,
            0.66,
            27.0,
            3.6,
            5.1,
            vec![[210.0, 435.0], [450.0, 395.0], [690.0, 405.0], [855.0, 368.0]],
            0.0,
            71.0,
            true,
        ),
        // 右上角宣纸留白处竖排宋体题跋（1960 上美影片头美学）
        TextTrackBuilder::new(W, H, "小蝌蚪寻母", 1152.0, 74.0)
            .font_size(52.0)
            .font_path(FONT_SERIF_CJK)
            .color([36, 36, 34, 236])
            .vertical(true)
            .letter_spacing(10.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 8, 4.0)
            .build("s1_title", "s1_title", 20),
        TextTrackBuilder::new(W, H, "齐白石写意水墨", 1086.0, 108.0)
            .font_size(20.0)
            .font_path(FONT_SERIF_CJK)
            .color([74, 72, 66, 212])
            .vertical(true)
            .letter_spacing(6.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 20, 2.5)
            .build("s1_sub", "s1_sub", 20),
    ];
    tracks.extend(Track::vermilion_seal_tracks(
        "s1_seal", 22, W, H, 1068.0, 336.0, 34.0, "墨", 30,
    ));

    let mut proj = AnimationProject::new("ink_tadpoles_s1", W, H, FPS, SHOT_FRAMES)
        .with_background([236, 226, 204, 255])
        .with_tracks(tracks)
        .with_post_process(ink_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.11;
    proj
}

fn build_shot2_shrimp_goldfish(assets: &InkAssets) -> AnimationProject {
    let tracks = vec![
        xuan_bg_track("s2_pond_bg", IMG_POND_BG, -38.0, -24.0, 1.02, 1.05),
        water_ripple_track("s2_rip1", 4, 620.0, 440.0, 8.0, 44.0),
        water_ripple_track("s2_rip2", 4, 790.0, 240.0, 26.0, 42.0),
        // 三只好奇的小蝌蚪从左侧游向池心询问
        swimming_creature_track(
            "s2_tad1",
            10,
            &assets.tadpole_r,
            true,
            0.90,
            24.0,
            3.0,
            0.4,
            vec![[95.0, 350.0], [275.0, 315.0], [430.0, 335.0]],
            0.0,
            71.0,
            true,
        ),
        swimming_creature_track(
            "s2_tad2",
            11,
            &assets.tadpole_r,
            true,
            0.82,
            26.0,
            3.4,
            1.9,
            vec![[130.0, 445.0], [310.0, 415.0], [455.0, 435.0]],
            0.0,
            71.0,
            true,
        ),
        swimming_creature_track(
            "s2_tad3",
            9,
            &assets.tadpole_r,
            true,
            0.72,
            25.0,
            3.2,
            3.6,
            vec![[65.0, 505.0], [235.0, 485.0], [375.0, 495.0]],
            0.0,
            71.0,
            true,
        ),
        // 右上方：齐白石淡墨半透明河虾轻盈向左游曳（触须与虾腹淡墨零白边融合）
        swimming_creature_track(
            "s2_shrimp",
            12,
            &assets.shrimp_l,
            false,
            0.92,
            11.0,
            2.2,
            0.8,
            vec![[820.0, 125.0], [725.0, 148.0], [645.0, 132.0]],
            0.0,
            71.0,
            false,
        ),
        // 右下方：朱砂水墨纱尾金鱼摇曳大尾向左悠然游来
        swimming_creature_track(
            "s2_goldfish",
            14,
            &assets.goldfish_l,
            false,
            0.95,
            15.0,
            2.0,
            1.7,
            vec![[760.0, 355.0], [665.0, 332.0], [585.0, 358.0]],
            0.0,
            71.0,
            false,
        ),
        // 无黑底框的清雅宋体台词字幕（锁屏防抖，宣纸深墨色）
        TextTrackBuilder::new(W, H, "“虾公公、金鱼阿姨，你们看见我们的妈妈了吗？”", 450.0, 662.0)
            .font_path(FONT_SERIF_CJK)
            .font_size(21.0)
            .color([44, 42, 38, 228])
            .align(TextAlign::Center)
            .letter_spacing(3.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 8, 1.4)
            .build("s2_subtitle", "s2_subtitle", 22),
    ];

    let mut proj = AnimationProject::new("ink_tadpoles_s2", W, H, FPS, SHOT_FRAMES)
        .with_background([236, 226, 204, 255])
        .with_tracks(tracks)
        .with_post_process(ink_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.11;
    proj
}

fn build_shot3_lotus_reunion(assets: &InkAssets) -> AnimationProject {
    let mut tracks = vec![
        xuan_bg_track("s3_frog_bg", IMG_FROG_LOTUS, -32.0, -38.0, 1.00, 1.05),
        water_ripple_track("s3_rip1", 4, 540.0, 485.0, 6.0, 46.0),
        water_ripple_track("s3_rip2", 4, 650.0, 560.0, 28.0, 42.0),
        // 四只欢快的小蝌蚪自左侧水面涌向荷叶上的青蛙妈妈身边（停留在荷叶边缘，不遮挡青蛙脸部）
        swimming_creature_track(
            "s3_tad1",
            10,
            &assets.tadpole_r,
            true,
            0.94,
            26.0,
            3.4,
            0.2,
            vec![[95.0, 360.0], [315.0, 375.0], [500.0, 410.0]],
            0.0,
            71.0,
            true,
        ),
        swimming_creature_track(
            "s3_tad2",
            11,
            &assets.tadpole_r,
            true,
            0.84,
            28.0,
            3.6,
            1.6,
            vec![[145.0, 465.0], [360.0, 470.0], [535.0, 488.0]],
            0.0,
            71.0,
            true,
        ),
        swimming_creature_track(
            "s3_tad3",
            9,
            &assets.tadpole_r,
            true,
            0.78,
            25.0,
            3.3,
            3.1,
            vec![[65.0, 545.0], [285.0, 545.0], [470.0, 555.0]],
            0.0,
            71.0,
            true,
        ),
        swimming_creature_track(
            "s3_tad4",
            8,
            &assets.tadpole_r,
            true,
            0.72,
            27.0,
            3.5,
            4.5,
            vec![[185.0, 290.0], [375.0, 312.0], [520.0, 342.0]],
            0.0,
            71.0,
            true,
        ),
        // 左上角宣纸留白处温馨落款
        TextTrackBuilder::new(W, H, "妈妈在这里", 112.0, 74.0)
            .font_size(46.0)
            .font_path(FONT_SERIF_CJK)
            .color([36, 38, 34, 236])
            .vertical(true)
            .letter_spacing(10.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 12, 4.0)
            .build("s3_title", "s3_title", 20),
        TextTrackBuilder::new(W, H, "春塘水暖 · 墨韵童心", 174.0, 108.0)
            .font_size(20.0)
            .font_path(FONT_SERIF_CJK)
            .color([76, 74, 68, 210])
            .vertical(true)
            .letter_spacing(6.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 24, 2.5)
            .build("s3_sub", "s3_sub", 20),
    ];
    tracks.extend(Track::vermilion_seal_tracks(
        "s3_seal", 22, W, H, 156.0, 378.0, 34.0, "韵", 32,
    ));

    let mut proj = AnimationProject::new("ink_tadpoles_s3", W, H, FPS, SHOT_FRAMES)
        .with_background([236, 226, 204, 255])
        .with_tracks(tracks)
        .with_post_process(ink_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.11;
    proj
}

fn main() {
    let assets = prepare_ink_assets();
    let s1 = build_shot1_pond_awakening(&assets);
    let s2 = build_shot2_shrimp_goldfish(&assets);
    let s3 = build_shot3_lotus_reunion(&assets);

    for p in [&s1, &s2, &s3] {
        let diag = audit_project_diagnostics(p);
        println!("[diag] {}: warnings={}", p.title, diag.layout_warnings.len());
        for w in &diag.layout_warnings {
            println!("  WARN: {w}");
        }
    }

    // 传统五声古琴与池塘水波配乐（宫商角徵羽）
    let audio_path = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/intermediate/ink_tadpoles_foley.wav",
    );
    let foley_cues = vec![
        FoleyCue::new(FoleyKind::BambooWind, 0.0).duration(9.0).gain(0.18),
        FoleyCue::new(FoleyKind::WaterRipple, 0.25).gain(0.42).pan(-0.25),
        FoleyCue::new(FoleyKind::GuqinPluck, 0.40).pitch(1.00).gain(0.55).pan(-0.15),
        FoleyCue::new(FoleyKind::GuqinPluck, 1.35).pitch(1.125).gain(0.48).pan(0.10),
        FoleyCue::new(FoleyKind::WaterRipple, 1.90).pitch(1.12).gain(0.36).pan(0.30),
        FoleyCue::new(FoleyKind::GuqinPluck, 2.35).pitch(1.333).gain(0.50).pan(-0.10),
        FoleyCue::new(FoleyKind::InkSplash, 2.85).gain(0.24),
        FoleyCue::new(FoleyKind::GuqinPluck, 3.30).pitch(1.50).gain(0.54).pan(0.18),
        FoleyCue::new(FoleyKind::WaterRipple, 3.95).pitch(0.92).gain(0.40).pan(-0.20),
        FoleyCue::new(FoleyKind::GuqinPluck, 4.45).pitch(1.333).gain(0.46).pan(-0.12),
        FoleyCue::new(FoleyKind::GuqinPluck, 5.40).pitch(1.125).gain(0.48).pan(0.12),
        FoleyCue::new(FoleyKind::InkSplash, 5.85).gain(0.24),
        FoleyCue::new(FoleyKind::WaterRipple, 6.20).pitch(1.08).gain(0.42).pan(-0.18),
        FoleyCue::new(FoleyKind::GuqinPluck, 6.45).pitch(1.50).gain(0.52).pan(0.05),
        FoleyCue::new(FoleyKind::GuqinPluck, 7.25).pitch(2.00).gain(0.56).pan(-0.08),
        FoleyCue::new(FoleyKind::GuqinPluck, 7.80).pitch(1.00).gain(0.60).duration(2.2),
    ];
    let audio_clip = render_foley_wav(&foley_cues, 9.2, &audio_path).expect("render foley wav");

    let seq = ShotSequence::new("ink_tadpoles_mama_9s", W, H, FPS)
        .with_shot(ShotClip::new("s1_pond_awakening", s1).with_transition(TransitionKind::InkWashWipe, 14, [236, 226, 204, 255]))
        .with_shot(ShotClip::new("s2_shrimp_goldfish", s2).with_transition(TransitionKind::InkWashWipe, 14, [236, 226, 204, 255]))
        .with_shot(ShotClip::new("s3_lotus_reunion", s3))
        .with_audio(audio_clip);

    let out_mp4 = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output/ink_tadpoles_mama_9s.mp4",
    );
    let out_qa = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output/ink_tadpoles_mama_9s_seq_qa.png",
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
    .expect("export ink_tadpoles_mama_9s.mp4");
    println!(
        "Exported {} ({}x{}, {} frames, {}ms)",
        out_mp4.display(),
        rep.width,
        rep.height,
        rep.total_frames,
        rep.elapsed_ms
    );
}
