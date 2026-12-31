//! 15 秒 5 镜头完整分镜叙事水墨短片（《寒江独钓 · SOLITARY ANGLER》 1280×720）。
//!
//! 完整起承转合电影叙事 + 全程真动态多层水墨动画（拒绝静态 PPT）：
//! - 镜头 1（0–3s 孤舟入画）：马远留白寒江漫天飞雪（`ParticleKind::Snow`）+ 孤舟蓑笠翁（`extract_ink_wash_layer` 无白边提取）
//!   随波浪 `Oscillate2D` 摇曳并沿 `MotionPath` 缓缓划入江心 + 船尾淡墨水波涟漪
//! - 镜头 2（3–6s 垂纶静候）：近景摇曳孤舟 + 钓线浮漂微颤与水纹荡漾 + 山岚江雾飘拂
//! - 镜头 3（6–9s 锦鲤跃波·叙事转折）：清墨江水中朱砂锦鲤与两尾墨色小鱼（`Rig2D::swimming_tail_rig` S 形真实摆尾）
//!   自深水盘旋上浮趋近钓钩，荡开层层同心水波
//! - 镜头 4（9–12s 暮雪渔灯·情绪高潮）：暮色降临，船头暖黄纸灯笼随 `PointLight` 温暖微颤，
//!   在江面投下真实波动的琥珀色倒影（`Track::water_reflection_tinted`），纷飞大雪与寒雾拂面
//! - 镜头 5（12–15s 独钓寒江雪·诗意收尾）：远景拉出，摇曳孤舟载着微光向烟波深处缓缓飘远，
//!   `TrackKind::InkPhysics` 现场毛笔书写一抹远江水波飞白 + 竖排题跋与朱文印章「雪」

use std::path::PathBuf;
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence,
    extract_ink_wash_layer, render_foley_wav, AnimTrack, AnimationProject, BlendMode, Easing,
    ExportFormat, ExportOptions, ExposureMode, FoleyCue, FoleyKind, InkStrokeClip, Keyframe,
    MotionPath, Oscillate2D, PaperLockMode, ParticleKind, ParticleTrackBuilder, PostProcess, Rig2D,
    ShotClip, ShotSequence, TextAlign, TextStaggerMode, TextTrackBuilder, Track, TrackKind,
    Transform2D, TransitionKind, VectorShape,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72; // 5 shots × 3s = 15s

const IMG_RIVER_BG: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_11346112235397590136.jpg";
const IMG_SKIFF_RAW: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_2720463829297547906.jpg";
const IMG_LANTERN_DUSK: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_4573246169188849026.jpg";
const IMG_CARP_RAW: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_8670736404110832404.jpg";
const IMG_MINNOW_RAW: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_16372900778079891955.jpg";

const FONT_SERIF_CJK: &str = "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc";
const FONT_PLAYFAIR_ITALIC: &str = "/usr/share/fonts/truetype/remy-style-packs/PlayfairDisplay-Italic.ttf";

struct AnglerAssets {
    skiff_r: (u32, u32, String),
    carp_l: (u32, u32, String),
    minnow_r: (u32, u32, String),
}

fn prepare_angler_assets() -> AnglerAssets {
    let dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/intermediate/angler_15s_layers",
    );
    let _ = std::fs::create_dir_all(&dir);

    let skiff_r = extract_ink_wash_layer(
        IMG_SKIFF_RAW,
        dir.join("skiff_right.png"),
        0.055,
        18,
        520,
        false,
    )
    .expect("extract skiff ink wash");

    let carp_l = extract_ink_wash_layer(
        IMG_CARP_RAW,
        dir.join("carp_left.png"),
        0.055,
        22,
        360,
        true,
    )
    .expect("extract carp ink wash");

    let minnow_r = extract_ink_wash_layer(
        IMG_MINNOW_RAW,
        dir.join("minnow_right.png"),
        0.065,
        14,
        120,
        false,
    )
    .expect("extract minnow ink wash");

    AnglerAssets {
        skiff_r,
        carp_l,
        minnow_r,
    }
}

fn winter_ink_post_process(warmth: f32) -> PostProcess {
    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.18;
    pp.vignette_softness = 0.72;
    pp.warmth = warmth;
    pp.contrast = 1.04;
    pp.saturation = 1.02;
    pp.grain_strength = 0.016;
    pp
}

fn bg_track(id: &str, path: &str, tx0: f32, tx1: f32, ty0: f32, ty1: f32, s0: f32, s1: f32) -> Track {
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
            extrapolation: Default::default(),
            default_value: mk(tx0, ty0, s0),
            keyframes: vec![
                Keyframe::new(0.0, mk(tx0, ty0, s0), Easing::EaseInOutCubic),
                Keyframe::new((SHOT_FRAMES - 1) as f32, mk(tx1, ty1, s1), Easing::EaseInOutCubic),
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

fn snow_track(id: &str, z: i32, count: u32, seed: u64) -> Track {
    ParticleTrackBuilder::new(W, H)
        .kind(ParticleKind::Snow)
        .count(count)
        .color([252, 250, 246, 205])
        .secondary_color([222, 224, 222, 160])
        .size(2.0, 5.2)
        .speed(20.0)
        .drift(-14.0, 22.0)
        .seed(seed)
        .build(id, id, z)
}

fn ripple_ring(id: &str, z: i32, cx: f32, cy: f32, start_f: f32, dur_f: f32) -> Track {
    let mk = |s: f32, op: f32| Transform2D {
        sx: s,
        sy: s * 0.42,
        pivot_x: cx,
        pivot_y: cy,
        opacity: op,
        ..Default::default()
    };
    Track {
        id: id.into(),
        name: id.into(),
        z_index: z,
        exposure: ExposureMode::OnTwos,
        in_frame: Some(start_f as u32),
        out_frame: Some((start_f + dur_f) as u32),
        transform: AnimTrack {
            extrapolation: Default::default(),
            default_value: mk(0.25, 0.0),
            keyframes: vec![
                Keyframe::new(start_f, mk(0.28, 0.0), Easing::EaseOutCubic),
                Keyframe::new(start_f + dur_f * 0.25, mk(0.75, 0.44), Easing::EaseOutCubic),
                Keyframe::new(start_f + dur_f, mk(1.75, 0.0), Easing::EaseOutCubic),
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
                    fill: [92, 96, 94, 155],
                },
                VectorShape::Ring {
                    cx,
                    cy,
                    radius: 34.0,
                    thickness: 1.5,
                    start_deg: 0.0,
                    end_deg: 360.0,
                    fill: [115, 118, 114, 115],
                },
            ],
        },
        ..Default::default()
    }
}

/// 摇曳航行的马远水墨孤舟轨道（真实水波起伏 + 轻摇倾角 + 平滑位移）。
fn rocking_skiff_track(
    id: &str,
    z: i32,
    asset: &(u32, u32, String),
    scale: f32,
    pts: Vec<[f32; 2]>,
) -> Track {
    let (aw, ah, ref fpath) = *asset;
    Track {
        id: id.into(),
        name: id.into(),
        z_index: z,
        blend_mode: BlendMode::SrcOver,
        transform: AnimTrack::constant(Transform2D {
            sx: scale,
            sy: scale,
            pivot_x: aw as f32 * 0.5,
            pivot_y: ah as f32 * 0.72,
            ..Default::default()
        }),
        oscillate: Some(Oscillate2D {
            ty_amp: 5.5,
            ty_hz: 0.55,
            rot_amp_deg: 2.2,
            rot_hz: 0.42,
            ..Default::default()
        }),
        motion_path: Some(MotionPath {
            points: pts,
            start_frame: 0.0,
            end_frame: (SHOT_FRAMES - 1) as f32,
            easing: Easing::EaseInOutCubic,
            auto_orient: false,
            orient_offset_deg: 0.0,
            loop_path: false,
        }),
        content: TrackKind::BitmapRgba {
            width: aw,
            height: ah,
            file_path: Some(fpath.clone()),
            rgba_b64: String::new(),
            source_layer_id: None,
        },
        ..Default::default()
    }
}

fn build_shot1_skiff_enters(assets: &AnglerAssets) -> AnimationProject {
    let mut tracks = vec![
        bg_track("s1_river", IMG_RIVER_BG, -20.0, -44.0, -18.0, -18.0, 1.00, 1.03),
        Track::smoke_flow(
            "s1_mist",
            4,
            W,
            H,
            [244, 242, 236, 48],
            [222, 224, 220, 30],
            0.26,
            Some([0.0, 260.0, W as f32, 280.0]),
        ),
        ripple_ring("s1_wake1", 7, 360.0, 562.0, 6.0, 44.0),
        ripple_ring("s1_wake2", 7, 540.0, 568.0, 26.0, 42.0),
        // 孤舟自左缓缓划入寒江中心，船身随水波摇曳起伏
        rocking_skiff_track(
            "s1_skiff",
            10,
            &assets.skiff_r,
            0.88,
            vec![[60.0, 372.0], [240.0, 380.0], [410.0, 376.0]],
        ),
        snow_track("s1_snow", 16, 42, 901),
        TextTrackBuilder::new(W, H, "寒江独钓", 114.0, 76.0)
            .font_size(50.0)
            .font_path(FONT_SERIF_CJK)
            .color([34, 36, 36, 238])
            .vertical(true)
            .letter_spacing(12.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 8, 4.0)
            .build("s1_title", "s1_title", 20),
        TextTrackBuilder::new(W, H, "千山鸟飞绝 · 孤舟蓑笠翁", 178.0, 114.0)
            .font_size(20.0)
            .font_path(FONT_SERIF_CJK)
            .color([72, 74, 72, 214])
            .vertical(true)
            .letter_spacing(6.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 20, 2.2)
            .build("s1_sub", "s1_sub", 20),
    ];
    tracks.extend(Track::vermilion_seal_tracks(
        "s1_seal", 22, W, H, 160.0, 408.0, 34.0, "寒", 30,
    ));

    let mut proj = AnimationProject::new("angler_s1", W, H, FPS, SHOT_FRAMES)
        .with_background([238, 234, 224, 255])
        .with_tracks(tracks)
        .with_post_process(winter_ink_post_process(-0.02));
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.11;
    proj
}

fn build_shot2_line_and_stillness(assets: &AnglerAssets) -> AnimationProject {
    // 浮漂在钓线落水处轻轻上下点水
    let bobber = Track {
        id: "s2_bobber".into(),
        name: "s2_bobber".into(),
        z_index: 12,
        oscillate: Some(Oscillate2D {
            ty_amp: 6.5,
            ty_hz: 1.25,
            ..Default::default()
        }),
        content: TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![VectorShape::Circle {
                cx: 855.0,
                cy: 562.0,
                radius: 5.5,
                fill: [188, 54, 42, 235],
                stroke: Some([36, 34, 32, 200]),
                stroke_width: 1.5,
            }],
        },
        ..Default::default()
    };

    let tracks = vec![
        bg_track("s2_river", IMG_RIVER_BG, -42.0, -56.0, -24.0, -32.0, 1.08, 1.15),
        Track::smoke_flow(
            "s2_mist",
            4,
            W,
            H,
            [244, 242, 236, 44],
            [220, 222, 218, 28],
            0.24,
            Some([0.0, 220.0, W as f32, 320.0]),
        ),
        ripple_ring("s2_bob_rip1", 8, 855.0, 564.0, 4.0, 34.0),
        ripple_ring("s2_bob_rip2", 8, 855.0, 564.0, 32.0, 38.0),
        // 近景放大的孤舟静候垂纶
        rocking_skiff_track(
            "s2_skiff",
            10,
            &assets.skiff_r,
            1.16,
            vec![[270.0, 345.0], [295.0, 350.0], [310.0, 346.0]],
        ),
        bobber,
        snow_track("s2_snow", 16, 46, 911),
        TextTrackBuilder::new(W, H, "“一竿霜雪静，江心待鱼来”", W as f32 * 0.5, 658.0)
            .font_path(FONT_SERIF_CJK)
            .font_size(22.0)
            .color([42, 44, 44, 228])
            .align(TextAlign::Center)
            .letter_spacing(3.5)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 8, 1.4)
            .build("s2_sub", "s2_sub", 20),
    ];

    let mut proj = AnimationProject::new("angler_s2", W, H, FPS, SHOT_FRAMES)
        .with_background([238, 234, 224, 255])
        .with_tracks(tracks)
        .with_post_process(winter_ink_post_process(-0.02));
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.11;
    proj
}

fn build_shot3_carp_rises(assets: &AnglerAssets) -> AnimationProject {
    let (cw, ch, ref cpath) = assets.carp_l;
    let carp_rig = Rig2D::swimming_tail_rig(
        cpath.clone(),
        0.0,
        0.0,
        cw as f32,
        ch as f32,
        SHOT_FRAMES,
        false,
        18.0,
        2.5,
        0.0,
    );
    let carp_track = Track {
        id: "s3_carp".into(),
        name: "s3_carp".into(),
        z_index: 12,
        blend_mode: BlendMode::SrcOver,
        exposure: ExposureMode::OnTwos,
        transform: AnimTrack::constant(Transform2D {
            sx: 1.04,
            sy: 1.04,
            pivot_x: cw as f32 * 0.5,
            pivot_y: ch as f32 * 0.5,
            ..Default::default()
        }),
        motion_path: Some(MotionPath {
            points: vec![[930.0, 490.0], [670.0, 395.0], [450.0, 320.0]],
            start_frame: 0.0,
            end_frame: 71.0,
            easing: Easing::EaseInOutCubic,
            auto_orient: false,
            orient_offset_deg: 180.0,
            loop_path: false,
        }),
        content: TrackKind::Rigged {
            canvas_w: W,
            canvas_h: H,
            rig: carp_rig,
        },
        ..Default::default()
    };

    let (mw, mh, ref mpath) = assets.minnow_r;
    let mk_minnow = |id: &str, pts: Vec<[f32; 2]>, phase: f32, sc: f32| Track {
        id: id.into(),
        name: id.into(),
        z_index: 10,
        blend_mode: BlendMode::SrcOver,
        exposure: ExposureMode::OnTwos,
        transform: AnimTrack::constant(Transform2D {
            sx: sc,
            sy: sc,
            pivot_x: mw as f32 * 0.5,
            pivot_y: mh as f32 * 0.5,
            ..Default::default()
        }),
        motion_path: Some(MotionPath {
            points: pts,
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
            rig: Rig2D::swimming_tail_rig(
                mpath.clone(),
                0.0,
                0.0,
                mw as f32,
                mh as f32,
                SHOT_FRAMES,
                true,
                26.0,
                3.4,
                phase,
            ),
        },
        ..Default::default()
    };

    // 自上垂入水中的细墨钓线与轻颤朱红浮漂
    let line_and_hook = Track {
        id: "s3_line".into(),
        name: "s3_line".into(),
        z_index: 14,
        oscillate: Some(Oscillate2D {
            tx_amp: 3.0,
            tx_hz: 0.9,
            ty_amp: 5.0,
            ty_hz: 1.3,
            ..Default::default()
        }),
        content: TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![
                VectorShape::Polyline {
                    points: vec![[435.0, 0.0], [440.0, 180.0], [434.0, 345.0]],
                    width_start: 1.8,
                    width_end: 1.2,
                    color: [52, 54, 52, 180],
                },
                VectorShape::Circle {
                    cx: 434.0,
                    cy: 348.0,
                    radius: 5.0,
                    fill: [192, 56, 44, 225],
                    stroke: None,
                    stroke_width: 0.0,
                },
            ],
        },
        ..Default::default()
    };

    let tracks = vec![
        bg_track("s3_river", IMG_RIVER_BG, -30.0, -20.0, -40.0, -28.0, 1.06, 1.02),
        ripple_ring("s3_rip1", 6, 440.0, 348.0, 8.0, 42.0),
        ripple_ring("s3_rip2", 6, 650.0, 420.0, 24.0, 44.0),
        mk_minnow("s3_m1", vec![[110.0, 455.0], [320.0, 420.0], [560.0, 445.0]], 0.2, 0.85),
        mk_minnow("s3_m2", vec![[165.0, 525.0], [375.0, 495.0], [600.0, 515.0]], 2.1, 0.72),
        // 叙事高光：一抹朱砂红鲤破墨游出，趋近钓线！
        carp_track,
        line_and_hook,
        TextTrackBuilder::new(W, H, "“忽见朱鳞破寒水，涟漪微起动孤竿”", W as f32 * 0.5, 658.0)
            .font_path(FONT_SERIF_CJK)
            .font_size(22.0)
            .color([44, 42, 40, 228])
            .align(TextAlign::Center)
            .letter_spacing(3.5)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 8, 1.4)
            .build("s3_sub", "s3_sub", 20),
    ];

    let mut proj = AnimationProject::new("angler_s3", W, H, FPS, SHOT_FRAMES)
        .with_background([238, 234, 224, 255])
        .with_tracks(tracks)
        .with_post_process(winter_ink_post_process(0.01));
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.11;
    proj
}

fn build_shot4_lantern_dusk() -> AnimationProject {
    let tracks = vec![
        // 暮色渔舟暖灯缓缓推近
        bg_track("s4_dusk_bg", IMG_LANTERN_DUSK, -24.0, -44.0, -18.0, -24.0, 1.02, 1.08),
        // 船头暖黄纸灯笼真实微颤光晕
        Track::point_light(
            "s4_lantern_glow",
            6,
            W,
            H,
            735.0,
            500.0,
            340.0,
            [255, 198, 108, 255],
            0.34,
        ),
        // 江面暖调暮色水波倒影
        Track::water_reflection_tinted(
            "s4_water_refl",
            7,
            W,
            H,
            0.80,
            0.28,
            [218, 208, 192, 255],
            2.6,
            0.06,
        ),
        Track::smoke_flow(
            "s4_mist",
            9,
            W,
            H,
            [236, 228, 214, 42],
            [208, 204, 194, 26],
            0.28,
            Some([360.0, 260.0, 920.0, 320.0]),
        ),
        snow_track("s4_snow", 16, 56, 921),
        TextTrackBuilder::new(W, H, "“暮雪渔灯暖，相逢一笑归”", 960.0, 178.0)
            .font_path(FONT_SERIF_CJK)
            .font_size(24.0)
            .color([46, 42, 38, 232])
            .vertical(true)
            .letter_spacing(8.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 10, 2.2)
            .build("s4_verse", "s4_verse", 20),
    ];

    let mut proj = AnimationProject::new("angler_s4", W, H, FPS, SHOT_FRAMES)
        .with_background([226, 218, 202, 255])
        .with_tracks(tracks)
        .with_post_process(winter_ink_post_process(0.05));
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.11;
    proj
}

fn build_shot5_poetic_finale(assets: &AnglerAssets) -> AnimationProject {
    // 远景水面一抹实时物理毛笔飞白水纹
    let wave_stroke = InkStrokeClip::quadratic_brush_curve(
        10,
        40,
        [240.0, 590.0],
        [520.0, 572.0],
        [820.0, 588.0],
        34,
        10.0,
        "jianhao",
    );
    let mut ink_wave = Track {
        id: "s5_ink_wave".into(),
        name: "s5_ink_wave".into(),
        z_index: 8,
        exposure: ExposureMode::OnTwos,
        transform: AnimTrack::constant(Transform2D {
            opacity: 0.36,
            ..Default::default()
        }),
        content: TrackKind::InkPhysics {
            canvas_w: W,
            canvas_h: H,
            seed: 1190,
            paper_kind: "xuan_semi_sized".into(),
            live_wet_bloom: true,
            bloom_substeps_per_frame: 2,
            advection_px_per_frame: [0.3, 0.0],
            strokes: vec![wave_stroke],
        },
        ..Default::default()
    };
    ink_wave.in_frame = Some(8);

    let mut tracks = vec![
        bg_track("s5_river", IMG_RIVER_BG, -44.0, -32.0, -24.0, -18.0, 1.07, 1.00),
        Track::smoke_flow(
            "s5_mist",
            5,
            W,
            H,
            [244, 242, 236, 46],
            [224, 224, 218, 28],
            0.22,
            Some([0.0, 280.0, W as f32, 280.0]),
        ),
        ink_wave,
        // 孤舟缓缓向烟波远方摇曳离去
        rocking_skiff_track(
            "s5_skiff_depart",
            10,
            &assets.skiff_r,
            0.76,
            vec![[340.0, 415.0], [500.0, 422.0], [660.0, 418.0]],
        ),
        snow_track("s5_snow", 16, 48, 931),
        TextTrackBuilder::new(W, H, "独 钓 寒 江 雪", 410.0, 110.0)
            .font_size(50.0)
            .font_path(FONT_SERIF_CJK)
            .color([34, 36, 36, 240])
            .letter_spacing(12.0)
            .align(TextAlign::Center)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 10, 4.0)
            .build("s5_title", "s5_title", 20),
        TextTrackBuilder::new(W, H, "Solitary Angler · Sumi-e Short Film", 410.0, 178.0)
            .font_size(19.0)
            .font_path(FONT_PLAYFAIR_ITALIC)
            .color([82, 82, 78, 216])
            .letter_spacing(2.2)
            .align(TextAlign::Center)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 22, 1.1)
            .build("s5_en", "s5_en", 20),
    ];
    tracks.extend(Track::vermilion_seal_tracks(
        "s5_seal", 22, W, H, 622.0, 118.0, 38.0, "雪", 28,
    ));

    let mut proj = AnimationProject::new("angler_s5", W, H, FPS, SHOT_FRAMES)
        .with_background([238, 234, 224, 255])
        .with_tracks(tracks)
        .with_post_process(winter_ink_post_process(0.01));
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.11;
    proj
}

fn main() {
    let assets = prepare_angler_assets();
    let s1 = build_shot1_skiff_enters(&assets);
    let s2 = build_shot2_line_and_stillness(&assets);
    let s3 = build_shot3_carp_rises(&assets);
    let s4 = build_shot4_lantern_dusk();
    let s5 = build_shot5_poetic_finale(&assets);

    for p in [&s1, &s2, &s3, &s4, &s5] {
        let diag = audit_project_diagnostics(p);
        println!("[diag] {}: warnings={}", p.title, diag.layout_warnings.len());
        for w in &diag.layout_warnings {
            println!("  WARN: {w}");
        }
    }

    let audio_path = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/intermediate/ink_solitary_angler_15s_foley.wav",
    );
    let cues = vec![
        FoleyCue::new(FoleyKind::BambooWind, 0.0).duration(15.0).gain(0.28),
        FoleyCue::new(FoleyKind::GuqinPluck, 0.35).pitch(0.75).gain(0.54).pan(-0.15),
        FoleyCue::new(FoleyKind::WaterRipple, 1.10).pitch(0.92).gain(0.36).pan(0.20),
        FoleyCue::new(FoleyKind::GuqinPluck, 1.85).pitch(1.00).gain(0.52).pan(0.10),
        FoleyCue::new(FoleyKind::InkSplash, 2.85).gain(0.22),
        FoleyCue::new(FoleyKind::GuqinPluck, 3.30).pitch(1.125).gain(0.50).pan(-0.12),
        FoleyCue::new(FoleyKind::WaterRipple, 4.15).pitch(1.04).gain(0.40).pan(0.25),
        FoleyCue::new(FoleyKind::GuqinPluck, 4.95).pitch(1.333).gain(0.48),
        FoleyCue::new(FoleyKind::InkSplash, 5.85).gain(0.28),
        // 镜头 3 锦鲤破水：节奏灵动上扬
        FoleyCue::new(FoleyKind::WaterRipple, 6.20).pitch(1.18).gain(0.46).pan(-0.20),
        FoleyCue::new(FoleyKind::GuqinPluck, 6.45).pitch(1.50).gain(0.56).pan(0.15),
        FoleyCue::new(FoleyKind::GuqinPluck, 7.25).pitch(1.667).gain(0.52).pan(-0.10),
        FoleyCue::new(FoleyKind::WaterRipple, 7.95).pitch(1.08).gain(0.42).pan(0.18),
        FoleyCue::new(FoleyKind::InkSplash, 8.85).gain(0.24),
        // 镜头 4 暮雪渔灯：玉磬与温暖低音古琴
        FoleyCue::new(FoleyKind::JadeChime, 9.20).pitch(0.75).gain(0.48),
        FoleyCue::new(FoleyKind::GuqinPluck, 9.85).pitch(1.00).gain(0.56).pan(-0.10),
        FoleyCue::new(FoleyKind::GuqinPluck, 10.95).pitch(1.125).gain(0.52).pan(0.12),
        FoleyCue::new(FoleyKind::InkSplash, 11.85).gain(0.22),
        // 镜头 5 独钓寒江雪：悠远余韵收束
        FoleyCue::new(FoleyKind::GuqinPluck, 12.35).pitch(1.50).gain(0.54),
        FoleyCue::new(FoleyKind::GuqinPluck, 13.25).pitch(1.00).gain(0.58).duration(2.2),
        FoleyCue::new(FoleyKind::JadeChime, 13.70).pitch(1.00).gain(0.44).duration(2.0),
    ];
    let audio_clip = render_foley_wav(&cues, 15.2, &audio_path).expect("render foley wav");

    let seq = ShotSequence::new("ink_solitary_angler_15s", W, H, FPS)
        .with_shot(ShotClip::new("s1_skiff_enters", s1).with_transition(TransitionKind::InkWashWipe, 14, [238, 234, 224, 255]))
        .with_shot(ShotClip::new("s2_line_stillness", s2).with_transition(TransitionKind::InkWashWipe, 14, [238, 234, 224, 255]))
        .with_shot(ShotClip::new("s3_carp_rises", s3).with_transition(TransitionKind::InkWashWipe, 14, [238, 234, 224, 255]))
        .with_shot(ShotClip::new("s4_lantern_dusk", s4).with_transition(TransitionKind::InkWashWipe, 14, [230, 224, 210, 255]))
        .with_shot(ShotClip::new("s5_poetic_finale", s5))
        .with_audio(audio_clip);

    let out_mp4 = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output/ink_solitary_angler_15s.mp4",
    );
    let out_qa = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output/ink_solitary_angler_15s_seq_qa.png",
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
    .expect("export ink_solitary_angler_15s.mp4");
    println!(
        "Exported {} ({}x{}, {} frames, {}ms)",
        out_mp4.display(),
        rep.width,
        rep.height,
        rep.total_frames,
        rep.elapsed_ms
    );
}
