//! 《雾山火行 · 重彩粗墨武打》（Fog Hill of Five Elements Style）— 100% 纯偃师原生 9 秒三镜头动画。
//!
//! 零外部位图、零第三方生图：
//! - 全部焦墨峭壁、炽金赤霞天空、飞白墨点、重彩火焰流光与粗墨赛璐璐角色部件均由 `NativePaintCanvas` 原生精绘；
//! - 镜头二采用大特写 `Rig2D` 火行武者（粗墨勾线 + 炽烈暖金受光边 + 双层飘扬火焰/墨色 `SkinnedRibbon` + 烈焰长枪），
//!   配合 `CelFxKind::SlashArc`、`YutaponCubes` 3D 翻滚碎石、`CelSparks` 与 2 帧黑白 `TrackKind::ImpactFrame` 冲击闪白！

use std::path::{Path, PathBuf};
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence, render_foley_wav,
    AnimTrack, AnimationProject, AudioClip, BlendMode, BoneAttachmentShape, BoneDef, Camera2D,
    CelFxKind, CelFxParams, Easing, ExportFormat, ExportOptions, FoleyCue, FoleyKind,
    ImpactFrameParams, ImpactFrameStyle, Keyframe, LayerEffects, NativePaintCanvas, ParticleKind,
    ParticleTrackBuilder, PostProcess, Rig2D, ShotClip, ShotSequence, SpringBoneConfig, TextAlign,
    TextTrackBuilder, Track, TrackKind, Transform2D, TransitionKind, VectorShape,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72;
const CJK_FONT: &str = "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc";
const LAT_FONT: &str = "/usr/share/fonts/truetype/remy-style-packs/PlayfairDisplay-Italic.ttf";

fn kf<T: Clone>(frame: f32, value: T, easing: Easing) -> Keyframe<T> {
    Keyframe::new(frame, value, easing)
}

fn build_tf_track(keys: Vec<(f32, Transform2D, Easing)>) -> AnimTrack<Transform2D> {
    let default = keys.first().map(|(_, v, _)| *v).unwrap_or_default();
    let kfs = keys.into_iter().map(|(f, v, e)| Keyframe::new(f, v, e)).collect();
    AnimTrack::from_keyframes(default, kfs)
}

fn build_f32_track(keys: Vec<(f32, f32, Easing)>) -> AnimTrack<f32> {
    let default = keys.first().map(|(_, v, _)| *v).unwrap_or(0.0);
    let kfs = keys.into_iter().map(|(f, v, e)| Keyframe::new(f, v, e)).collect();
    AnimTrack::from_keyframes(default, kfs)
}

struct WushanAssets {
    bg_canyon: PathBuf,
    mid_flame_ink: PathBuf,
    fg_cliffs: PathBuf,
    bg_ember_finale: PathBuf,
    torso: PathBuf,
    skirt: PathBuf,
    head: PathBuf,
    arm: PathBuf,
    leg: PathBuf,
    spear: PathBuf,
}

fn paint_wushan_assets(dir: &Path) -> WushanAssets {
    std::fs::create_dir_all(dir).expect("create wushan dir");
    let bg_canyon = dir.join("wushan_bg_canyon.png");
    let mid_flame_ink = dir.join("wushan_mid_flame_ink.png");
    let fg_cliffs = dir.join("wushan_fg_cliffs.png");
    let bg_ember_finale = dir.join("wushan_bg_ember_finale.png");

    // 1. 炽烈朱砂赤霞重彩峡谷底图（焦墨峭壁 + 矿彩石青/金赭反光 + 灼热火云）
    {
        let mut c = NativePaintCanvas::new(W, H);
        c.fill_vertical_gradient([42, 16, 16, 255], [198, 76, 30, 255])
            // 炽日红轮 + 灼热金红天光
            .paint_radial_glow(920.0, 210.0, 440.0, [255, 162, 54, 170])
            .paint_textured_moon(920.0, 210.0, 108.0, [255, 224, 148], [238, 124, 52], 501)
            // 翻涌炽金火云
            .paint_mist_sea(230.0, 95.0, [255, 146, 54, 118], 502)
            // 第 1 层：远景朱褐峭壁（带金红逆光缘）
            .paint_ink_mountain_ridge(420.0, 235.0, [58, 22, 22], [178, 66, 28], [255, 178, 82], 195.0, 0.88, 503)
            .paint_mist_sea(445.0, 82.0, [246, 118, 42, 138], 504)
            // 第 2 层：中景粗墨玄岩（强烈明暗反差 + 石青冷色矿彩微映）
            .paint_ink_mountain_ridge(530.0, 215.0, [18, 14, 18], [88, 32, 22], [252, 142, 52], 175.0, 0.96, 505)
            // 灼热峡谷地面熔岩反光
            .paint_filled_polygon_gradient(
                &[
                    [0.0, 580.0],
                    [420.0, 566.0],
                    [880.0, 574.0],
                    [1280.0, 562.0],
                    [1280.0, 720.0],
                    [0.0, 720.0],
                ],
                [46, 20, 18, 255],
                [14, 10, 12, 255],
            )
            // 焦墨粗笔地裂与飞溅墨点
            .paint_tapered_calligraphy_stroke(
                &[[40.0, 610.0, 0.3], [380.0, 592.0, 1.0], [740.0, 608.0, 0.7], [1180.0, 590.0, 0.25]],
                [255, 136, 46],
                9.0,
                0.72,
                0.45,
                506,
            )
            .paint_ink_splatter(320.0, 320.0, 220.0, 36, [16, 12, 14], 507)
            .paint_ink_splatter(980.0, 280.0, 240.0, 42, [16, 12, 14], 508)
            .apply_xuan_paper_grain(0.14, 509);
        c.save_png(&bg_canyon).expect("save bg_canyon");
    }

    // 2. 狂草火焰与飞白粗墨旋涡中景（透明底，动态缩放/漂移营造《雾山五行》张力）
    {
        let mut c = NativePaintCanvas::new(W, H);
        // 两条狂野粗墨干笔扫过画面
        c.paint_tapered_calligraphy_stroke(
            &[[60.0, 540.0, 0.2], [320.0, 380.0, 1.0], [680.0, 240.0, 0.9], [1080.0, 140.0, 0.12]],
            [14, 10, 12],
            38.0,
            0.88,
            0.52,
            601,
        )
        .paint_flame_ribbon(
            &[[110.0, 560.0, 0.2], [390.0, 400.0, 0.95], [720.0, 270.0, 0.85], [1040.0, 165.0, 0.1]],
            [196, 36, 18],
            [255, 134, 34],
            [255, 242, 178],
            26.0,
            602,
        )
        .paint_ink_splatter(620.0, 310.0, 260.0, 64, [16, 12, 14], 603)
        .paint_ink_splatter(620.0, 310.0, 220.0, 42, [255, 148, 42], 604);
        c.save_png(&mid_flame_ink).expect("save mid_flame_ink");
    }

    // 3. 前景极暗焦墨陡岩与枯松剪影（强逆光电影框景）
    {
        let mut c = NativePaintCanvas::new(W, H);
        c.paint_filled_polygon_gradient(
            &[[-20.0, 730.0], [-20.0, 560.0], [120.0, 595.0], [260.0, 665.0], [340.0, 730.0]],
            [18, 12, 14, 255],
            [8, 6, 8, 255],
        )
        .paint_filled_polygon_gradient(
            &[[950.0, 730.0], [1080.0, 645.0], [1190.0, 540.0], [1300.0, 520.0], [1300.0, 730.0]],
            [20, 12, 14, 255],
            [8, 6, 8, 255],
        )

        .paint_tapered_calligraphy_stroke(&[[1188.0, 542.0, 0.4], [1080.0, 646.0, 0.85]], [255, 146, 52], 4.5, 0.85, 0.1, 703)
        .blur(1.4);
        c.save_png(&fg_cliffs).expect("save fg_cliffs");
    }

    // 4. 镜头三余烬深墨定版背景（黑金重彩）
    {
        let mut c = NativePaintCanvas::new(W, H);
        c.fill_vertical_gradient([14, 10, 14, 255], [76, 26, 18, 255])
            .paint_radial_glow(640.0, 310.0, 440.0, [255, 116, 36, 125])
            .paint_ink_mountain_ridge(475.0, 210.0, [18, 12, 14], [92, 32, 20], [255, 152, 56], 185.0, 0.94, 801)
            .paint_mist_sea(520.0, 75.0, [242, 98, 34, 105], 802)
            .paint_ink_splatter(640.0, 340.0, 360.0, 58, [12, 8, 10], 803)
            .apply_xuan_paper_grain(0.13, 804);
        c.save_png(&bg_ember_finale).expect("save bg_ember_finale");
    }

    // 5. 《雾山五行》风格粗墨重彩武者精绘分件（粗黑墨线 + 朱砂战甲 + 炽金受光边）
    let ink = [10, 8, 10];
    let rim = [255, 198, 92];

    let torso = dir.join("wushan_torso.png");
    {
        let mut c = NativePaintCanvas::new(200, 160);
        // 墨黑玄甲 + 朱红内衬
        c.paint_filled_polygon_gradient(
            &[[20.0, 34.0], [164.0, 24.0], [182.0, 74.0], [174.0, 126.0], [22.0, 122.0]],
            [52, 28, 28, 255],
            [18, 12, 16, 255],
        )
        // 朱砂战袍交领 + 鎏金护肩
        .paint_filled_polygon_gradient(
            &[[168.0, 48.0], [172.0, 104.0], [92.0, 92.0], [116.0, 52.0]],
            [222, 54, 34, 255],
            [132, 22, 18, 255],
        )
        // 炽金宽腰甲
        .paint_filled_polygon_gradient(
            &[[18.0, 32.0], [52.0, 30.0], [52.0, 126.0], [18.0, 124.0]],
            [246, 178, 66, 255],
            [148, 72, 22, 255],
        )
        // 强烈火光金边 + 粗重狂草墨线
        .paint_tapered_calligraphy_stroke(&[[24.0, 32.0, 0.5], [164.0, 24.0, 1.0]], rim, 7.0, 0.92, 0.12, 91)
        .paint_tapered_calligraphy_stroke(&[[58.0, 52.0, 0.3], [118.0, 68.0, 1.0], [166.0, 54.0, 0.2]], ink, 6.8, 0.95, 0.25, 92)
        .paint_tapered_calligraphy_stroke(
            &[[20.0, 34.0, 0.8], [164.0, 24.0, 1.0], [178.0, 124.0, 0.95], [22.0, 122.0, 0.85], [20.0, 34.0, 0.8]],
            ink,
            7.2,
            0.96,
            0.18,
            93,
        );
        c.save_png(&torso).expect("save torso");
    }

    let skirt = dir.join("wushan_skirt.png");
    {
        let mut c = NativePaintCanvas::new(190, 160);
        c.paint_filled_polygon_gradient(
            &[[14.0, 36.0], [168.0, 14.0], [182.0, 84.0], [156.0, 142.0], [14.0, 118.0]],
            [184, 42, 28, 255],
            [32, 12, 14, 255],
        )
        .paint_tapered_calligraphy_stroke(&[[162.0, 18.0, 0.5], [176.0, 84.0, 1.0], [152.0, 138.0, 0.5]], rim, 7.5, 0.9, 0.15, 94)
        .paint_tapered_calligraphy_stroke(&[[26.0, 62.0, 0.25], [108.0, 48.0, 1.0], [164.0, 42.0, 0.2]], ink, 6.5, 0.94, 0.3, 95)
        .paint_tapered_calligraphy_stroke(
            &[[14.0, 36.0, 0.7], [168.0, 14.0, 1.0], [182.0, 84.0, 1.0], [156.0, 142.0, 0.9], [14.0, 118.0, 0.7]],
            ink,
            6.8,
            0.96,
            0.2,
            96,
        );
        c.save_png(&skirt).expect("save skirt");
    }

    let head = dir.join("wushan_head.png");
    {
        let mut c = NativePaintCanvas::new(150, 150);
        c.paint_filled_polygon_gradient(
            &[[18.0, 56.0], [46.0, 44.0], [98.0, 42.0], [116.0, 72.0], [102.0, 108.0], [68.0, 114.0], [42.0, 104.0], [22.0, 88.0]],
            [218, 158, 118, 255],
            [134, 74, 54, 255],
        )
        // 狂放散乱黑发 + 火红额纹 + 凌厉金瞳
        .paint_filled_polygon_gradient(
            &[[22.0, 42.0], [96.0, 24.0], [128.0, 48.0], [118.0, 92.0], [88.0, 66.0], [46.0, 62.0], [16.0, 52.0]],
            [24, 18, 22, 255],
            [8, 6, 10, 255],
        )
        .paint_filled_polygon_gradient(
            &[[74.0, 36.0], [90.0, 36.0], [94.0, 104.0], [78.0, 104.0]],
            [232, 46, 28, 255],
            [146, 18, 16, 255],
        )
        .paint_tapered_calligraphy_stroke(&[[70.0, 84.0, 0.35], [78.0, 104.0, 1.0]], ink, 5.8, 0.98, 0.1, 97)
        .paint_radial_glow(64.0, 94.0, 5.0, [255, 206, 82, 240])
        .paint_tapered_calligraphy_stroke(&[[58.0, 84.0, 0.45], [64.0, 98.0, 1.0]], ink, 6.0, 0.98, 0.08, 98)
        .paint_tapered_calligraphy_stroke(&[[96.0, 26.0, 0.5], [126.0, 48.0, 0.9]], rim, 4.5, 0.9, 0.1, 99)
        .paint_tapered_calligraphy_stroke(&[[92.0, 42.0, 0.6], [116.0, 72.0, 0.9], [102.0, 108.0, 0.95], [68.0, 114.0, 0.85]], ink, 5.5, 0.95, 0.15, 100);
        c.save_png(&head).expect("save head");
    }

    let arm = dir.join("wushan_arm.png");
    {
        let mut c = NativePaintCanvas::new(150, 115);
        c.paint_filled_polygon_gradient(
            &[[12.0, 32.0], [122.0, 28.0], [126.0, 74.0], [74.0, 98.0], [16.0, 78.0]],
            [58, 28, 26, 255],
            [18, 12, 14, 255],
        )
        .paint_filled_polygon_gradient(
            &[[104.0, 28.0], [124.0, 28.0], [126.0, 74.0], [106.0, 76.0]],
            [244, 174, 62, 255],
            [148, 72, 22, 255],
        )
        .paint_tapered_calligraphy_stroke(&[[14.0, 32.0, 0.5], [122.0, 28.0, 0.95]], rim, 5.0, 0.88, 0.12, 101)
        .paint_tapered_calligraphy_stroke(
            &[[12.0, 32.0, 0.7], [122.0, 28.0, 1.0], [126.0, 74.0, 0.95], [74.0, 98.0, 0.9], [16.0, 78.0, 0.75]],
            ink,
            6.2,
            0.96,
            0.2,
            102,
        );
        c.save_png(&arm).expect("save arm");
    }

    let leg = dir.join("wushan_leg.png");
    {
        let mut c = NativePaintCanvas::new(150, 88);
        c.paint_filled_polygon_gradient(
            &[[10.0, 18.0], [126.0, 22.0], [140.0, 64.0], [116.0, 68.0], [10.0, 62.0]],
            [38, 22, 24, 255],
            [14, 10, 12, 255],
        )
        .paint_tapered_calligraphy_stroke(&[[82.0, 22.0, 0.7], [82.0, 66.0, 0.7]], rim, 6.0, 0.9, 0.1, 103)
        .paint_tapered_calligraphy_stroke(
            &[[10.0, 18.0, 0.8], [126.0, 22.0, 1.0], [140.0, 64.0, 1.0], [116.0, 68.0, 0.9], [10.0, 62.0, 0.8]],
            ink,
            6.0,
            0.96,
            0.18,
            104,
        );
        c.save_png(&leg).expect("save leg");
    }

    // 烈焰火浣长枪（420x100，黑铁枪杆 + 炽红火缨 + 焚天金焰枪刃）
    let spear = dir.join("wushan_spear.png");
    {
        let mut c = NativePaintCanvas::new(420, 100);
        c.paint_radial_glow(315.0, 50.0, 105.0, [255, 134, 34, 145])
            // 粗墨黑铁枪杆
            .paint_filled_polygon_gradient(
                &[[10.0, 44.0], [278.0, 44.0], [278.0, 56.0], [10.0, 56.0]],
                [42, 34, 34, 255],
                [14, 10, 12, 255],
            )
            // 烈焰枪缨
            .paint_flame_ribbon(
                &[[268.0, 50.0, 0.9], [236.0, 74.0, 0.75], [198.0, 82.0, 0.18]],
                [214, 34, 20],
                [255, 132, 30],
                [255, 240, 168],
                22.0,
                105,
            )
            // 鎏金枪喉 + 白炽金焰枪刃
            .paint_filled_polygon_gradient(
                &[[266.0, 32.0], [286.0, 38.0], [286.0, 62.0], [266.0, 68.0]],
                [255, 212, 108, 255],
                [172, 84, 22, 255],
            )
            .paint_filled_polygon_gradient(
                &[[282.0, 34.0], [368.0, 40.0], [414.0, 50.0], [368.0, 60.0], [282.0, 66.0]],
                [255, 252, 222, 255],
                [255, 138, 36, 255],
            )
            .paint_tapered_calligraphy_stroke(
                &[[282.0, 34.0, 0.7], [414.0, 50.0, 0.95], [282.0, 66.0, 0.7]],
                ink,
                4.0,
                0.92,
                0.1,
                106,
            );
        c.save_png(&spear).expect("save spear");
    }

    WushanAssets {
        bg_canyon,
        mid_flame_ink,
        fg_cliffs,
        bg_ember_finale,
        torso,
        skirt,
        head,
        arm,
        leg,
        spear,
    }
}

fn build_fire_warrior_rig(a: &WushanAssets) -> Rig2D {
    let ink = [10, 8, 10, 255];
    let flame_red = [226, 48, 26, 255];
    let cloak_dark = [28, 14, 16, 242];

    let root_x = build_f32_track(vec![
        (0.0, -40.0, Easing::EaseInOutCubic),
        (16.0, -86.0, Easing::EaseInOutCubic),
        (27.0, 175.0, Easing::EaseOutCubic),
        (46.0, 245.0, Easing::EaseInOutCubic),
        (62.0, 268.0, Easing::EaseOutCubic),
        (71.0, 272.0, Easing::Linear),
    ]);
    let root_y = build_f32_track(vec![
        (0.0, 14.0, Easing::EaseInOutCubic),
        (16.0, 44.0, Easing::EaseInOutCubic),
        (27.0, -32.0, Easing::EaseOutCubic),
        (44.0, 18.0, Easing::EaseInOutCubic),
        (60.0, 6.0, Easing::EaseOutCubic),
    ]);

    let pelvis = BoneDef::new(
        "pelvis",
        None,
        460.0,
        452.0,
        28.0,
        build_f32_track(vec![
            (0.0, -86.0, Easing::EaseInOutCubic),
            (16.0, -68.0, Easing::EaseInOutCubic),
            (27.0, -56.0, Easing::EaseOutCubic),
            (46.0, -78.0, Easing::EaseInOutCubic),
            (62.0, -86.0, Easing::EaseOutCubic),
        ]),
    )
    .with_offset_x(root_x)
    .with_offset_y(root_y);

    let torso = BoneDef::new(
        "torso",
        Some("pelvis"),
        28.0,
        0.0,
        106.0,
        build_f32_track(vec![
            (0.0, 12.0, Easing::EaseInOutCubic),
            (16.0, 26.0, Easing::EaseInOutCubic),
            (27.0, 32.0, Easing::EaseOutCubic),
            (46.0, -8.0, Easing::EaseInOutCubic),
            (62.0, 6.0, Easing::EaseOutCubic),
        ]),
    );

    let head = BoneDef::new(
        "head",
        Some("torso"),
        106.0,
        0.0,
        48.0,
        build_f32_track(vec![
            (0.0, -10.0, Easing::EaseInOutCubic),
            (16.0, -22.0, Easing::EaseInOutCubic),
            (27.0, -24.0, Easing::EaseOutCubic),
            (46.0, 6.0, Easing::EaseInOutCubic),
            (62.0, -6.0, Easing::EaseOutCubic),
        ]),
    );

    let hb1 = BoneDef::new("hb1", Some("head"), 24.0, -18.0, 60.0, AnimTrack::constant(-155.0))
        .with_spring(SpringBoneConfig::soft_sway(26.0, 2.8, 71));
    let hb2 = BoneDef::new("hb2", Some("hb1"), 60.0, 0.0, 72.0, AnimTrack::constant(-14.0))
        .with_spring(SpringBoneConfig::soft_sway(34.0, 3.3, 72));

    let cloak1 = BoneDef::new("cloak1", Some("torso"), 90.0, -18.0, 82.0, AnimTrack::constant(-138.0))
        .with_spring(SpringBoneConfig::soft_sway(22.0, 2.0, 73));
    let cloak2 = BoneDef::new("cloak2", Some("cloak1"), 82.0, 0.0, 92.0, AnimTrack::constant(-10.0))
        .with_spring(SpringBoneConfig::soft_sway(28.0, 2.5, 74));

    let skirt = BoneDef::new(
        "skirt",
        Some("pelvis"),
        0.0,
        0.0,
        92.0,
        build_f32_track(vec![
            (0.0, 178.0, Easing::EaseInOutCubic),
            (16.0, 198.0, Easing::EaseInOutCubic),
            (27.0, 224.0, Easing::EaseOutCubic),
            (46.0, 172.0, Easing::EaseInOutCubic),
            (62.0, 184.0, Easing::EaseOutCubic),
        ]),
    )
    .with_spring(SpringBoneConfig::soft_sway(16.0, 2.2, 75));

    let thigh_l = BoneDef::new(
        "thigh_l",
        Some("pelvis"),
        -6.0,
        -10.0,
        74.0,
        build_f32_track(vec![
            (0.0, 214.0, Easing::EaseInOutCubic),
            (16.0, 232.0, Easing::EaseInOutCubic),
            (27.0, 242.0, Easing::EaseOutCubic),
            (46.0, 208.0, Easing::EaseInOutCubic),
            (62.0, 216.0, Easing::EaseOutCubic),
        ]),
    );
    let shin_l = BoneDef::new(
        "shin_l",
        Some("thigh_l"),
        74.0,
        0.0,
        72.0,
        build_f32_track(vec![
            (0.0, -28.0, Easing::EaseInOutCubic),
            (16.0, -50.0, Easing::EaseInOutCubic),
            (27.0, -20.0, Easing::EaseOutCubic),
            (46.0, -24.0, Easing::EaseInOutCubic),
            (62.0, -26.0, Easing::EaseOutCubic),
        ]),
    );
    let thigh_r = BoneDef::new(
        "thigh_r",
        Some("pelvis"),
        -6.0,
        10.0,
        74.0,
        build_f32_track(vec![
            (0.0, 144.0, Easing::EaseInOutCubic),
            (16.0, 126.0, Easing::EaseInOutCubic),
            (27.0, 114.0, Easing::EaseOutCubic),
            (46.0, 140.0, Easing::EaseInOutCubic),
            (62.0, 146.0, Easing::EaseOutCubic),
        ]),
    );
    let shin_r = BoneDef::new(
        "shin_r",
        Some("thigh_r"),
        74.0,
        0.0,
        72.0,
        build_f32_track(vec![
            (0.0, 34.0, Easing::EaseInOutCubic),
            (16.0, 52.0, Easing::EaseInOutCubic),
            (27.0, 58.0, Easing::EaseOutCubic),
            (46.0, 34.0, Easing::EaseInOutCubic),
            (62.0, 30.0, Easing::EaseOutCubic),
        ]),
    );

    let uarm_l = BoneDef::new(
        "uarm_l",
        Some("torso"),
        88.0,
        -12.0,
        56.0,
        build_f32_track(vec![
            (0.0, -142.0, Easing::EaseInOutCubic),
            (16.0, -118.0, Easing::EaseInOutCubic),
            (27.0, -172.0, Easing::EaseOutCubic),
            (46.0, -135.0, Easing::EaseInOutCubic),
            (62.0, -150.0, Easing::EaseOutCubic),
        ]),
    );
    let farm_l = BoneDef::new(
        "farm_l",
        Some("uarm_l"),
        56.0,
        0.0,
        54.0,
        build_f32_track(vec![
            (0.0, -28.0, Easing::EaseInOutCubic),
            (16.0, -48.0, Easing::EaseInOutCubic),
            (27.0, -18.0, Easing::EaseOutCubic),
            (46.0, -34.0, Easing::EaseInOutCubic),
            (62.0, -22.0, Easing::EaseOutCubic),
        ]),
    );

    let uarm_r = BoneDef::new(
        "uarm_r",
        Some("torso"),
        88.0,
        12.0,
        58.0,
        build_f32_track(vec![
            (0.0, 122.0, Easing::EaseInOutCubic),
            (16.0, 174.0, Easing::EaseInOutCubic),
            (27.0, 26.0, Easing::EaseOutCubic),
            (44.0, -34.0, Easing::EaseInOutCubic),
            (54.0, 62.0, Easing::EaseOutCubic),
            (71.0, 68.0, Easing::EaseOutCubic),
        ]),
    );
    let farm_r = BoneDef::new(
        "farm_r",
        Some("uarm_r"),
        58.0,
        0.0,
        56.0,
        build_f32_track(vec![
            (0.0, -30.0, Easing::EaseInOutCubic),
            (16.0, -58.0, Easing::EaseInOutCubic),
            (27.0, 12.0, Easing::EaseOutCubic),
            (44.0, -20.0, Easing::EaseInOutCubic),
            (54.0, 16.0, Easing::EaseOutCubic),
            (71.0, 12.0, Easing::EaseOutCubic),
        ]),
    );
    let spear = BoneDef::new(
        "spear",
        Some("farm_r"),
        56.0,
        0.0,
        215.0,
        build_f32_track(vec![
            (0.0, -14.0, Easing::EaseInOutCubic),
            (16.0, -40.0, Easing::EaseInOutCubic),
            (27.0, 8.0, Easing::EaseOutCubic),
            (44.0, 24.0, Easing::EaseInOutCubic),
            (54.0, 6.0, Easing::EaseOutCubic),
            (71.0, 8.0, Easing::EaseOutCubic),
        ]),
    );

    let sprite = |path: &Path, w: u32, h: u32, sx: f32, sy: f32, ax: f32, ay: f32| {
        BoneAttachmentShape::Sprite {
            file_path: Some(path.to_string_lossy().into_owned()),
            rgba_b64: None,
            width: w,
            height: h,
            offset_x: 0.0,
            offset_y: 0.0,
            scale_x: sx,
            scale_y: sy,
            anchor_x: ax,
            anchor_y: ay,
            rot_offset_deg: 0.0,
        }
    };

    Rig2D::new()
        .with_bone(pelvis)
        .with_bone(torso)
        .with_bone(head)
        .with_bone(hb1)
        .with_bone(hb2)
        .with_bone(cloak1)
        .with_bone(cloak2)
        .with_bone(skirt)
        .with_bone(thigh_l)
        .with_bone(shin_l)
        .with_bone(thigh_r)
        .with_bone(shin_r)
        .with_bone(uarm_l)
        .with_bone(farm_l)
        .with_bone(uarm_r)
        .with_bone(farm_r)
        .with_bone(spear)
        .with_attachment(
            "cloak1",
            1,
            BoneAttachmentShape::SkinnedRibbon {
                bone_ids: vec!["cloak1".into(), "cloak2".into()],
                width_start: 56.0,
                width_end: 26.0,
                color: cloak_dark,
                stroke: Some([255, 134, 42, 220]),
                stroke_width: 2.4,
            },
        )
        .with_attachment("uarm_l", 2, sprite(&a.arm, 150, 115, 0.50, 0.52, 0.14, 0.46))
        .with_attachment("farm_l", 3, sprite(&a.arm, 150, 115, 0.52, 0.54, 0.14, 0.46))
        .with_attachment(
            "hb1",
            4,
            BoneAttachmentShape::SkinnedRibbon {
                bone_ids: vec!["hb1".into(), "hb2".into()],
                width_start: 14.0,
                width_end: 4.0,
                color: flame_red,
                stroke: Some(ink),
                stroke_width: 1.8,
            },
        )
        .with_attachment("thigh_l", 6, sprite(&a.leg, 150, 88, 0.62, 0.72, 0.10, 0.48))
        .with_attachment("shin_l", 7, sprite(&a.leg, 150, 88, 0.62, 0.72, 0.10, 0.48))
        .with_attachment("skirt", 8, sprite(&a.skirt, 190, 160, 0.68, 0.70, 0.12, 0.50))
        .with_attachment("thigh_r", 9, sprite(&a.leg, 150, 88, 0.64, 0.74, 0.10, 0.48))
        .with_attachment("shin_r", 10, sprite(&a.leg, 150, 88, 0.64, 0.74, 0.10, 0.48))
        .with_attachment("torso", 12, sprite(&a.torso, 200, 160, 0.72, 0.74, 0.14, 0.50))
        .with_attachment("head", 15, sprite(&a.head, 150, 150, 0.62, 0.62, 0.22, 0.52))
        .with_attachment("spear", 20, sprite(&a.spear, 420, 100, 0.78, 0.78, 0.42, 0.50))
        .with_attachment("uarm_r", 22, sprite(&a.arm, 150, 115, 0.52, 0.54, 0.14, 0.46))
        .with_attachment("farm_r", 23, sprite(&a.arm, 150, 115, 0.54, 0.56, 0.14, 0.46))
}

fn bitmap_track(id: &str, z: i32, path: &Path, parallax: f32, tf: AnimTrack<Transform2D>) -> Track {
    Track {
        id: id.into(),
        name: id.into(),
        z_index: z,
        parallax_factor: parallax,
        transform: tf,
        content: TrackKind::BitmapRgba {
            width: W,
            height: H,
            rgba_b64: String::new(),
            file_path: Some(path.to_string_lossy().into_owned()),
            source_layer_id: None,
        },
        ..Default::default()
    }
}

fn make_seal_track(id: &str, z: i32, cx: f32, cy: f32, ch: &str) -> Vec<Track> {
    let box_t = Track {
        id: format!("{id}_box"),
        name: format!("{id}_box"),
        z_index: z,
        screen_space: true,
        content: TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![VectorShape::Polygon {
                points: vec![[cx - 22.0, cy - 22.0], [cx + 22.0, cy - 22.0], [cx + 22.0, cy + 22.0], [cx - 22.0, cy + 22.0]],
                fill: [188, 34, 24, 240],
                stroke: Some([255, 206, 116, 220]),
                stroke_width: 2.2,
            }],
        },
        ..Default::default()
    };
    let mut txt_t = TextTrackBuilder::new(W, H, ch, cx, cy - 14.0)
        .font_path(CJK_FONT)
        .font_size(28.0)
        .color([255, 244, 222, 255])
        .align(TextAlign::Center)
        .build(format!("{id}_txt"), format!("{id}_txt"), z + 1);
    txt_t.screen_space = true;
    vec![box_t, txt_t]
}

fn build_shot1_intro(a: &WushanAssets) -> AnimationProject {
    let mut p = AnimationProject::new("wushan_shot1", W, H, FPS, SHOT_FRAMES);
    p.camera = Camera2D {
        x: AnimTrack::from_keyframes(640.0, vec![kf(0.0, 616.0, Easing::EaseInOutCubic), kf(71.0, 664.0, Easing::EaseInOutCubic)]),
        y: AnimTrack::constant(360.0),
        zoom: AnimTrack::from_keyframes(1.02, vec![kf(0.0, 1.02, Easing::EaseInOutCubic), kf(71.0, 1.12, Easing::EaseInOutCubic)]),
        rotation_deg: AnimTrack::constant(0.0),
        focus_depth: AnimTrack::constant(0.0),
        dof_strength: AnimTrack::constant(0.0),
    };
    p.post_process = PostProcess {
        vignette_strength: 0.28,
        contrast: 1.12,
        warmth: 0.14,
        ..Default::default()
    };

    p.tracks.push(bitmap_track("bg_canyon", 0, &a.bg_canyon, 0.35, AnimTrack::constant(Transform2D::default())));
    p.tracks.push(Track::volumetric_rays("fire_rays", 8, W, H, 920.0, 180.0, 138.0, [255, 178, 72, 86]));
    p.tracks.push(bitmap_track(
        "mid_flame_ink",
        15,
        &a.mid_flame_ink,
        0.75,
        build_tf_track(vec![
            (0.0, Transform2D { tx: -60.0, ty: 30.0, sx: 0.92, sy: 0.92, opacity: 0.15, ..Default::default() }, Easing::EaseOutCubic),
            (28.0, Transform2D { tx: 0.0, ty: 0.0, sx: 1.02, sy: 1.02, opacity: 0.96, ..Default::default() }, Easing::EaseInOutCubic),
            (71.0, Transform2D { tx: 48.0, ty: -18.0, sx: 1.08, sy: 1.08, opacity: 0.85, ..Default::default() }, Easing::Linear),
        ]),
    ));
    p.tracks.push(
        ParticleTrackBuilder::new(W, H)
            .kind(ParticleKind::Sparkle)
            .count(46)
            .color([255, 186, 68, 220])
            .secondary_color([236, 64, 28, 195])
            .size(3.0, 8.5)
            .speed(58.0)
            .drift(92.0, -48.0)
            .seed(901)
            .build("embers_1", "embers_1", 26),
    );
    p.tracks.push(bitmap_track("fg_cliffs", 36, &a.fg_cliffs, 1.3, AnimTrack::constant(Transform2D::default())));

    let mut title = TextTrackBuilder::new(W, H, "雾山火行", 178.0, 88.0)
        .font_path(CJK_FONT)
        .font_size(72.0)
        .color([255, 240, 206, 255])
        .stroke([18, 10, 10, 245], 4.5)
        .align(TextAlign::Center)
        .vertical(true)
        .letter_spacing(10.0)
        .build("title_wushan", "title_wushan", 50);
    title.screen_space = true;
    title.transform = build_tf_track(vec![
        (0.0, Transform2D { opacity: 0.0, ty: 24.0, ..Default::default() }, Easing::EaseOutCubic),
        (16.0, Transform2D { opacity: 1.0, ty: 0.0, ..Default::default() }, Easing::EaseOutCubic),
        (60.0, Transform2D { opacity: 1.0, ..Default::default() }, Easing::EaseInCubic),
        (71.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::Linear),
    ]);
    p.tracks.push(title);
    for mut t in make_seal_track("seal_huo", 52, 178.0, 492.0, "火") {
        t.transform = build_tf_track(vec![
            (0.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::EaseOutCubic),
            (18.0, Transform2D { opacity: 1.0, ..Default::default() }, Easing::EaseOutCubic),
            (60.0, Transform2D { opacity: 1.0, ..Default::default() }, Easing::EaseInCubic),
            (71.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::Linear),
        ]);
        p.tracks.push(t);
    }
    p
}

fn build_shot2_sakuga(a: &WushanAssets) -> AnimationProject {
    let mut p = AnimationProject::new("wushan_shot2", W, H, FPS, SHOT_FRAMES);
    p.camera = Camera2D {
        x: AnimTrack::from_keyframes(
            580.0,
            vec![
                kf(0.0, 580.0, Easing::EaseInOutCubic),
                kf(16.0, 558.0, Easing::EaseInOutCubic),
                kf(27.0, 682.0, Easing::EaseOutCubic),
                kf(48.0, 718.0, Easing::EaseOutCubic),
                kf(71.0, 725.0, Easing::Linear),
            ],
        ),
        y: AnimTrack::from_keyframes(
            384.0,
            vec![
                kf(0.0, 384.0, Easing::EaseInOutCubic),
                kf(27.0, 344.0, Easing::EaseOutCubic),
                kf(50.0, 372.0, Easing::EaseOutCubic),
            ],
        ),
        zoom: AnimTrack::from_keyframes(
            1.14,
            vec![
                kf(0.0, 1.14, Easing::EaseInOutCubic),
                kf(27.0, 1.28, Easing::EaseOutCubic),
                kf(52.0, 1.18, Easing::EaseInOutCubic),
            ],
        ),
        rotation_deg: AnimTrack::from_keyframes(
            0.0,
            vec![
                kf(0.0, -1.2, Easing::EaseInOutCubic),
                kf(27.0, 2.2, Easing::EaseOutCubic),
                kf(52.0, 0.0, Easing::EaseOutCubic),
            ],
        ),
        focus_depth: AnimTrack::constant(0.0),
        dof_strength: AnimTrack::constant(0.0),
    };
    p.post_process = PostProcess {
        vignette_strength: 0.30,
        contrast: 1.15,
        warmth: 0.14,
        shake_amplitude: 4.5,
        shake_frequency: 16.0,
        ..Default::default()
    };

    p.tracks.push(bitmap_track("bg_canyon_2", 0, &a.bg_canyon, 0.35, AnimTrack::constant(Transform2D::default())));
    p.tracks.push(Track::volumetric_rays("fire_rays_2", 6, W, H, 920.0, 180.0, 138.0, [255, 174, 68, 92]));

    // 脚底重影
    p.tracks.push(Track {
        id: "wushan_shadow".into(),
        name: "wushan_shadow".into(),
        z_index: 18,
        transform: build_tf_track(vec![
            (0.0, Transform2D { tx: -40.0, ..Default::default() }, Easing::EaseInOutCubic),
            (16.0, Transform2D { tx: -86.0, sx: 1.12, ..Default::default() }, Easing::EaseInOutCubic),
            (27.0, Transform2D { tx: 175.0, sx: 0.78, opacity: 0.6, ..Default::default() }, Easing::EaseOutCubic),
            (46.0, Transform2D { tx: 245.0, sx: 1.06, opacity: 0.92, ..Default::default() }, Easing::EaseInOutCubic),
            (62.0, Transform2D { tx: 268.0, ..Default::default() }, Easing::EaseOutCubic),
        ]),
        content: TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![VectorShape::Ellipse {
                cx: 465.0,
                cy: 598.0,
                rx: 96.0,
                ry: 18.0,
                rot_deg: 0.0,
                fill: [10, 6, 8, 165],
                stroke: None,
                stroke_width: 0.0,
            }],
        },
        effects: LayerEffects { blur_px: 7.0, ..Default::default() },
        ..Default::default()
    });

    // 重彩火行武者 Rig2D
    p.tracks.push(Track {
        id: "fire_warrior".into(),
        name: "火行武者".into(),
        z_index: 25,
        content: TrackKind::Rigged {
            canvas_w: W,
            canvas_h: H,
            rig: build_fire_warrior_rig(a),
        },
        ..Default::default()
    });

    // 炽烈火行斩击弧光 #1
    p.tracks.push(Track {
        id: "fire_slash_1".into(),
        name: "fire_slash_1".into(),
        z_index: 30,
        blend_mode: BlendMode::Screen,
        content: TrackKind::CelFx {
            params: CelFxParams {
                canvas_w: W,
                canvas_h: H,
                kind: CelFxKind::SlashArc,
                start_frame: 22,
                duration_frames: 15,
                origin_uv: [0.58, 0.52],
                lit_color: [255, 248, 198, 255],
                shade_color: [246, 82, 28, 245],
                outline_color: [18, 8, 10, 235],
                count: 5,
                scale: 1.65,
                seed: 911,
            },
        },
        ..Default::default()
    });

    // 中村丰式 3D 翻滚裂岩碎块（YutaponCubes）
    p.tracks.push(Track {
        id: "yutapon_rocks".into(),
        name: "yutapon_rocks".into(),
        z_index: 31,
        content: TrackKind::CelFx {
            params: CelFxParams {
                canvas_w: W,
                canvas_h: H,
                kind: CelFxKind::YutaponCubes,
                start_frame: 24,
                duration_frames: 24,
                origin_uv: [0.64, 0.68],
                lit_color: [255, 162, 68, 255],
                shade_color: [38, 18, 18, 255],
                outline_color: [12, 8, 10, 255],
                count: 14,
                scale: 1.25,
                seed: 912,
            },
        },
        ..Default::default()
    });

    // 熔金火星飞溅
    p.tracks.push(Track {
        id: "fire_sparks".into(),
        name: "fire_sparks".into(),
        z_index: 32,
        blend_mode: BlendMode::Screen,
        content: TrackKind::CelFx {
            params: CelFxParams {
                canvas_w: W,
                canvas_h: H,
                kind: CelFxKind::CelSparks,
                start_frame: 24,
                duration_frames: 16,
                origin_uv: [0.62, 0.50],
                lit_color: [255, 252, 212, 255],
                shade_color: [255, 118, 32, 245],
                outline_color: [24, 10, 10, 210],
                count: 18,
                scale: 1.45,
                seed: 913,
            },
        },
        ..Default::default()
    });

    // 炽烈火行斩击弧光 #2（二段破空）
    p.tracks.push(Track {
        id: "fire_slash_2".into(),
        name: "fire_slash_2".into(),
        z_index: 33,
        blend_mode: BlendMode::Screen,
        content: TrackKind::CelFx {
            params: CelFxParams {
                canvas_w: W,
                canvas_h: H,
                kind: CelFxKind::SlashArc,
                start_frame: 44,
                duration_frames: 14,
                origin_uv: [0.66, 0.56],
                lit_color: [255, 246, 196, 255],
                shade_color: [238, 68, 26, 242],
                outline_color: [16, 8, 10, 230],
                count: 4,
                scale: 1.45,
                seed: 914,
            },
        },
        ..Default::default()
    });

    // 2 帧黑白冲击闪帧（Sakuga ImpactFrame，高潮打击瞬间爆发）
    p.tracks.push(Track {
        id: "impact_flash".into(),
        name: "impact_flash".into(),
        z_index: 44,
        content: TrackKind::ImpactFrame {
            params: ImpactFrameParams {
                canvas_w: W,
                canvas_h: H,
                trigger_frames: vec![26],
                duration_frames: 2,
                center_uv: [0.62, 0.50],
                style: ImpactFrameStyle::CrimsonBurst,
                ray_count: 36,
                opacity: 0.92,
                seed: 915,
            },
        },
        ..Default::default()
    });

    p.tracks.push(
        ParticleTrackBuilder::new(W, H)
            .kind(ParticleKind::Sparkle)
            .count(52)
            .color([255, 196, 78, 235])
            .secondary_color([238, 68, 26, 210])
            .size(3.5, 9.5)
            .speed(74.0)
            .drift(125.0, -38.0)
            .seed(916)
            .build("embers_2", "embers_2", 35),
    );
    p.tracks.push(bitmap_track("fg_cliffs_2", 40, &a.fg_cliffs, 1.32, AnimTrack::constant(Transform2D::default())));
    p
}

fn build_shot3_finale(a: &WushanAssets) -> AnimationProject {
    let mut p = AnimationProject::new("wushan_shot3", W, H, FPS, SHOT_FRAMES);
    p.camera = Camera2D {
        x: AnimTrack::constant(640.0),
        y: AnimTrack::from_keyframes(368.0, vec![kf(0.0, 368.0, Easing::EaseInOutCubic), kf(71.0, 352.0, Easing::EaseInOutCubic)]),
        zoom: AnimTrack::from_keyframes(1.08, vec![kf(0.0, 1.08, Easing::EaseInOutCubic), kf(71.0, 1.00, Easing::EaseInOutCubic)]),
        rotation_deg: AnimTrack::constant(0.0),
        focus_depth: AnimTrack::constant(0.0),
        dof_strength: AnimTrack::constant(0.0),
    };
    p.post_process = PostProcess {
        vignette_strength: 0.30,
        contrast: 1.12,
        warmth: 0.12,
        ..Default::default()
    };

    p.tracks.push(bitmap_track("bg_ember_finale", 0, &a.bg_ember_finale, 0.35, AnimTrack::constant(Transform2D::default())));
    p.tracks.push(bitmap_track(
        "mid_flame_3",
        10,
        &a.mid_flame_ink,
        0.65,
        build_tf_track(vec![
            (0.0, Transform2D { opacity: 0.55, sx: 1.05, sy: 1.05, ..Default::default() }, Easing::EaseOutCubic),
            (71.0, Transform2D { opacity: 0.28, tx: 24.0, sx: 1.12, sy: 1.12, ..Default::default() }, Easing::Linear),
        ]),
    ));
    p.tracks.push(
        ParticleTrackBuilder::new(W, H)
            .kind(ParticleKind::Sparkle)
            .count(44)
            .color([255, 198, 86, 225])
            .secondary_color([236, 74, 28, 190])
            .size(3.0, 8.0)
            .speed(36.0)
            .drift(42.0, -48.0)
            .seed(921)
            .build("embers_3", "embers_3", 22),
    );
    p.tracks.push(bitmap_track("fg_cliffs_3", 30, &a.fg_cliffs, 1.22, AnimTrack::constant(Transform2D { opacity: 0.85, ..Default::default() })));

    let mut end_title = TextTrackBuilder::new(W, H, "雾 山 火 行", 640.0, 272.0)
        .font_path(CJK_FONT)
        .font_size(74.0)
        .color([255, 240, 202, 255])
        .stroke([16, 8, 10, 245], 4.5)
        .align(TextAlign::Center)
        .letter_spacing(10.0)
        .build("end_title", "end_title", 50);
    end_title.screen_space = true;
    end_title.transform = build_tf_track(vec![
        (0.0, Transform2D { opacity: 0.0, ty: 18.0, ..Default::default() }, Easing::EaseOutCubic),
        (18.0, Transform2D { opacity: 1.0, ty: 0.0, ..Default::default() }, Easing::EaseOutCubic),
    ]);
    p.tracks.push(end_title);

    let mut end_sub = TextTrackBuilder::new(W, H, "Heavy Mineral Pigment & Coarse Ink Sakuga", 640.0, 392.0)
        .font_path(LAT_FONT)
        .font_size(30.0)
        .color([255, 202, 128, 245])
        .stroke([16, 8, 10, 220], 2.0)
        .align(TextAlign::Center)
        .letter_spacing(1.4)
        .build("end_sub", "end_sub", 51);
    end_sub.screen_space = true;
    end_sub.transform = build_tf_track(vec![
        (0.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::EaseOutCubic),
        (16.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::EaseOutCubic),
        (34.0, Transform2D { opacity: 0.94, ..Default::default() }, Easing::EaseOutCubic),
    ]);
    p.tracks.push(end_sub);

    for mut t in make_seal_track("seal_yan", 52, 888.0, 306.0, "焰") {
        t.transform = build_tf_track(vec![
            (0.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::EaseOutCubic),
            (18.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::EaseOutCubic),
            (32.0, Transform2D { opacity: 1.0, ..Default::default() }, Easing::EaseOutCubic),
        ]);
        p.tracks.push(t);
    }
    p
}

fn main() {
    let out_dir = PathBuf::from("/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output");
    std::fs::create_dir_all(&out_dir).expect("create output dir");
    let assets_dir = PathBuf::from("/tmp/yanshi_wushan_heavy_ink");
    let assets = paint_wushan_assets(&assets_dir);

    let s1 = build_shot1_intro(&assets);
    let s2 = build_shot2_sakuga(&assets);
    let s3 = build_shot3_finale(&assets);

    for (name, proj) in [("shot1", &s1), ("shot2", &s2), ("shot3", &s3)] {
        let diag = audit_project_diagnostics(proj);
        println!("[wushan {name}] grade={} heavy={:?} warnings={:?}", diag.performance_grade, diag.heavy_tracks, diag.layout_warnings);
    }

    let wav_path = assets_dir.join("native_wushan_heavy_ink_9s.wav");
    let cues = vec![
        FoleyCue { kind: FoleyKind::BambooWind, time_sec: 0.0, duration_sec: 9.0, gain: 0.45, pitch: 0.72, pan: 0.0 },
        FoleyCue { kind: FoleyKind::PekingGong, time_sec: 0.15, duration_sec: 2.6, gain: 0.95, pitch: 0.85, pan: 0.0 },
        FoleyCue { kind: FoleyKind::ClapperWood, time_sec: 3.45, duration_sec: 0.35, gain: 0.92, pitch: 0.95, pan: -0.2 },
        FoleyCue { kind: FoleyKind::SwordSlash, time_sec: 3.88, duration_sec: 0.7, gain: 1.25, pitch: 0.92, pan: 0.1 },
        FoleyCue { kind: FoleyKind::PekingGong, time_sec: 4.05, duration_sec: 1.8, gain: 0.92, pitch: 1.05, pan: 0.15 },
        FoleyCue { kind: FoleyKind::SwordSlash, time_sec: 4.82, duration_sec: 0.65, gain: 1.15, pitch: 0.86, pan: 0.25 },
        FoleyCue { kind: FoleyKind::PekingGong, time_sec: 6.1, duration_sec: 2.8, gain: 0.88, pitch: 0.78, pan: 0.0 },
        FoleyCue { kind: FoleyKind::GuqinPluck, time_sec: 6.7, duration_sec: 2.2, gain: 0.80, pitch: 0.75, pan: -0.1 },
    ];
    render_foley_wav(&cues, 9.0, &wav_path).expect("render wushan wav");

    let seq = ShotSequence::new("雾山火行 · Heavy Mineral & Coarse Ink", W, H, FPS)
        .with_shot(ShotClip::new("烈焰起势", s1).with_transition(TransitionKind::InkWashWipe, 10, [14, 8, 10, 255]))
        .with_shot(ShotClip::new("火浣破墨", s2).with_transition(TransitionKind::InkWashWipe, 10, [14, 8, 10, 255]))
        .with_shot(ShotClip::new("余烬定版", s3))
        .with_audio(AudioClip {
            path: wav_path.to_string_lossy().into_owned(),
            start_sec: 0.0,
            trim_in_sec: 0.0,
            duration_sec: None,
            volume: 1.0,
            fade_in_sec: 0.1,
            fade_out_sec: 0.35,
            loop_audio: false,
        });

    let mp4_path = out_dir.join("native_wushan_heavy_ink_9s.mp4");
    let qa_path = out_dir.join("native_wushan_heavy_ink_9s_seq_qa.png");
    export_qa_sequence_sheet(&seq, &qa_path, 480).expect("export wushan qa");
    export_shot_sequence(&seq, &mp4_path, ExportOptions { format: ExportFormat::Mp4H264, crf: 17, ..Default::default() }, None)
        .expect("export wushan mp4");
    println!("Exported MP4: {}", mp4_path.display());
    println!("Exported QA:  {}", qa_path.display());
}
