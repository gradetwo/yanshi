//! 盛唐敦煌莫高窟壁画飞天飘带 9 秒 3 镜头动态动画（《敦煌飞天 · DUNHUANG APSARAS》 1280×720）。
//!
//! 真动态多层动画（拒绝静态图 PPT）：
//! - `extract_clean_cutout` 无损分离敦煌飞天与矿物颜料飘带（保留人物肤色、眼白与铁线描细节）
//! - `Rig2D::flowing_ribbon_rig` 4 节行波骨骼 + `24×16` DQS 体积保持网格，驱动飘带“吴带当风”真实翻飞与 8 字御风悬浮
//! - 双飞天交叉弧线 `MotionPath` 凌空翱翔 + 飘落莲瓣 `ParticleKind::Petal` + 飞舞金箔尘埃 `Bokeh` + `SmokeFlow` 洞窟香烟云气
//! - `FoleyKind::PipaPluck` 盛唐琵琶弹挑轮指 + `FoleyKind::JadeChime` 天界玉磬余韵

use std::path::PathBuf;
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence,
    extract_clean_cutout, flip_rgba_horizontal, load_image_rgba, render_foley_wav, AnimTrack,
    AnimationProject, BlendMode, Easing, ExportFormat, ExportOptions, ExposureMode, FoleyCue,
    FoleyKind, Keyframe, MotionPath, PaperLockMode, ParticleKind, ParticleTrackBuilder,
    PostProcess, Rig2D, ShotClip, ShotSequence, TextAlign, TextStaggerMode, TextTrackBuilder,
    Track, TrackKind, Transform2D, TransitionKind,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72;

const IMG_MURAL_BG: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_16244028569533601493.jpg";
const IMG_APSARA_RAW: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_16570618999280850210.jpg";
const IMG_FANTAN_PIPA: &str = "/working_dir/c_ecf0249697babe20/user_uploaded_files/ttl=63d/tool_generated/watermarked_img_7788184821959380442.jpg";

const FONT_SERIF_CJK: &str = "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc";
const FONT_PLAYFAIR_ITALIC: &str = "/usr/share/fonts/truetype/remy-style-packs/PlayfairDisplay-Italic.ttf";

struct DunhuangAssets {
    apsara_r: (u32, u32, String),
    apsara_l: (u32, u32, String),
}

fn prepare_dunhuang_assets() -> DunhuangAssets {
    let dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/intermediate/dunhuang_layers",
    );
    let _ = std::fs::create_dir_all(&dir);

    let bg_path = PathBuf::from(IMG_MURAL_BG);
    let r_path = dir.join("apsara_right.png");
    let apsara_r = extract_clean_cutout(
        IMG_APSARA_RAW,
        &r_path,
        242,
        true,
        18,
        420,
        Some(bg_path.as_path()),
        0.24,
    )
    .expect("extract apsara right cutout");

    // 生成水平镜像飞天（朝左翱翔，用于双飞天对称御风编舞）
    let l_path = dir.join("apsara_left.png");
    let img = load_image_rgba(&apsara_r.2).expect("load apsara_r");
    let mut pix = img.pixels.clone();
    flip_rgba_horizontal(&mut pix, img.width, img.height);
    let png = yanshi_render::png::encode_png(img.width, img.height, &pix).expect("encode flip");
    std::fs::write(&l_path, png).expect("write apsara_left");

    DunhuangAssets {
        apsara_l: (img.width, img.height, l_path.to_string_lossy().into_owned()),
        apsara_r,
    }
}

fn dunhuang_post_process() -> PostProcess {
    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.22;
    pp.vignette_softness = 0.72;
    pp.warmth = 0.05;
    pp.contrast = 1.04;
    pp.saturation = 1.05;
    pp.bloom_strength = 0.10;
    pp.bloom_threshold = 0.78;
    pp.grain_strength = 0.018;
    pp
}

fn mural_bg_track(id: &str, path: &str, tx0: f32, tx1: f32, s0: f32, s1: f32) -> Track {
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

#[allow(clippy::too_many_arguments)]
fn flying_apsara_track(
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
        content: TrackKind::Rigged {
            canvas_w: W,
            canvas_h: H,
            rig,
        },
        ..Default::default()
    }
}

fn celestial_petals_track(id: &str, z: i32, seed: u64) -> Track {
    ParticleTrackBuilder::new(W, H)
        .kind(ParticleKind::Petal)
        .count(28)
        .color([236, 178, 156, 185])
        .secondary_color([246, 214, 146, 165])
        .size(4.0, 9.5)
        .speed(22.0)
        .drift(34.0, 14.0)
        .seed(seed)
        .build(id, id, z)
}

fn gold_dust_track(id: &str, z: i32, seed: u64) -> Track {
    ParticleTrackBuilder::new(W, H)
        .kind(ParticleKind::Bokeh)
        .count(24)
        .color([255, 224, 142, 130])
        .secondary_color([244, 186, 118, 95])
        .size(2.0, 5.5)
        .speed(14.0)
        .drift(18.0, -10.0)
        .seed(seed)
        .build(id, id, z)
}

fn build_shot1_apsaras_soar(assets: &DunhuangAssets) -> AnimationProject {
    let mut tracks = vec![
        mural_bg_track("s1_mural_bg", IMG_MURAL_BG, -10.0, -54.0, 1.03, 1.07),
        // 洞窟轻烟云气
        Track::smoke_flow(
            "s1_incense",
            4,
            W,
            H,
            [244, 224, 188, 42],
            [220, 194, 152, 26],
            0.32,
            Some([0.0, 210.0, W as f32, 340.0]),
        ),
        // 远景伴舞飞天（自右向左轻盈掠过上空，飘带随风翻涌）
        flying_apsara_track(
            "s1_apsara_bg",
            8,
            &assets.apsara_l,
            false,
            0.48,
            15.0,
            12.0,
            2.2,
            1.4,
            vec![[960.0, 165.0], [640.0, 128.0], [310.0, 162.0]],
            0.84,
        ),
        // 前景主飞天（怀抱琵琶，自左向右御风滑翔，四节飘带大幅 S 形行波摆动）
        flying_apsara_track(
            "s1_apsara_hero",
            12,
            &assets.apsara_r,
            true,
            0.82,
            18.0,
            16.0,
            2.4,
            0.0,
            vec![[65.0, 275.0], [345.0, 215.0], [610.0, 245.0]],
            1.0,
        ),
        celestial_petals_track("s1_petals", 15, 701),
        gold_dust_track("s1_gold", 16, 702),
        // 右侧竖排盛唐题字
        TextTrackBuilder::new(W, H, "敦煌飞天", 1158.0, 82.0)
            .font_size(52.0)
            .font_path(FONT_SERIF_CJK)
            .color([58, 34, 24, 238])
            .vertical(true)
            .letter_spacing(12.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 8, 4.0)
            .build("s1_title", "s1_title", 22),
        TextTrackBuilder::new(W, H, "吴带当风 · 伎乐天人", 1094.0, 118.0)
            .font_size(20.0)
            .font_path(FONT_SERIF_CJK)
            .color([94, 58, 40, 218])
            .vertical(true)
            .letter_spacing(6.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 20, 2.2)
            .build("s1_sub", "s1_sub", 22),
    ];
    tracks.extend(Track::vermilion_seal_tracks(
        "s1_seal", 24, W, H, 1076.0, 386.0, 34.0, "唐", 30,
    ));

    let mut proj = AnimationProject::new("dunhuang_s1", W, H, FPS, SHOT_FRAMES)
        .with_background([206, 168, 124, 255])
        .with_tracks(tracks)
        .with_post_process(dunhuang_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.09;
    proj
}

fn build_shot2_fantan_pipa(assets: &DunhuangAssets) -> AnimationProject {
    let tracks = vec![
        // 盛唐反弹琵琶壁画缓推视差底景
        mural_bg_track("s2_fantan_bg", IMG_FANTAN_PIPA, -24.0, -48.0, 1.02, 1.08),
        // 佛光金箔柔晕随琵琶乐韵微颤
        Track::point_light(
            "s2_halo_glow",
            5,
            W,
            H,
            310.0,
            195.0,
            360.0,
            [255, 220, 138, 255],
            0.26,
        ),
        Track::smoke_flow(
            "s2_cloud_mist",
            6,
            W,
            H,
            [248, 228, 192, 36],
            [228, 198, 152, 22],
            0.28,
            Some([360.0, 180.0, 920.0, 420.0]),
        ),
        // 前景右侧伴舞飞天近景凌空掠过，飘带迎风大波浪舒展，与左侧反弹琵琶形成双人动态合奏
        flying_apsara_track(
            "s2_apsara_duet",
            12,
            &assets.apsara_l,
            false,
            0.76,
            20.0,
            18.0,
            2.6,
            0.7,
            vec![[940.0, 265.0], [770.0, 210.0], [610.0, 238.0]],
            0.96,
        ),
        celestial_petals_track("s2_petals", 16, 711),
        gold_dust_track("s2_gold", 17, 712),
        TextTrackBuilder::new(
            W,
            H,
            "“纤云弄巧飘丝带，大漠琵琶天外声”",
            W as f32 * 0.5,
            658.0,
        )
        .font_path(FONT_SERIF_CJK)
        .font_size(22.0)
        .color([62, 36, 24, 232])
        .align(TextAlign::Center)
        .letter_spacing(3.0)
        .screen_space(true)
        .stagger(TextStaggerMode::FadeUp, 8, 1.4)
        .build("s2_sub", "s2_sub", 22),
    ];

    let mut proj = AnimationProject::new("dunhuang_s2", W, H, FPS, SHOT_FRAMES)
        .with_background([206, 168, 124, 255])
        .with_tracks(tracks)
        .with_post_process(dunhuang_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.09;
    proj
}

fn build_shot3_celestial_finale(assets: &DunhuangAssets) -> AnimationProject {
    let mut tracks = vec![
        mural_bg_track("s3_mural_bg", IMG_MURAL_BG, -44.0, -24.0, 1.07, 1.02),
        Track::volumetric_rays("s3_temple_rays", 4, W, H, 640.0, 40.0, 120.0, [255, 224, 152, 72]),
        // 双飞天对称盘旋交错飞舞
        flying_apsara_track(
            "s3_apsara_left",
            10,
            &assets.apsara_r,
            true,
            0.68,
            19.0,
            16.0,
            2.5,
            0.2,
            vec![[40.0, 315.0], [215.0, 268.0], [360.0, 290.0]],
            0.98,
        ),
        flying_apsara_track(
            "s3_apsara_right",
            11,
            &assets.apsara_l,
            false,
            0.68,
            19.0,
            16.0,
            2.5,
            2.8,
            vec![[860.0, 285.0], [720.0, 238.0], [590.0, 272.0]],
            0.98,
        ),
        celestial_petals_track("s3_petals", 15, 721),
        gold_dust_track("s3_gold", 16, 722),
        TextTrackBuilder::new(W, H, "天 乐 飞 仙", 270.0, 336.0)
            .font_size(52.0)
            .font_path(FONT_SERIF_CJK)
            .color([56, 32, 22, 242])
            .letter_spacing(14.0)
            .align(TextAlign::Center)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 8, 4.0)
            .build("s3_title", "s3_title", 22),
        TextTrackBuilder::new(W, H, "Dunhuang Mogao · Celestial Apsaras", 270.0, 408.0)
            .font_size(20.0)
            .font_path(FONT_PLAYFAIR_ITALIC)
            .color([98, 62, 42, 220])
            .letter_spacing(2.2)
            .align(TextAlign::Center)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 20, 1.1)
            .build("s3_en", "s3_en", 22),
    ];
    tracks.extend(Track::vermilion_seal_tracks(
        "s3_seal", 24, W, H, 458.0, 344.0, 38.0, "敦", 28,
    ));

    let mut proj = AnimationProject::new("dunhuang_s3", W, H, FPS, SHOT_FRAMES)
        .with_background([206, 168, 124, 255])
        .with_tracks(tracks)
        .with_post_process(dunhuang_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.09;
    proj
}

fn main() {
    let assets = prepare_dunhuang_assets();
    let s1 = build_shot1_apsaras_soar(&assets);
    let s2 = build_shot2_fantan_pipa(&assets);
    let s3 = build_shot3_celestial_finale(&assets);

    for p in [&s1, &s2, &s3] {
        let diag = audit_project_diagnostics(p);
        println!("[diag] {}: warnings={}", p.title, diag.layout_warnings.len());
        for w in &diag.layout_warnings {
            println!("  WARN: {w}");
        }
    }

    let audio_path = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/intermediate/dunhuang_apsaras_foley.wav",
    );
    let cues = vec![
        FoleyCue::new(FoleyKind::BambooWind, 0.0).duration(9.0).gain(0.22),
        FoleyCue::new(FoleyKind::JadeChime, 0.15).pitch(0.75).gain(0.45),
        FoleyCue::new(FoleyKind::PipaPluck, 0.55).pitch(1.00).gain(0.58).pan(-0.2),
        FoleyCue::new(FoleyKind::PipaPluck, 1.05).pitch(1.125).gain(0.54).pan(0.15),
        FoleyCue::new(FoleyKind::PipaPluck, 1.55).pitch(1.333).gain(0.56).pan(-0.1),
        FoleyCue::new(FoleyKind::PipaPluck, 2.15).pitch(1.50).gain(0.60).pan(0.2),
        FoleyCue::new(FoleyKind::WhooshTransition, 2.85).gain(0.32),
        FoleyCue::new(FoleyKind::PipaPluck, 3.20).pitch(1.50).gain(0.62).pan(-0.25),
        FoleyCue::new(FoleyKind::PipaPluck, 3.55).pitch(1.333).gain(0.55).pan(0.1),
        FoleyCue::new(FoleyKind::PipaPluck, 3.90).pitch(1.125).gain(0.55).pan(0.25),
        FoleyCue::new(FoleyKind::PipaPluck, 4.45).pitch(1.00).gain(0.58).pan(-0.1),
        FoleyCue::new(FoleyKind::JadeChime, 5.10).pitch(1.00).gain(0.48),
        FoleyCue::new(FoleyKind::WhooshTransition, 5.85).gain(0.32),
        FoleyCue::new(FoleyKind::PipaPluck, 6.25).pitch(1.333).gain(0.58).pan(-0.15),
        FoleyCue::new(FoleyKind::PipaPluck, 6.85).pitch(1.50).gain(0.60).pan(0.15),
        FoleyCue::new(FoleyKind::PipaPluck, 7.45).pitch(2.00).gain(0.62),
        FoleyCue::new(FoleyKind::JadeChime, 7.75).pitch(1.00).gain(0.55).duration(2.2),
    ];
    let audio_clip = render_foley_wav(&cues, 9.2, &audio_path).expect("render foley wav");

    let seq = ShotSequence::new("dunhuang_apsaras_9s", W, H, FPS)
        .with_shot(ShotClip::new("s1_apsaras_soar", s1).with_transition(TransitionKind::InkWashWipe, 14, [214, 178, 134, 255]))
        .with_shot(ShotClip::new("s2_fantan_pipa", s2).with_transition(TransitionKind::InkWashWipe, 14, [214, 178, 134, 255]))
        .with_shot(ShotClip::new("s3_celestial_finale", s3))
        .with_audio(audio_clip);

    let out_mp4 = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output/dunhuang_apsaras_9s.mp4",
    );
    let out_qa = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output/dunhuang_apsaras_9s_seq_qa.png",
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
    .expect("export dunhuang_apsaras_9s.mp4");
    println!(
        "Exported {} ({}x{}, {} frames, {}ms)",
        out_mp4.display(),
        rep.width,
        rep.height,
        rep.total_frames,
        rep.elapsed_ms
    );
}
