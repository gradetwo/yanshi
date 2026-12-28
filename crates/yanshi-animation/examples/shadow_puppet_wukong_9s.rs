//! 陕西驴皮皮影戏 9 秒 3 镜头动态动画（《皮影美猴王 · SHADOW PUPPET MONKEY KING》 1280×720）。
//!
//! 真动态多层皮影戏台动画（拒绝静态图 PPT）：
//! - `CutoutOptions::backlit_translucent(0.24)` 单遍提取透光染色驴皮皮影，暗墨轮廓实黑不透、亮彩皮料透射戏台暖灯
//! - 美猴王绑定 `Rig2D::textured_mesh_sway` 弹性武打身段 + 腾跃弧线 `MotionPath`
//! - 东海青龙绑定 `Rig2D::flowing_ribbon_rig` 4 节行波骨骼 + 24×16 DQS 蛇形游动网格
//! - 戏台油灯 `PointLight` 暖琥珀光晕微颤 + 龙猴交锋 `CelFxKind::CelSparks` 火星迸溅 + `SmokeFlow` 轻烟
//! - 传统戏曲武场打击乐：`FoleyKind::ClapperWood`（檀板起板）+ `FoleyKind::PekingGong`（大锣开场与交锋重击）+ `SwordSlash` + `PipaPluck`

use std::path::PathBuf;
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence,
    extract_clean_cutout_opts, render_foley_wav, AnimTrack, AnimationProject, BlendMode,
    CelFxKind, CelFxParams, CutoutOptions, DropShadow, Easing, ExportFormat, ExportOptions,
    ExposureMode, FoleyCue, FoleyKind, Keyframe, LayerEffects, MotionPath, PaperLockMode, ParticleKind,
    ParticleTrackBuilder, PostProcess, Rig2D, ShotClip, ShotSequence, TextAlign, TextStaggerMode,
    TextTrackBuilder, Track, TrackKind, Transform2D, TransitionKind,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72;

const IMG_STAGE_BG: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_13917729909285179100.jpg";
const IMG_WUKONG_RAW: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_12581376352357648172.jpg";
const IMG_DRAGON_RAW: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_6761788199305901448.jpg";

const FONT_SERIF_CJK: &str = "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc";
const FONT_PLAYFAIR_ITALIC: &str = "/usr/share/fonts/truetype/remy-style-packs/PlayfairDisplay-Italic.ttf";

struct ShadowAssets {
    wukong_r: (u32, u32, String),
    dragon_l: (u32, u32, String),
    dragon_r: (u32, u32, String),
}

fn prepare_shadow_assets() -> ShadowAssets {
    let dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/intermediate/shadow_puppet_layers",
    );
    let _ = std::fs::create_dir_all(&dir);

    let bg = PathBuf::from(IMG_STAGE_BG);
    let wukong_r = extract_clean_cutout_opts(
        IMG_WUKONG_RAW,
        dir.join("wukong_right.png"),
        &CutoutOptions::new()
            .white_threshold(240)
            .clean_enclosed_holes(true)
            .pad_px(18)
            .max_height(390)
            .color_match(&bg, 0.20)
            .backlit_translucent(0.24),
    )
    .expect("extract shadow puppet wukong");

    let dragon_l = extract_clean_cutout_opts(
        IMG_DRAGON_RAW,
        dir.join("dragon_left.png"),
        &CutoutOptions::new()
            .white_threshold(240)
            .clean_enclosed_holes(true)
            .pad_px(22)
            .max_height(350)
            .color_match(&bg, 0.18)
            .backlit_translucent(0.22),
    )
    .expect("extract shadow puppet dragon left");

    let dragon_r = extract_clean_cutout_opts(
        IMG_DRAGON_RAW,
        dir.join("dragon_right.png"),
        &CutoutOptions::new()
            .white_threshold(240)
            .clean_enclosed_holes(true)
            .pad_px(22)
            .max_height(350)
            .flip_horizontal(true)
            .color_match(&bg, 0.18)
            .backlit_translucent(0.22),
    )
    .expect("extract shadow puppet dragon right");

    ShadowAssets {
        wukong_r,
        dragon_l,
        dragon_r,
    }
}

fn shadow_post_process() -> PostProcess {
    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.28;
    pp.vignette_softness = 0.70;
    pp.warmth = 0.08;
    pp.contrast = 1.07;
    pp.saturation = 1.06;
    pp.bloom_strength = 0.14;
    pp.bloom_threshold = 0.74;
    pp.grain_strength = 0.022;
    pp
}

fn stage_bg_track(id: &str, tx0: f32, tx1: f32, s0: f32, s1: f32) -> Track {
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
            file_path: Some(IMG_STAGE_BG.into()),
            rgba_b64: String::new(),
            source_layer_id: None,
        },
        ..Default::default()
    }
}

fn wukong_puppet_track(
    id: &str,
    z_index: i32,
    asset: &(u32, u32, String),
    scale: f32,
    sway_deg: f32,
    breath_px: f32,
    path_points: Vec<[f32; 2]>,
    exposure: ExposureMode,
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
                dx: 4.0,
                dy: 5.0,
                blur_px: 4.0,
                color: [36, 18, 6, 85],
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

#[allow(clippy::too_many_arguments)]
fn dragon_puppet_track(
    id: &str,
    z_index: i32,
    asset: &(u32, u32, String),
    anchor_on_right: bool,
    scale: f32,
    wave_deg: f32,
    hover_px: f32,
    cycles: f32,
    phase: f32,
    path_points: Vec<[f32; 2]>,
    opacity: f32,
) -> Track {
    let (aw, ah, ref fpath) = *asset;
    let rig = Rig2D::flowing_ribbon_rig(
        fpath.clone(),
        0.0,
        0.0,
        aw as f32,
        ah as f32,
        SHOT_FRAMES,
        anchor_on_right,
        wave_deg,
        hover_px,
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
        opacity,
    };
    Track {
        id: id.into(),
        name: id.into(),
        z_index,
        blend_mode: BlendMode::SrcOver,
        exposure: ExposureMode::OnOnes,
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
                dx: 5.0,
                dy: 6.0,
                blur_px: 5.0,
                color: [34, 16, 6, 82],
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

fn ember_dust_track(id: &str, z: i32, seed: u64) -> Track {
    ParticleTrackBuilder::new(W, H)
        .kind(ParticleKind::Bokeh)
        .count(22)
        .color([255, 214, 118, 120])
        .secondary_color([246, 158, 72, 85])
        .size(2.0, 5.0)
        .speed(16.0)
        .drift(20.0, -14.0)
        .seed(seed)
        .build(id, id, z)
}

fn build_shot1_wukong_entry(assets: &ShadowAssets) -> AnimationProject {
    let mut tracks = vec![
        stage_bg_track("s1_stage", -18.0, -44.0, 1.01, 1.04),
        // 幕后油灯暖琥珀背光，照透皮影镂空皮料
        Track::point_light(
            "s1_lamp",
            3,
            W,
            H,
            640.0,
            345.0,
            490.0,
            [255, 214, 128, 255],
            0.24,
        ),
        Track::smoke_flow(
            "s1_incense",
            5,
            W,
            H,
            [250, 216, 148, 34],
            [218, 164, 96, 20],
            0.28,
            Some([0.0, 140.0, W as f32, 420.0]),
        ),
        // 东海青龙自右上幕布蜿蜒盘旋入场（4 节 DQS 行波游动）
        dragon_puppet_track(
            "s1_dragon",
            9,
            &assets.dragon_l,
            false,
            0.94,
            16.0,
            15.0,
            2.3,
            0.5,
            vec![[790.0, 145.0], [680.0, 182.0], [605.0, 152.0]],
            0.96,
        ),
        // 美猴王挥舞金箍棒自左下方腾云跃入戏台中央
        wukong_puppet_track(
            "s1_wukong",
            12,
            &assets.wukong_r,
            0.96,
            12.0,
            14.0,
            vec![[165.0, 290.0], [275.0, 192.0], [350.0, 224.0]],
            ExposureMode::OnTwos,
        ),
        ember_dust_track("s1_embers", 15, 811),
        // 左侧戏台留白区竖排片名（避开上下雕花木框）
        TextTrackBuilder::new(W, H, "皮影美猴王", 92.0, 132.0)
            .font_size(46.0)
            .font_path(FONT_SERIF_CJK)
            .color([42, 18, 8, 238])
            .vertical(true)
            .letter_spacing(10.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 6, 3.5)
            .build("s1_title", "s1_title", 22),
        TextTrackBuilder::new(W, H, "陕西驴皮 · 戏台光影", 148.0, 152.0)
            .font_size(19.0)
            .font_path(FONT_SERIF_CJK)
            .color([82, 36, 16, 215])
            .vertical(true)
            .letter_spacing(5.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 18, 2.0)
            .build("s1_sub", "s1_sub", 22),
    ];
    tracks.extend(Track::vermilion_seal_tracks(
        "s1_seal", 24, W, H, 134.0, 412.0, 32.0, "影", 28,
    ));

    let mut proj = AnimationProject::new("shadow_s1", W, H, FPS, SHOT_FRAMES)
        .with_background([196, 146, 78, 255])
        .with_tracks(tracks)
        .with_post_process(shadow_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.08;
    proj
}

fn build_shot2_dragon_clash(assets: &ShadowAssets) -> AnimationProject {
    let sparks = CelFxParams {
        canvas_w: W,
        canvas_h: H,
        kind: CelFxKind::CelSparks,
        start_frame: 14,
        duration_frames: 48,
        origin_uv: [0.49, 0.48],
        lit_color: [255, 224, 118, 235],
        shade_color: [238, 126, 42, 215],
        outline_color: [48, 20, 8, 210],
        count: 18,
        scale: 1.05,
        seed: 822,
    };

    let slash = CelFxParams {
        canvas_w: W,
        canvas_h: H,
        kind: CelFxKind::SlashArc,
        start_frame: 10,
        duration_frames: 50,
        origin_uv: [0.49, 0.49],
        lit_color: [255, 236, 148, 220],
        shade_color: [245, 162, 54, 190],
        outline_color: [56, 22, 10, 195],
        count: 10,
        scale: 0.78,
        seed: 823,
    };

    let tracks = vec![
        stage_bg_track("s2_stage", -26.0, -56.0, 1.04, 1.10),
        Track::point_light(
            "s2_clash_lamp",
            3,
            W,
            H,
            600.0,
            325.0,
            460.0,
            [255, 204, 108, 255],
            0.30,
        ),
        // 青龙翻腾迎击（大幅度蛇形行波）
        dragon_puppet_track(
            "s2_dragon",
            9,
            &assets.dragon_l,
            false,
            1.06,
            22.0,
            18.0,
            3.0,
            0.2,
            vec![[710.0, 172.0], [610.0, 194.0], [565.0, 168.0]],
            0.98,
        ),
        // 美猴王挥棒猛扑交锋
        wukong_puppet_track(
            "s2_wukong",
            12,
            &assets.wukong_r,
            1.06,
            16.0,
            18.0,
            vec![[155.0, 240.0], [275.0, 186.0], [345.0, 212.0]],
            ExposureMode::OnOnes,
        ),
        // 金箍棒与龙鳞撞击弧光与火星
        Track {
            id: "s2_slash".into(),
            name: "s2_slash".into(),
            z_index: 14,
            blend_mode: BlendMode::Add,
            content: TrackKind::CelFx { params: slash },
            ..Default::default()
        },
        Track {
            id: "s2_sparks".into(),
            name: "s2_sparks".into(),
            z_index: 15,
            blend_mode: BlendMode::SrcOver,
            content: TrackKind::CelFx { params: sparks },
            ..Default::default()
        },
        ember_dust_track("s2_embers", 16, 824),
        TextTrackBuilder::new(W, H, "大闹东海 · 龙猴交锋", 640.0, 118.0)
            .font_size(26.0)
            .font_path(FONT_SERIF_CJK)
            .color([42, 18, 6, 235])
            .align(TextAlign::Center)
            .letter_spacing(6.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 8, 2.0)
            .build("s2_caption", "s2_caption", 22),
    ];

    let mut proj = AnimationProject::new("shadow_s2", W, H, FPS, SHOT_FRAMES)
        .with_background([196, 146, 78, 255])
        .with_tracks(tracks)
        .with_post_process(shadow_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.08;
    proj
}

fn build_shot3_triumph_endcard(assets: &ShadowAssets) -> AnimationProject {
    let mut tracks = vec![
        stage_bg_track("s3_stage", -44.0, -18.0, 1.05, 1.01),
        Track::point_light(
            "s3_lamp",
            3,
            W,
            H,
            510.0,
            320.0,
            500.0,
            [255, 218, 134, 255],
            0.25,
        ),
        Track::smoke_flow(
            "s3_cloud",
            5,
            W,
            H,
            [252, 222, 158, 32],
            [224, 174, 108, 18],
            0.24,
            Some([0.0, 160.0, W as f32, 380.0]),
        ),
        // 败退盘旋的青龙（向右下方潜游退去，给右侧题字留足干净亮幕）
        dragon_puppet_track(
            "s3_dragon_retreat",
            8,
            &assets.dragon_r,
            true,
            0.78,
            18.0,
            14.0,
            2.4,
            1.1,
            vec![[360.0, 325.0], [510.0, 360.0], [645.0, 338.0]],
            0.86,
        ),
        // 美猴王得胜凌空高跃
        wukong_puppet_track(
            "s3_wukong_victory",
            12,
            &assets.wukong_r,
            1.02,
            14.0,
            15.0,
            vec![[115.0, 265.0], [248.0, 152.0], [345.0, 188.0]],
            ExposureMode::OnTwos,
        ),
        ember_dust_track("s3_embers", 15, 831),
        // 右侧亮幕区定版题字（严格位于上下木框之内）
        TextTrackBuilder::new(W, H, "闹 海 降 龙", 965.0, 212.0)
            .font_size(56.0)
            .font_path(FONT_SERIF_CJK)
            .color([42, 18, 8, 240])
            .align(TextAlign::Center)
            .letter_spacing(10.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 8, 3.0)
            .build("s3_title", "s3_title", 22),
        TextTrackBuilder::new(W, H, "Shaanxi Shadow Puppetry", 965.0, 296.0)
            .font_size(24.0)
            .font_path(FONT_PLAYFAIR_ITALIC)
            .color([94, 46, 20, 220])
            .align(TextAlign::Center)
            .letter_spacing(2.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 20, 1.5)
            .build("s3_en", "s3_en", 22),
    ];
    tracks.extend(Track::vermilion_seal_tracks(
        "s3_seal", 24, W, H, 948.0, 356.0, 36.0, "戏", 30,
    ));

    let mut proj = AnimationProject::new("shadow_s3", W, H, FPS, SHOT_FRAMES)
        .with_background([196, 146, 78, 255])
        .with_tracks(tracks)
        .with_post_process(shadow_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.08;
    proj
}

fn build_opera_audio() -> yanshi_animation::AudioClip {
    let wav = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/intermediate/shadow_puppet_wukong_9s.wav",
    );
    let cues = vec![
        // Shot 1: 檀板起板 + 大锣开场 + 急促琵琶入戏
        FoleyCue::new(FoleyKind::ClapperWood, 0.08).gain(0.55),
        FoleyCue::new(FoleyKind::ClapperWood, 0.32).gain(0.62),
        FoleyCue::new(FoleyKind::PekingGong, 0.55).pitch(0.96).gain(0.66),
        FoleyCue::new(FoleyKind::PipaPluck, 1.15).pitch(1.00).gain(0.40),
        FoleyCue::new(FoleyKind::PipaPluck, 1.48).pitch(1.18).gain(0.42),
        FoleyCue::new(FoleyKind::SwordSlash, 1.95).pitch(1.10).gain(0.46),
        FoleyCue::new(FoleyKind::ClapperWood, 2.55).gain(0.58),
        // Shot 2: 龙猴交锋武场急锣密鼓 + 金箍棒破风撞击
        FoleyCue::new(FoleyKind::PekingGong, 3.05).pitch(1.08).gain(0.72),
        FoleyCue::new(FoleyKind::SwordSlash, 3.45).pitch(1.18).gain(0.54),
        FoleyCue::new(FoleyKind::ClapperWood, 3.72).gain(0.60),
        FoleyCue::new(FoleyKind::ImpactBoom, 4.15).pitch(0.95).gain(0.58),
        FoleyCue::new(FoleyKind::PekingGong, 4.22).pitch(1.00).gain(0.70),
        FoleyCue::new(FoleyKind::PipaPluck, 4.78).pitch(1.33).gain(0.44),
        FoleyCue::new(FoleyKind::ClapperWood, 5.25).gain(0.56),
        // Shot 3: 降龙得胜收板大锣 + 琵琶定音
        FoleyCue::new(FoleyKind::SwordSlash, 6.10).pitch(1.04).gain(0.48),
        FoleyCue::new(FoleyKind::PekingGong, 6.45).pitch(0.92).gain(0.72),
        FoleyCue::new(FoleyKind::ClapperWood, 7.20).gain(0.54),
        FoleyCue::new(FoleyKind::PipaPluck, 7.65).pitch(1.12).gain(0.38),
        FoleyCue::new(FoleyKind::JadeChime, 8.15).pitch(1.00).gain(0.28),
    ];
    render_foley_wav(&cues, 9.0, &wav).expect("render opera percussion audio")
}

fn main() {
    let assets = prepare_shadow_assets();
    let s1 = build_shot1_wukong_entry(&assets);
    let s2 = build_shot2_dragon_clash(&assets);
    let s3 = build_shot3_triumph_endcard(&assets);

    for (name, p) in [("s1", &s1), ("s2", &s2), ("s3", &s3)] {
        let diag = audit_project_diagnostics(p);
        if !diag.layout_warnings.is_empty() {
            eprintln!("[shadow_puppet_wukong {name}] diagnostics: {:?}", diag.layout_warnings);
        }
    }

    let audio = build_opera_audio();
    let seq = ShotSequence::new("皮影美猴王 · Shadow Puppet Monkey King", W, H, FPS)
        .with_shot(ShotClip::new("美猴王腾云登场", s1))
        .with_shot(ShotClip::new("大闹东海·龙猴交锋", s2).with_transition(
            TransitionKind::InkWashWipe,
            8,
            [36, 18, 6, 255],
        ))
        .with_shot(ShotClip::new("金箍降龙·戏台定版", s3).with_transition(
            TransitionKind::InkWashWipe,
            10,
            [36, 18, 6, 255],
        ))
        .with_audio(audio);

    let out_dir = PathBuf::from("/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output");
    let _ = std::fs::create_dir_all(&out_dir);
    let out_mp4 = out_dir.join("shadow_puppet_wukong_9s.mp4");
    let out_qa = out_dir.join("shadow_puppet_wukong_9s_seq_qa.png");

    export_qa_sequence_sheet(&seq, &out_qa, 480).expect("export shadow puppet QA sheet");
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
    .expect("export shadow puppet MP4");

    println!("Rendered Shadow Puppet Monkey King: {}", out_mp4.display());
    println!("Rendered QA contact sheet: {}", out_qa.display());
}
