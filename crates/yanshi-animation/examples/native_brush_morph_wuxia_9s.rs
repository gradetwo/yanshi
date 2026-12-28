//! 《青锋化鹤 · Native Brush, Morph & Rig》— 100% 纯偃师原生 9 秒三镜头武侠水墨动画。
//!
//! 零外部位图、零第三方生图：
//! 1. 全部山水、竹林、墨岩图层均由 `NativePaintCanvas` 直接调用 `yanshi-render` 原生毛笔/水彩/油画笔刷离屏绘制；
//! 2. 镜头一与镜头三采用带 `EaseInOutCubic` 缓动的 `TrackKind::VectorMorph`（水滴→荷瓣→飞鹤→明月）与 `Track::gobo_shadow_styled` 柔和竹影光斑；
//! 3. 镜头二采用 15 骨纯矢量 `Rig2D` 武侠剑客（双臂挥剑、发带 `SkinnedRibbon` 弹簧物理飘动、衣摆次级运动、脚底接触阴影）配合 `CelFxKind::SlashArc` 与 `CelSparks`；
//! 4. 全片配以原生合成古琴、剑鸣、檀板、京锣、玉磬 Foley 音轨。

use std::path::PathBuf;
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence, morph_droplet,
    morph_flying_bird, morph_full_moon, morph_lotus_petal, render_foley_wav, AnimTrack,
    AnimationProject, AudioClip, BlendMode, BoneAttachmentShape, BoneDef, Camera2D, CelFxKind, CelFxParams,
    Easing, ExportFormat, ExportOptions, FoleyCue, FoleyKind, GoboPattern, Keyframe, LayerEffects,
    NativePaintCanvas, ParticleKind, ParticleTrackBuilder, PostProcess, Rig2D, ShotClip,
    ShotSequence, SpringBoneConfig, TextAlign, TextTrackBuilder, Track, TrackKind, Transform2D,
    TransitionKind, VectorMorphBuilder, VectorShape,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72; // 3.0s per shot, 9.0s total
const CJK_FONT: &str = "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc";
const LAT_FONT: &str = "/usr/share/fonts/truetype/remy-style-packs/PlayfairDisplay-Italic.ttf";

fn kf<T: Clone>(frame: f32, value: T, easing: Easing) -> Keyframe<T> {
    Keyframe::new(frame, value, easing)
}

fn build_tf_track(keys: Vec<(f32, Transform2D, Easing)>) -> AnimTrack<Transform2D> {
    let default = keys
        .first()
        .map(|(_, v, _)| *v)
        .unwrap_or_default();
    let kfs = keys
        .into_iter()
        .map(|(f, v, e)| Keyframe::new(f, v, e))
        .collect();
    AnimTrack::from_keyframes(default, kfs)
}

fn build_f32_track(keys: Vec<(f32, f32, Easing)>) -> AnimTrack<f32> {
    let default = keys.first().map(|(_, v, _)| *v).unwrap_or(0.0);
    let kfs = keys
        .into_iter()
        .map(|(f, v, e)| Keyframe::new(f, v, e))
        .collect();
    AnimTrack::from_keyframes(default, kfs)
}

/// 生成 4 张纯原生 `yanshi-render` 笔刷分层画布（宣纸远山、中景竹林、前景墨岩、月夜远峰）。
fn paint_native_scenery(dir: &PathBuf) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    std::fs::create_dir_all(dir).expect("create scenery dir");
    let day_bg = dir.join("native_day_mountains.png");
    let mid_bamboo = dir.join("native_mid_bamboo.png");
    let fg_frame = dir.join("native_fg_rock_bamboo.png");
    let night_bg = dir.join("native_night_mountains.png");

    // 1. 宣纸水彩远山（镜头一 & 镜头二通用底图）
    let mut c_day = NativePaintCanvas::new(W, H);
    c_day
        .fill_vertical_gradient([236, 232, 218, 255], [202, 212, 206, 255])
        .paint_radial_glow(930.0, 175.0, 320.0, [255, 246, 216, 175])
        .paint_radial_glow(640.0, 340.0, 420.0, [242, 244, 234, 95]);

    // 远山层 1（淡青黛水彩晕染）
    c_day.paint_watercolor_wash(
        &[
            [-40.0, 520.0, 0.85],
            [180.0, 310.0, 1.0],
            [380.0, 395.0, 0.9],
            [620.0, 265.0, 1.0],
            [860.0, 380.0, 0.88],
            [1110.0, 290.0, 0.95],
            [1320.0, 470.0, 0.8],
        ],
        [98, 128, 134],
        210.0,
        0.52,
        101,
    );
    // 远山层 2（中青绿山脊）
    c_day.paint_watercolor_wash(
        &[
            [-30.0, 580.0, 0.9],
            [240.0, 420.0, 1.0],
            [490.0, 485.0, 0.85],
            [790.0, 390.0, 0.98],
            [1060.0, 460.0, 0.9],
            [1320.0, 560.0, 0.85],
        ],
        [62, 92, 98],
        195.0,
        0.60,
        102,
    );
    // 淡淡的山脊毛笔勾勒
    c_day
        .paint_ink_stroke(
            &[
                [120.0, 370.0, 0.25],
                [185.0, 305.0, 0.72],
                [280.0, 355.0, 0.45],
                [385.0, 395.0, 0.22],
            ],
            [52, 74, 80],
            14.0,
            0.42,
            0.35,
            103,
        )
        .paint_ink_stroke(
            &[
                [530.0, 325.0, 0.28],
                [625.0, 258.0, 0.82],
                [740.0, 330.0, 0.48],
                [855.0, 385.0, 0.22],
            ],
            [46, 68, 76],
            16.0,
            0.45,
            0.35,
            104,
        )
        // 底部留白烟岚与石阶地面
        .paint_watercolor_wash(
            &[
                [0.0, 595.0, 0.9],
                [420.0, 575.0, 1.0],
                [880.0, 585.0, 0.95],
                [1280.0, 600.0, 0.85],
            ],
            [232, 232, 222],
            160.0,
            0.68,
            105,
        )
        .paint_oil_stroke(
            &[
                [0.0, 650.0, 0.9],
                [380.0, 622.0, 1.0],
                [860.0, 630.0, 0.95],
                [1280.0, 648.0, 0.9],
            ],
            [74, 86, 82],
            130.0,
            0.55,
            106,
        )
        .blur(1.8);
    c_day.save_png(&day_bg).expect("save day_bg");

    // 2. 中景原生毛笔竹林（透明底，供视差与风动）
    let mut c_bam = NativePaintCanvas::new(W, H);
    let stalks: &[(f32, f32, f32, [u8; 3], u64)] = &[
        (135.0, 118.0, 13.0, [40, 62, 56], 201),
        (215.0, 232.0, 10.5, [54, 78, 70], 202),
        (310.0, 292.0, 8.5, [66, 92, 84], 203),
        (985.0, 1005.0, 9.5, [58, 84, 76], 204),
        (1075.0, 1055.0, 12.5, [42, 66, 58], 205),
        (1165.0, 1182.0, 14.5, [32, 50, 46], 206),
    ];
    for &(bx, tx, sz, col, seed) in stalks {
        // 分段竹竿 + 竹节顿笔
        for seg in 0..5 {
            let t0 = seg as f32 / 5.0;
            let t1 = (seg + 1) as f32 / 5.0;
            let x0 = bx + (tx - bx) * t0;
            let y0 = 735.0 - t0 * 755.0;
            let x1 = bx + (tx - bx) * t1;
            let y1 = 735.0 - t1 * 755.0;
            let xm = (x0 + x1) * 0.5 + if seg % 2 == 0 { 2.5 } else { -2.0 };
            let ym = (y0 + y1) * 0.5;
            c_bam.paint_ink_stroke(
                &[[x0, y0, 0.92], [xm, ym, 0.78], [x1, y1, 0.95]],
                col,
                sz * (1.0 - t0 * 0.22),
                0.86,
                0.76,
                seed + seg as u64 * 17,
            );
            // 竹节横顿
            c_bam.paint_ink_stroke(
                &[[x1 - sz * 0.85, y1, 0.65], [x1 + sz * 0.85, y1, 0.65]],
                [24, 38, 36],
                3.8,
                0.82,
                0.85,
                seed + 90 + seg as u64,
            );
        }
        // 个字形/介字形毛笔竹叶丛
        for cluster in 0..4 {
            let cy = 95.0 + cluster as f32 * 135.0;
            let cx = bx + (tx - bx) * ((735.0 - cy) / 755.0);
            let dir_sign = if bx < 640.0 { 1.0 } else { -1.0 };
            for leaf in 0..4 {
                let ang = (leaf as f32 - 1.4) * 0.32 + if dir_sign > 0.0 { 0.35 } else { 2.75 };
                let len = 58.0 + ((seed as usize + cluster * 7 + leaf * 13) % 36) as f32;
                let lx1 = cx + ang.cos() * len * 0.45;
                let ly1 = cy + ang.sin() * len * 0.45 + 6.0;
                let lx2 = cx + ang.cos() * len;
                let ly2 = cy + ang.sin() * len + 18.0;
                c_bam.paint_ink_stroke(
                    &[[cx, cy, 0.25], [lx1, ly1, 0.95], [lx2, ly2, 0.10]],
                    col,
                    11.5,
                    0.82,
                    0.72,
                    seed + 300 + (cluster * 10 + leaf) as u64,
                );
            }
        }
    }
    c_bam.save_png(&mid_bamboo).expect("save mid_bamboo");

    // 3. 前景墨岩与浓墨竹枝框景（透明底）
    let mut c_fg = NativePaintCanvas::new(W, H);
    // 左下与右下厚涂墨岩
    c_fg
        .paint_oil_stroke(
            &[
                [-30.0, 730.0, 1.0],
                [110.0, 645.0, 0.95],
                [250.0, 680.0, 0.85],
                [340.0, 735.0, 0.7],
            ],
            [24, 32, 34],
            125.0,
            0.94,
            301,
        )
        .paint_oil_stroke(
            &[
                [960.0, 735.0, 0.75],
                [1090.0, 650.0, 0.95],
                [1220.0, 630.0, 1.0],
                [1310.0, 730.0, 1.0],
            ],
            [22, 30, 32],
            135.0,
            0.95,
            302,
        )
        // 右上悬垂浓墨竹枝
        .paint_ink_stroke(
            &[[1300.0, 30.0, 0.8], [1180.0, 88.0, 0.55], [1085.0, 152.0, 0.2]],
            [18, 28, 28],
            9.0,
            0.9,
            0.8,
            303,
        )
        .paint_ink_stroke(
            &[[1185.0, 86.0, 0.25], [1135.0, 128.0, 0.95], [1095.0, 178.0, 0.1]],
            [18, 28, 28],
            14.0,
            0.88,
            0.78,
            304,
        )
        .paint_ink_stroke(
            &[[1150.0, 108.0, 0.25], [1085.0, 118.0, 0.95], [1025.0, 148.0, 0.1]],
            [18, 28, 28],
            13.0,
            0.85,
            0.78,
            305,
        )
        .blur(1.2);
    c_fg.save_png(&fg_frame).expect("save fg_frame");

    // 4. 月夜青黛山水（镜头三：鹤归明月）
    let mut c_night = NativePaintCanvas::new(W, H);
    c_night
        .fill_vertical_gradient([18, 30, 48, 255], [46, 72, 86, 255])
        .paint_radial_glow(640.0, 230.0, 340.0, [252, 238, 198, 155])
        .paint_radial_glow(640.0, 230.0, 165.0, [255, 250, 230, 140])
        .paint_watercolor_wash(
            &[
                [-40.0, 500.0, 0.9],
                [190.0, 340.0, 1.0],
                [420.0, 435.0, 0.85],
                [760.0, 440.0, 0.85],
                [1030.0, 330.0, 1.0],
                [1320.0, 495.0, 0.9],
            ],
            [24, 42, 56],
            195.0,
            0.78,
            401,
        )
        .paint_watercolor_wash(
            &[
                [-30.0, 540.0, 0.95],
                [290.0, 455.0, 0.95],
                [640.0, 495.0, 0.88],
                [990.0, 450.0, 0.95],
                [1310.0, 535.0, 0.9],
            ],
            [14, 24, 34],
            150.0,
            0.85,
            402,
        )
        // 月色山岚
        .paint_watercolor_wash(
            &[
                [0.0, 495.0, 0.8],
                [460.0, 478.0, 0.9],
                [840.0, 482.0, 0.9],
                [1280.0, 498.0, 0.8],
            ],
            [180, 206, 214],
            95.0,
            0.34,
            403,
        )
        .blur(1.6);
    c_night.save_png(&night_bg).expect("save night_bg");

    (day_bg, mid_bamboo, fg_frame, night_bg)
}

/// 构造 15 骨纯矢量 `Rig2D` 武侠剑客（有脸型轮廓、发髻、弹簧红绸发带、广袖青袍、双腿扎马冲刺、青锋长剑）。
fn build_wuxia_swordsman_rig() -> Rig2D {
    let ink = [20, 26, 34, 255];
    let robe_dark = [30, 52, 68, 255];
    let robe_mid = [46, 78, 96, 255];
    let inner_ivory = [236, 232, 220, 255];
    let sash_red = [168, 42, 38, 255];
    let skin = [238, 212, 186, 255];
    let hair = [22, 24, 30, 255];
    let boot = [26, 30, 36, 255];
    let blade = [226, 244, 248, 255];
    let bronze = [184, 148, 78, 255];

    // 剑客重心水平冲刺 + 蓄力下沉/腾跃/收势
    let root_x = build_f32_track(vec![
        (0.0, 0.0, Easing::EaseInOutCubic),
        (16.0, -32.0, Easing::EaseInOutCubic), // 蓄力微退
        (30.0, 155.0, Easing::EaseOutCubic),  // 爆发前冲挥剑
        (46.0, 215.0, Easing::EaseInOutCubic),// 二段旋斩
        (60.0, 235.0, Easing::EaseOutCubic),  // 稳稳收势
        (71.0, 238.0, Easing::Linear),
    ]);
    let root_y = build_f32_track(vec![
        (0.0, 0.0, Easing::EaseInOutCubic),
        (16.0, 22.0, Easing::EaseInOutCubic),  // 压低重心
        (28.0, -28.0, Easing::EaseOutCubic),   // 跃起斩击
        (42.0, 14.0, Easing::EaseInOutCubic),  // 落地扎马
        (56.0, 4.0, Easing::EaseOutCubic),
        (71.0, 6.0, Easing::Linear),
    ]);

    let pelvis = BoneDef::new(
        "pelvis",
        None,
        470.0,
        475.0,
        24.0,
        build_f32_track(vec![
            (0.0, -90.0, Easing::EaseInOutCubic),
            (16.0, -76.0, Easing::EaseInOutCubic),
            (30.0, -68.0, Easing::EaseOutCubic),
            (46.0, -82.0, Easing::EaseInOutCubic),
            (62.0, -88.0, Easing::EaseOutCubic),
        ]),
    )
    .with_offset_x(root_x)
    .with_offset_y(root_y);

    let torso = BoneDef::new(
        "torso",
        Some("pelvis"),
        24.0,
        0.0,
        88.0,
        build_f32_track(vec![
            (0.0, 8.0, Easing::EaseInOutCubic),
            (16.0, 18.0, Easing::EaseInOutCubic),
            (30.0, 24.0, Easing::EaseOutCubic),
            (46.0, -10.0, Easing::EaseInOutCubic),
            (62.0, 4.0, Easing::EaseOutCubic),
        ]),
    );

    let head = BoneDef::new(
        "head",
        Some("torso"),
        88.0,
        0.0,
        36.0,
        build_f32_track(vec![
            (0.0, -8.0, Easing::EaseInOutCubic),
            (16.0, -16.0, Easing::EaseInOutCubic),
            (30.0, -18.0, Easing::EaseOutCubic),
            (46.0, 8.0, Easing::EaseInOutCubic),
            (62.0, -4.0, Easing::EaseOutCubic),
        ]),
    );

    // 弹簧物理红绸发带（2 骨 SkinnedRibbon，随前冲自然拖尾！）
    let hb1 = BoneDef::new(
        "headband_1",
        Some("head"),
        18.0,
        -16.0,
        42.0,
        AnimTrack::constant(-160.0),
    )
    .with_spring(SpringBoneConfig::soft_sway(14.0, 2.2, 77));
    let hb2 = BoneDef::new(
        "headband_2",
        Some("headband_1"),
        42.0,
        0.0,
        46.0,
        AnimTrack::constant(-12.0),
    )
    .with_spring(SpringBoneConfig::soft_sway(18.0, 2.6, 88));

    // 飘动下摆（弹簧次级运动）
    let skirt = BoneDef::new(
        "robe_skirt",
        Some("pelvis"),
        0.0,
        0.0,
        74.0,
        build_f32_track(vec![
            (0.0, 178.0, Easing::EaseInOutCubic),
            (16.0, 192.0, Easing::EaseInOutCubic),
            (30.0, 212.0, Easing::EaseOutCubic),
            (46.0, 172.0, Easing::EaseInOutCubic),
            (62.0, 184.0, Easing::EaseOutCubic),
        ]),
    )
    .with_spring(SpringBoneConfig::soft_sway(10.0, 1.8, 99));

    // 后腿（左腿）
    let thigh_l = BoneDef::new(
        "thigh_l",
        Some("pelvis"),
        -6.0,
        -8.0,
        58.0,
        build_f32_track(vec![
            (0.0, 210.0, Easing::EaseInOutCubic),
            (16.0, 224.0, Easing::EaseInOutCubic),
            (30.0, 232.0, Easing::EaseOutCubic),
            (46.0, 206.0, Easing::EaseInOutCubic),
            (62.0, 214.0, Easing::EaseOutCubic),
        ]),
    );
    let shin_l = BoneDef::new(
        "shin_l",
        Some("thigh_l"),
        58.0,
        0.0,
        56.0,
        build_f32_track(vec![
            (0.0, -28.0, Easing::EaseInOutCubic),
            (16.0, -44.0, Easing::EaseInOutCubic),
            (30.0, -22.0, Easing::EaseOutCubic),
            (46.0, -24.0, Easing::EaseInOutCubic),
            (62.0, -26.0, Easing::EaseOutCubic),
        ]),
    );

    // 前腿（右腿）
    let thigh_r = BoneDef::new(
        "thigh_r",
        Some("pelvis"),
        -6.0,
        8.0,
        58.0,
        build_f32_track(vec![
            (0.0, 148.0, Easing::EaseInOutCubic),
            (16.0, 132.0, Easing::EaseInOutCubic),
            (30.0, 122.0, Easing::EaseOutCubic),
            (46.0, 142.0, Easing::EaseInOutCubic),
            (62.0, 148.0, Easing::EaseOutCubic),
        ]),
    );
    let shin_r = BoneDef::new(
        "shin_r",
        Some("thigh_r"),
        58.0,
        0.0,
        56.0,
        build_f32_track(vec![
            (0.0, 32.0, Easing::EaseInOutCubic),
            (16.0, 48.0, Easing::EaseInOutCubic),
            (30.0, 52.0, Easing::EaseOutCubic),
            (46.0, 34.0, Easing::EaseInOutCubic),
            (62.0, 30.0, Easing::EaseOutCubic),
        ]),
    );

    // 左臂（平衡手 + 广袖）
    let uarm_l = BoneDef::new(
        "upper_arm_l",
        Some("torso"),
        74.0,
        -10.0,
        46.0,
        build_f32_track(vec![
            (0.0, -142.0, Easing::EaseInOutCubic),
            (16.0, -122.0, Easing::EaseInOutCubic),
            (30.0, -168.0, Easing::EaseOutCubic),
            (46.0, -135.0, Easing::EaseInOutCubic),
            (62.0, -150.0, Easing::EaseOutCubic),
        ]),
    );
    let farm_l = BoneDef::new(
        "forearm_l",
        Some("upper_arm_l"),
        46.0,
        0.0,
        44.0,
        build_f32_track(vec![
            (0.0, -28.0, Easing::EaseInOutCubic),
            (16.0, -45.0, Easing::EaseInOutCubic),
            (30.0, -18.0, Easing::EaseOutCubic),
            (46.0, -34.0, Easing::EaseInOutCubic),
            (62.0, -22.0, Easing::EaseOutCubic),
        ]),
    );

    // 右臂（持剑主臂：蓄力后拉 -> 上挑斜斩 -> 旋身反切 -> 剑指苍穹收势）
    let uarm_r = BoneDef::new(
        "upper_arm_r",
        Some("torso"),
        74.0,
        10.0,
        48.0,
        build_f32_track(vec![
            (0.0, 125.0, Easing::EaseInOutCubic),
            (16.0, 165.0, Easing::EaseInOutCubic), // 剑柄后引蓄力
            (28.0, 34.0, Easing::EaseOutCubic),    // 凌厉斜上挥出
            (44.0, -35.0, Easing::EaseInOutCubic), // 高举过顶
            (54.0, 68.0, Easing::EaseOutCubic),    // 横斩收锋
            (71.0, 74.0, Easing::EaseOutCubic),
        ]),
    );
    let farm_r = BoneDef::new(
        "forearm_r",
        Some("upper_arm_r"),
        48.0,
        0.0,
        46.0,
        build_f32_track(vec![
            (0.0, -32.0, Easing::EaseInOutCubic),
            (16.0, -56.0, Easing::EaseInOutCubic),
            (28.0, 12.0, Easing::EaseOutCubic),
            (44.0, -20.0, Easing::EaseInOutCubic),
            (54.0, 18.0, Easing::EaseOutCubic),
            (71.0, 14.0, Easing::EaseOutCubic),
        ]),
    );
    let sword = BoneDef::new(
        "sword",
        Some("forearm_r"),
        46.0,
        0.0,
        142.0,
        build_f32_track(vec![
            (0.0, -18.0, Easing::EaseInOutCubic),
            (16.0, -42.0, Easing::EaseInOutCubic),
            (28.0, 8.0, Easing::EaseOutCubic),
            (44.0, 26.0, Easing::EaseInOutCubic),
            (54.0, 4.0, Easing::EaseOutCubic),
            (71.0, 6.0, Easing::EaseOutCubic),
        ]),
    );

    Rig2D::new()
        .with_bone(pelvis)
        .with_bone(torso)
        .with_bone(head)
        .with_bone(hb1)
        .with_bone(hb2)
        .with_bone(skirt)
        .with_bone(thigh_l)
        .with_bone(shin_l)
        .with_bone(thigh_r)
        .with_bone(shin_r)
        .with_bone(uarm_l)
        .with_bone(farm_l)
        .with_bone(uarm_r)
        .with_bone(farm_r)
        .with_bone(sword)
        // 后臂广袖
        .with_attachment(
            "upper_arm_l",
            2,
            BoneAttachmentShape::Polygon {
                points: vec![[0.0, -12.0], [48.0, -16.0], [46.0, 18.0], [0.0, 14.0]],
                fill: robe_dark,
                stroke: Some(ink),
                stroke_width: 2.0,
            },
        )
        .with_attachment(
            "forearm_l",
            3,
            BoneAttachmentShape::Polygon {
                points: vec![[0.0, -12.0], [44.0, -9.0], [42.0, 22.0], [4.0, 28.0]],
                fill: robe_mid,
                stroke: Some(ink),
                stroke_width: 2.0,
            },
        )
        .with_attachment(
            "forearm_l",
            4,
            BoneAttachmentShape::Circle {
                offset_x: 45.0,
                offset_y: 0.0,
                radius: 7.5,
                color: skin,
            },
        )
        // 红绸发带（SkinnedRibbon 柔软连续过渡）
        .with_attachment(
            "headband_1",
            5,
            BoneAttachmentShape::SkinnedRibbon {
                bone_ids: vec!["headband_1".into(), "headband_2".into()],
                width_start: 11.0,
                width_end: 3.5,
                color: sash_red,
                stroke: Some(ink),
                stroke_width: 1.5,
            },
        )
        // 后腿 + 战靴
        .with_attachment(
            "thigh_l",
            6,
            BoneAttachmentShape::Capsule {
                radius_start: 14.0,
                radius_end: 11.0,
                color: [28, 36, 44, 255],
            },
        )
        .with_attachment(
            "shin_l",
            7,
            BoneAttachmentShape::Polygon {
                points: vec![[0.0, -10.0], [54.0, -8.0], [60.0, 14.0], [48.0, 16.0], [0.0, 10.0]],
                fill: boot,
                stroke: Some(ink),
                stroke_width: 2.0,
            },
        )
        // 飘逸下摆
        .with_attachment(
            "robe_skirt",
            8,
            BoneAttachmentShape::Polygon {
                points: vec![[-4.0, -24.0], [74.0, -38.0], [82.0, 10.0], [66.0, 36.0], [-4.0, 22.0]],
                fill: robe_dark,
                stroke: Some(ink),
                stroke_width: 2.2,
            },
        )
        // 前腿 + 战靴
        .with_attachment(
            "thigh_r",
            9,
            BoneAttachmentShape::Capsule {
                radius_start: 14.5,
                radius_end: 11.5,
                color: [34, 46, 56, 255],
            },
        )
        .with_attachment(
            "shin_r",
            10,
            BoneAttachmentShape::Polygon {
                points: vec![[0.0, -10.0], [54.0, -8.0], [62.0, 15.0], [48.0, 16.0], [0.0, 10.0]],
                fill: boot,
                stroke: Some(ink),
                stroke_width: 2.0,
            },
        )
        // 交领汉服上身 + 白中衣 + 朱红腰带
        .with_attachment(
            "torso",
            12,
            BoneAttachmentShape::Polygon {
                points: vec![
                    [-8.0, -22.0],
                    [82.0, -25.0],
                    [88.0, 24.0],
                    [-8.0, 22.0],
                ],
                fill: robe_mid,
                stroke: Some(ink),
                stroke_width: 2.4,
            },
        )
        .with_attachment(
            "torso",
            13,
            BoneAttachmentShape::Polygon {
                points: vec![[84.0, -10.0], [84.0, 14.0], [42.0, 10.0], [54.0, -8.0]],
                fill: inner_ivory,
                stroke: Some(ink),
                stroke_width: 1.6,
            },
        )
        .with_attachment(
            "torso",
            14,
            BoneAttachmentShape::Polygon {
                points: vec![[-4.0, -24.0], [16.0, -24.0], [16.0, 24.0], [-4.0, 24.0]],
                fill: sash_red,
                stroke: Some(ink),
                stroke_width: 1.8,
            },
        )
        // 头部轮廓（颈部 + 侧脸下颌 + 墨发 + 发髻 + 玉簪 + 抹额 + 眉眼）
        .with_attachment(
            "head",
            15,
            BoneAttachmentShape::Polygon {
                points: vec![
                    [-4.0, -8.0],
                    [10.0, -14.0],
                    [28.0, -15.0],
                    [36.0, 2.0],
                    [28.0, 18.0],
                    [10.0, 17.0],
                    [-2.0, 9.0],
                ],
                fill: skin,
                stroke: Some(ink),
                stroke_width: 2.0,
            },
        )
        .with_attachment(
            "head",
            16,
            BoneAttachmentShape::Polygon {
                points: vec![
                    [6.0, -16.0],
                    [30.0, -18.0],
                    [38.0, -4.0],
                    [32.0, 8.0],
                    [20.0, -6.0],
                    [4.0, -6.0],
                ],
                fill: hair,
                stroke: Some(ink),
                stroke_width: 1.8,
            },
        )
        // 发髻 + 抹额红带 + 剑眉星目
        .with_attachment(
            "head",
            17,
            BoneAttachmentShape::Circle {
                offset_x: 34.0,
                offset_y: -14.0,
                radius: 10.5,
                color: hair,
            },
        )
        .with_attachment(
            "head",
            18,
            BoneAttachmentShape::Polygon {
                points: vec![[18.0, -16.0], [25.0, -16.0], [26.0, 15.0], [19.0, 15.0]],
                fill: sash_red,
                stroke: None,
                stroke_width: 0.0,
            },
        )
        .with_attachment(
            "head",
            19,
            BoneAttachmentShape::Circle {
                offset_x: 15.0,
                offset_y: 10.0,
                radius: 2.4,
                color: ink,
            },
        )
        // 青锋宝剑（剑格 + 剑柄 + 寒光剑刃）
        .with_attachment(
            "sword",
            20,
            BoneAttachmentShape::Polygon {
                points: vec![[-18.0, -3.5], [4.0, -3.5], [4.0, 3.5], [-18.0, 3.5]],
                fill: [48, 36, 28, 255],
                stroke: Some(ink),
                stroke_width: 1.4,
            },
        )
        .with_attachment(
            "sword",
            21,
            BoneAttachmentShape::Polygon {
                points: vec![[2.0, -13.0], [11.0, -10.0], [11.0, 10.0], [2.0, 13.0]],
                fill: bronze,
                stroke: Some(ink),
                stroke_width: 1.6,
            },
        )
        .with_attachment(
            "sword",
            22,
            BoneAttachmentShape::Polygon {
                points: vec![[10.0, -6.0], [126.0, -3.2], [148.0, 0.0], [126.0, 3.2], [10.0, 6.0]],
                fill: blade,
                stroke: Some([62, 112, 128, 255]),
                stroke_width: 1.8,
            },
        )
        // 右臂广袖（置于最前，自然包裹剑柄）
        .with_attachment(
            "upper_arm_r",
            23,
            BoneAttachmentShape::Polygon {
                points: vec![[0.0, -13.0], [48.0, -15.0], [46.0, 18.0], [0.0, 14.0]],
                fill: robe_mid,
                stroke: Some(ink),
                stroke_width: 2.0,
            },
        )
        .with_attachment(
            "forearm_r",
            24,
            BoneAttachmentShape::Polygon {
                points: vec![[0.0, -11.0], [44.0, -8.0], [42.0, 20.0], [4.0, 26.0]],
                fill: robe_dark,
                stroke: Some(ink),
                stroke_width: 2.0,
            },
        )
        .with_attachment(
            "forearm_r",
            25,
            BoneAttachmentShape::Circle {
                offset_x: 45.0,
                offset_y: 0.0,
                radius: 7.5,
                color: skin,
            },
        )
}

fn bitmap_track(
    id: &str,
    z: i32,
    path: &PathBuf,
    parallax: f32,
    tf: AnimTrack<Transform2D>,
) -> Track {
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
    let box_track = Track {
        id: format!("{id}_box"),
        name: format!("{id}_box"),
        z_index: z,
        screen_space: true,
        content: TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![VectorShape::Polygon {
                points: vec![
                    [cx - 20.0, cy - 20.0],
                    [cx + 20.0, cy - 20.0],
                    [cx + 20.0, cy + 20.0],
                    [cx - 20.0, cy + 20.0],
                ],
                fill: [176, 40, 34, 232],
                stroke: Some([120, 24, 20, 240]),
                stroke_width: 2.0,
            }],
        },
        ..Default::default()
    };
    let mut text_track = TextTrackBuilder::new(W, H, ch, cx, cy - 13.0)
        .font_path(CJK_FONT)
        .font_size(26.0)
        .color([248, 242, 230, 255])
        .align(TextAlign::Center)
        .build(format!("{id}_txt"), format!("{id}_txt"), z + 1);
    text_track.screen_space = true;
    vec![box_track, text_track]
}

fn build_shot1_morph(day_bg: &PathBuf, mid_bamboo: &PathBuf, fg_frame: &PathBuf) -> AnimationProject {
    let mut p = AnimationProject::new("shot1_morph", W, H, FPS, SHOT_FRAMES);
    p.camera = Camera2D {
        x: AnimTrack::from_keyframes(
            640.0,
            vec![
                kf(0.0, 626.0, Easing::EaseInOutCubic),
                kf(71.0, 654.0, Easing::EaseInOutCubic),
            ],
        ),
        y: AnimTrack::constant(360.0),
        zoom: AnimTrack::from_keyframes(
            1.02,
            vec![
                kf(0.0, 1.02, Easing::EaseInOutCubic),
                kf(71.0, 1.08, Easing::EaseInOutCubic),
            ],
        ),
        rotation_deg: AnimTrack::constant(0.0),
        focus_depth: AnimTrack::constant(0.0),
        dof_strength: AnimTrack::constant(0.0),
    };
    p.post_process = PostProcess {
        vignette_strength: 0.16,
        ..Default::default()
    };

    p.tracks.push(bitmap_track(
        "day_bg",
        0,
        day_bg,
        0.35,
        AnimTrack::constant(Transform2D::default()),
    ));
    p.tracks.push(bitmap_track(
        "mid_bamboo",
        10,
        mid_bamboo,
        0.7,
        build_tf_track(vec![
            (0.0, Transform2D { tx: -6.0, ..Default::default() }, Easing::EaseInOutQuad),
            (36.0, Transform2D { tx: 8.0, rot_deg: 0.7, ..Default::default() }, Easing::EaseInOutQuad),
            (71.0, Transform2D { tx: -4.0, ..Default::default() }, Easing::EaseInOutQuad),
        ]),
    ));

    // 柔和竹林光斑（Track::gobo_shadow_styled，显式控制强度与柔边）
    p.tracks.push(Track::gobo_shadow_styled(
        "bamboo_gobo",
        15,
        W,
        H,
        GoboPattern::TreeCanopy,
        -24.0,
        92.0,
        0.18,
        12.0,
        [24, 42, 46, 255],
    ));

    // 核心缓动 VectorMorph：水滴 -> 青莲花瓣 -> 展翅飞鹤
    let morph = VectorMorphBuilder::new(W, H)
        .keyframe_eased(
            0.0,
            morph_droplet(640.0, 255.0, 62.0),
            [28, 62, 78, 240],
            Some([16, 36, 48, 220]),
            2.4,
            Easing::EaseInOutCubic,
        )
        .keyframe_eased(
            24.0,
            morph_lotus_petal(640.0, 330.0, 54.0, 108.0),
            [56, 128, 122, 242],
            Some([26, 62, 62, 220]),
            2.2,
            Easing::EaseInOutCubic,
        )
        .keyframe_eased(
            52.0,
            morph_flying_bird(655.0, 300.0, 225.0, 0.78),
            [248, 244, 232, 250],
            Some([34, 44, 52, 225]),
            2.4,
            Easing::EaseInOutCubic,
        )
        .keyframe_eased(
            71.0,
            morph_flying_bird(725.0, 262.0, 240.0, -0.62),
            [252, 248, 238, 252],
            Some([32, 42, 50, 225]),
            2.4,
            Easing::EaseInOutCubic,
        )
        .outer_glow([235, 246, 236, 255], 18.0, 0.52)
        .build("morph_crane", "水滴化鹤", 25);
    p.tracks.push(morph);

    // 随风竹叶粒子
    p.tracks.push(
        ParticleTrackBuilder::new(W, H)
            .kind(ParticleKind::Petal)
            .count(26)
            .color([56, 88, 76, 185])
            .secondary_color([92, 126, 108, 160])
            .size(5.0, 11.0)
            .speed(26.0)
            .drift(34.0, 14.0)
            .seed(511)
            .build("leaves_1", "leaves_1", 30),
    );

    p.tracks.push(bitmap_track(
        "fg_frame",
        40,
        fg_frame,
        1.25,
        AnimTrack::constant(Transform2D::default()),
    ));

    // 片头竖排书法标题（锁屏安全区）
    let mut title_v = TextTrackBuilder::new(W, H, "青锋化鹤", 425.0, 96.0)
        .font_path(CJK_FONT)
        .font_size(58.0)
        .color([28, 36, 40, 245])
        .stroke([244, 240, 228, 190], 2.0)
        .align(TextAlign::Center)
        .vertical(true)
        .letter_spacing(10.0)
        .build("title_v", "title_v", 50);
    title_v.screen_space = true;
    title_v.transform = build_tf_track(vec![
        (0.0, Transform2D { opacity: 0.0, ty: 16.0, ..Default::default() }, Easing::EaseOutCubic),
        (16.0, Transform2D { opacity: 1.0, ty: 0.0, ..Default::default() }, Easing::EaseOutCubic),
        (60.0, Transform2D { opacity: 1.0, ..Default::default() }, Easing::EaseInCubic),
        (71.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::Linear),
    ]);
    p.tracks.push(title_v);
    for mut t in make_seal_track("seal_mo", 52, 425.0, 388.0, "墨") {
        t.transform = build_tf_track(vec![
            (0.0, Transform2D { opacity: 0.0, ty: 12.0, ..Default::default() }, Easing::EaseOutCubic),
            (18.0, Transform2D { opacity: 1.0, ty: 0.0, ..Default::default() }, Easing::EaseOutCubic),
            (60.0, Transform2D { opacity: 1.0, ..Default::default() }, Easing::EaseInCubic),
            (71.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::Linear),
        ]);
        p.tracks.push(t);
    }

    p
}

fn build_shot2_wuxia(day_bg: &PathBuf, mid_bamboo: &PathBuf, fg_frame: &PathBuf) -> AnimationProject {
    let mut p = AnimationProject::new("shot2_wuxia", W, H, FPS, SHOT_FRAMES);
    p.camera = Camera2D {
        x: AnimTrack::from_keyframes(
            610.0,
            vec![
                kf(0.0, 610.0, Easing::EaseInOutCubic),
                kf(16.0, 598.0, Easing::EaseInOutCubic),
                kf(32.0, 668.0, Easing::EaseOutCubic),
                kf(54.0, 695.0, Easing::EaseOutCubic),
                kf(71.0, 700.0, Easing::Linear),
            ],
        ),
        y: AnimTrack::from_keyframes(
            372.0,
            vec![
                kf(0.0, 372.0, Easing::EaseInOutCubic),
                kf(28.0, 352.0, Easing::EaseOutCubic),
                kf(54.0, 368.0, Easing::EaseOutCubic),
            ],
        ),
        zoom: AnimTrack::from_keyframes(
            1.08,
            vec![
                kf(0.0, 1.08, Easing::EaseInOutCubic),
                kf(28.0, 1.18, Easing::EaseOutCubic),
                kf(54.0, 1.12, Easing::EaseInOutCubic),
            ],
        ),
        rotation_deg: AnimTrack::constant(0.0),
        focus_depth: AnimTrack::constant(0.0),
        dof_strength: AnimTrack::constant(0.0),
    };
    p.post_process = PostProcess {
        vignette_strength: 0.22,
        ..Default::default()
    };

    p.tracks.push(bitmap_track(
        "day_bg_2",
        0,
        day_bg,
        0.35,
        AnimTrack::constant(Transform2D::default()),
    ));
    p.tracks.push(bitmap_track(
        "mid_bamboo_2",
        10,
        mid_bamboo,
        0.72,
        AnimTrack::constant(Transform2D::default()),
    ));
    p.tracks.push(Track::gobo_shadow_styled(
        "bamboo_gobo_2",
        14,
        W,
        H,
        GoboPattern::TreeCanopy,
        -22.0,
        88.0,
        0.16,
        12.0,
        [22, 38, 42, 255],
    ));

    // 脚底接地接触阴影（同步跟踪剑客重心前冲）
    p.tracks.push(Track {
        id: "contact_shadow".into(),
        name: "contact_shadow".into(),
        z_index: 20,
        transform: build_tf_track(vec![
            (0.0, Transform2D { tx: 0.0, ..Default::default() }, Easing::EaseInOutCubic),
            (16.0, Transform2D { tx: -32.0, sx: 1.08, ..Default::default() }, Easing::EaseInOutCubic),
            (30.0, Transform2D { tx: 155.0, sx: 0.82, opacity: 0.65, ..Default::default() }, Easing::EaseOutCubic),
            (46.0, Transform2D { tx: 215.0, sx: 1.05, opacity: 0.92, ..Default::default() }, Easing::EaseInOutCubic),
            (60.0, Transform2D { tx: 235.0, sx: 1.0, opacity: 0.95, ..Default::default() }, Easing::EaseOutCubic),
            (71.0, Transform2D { tx: 238.0, ..Default::default() }, Easing::Linear),
        ]),
        content: TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![VectorShape::Ellipse {
                cx: 472.0,
                cy: 590.0,
                rx: 76.0,
                ry: 15.0,
                rot_deg: 0.0,
                fill: [20, 30, 32, 118],
                stroke: None,
                stroke_width: 0.0,
            }],
        },
        effects: LayerEffects {
            blur_px: 5.0,
            ..Default::default()
        },
        ..Default::default()
    });

    // 15 骨纯矢量武侠剑客
    p.tracks.push(Track {
        id: "wuxia_rig".into(),
        name: "武侠剑客".into(),
        z_index: 26,
        content: TrackKind::Rigged {
            canvas_w: W,
            canvas_h: H,
            rig: build_wuxia_swordsman_rig(),
        },
        ..Default::default()
    });

    // 剑光弧斩 #1（上挑爆发斩击）
    p.tracks.push(Track {
        id: "slash_1".into(),
        name: "slash_1".into(),
        z_index: 32,
        blend_mode: BlendMode::Screen,
        content: TrackKind::CelFx {
            params: CelFxParams {
                canvas_w: W,
                canvas_h: H,
                kind: CelFxKind::SlashArc,
                start_frame: 22,
                duration_frames: 14,
                origin_uv: [0.56, 0.56],
                lit_color: [242, 255, 252, 255],
                shade_color: [108, 212, 206, 235],
                outline_color: [24, 62, 74, 210],
                count: 3,
                scale: 1.35,
                seed: 701,
            },
        },
        ..Default::default()
    });

    // 金青火星飞溅
    p.tracks.push(Track {
        id: "sparks_1".into(),
        name: "sparks_1".into(),
        z_index: 33,
        blend_mode: BlendMode::Screen,
        content: TrackKind::CelFx {
            params: CelFxParams {
                canvas_w: W,
                canvas_h: H,
                kind: CelFxKind::CelSparks,
                start_frame: 25,
                duration_frames: 15,
                origin_uv: [0.60, 0.52],
                lit_color: [255, 246, 198, 255],
                shade_color: [122, 224, 212, 230],
                outline_color: [34, 72, 78, 190],
                count: 14,
                scale: 1.15,
                seed: 702,
            },
        },
        ..Default::default()
    });

    // 剑光弧斩 #2（二段旋斩收锋）
    p.tracks.push(Track {
        id: "slash_2".into(),
        name: "slash_2".into(),
        z_index: 34,
        blend_mode: BlendMode::Screen,
        content: TrackKind::CelFx {
            params: CelFxParams {
                canvas_w: W,
                canvas_h: H,
                kind: CelFxKind::SlashArc,
                start_frame: 44,
                duration_frames: 14,
                origin_uv: [0.64, 0.58],
                lit_color: [255, 252, 236, 255],
                shade_color: [148, 224, 216, 230],
                outline_color: [28, 56, 68, 200],
                count: 3,
                scale: 1.25,
                seed: 703,
            },
        },
        ..Default::default()
    });

    // 激荡竹叶
    p.tracks.push(
        ParticleTrackBuilder::new(W, H)
            .kind(ParticleKind::Petal)
            .count(34)
            .color([48, 82, 68, 200])
            .secondary_color([86, 128, 106, 175])
            .size(5.0, 12.0)
            .speed(34.0)
            .drift(78.0, 20.0)
            .seed(704)
            .build("leaves_2", "leaves_2", 36),
    );

    p.tracks.push(bitmap_track(
        "fg_frame_2",
        42,
        fg_frame,
        1.28,
        AnimTrack::constant(Transform2D::default()),
    ));
    p
}

fn build_shot3_moon(night_bg: &PathBuf, fg_frame: &PathBuf) -> AnimationProject {
    let mut p = AnimationProject::new("shot3_moon", W, H, FPS, SHOT_FRAMES);
    p.camera = Camera2D {
        x: AnimTrack::constant(640.0),
        y: AnimTrack::from_keyframes(
            368.0,
            vec![
                kf(0.0, 368.0, Easing::EaseInOutCubic),
                kf(71.0, 354.0, Easing::EaseInOutCubic),
            ],
        ),
        zoom: AnimTrack::from_keyframes(
            1.05,
            vec![
                kf(0.0, 1.05, Easing::EaseInOutCubic),
                kf(71.0, 1.00, Easing::EaseInOutCubic),
            ],
        ),
        rotation_deg: AnimTrack::constant(0.0),
        focus_depth: AnimTrack::constant(0.0),
        dof_strength: AnimTrack::constant(0.0),
    };
    p.post_process = PostProcess {
        vignette_strength: 0.24,
        ..Default::default()
    };

    p.tracks.push(bitmap_track(
        "night_bg",
        0,
        night_bg,
        0.35,
        AnimTrack::constant(Transform2D::default()),
    ));

    // 鹤归明月：缓动 VectorMorph（飞鹤斜掠升空 -> 化为皎洁明月）
    let morph_moon = VectorMorphBuilder::new(W, H)
        .keyframe_eased(
            0.0,
            morph_flying_bird(340.0, 385.0, 210.0, 0.68),
            [244, 246, 236, 250],
            Some([180, 212, 218, 200]),
            2.0,
            Easing::EaseInOutCubic,
        )
        .keyframe_eased(
            24.0,
            morph_flying_bird(585.0, 265.0, 185.0, -0.52),
            [252, 248, 230, 252],
            Some([220, 226, 210, 180]),
            1.6,
            Easing::EaseInOutCubic,
        )
        .keyframe_eased(
            52.0,
            morph_full_moon(640.0, 230.0, 84.0),
            [254, 246, 216, 255],
            None,
            0.0,
            Easing::EaseInOutCubic,
        )
        .keyframe_eased(
            71.0,
            morph_full_moon(640.0, 230.0, 86.0),
            [255, 248, 222, 255],
            None,
            0.0,
            Easing::EaseInOutCubic,
        )
        .outer_glow([255, 242, 198, 255], 26.0, 0.72)
        .build("morph_moon", "鹤归明月", 20);
    p.tracks.push(morph_moon);

    // 湖面月影水波倒影
    p.tracks.push(Track::water_reflection_tinted(
        "moon_water",
        28,
        W,
        H,
        0.72,
        0.48,
        [28, 48, 66, 255],
        6.5,
        1.1,
    ));

    // 星尘微光
    let mut ff = ParticleTrackBuilder::new(W, H)
        .kind(ParticleKind::Bokeh)
        .count(24)
        .color([255, 242, 196, 185])
        .secondary_color([186, 224, 232, 130])
        .size(3.0, 7.0)
        .speed(12.0)
        .drift(10.0, -12.0)
        .seed(808)
        .build("fireflies", "fireflies", 32);
    ff.blend_mode = BlendMode::Screen;
    p.tracks.push(ff);

    p.tracks.push(bitmap_track(
        "fg_frame_3",
        38,
        fg_frame,
        1.2,
        AnimTrack::constant(Transform2D {
            opacity: 0.75,
            ..Default::default()
        }),
    ));

    // 片尾标题 + 英文副标 + 朱印
    let mut end_title = TextTrackBuilder::new(W, H, "青 锋 化 鹤", 640.0, 514.0)
        .font_path(CJK_FONT)
        .font_size(56.0)
        .color([252, 246, 232, 255])
        .stroke([18, 30, 44, 210], 2.2)
        .align(TextAlign::Center)
        .letter_spacing(6.0)
        .build("end_title", "end_title", 50);
    end_title.screen_space = true;
    end_title.transform = build_tf_track(vec![
        (0.0, Transform2D { opacity: 0.0, ty: 12.0, ..Default::default() }, Easing::EaseOutCubic),
        (28.0, Transform2D { opacity: 0.0, ty: 12.0, ..Default::default() }, Easing::EaseOutCubic),
        (46.0, Transform2D { opacity: 1.0, ty: 0.0, ..Default::default() }, Easing::EaseOutCubic),
    ]);
    p.tracks.push(end_title);

    let mut end_sub = TextTrackBuilder::new(W, H, "Pure Yanshi Native Brush, Eased Morph & 2D Rig", 640.0, 622.0)
        .font_path(LAT_FONT)
        .font_size(28.0)
        .color([224, 234, 238, 245])
        .stroke([14, 24, 36, 180], 1.4)
        .align(TextAlign::Center)
        .letter_spacing(1.2)
        .build("end_sub", "end_sub", 51);
    end_sub.screen_space = true;
    end_sub.transform = build_tf_track(vec![
        (0.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::EaseOutCubic),
        (36.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::EaseOutCubic),
        (54.0, Transform2D { opacity: 0.92, ..Default::default() }, Easing::EaseOutCubic),
    ]);
    p.tracks.push(end_sub);
    for mut t in make_seal_track("seal_xia", 52, 858.0, 540.0, "侠") {
        t.transform = build_tf_track(vec![
            (0.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::EaseOutCubic),
            (34.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::EaseOutCubic),
            (50.0, Transform2D { opacity: 1.0, ..Default::default() }, Easing::EaseOutCubic),
        ]);
        p.tracks.push(t);
    }

    p
}

fn main() {
    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).expect("create output dir");
    let scenery_dir = PathBuf::from("/tmp/yanshi_native_brush_wuxia");
    let (day_bg, mid_bamboo, fg_frame, night_bg) = paint_native_scenery(&scenery_dir);

    let s1 = build_shot1_morph(&day_bg, &mid_bamboo, &fg_frame);
    let s2 = build_shot2_wuxia(&day_bg, &mid_bamboo, &fg_frame);
    let s3 = build_shot3_moon(&night_bg, &fg_frame);

    for (name, proj) in [("shot1", &s1), ("shot2", &s2), ("shot3", &s3)] {
        let diag = audit_project_diagnostics(proj);
        println!(
            "[{name}] grade={} cached={} dynamic={} heavy={:?} warnings={:?}",
            diag.performance_grade,
            diag.cached_tracks,
            diag.dynamic_tracks,
            diag.heavy_tracks,
            diag.layout_warnings
        );
    }

    // 合成 9 秒国风武侠 Foley 音轨
    let wav_path = scenery_dir.join("native_brush_morph_wuxia_9s.wav");
    let cues = vec![
        FoleyCue { kind: FoleyKind::BambooWind, time_sec: 0.0, duration_sec: 9.0, gain: 0.36, pitch: 1.0, pan: 0.0 },
        FoleyCue { kind: FoleyKind::GuqinPluck, time_sec: 0.2, duration_sec: 2.2, gain: 0.82, pitch: 1.0, pan: -0.2 },
        FoleyCue { kind: FoleyKind::GuqinPluck, time_sec: 1.2, duration_sec: 2.0, gain: 0.78, pitch: 1.25, pan: 0.15 },
        FoleyCue { kind: FoleyKind::JadeChime, time_sec: 2.2, duration_sec: 1.8, gain: 0.65, pitch: 1.15, pan: 0.25 },
        FoleyCue { kind: FoleyKind::ClapperWood, time_sec: 3.55, duration_sec: 0.35, gain: 0.85, pitch: 1.0, pan: -0.15 },
        FoleyCue { kind: FoleyKind::SwordSlash, time_sec: 3.92, duration_sec: 0.65, gain: 1.05, pitch: 1.08, pan: 0.1 },
        FoleyCue { kind: FoleyKind::SwordSlash, time_sec: 4.82, duration_sec: 0.65, gain: 0.98, pitch: 0.95, pan: 0.22 },
        FoleyCue { kind: FoleyKind::PekingGong, time_sec: 5.55, duration_sec: 2.2, gain: 0.72, pitch: 1.0, pan: 0.0 },
        FoleyCue { kind: FoleyKind::GuqinPluck, time_sec: 6.4, duration_sec: 2.4, gain: 0.84, pitch: 0.88, pan: -0.1 },
        FoleyCue { kind: FoleyKind::JadeChime, time_sec: 7.4, duration_sec: 1.8, gain: 0.76, pitch: 1.0, pan: 0.0 },
    ];
    render_foley_wav(&cues, 9.0, &wav_path).expect("render foley wav");

    let seq = ShotSequence::new("青锋化鹤 · Pure Native Brush, Morph & Rig", W, H, FPS)
        .with_shot(ShotClip::new("水墨化形", s1).with_transition(
            TransitionKind::InkWashWipe,
            10,
            [24, 38, 44, 255],
        ))
        .with_shot(ShotClip::new("竹林舞剑", s2).with_transition(
            TransitionKind::InkWashWipe,
            10,
            [18, 30, 44, 255],
        ))
        .with_shot(ShotClip::new("鹤归明月", s3))
        .with_audio(AudioClip { path: wav_path.to_string_lossy().into_owned(), start_sec: 0.0, trim_in_sec: 0.0, duration_sec: None, volume: 1.0, fade_in_sec: 0.15, fade_out_sec: 0.35, loop_audio: false });

    let mp4_path = out_dir.join("native_brush_morph_wuxia_9s.mp4");
    let qa_path = out_dir.join("native_brush_morph_wuxia_9s_seq_qa.png");
    export_qa_sequence_sheet(&seq, &qa_path, 480).expect("export qa sequence sheet");
    export_shot_sequence(
        &seq,
        &mp4_path,
        ExportOptions {
            format: ExportFormat::Mp4H264,
            crf: 17,
            ..Default::default()
        },
        None,
    )
    .expect("export mp4 with audio");
    println!("Exported MP4: {}", mp4_path.display());
    println!("Exported QA:  {}", qa_path.display());
}
