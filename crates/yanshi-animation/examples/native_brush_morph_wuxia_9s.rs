//! 《青锋化鹤 · Commercial Pure-Native Ink-Wash Wuxia PV》— 100% 纯偃师原生 9 秒三镜头商业级水墨动画。
//!
//! 零外部位图、零第三方生图，全部画面由偃师引擎原生能力精绘合成：
//! 1. **青绿泼墨层峦山水（`NativePaintCanvas`）**：宣纸纤维肌理 + 5 层分形斧劈皴山脉 + 多频 fBm 流动云海 + 非对称写意飞白竹林；
//! 2. **精绘光影角色部件 + 15 骨 `Rig2D` 骨骼表演**：用 `NativePaintCanvas` 离屏精绘带明暗渐变、金边受光、衣褶墨线、俊朗眉眼与青锋宝剑的高清透明部件，挂载至 `Rig2D` 骨骼与 `SkinnedRibbon` 弹簧物理红绸/披风；
//! 3. **电影级光影与特效**：`Track::volumetric_rays` 丁达尔林间晨光、`Track::gobo_shadow_styled` 柔和树影、双层缓动 `VectorMorph`、`CelFxKind::SlashArc` / `CelSparks` 与 `WaterReflection` 湖面月影倒影。

use std::path::{Path, PathBuf};
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence, morph_droplet,
    morph_flying_bird, morph_full_moon, morph_lotus_petal, render_foley_wav, AnimTrack,
    AnimationProject, AudioClip, BlendMode, BoneAttachmentShape, BoneDef, Camera2D, CelFxKind,
    CelFxParams, Easing, ExportFormat, ExportOptions, FoleyCue, FoleyKind, GoboPattern, Keyframe,
    LayerEffects, NativePaintCanvas, ParticleKind, ParticleTrackBuilder, PostProcess, Rig2D,
    ShotClip, ShotSequence, SpringBoneConfig, TextAlign, TextTrackBuilder, Track, TrackKind,
    Transform2D, TransitionKind, VectorMorphBuilder, VectorShape,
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
    let default = keys.first().map(|(_, v, _)| *v).unwrap_or_default();
    let kfs = keys.into_iter().map(|(f, v, e)| Keyframe::new(f, v, e)).collect();
    AnimTrack::from_keyframes(default, kfs)
}

fn build_f32_track(keys: Vec<(f32, f32, Easing)>) -> AnimTrack<f32> {
    let default = keys.first().map(|(_, v, _)| *v).unwrap_or(0.0);
    let kfs = keys.into_iter().map(|(f, v, e)| Keyframe::new(f, v, e)).collect();
    AnimTrack::from_keyframes(default, kfs)
}

/// 绘制一丛自然飘逸的国画飞白竹叶（非对称个字/介字撇叶，杜绝机械扇形）。
fn paint_bamboo_cluster(
    c: &mut NativePaintCanvas,
    cx: f32,
    cy: f32,
    dir: f32,
    scale: f32,
    col: [u8; 3],
    opacity: f32,
    seed: u64,
) {
    // 细枝
    let bx = cx + dir * 26.0 * scale;
    let by = cy - 16.0 * scale;
    c.paint_tapered_calligraphy_stroke(
        &[[cx, cy, 0.45], [bx, by, 0.22]],
        col,
        3.2 * scale,
        opacity * 0.85,
        0.15,
        seed,
    );

    // 5 片长短/俯仰各异的锐利柳叶形竹叶
    let specs: &[(f32, f32, f32, f32)] = &[
        (0.0, -0.35, 76.0, 12.0),
        (0.25, 0.12, 92.0, 14.5),
        (0.55, 0.48, 84.0, 13.0),
        (0.85, 0.86, 68.0, 11.0),
        (0.40, -0.72, 58.0, 9.5),
    ];
    for (i, &(t_off, ang_off, len, wid)) in specs.iter().enumerate() {
        let sx = cx + (bx - cx) * t_off;
        let sy = cy + (by - cy) * t_off;
        let base_ang = if dir >= 0.0 { 0.22 } else { std::f32::consts::PI - 0.22 };
        let ang = base_ang + ang_off * if dir >= 0.0 { 1.0 } else { -1.0 };
        let l = len * scale;
        let mx = sx + ang.cos() * l * 0.48;
        let my = sy + ang.sin() * l * 0.48 + 4.0 * scale;
        let ex = sx + ang.cos() * l;
        let ey = sy + ang.sin() * l + 22.0 * scale; // 叶尖自然下垂
        c.paint_tapered_calligraphy_stroke(
            &[[sx, sy, 0.12], [mx, my, 1.0], [ex, ey, 0.05]],
            col,
            wid * scale,
            opacity,
            0.22,
            seed + 13 * (i as u64 + 1),
        );
    }
}

/// 绘制一根带微弧度、竹节顿笔与不对称枝叶的写意竹竿。
#[allow(clippy::too_many_arguments)]
fn paint_organic_bamboo_stalk(
    c: &mut NativePaintCanvas,
    x_bottom: f32,
    lean_px: f32,
    thickness: f32,
    col: [u8; 3],
    joint_col: [u8; 3],
    opacity: f32,
    leaf_dir: f32,
    seed: u64,
) {
    let segs = 6;
    for s in 0..segs {
        let t0 = s as f32 / segs as f32;
        let t1 = (s + 1) as f32 / segs as f32;
        // 微微弯曲的竹竿曲线（二次弧度）
        let x0 = x_bottom + lean_px * t0 * t0;
        let y0 = 740.0 - t0 * 760.0;
        let x1 = x_bottom + lean_px * t1 * t1;
        let y1 = 740.0 - t1 * 760.0;
        let xm = (x0 + x1) * 0.5 + lean_px * 0.02;
        let ym = (y0 + y1) * 0.5;
        let w = thickness * (1.0 - t0 * 0.28);
        c.paint_tapered_calligraphy_stroke(
            &[[x0, y0, 0.96], [xm, ym, 0.84], [x1, y1, 0.98]],
            col,
            w,
            opacity,
            0.14,
            seed + s as u64 * 23,
        );
        // 浓墨竹节顿笔
        c.paint_tapered_calligraphy_stroke(
            &[[x1 - w * 0.65, y1 + 1.0, 0.5], [x1, y1 - 0.5, 1.0], [x1 + w * 0.65, y1 + 1.0, 0.5]],
            joint_col,
            (w * 0.34).max(2.5),
            (opacity * 1.1).min(1.0),
            0.05,
            seed + 200 + s as u64,
        );
        // 仅在上中段非对称生出枝叶，留出通透画面空间
        if s == 2 || s == 4 || (s == 3 && seed % 2 == 0) {
            paint_bamboo_cluster(
                c,
                x1,
                y1,
                leaf_dir,
                0.78 + (thickness / 18.0) * 0.45,
                col,
                opacity * 0.92,
                seed + 500 + s as u64 * 37,
            );
        }
    }
}

/// 生成 4 张商业级纯原生青绿山水/竹林/月夜分层画布。
fn paint_native_scenery(dir: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    std::fs::create_dir_all(dir).expect("create scenery dir");
    let day_bg = dir.join("native_day_mountains.png");
    let mid_bamboo = dir.join("native_mid_bamboo.png");
    let fg_frame = dir.join("native_fg_rock_bamboo.png");
    let night_bg = dir.join("native_night_mountains.png");

    // 1. 宣纸青绿金墨层峦山水（5 层山脉 + 3 层流动云海 + 石阶平台）
    let mut c_day = NativePaintCanvas::new(W, H);
    c_day
        .fill_vertical_gradient([236, 226, 202, 255], [208, 214, 206, 255])
        // 晨曦暖金天光（右上黄金分割点）
        .paint_radial_glow(960.0, 155.0, 420.0, [255, 238, 192, 145])
        .paint_radial_glow(960.0, 155.0, 180.0, [255, 250, 232, 130])
        // 第 1 层：极远淡青烟山
        .paint_ink_mountain_ridge(355.0, 195.0, [118, 142, 146], [224, 224, 212], [244, 224, 184], 160.0, 0.52, 1001)
        .paint_mist_sea(375.0, 75.0, [242, 238, 226, 150], 1002)
        // 第 2 层：中远石青层峰
        .paint_ink_mountain_ridge(445.0, 215.0, [74, 106, 112], [216, 222, 214], [224, 196, 146], 185.0, 0.78, 1003)
        .paint_mist_sea(468.0, 82.0, [238, 236, 226, 175], 1004)
        // 第 3 层：中近石绿黛峰（强斧劈皴肌理）
        .paint_ink_mountain_ridge(538.0, 180.0, [42, 68, 74], [198, 210, 204], [186, 168, 122], 170.0, 0.92, 1005)
        .paint_mist_sea(548.0, 70.0, [234, 234, 224, 185], 1006)
        // 底部古青石台地面（带岩石皴纹与微雾过渡）
        .paint_filled_polygon_gradient(
            &[
                [0.0, 588.0],
                [320.0, 578.0],
                [690.0, 582.0],
                [1020.0, 576.0],
                [1280.0, 586.0],
                [1280.0, 720.0],
                [0.0, 720.0],
            ],
            [72, 86, 84, 255],
            [32, 42, 44, 255],
        )
        .paint_mist_sea(582.0, 32.0, [226, 230, 220, 140], 1007)
        // 石台干笔墨纹
        .paint_tapered_calligraphy_stroke(
            &[[80.0, 616.0, 0.3], [360.0, 608.0, 0.85], [640.0, 618.0, 0.5], [960.0, 610.0, 0.25]],
            [24, 34, 36],
            8.0,
            0.45,
            0.55,
            1008,
        )
        .apply_xuan_paper_grain(0.11, 1009);
    c_day.save_png(&day_bg).expect("save day_bg");

    // 2. 中景非对称写意竹林（远淡近浓，留出中间开阔的表演舞台！）
    let mut c_bam = NativePaintCanvas::new(W, H);
    // 远景淡墨竹（左侧与极右侧）
    paint_organic_bamboo_stalk(&mut c_bam, 85.0, 42.0, 9.0, [86, 112, 104], [58, 80, 74], 0.48, 1.0, 2001);
    paint_organic_bamboo_stalk(&mut c_bam, 215.0, -28.0, 8.5, [92, 118, 110], [64, 86, 80], 0.42, 1.0, 2002);
    paint_organic_bamboo_stalk(&mut c_bam, 1125.0, -48.0, 9.5, [82, 108, 100], [56, 78, 72], 0.48, -1.0, 2003);
    // 中景浓墨主竹（微倾弧度，自然疏密错落）
    paint_organic_bamboo_stalk(&mut c_bam, 142.0, 56.0, 15.0, [34, 56, 50], [18, 32, 30], 0.90, 1.0, 2004);
    paint_organic_bamboo_stalk(&mut c_bam, 1192.0, -64.0, 16.5, [28, 48, 44], [14, 26, 24], 0.92, -1.0, 2005);
    c_bam.save_png(&mid_bamboo).expect("save mid_bamboo");

    // 3. 前景墨岩 + 右上垂竹枝（带轻柔景深散焦，强烈电影纵深）
    let mut c_fg = NativePaintCanvas::new(W, H);
    c_fg
        .paint_filled_polygon_gradient(
            &[
                [-20.0, 725.0],
                [-20.0, 625.0],
                [95.0, 610.0],
                [210.0, 650.0],
                [310.0, 725.0],
            ],
            [24, 34, 36, 245],
            [10, 16, 18, 255],
        )
        .paint_filled_polygon_gradient(
            &[
                [980.0, 725.0],
                [1085.0, 648.0],
                [1205.0, 608.0],
                [1300.0, 622.0],
                [1300.0, 725.0],
            ],
            [22, 32, 34, 245],
            [10, 16, 18, 255],
        );
    // 右上垂落的浓墨竹枝
    paint_bamboo_cluster(&mut c_fg, 1245.0, 48.0, -1.0, 1.45, [18, 28, 28], 0.92, 3001);
    paint_bamboo_cluster(&mut c_fg, 1145.0, 82.0, -1.0, 1.20, [22, 34, 34], 0.85, 3002);
    c_fg.blur(1.8);
    c_fg.save_png(&fg_frame).expect("save fg_frame");

    // 4. 月夜青黛层峰（肌理明月 + 多层月色远峰 + 细腻云岚）
    let mut c_night = NativePaintCanvas::new(W, H);
    c_night
        .fill_vertical_gradient([10, 18, 32, 255], [28, 48, 66, 255])
        // 细腻繁星点缀
        .paint_radial_glow(640.0, 235.0, 380.0, [146, 184, 206, 48])
        .paint_ink_mountain_ridge(425.0, 165.0, [32, 54, 72], [44, 70, 88], [164, 198, 212], 145.0, 0.72, 4001)
        .paint_mist_sea(452.0, 56.0, [142, 174, 192, 72], 4002)
        .paint_ink_mountain_ridge(498.0, 138.0, [16, 30, 44], [24, 42, 58], [116, 152, 174], 120.0, 0.92, 4003)
        .paint_mist_sea(508.0, 42.0, [168, 196, 210, 88], 4004)
        // 湖岸暗色剪影
        .paint_filled_polygon_gradient(
            &[[0.0, 518.0], [1280.0, 518.0], [1280.0, 720.0], [0.0, 720.0]],
            [16, 30, 44, 255],
            [8, 16, 26, 255],
        )
        .apply_xuan_paper_grain(0.08, 4005);
    c_night.save_png(&night_bg).expect("save night_bg");

    (day_bg, mid_bamboo, fg_frame, night_bg)
}

/// 纯原生 `NativePaintCanvas` 高清精绘武侠剑客分件贴图（明暗渐变 + 暖金受光边 + 飞白墨线衣褶 + 俊朗头雕 + 青锋名剑）。
struct WuxiaSprites {
    torso: PathBuf,
    skirt: PathBuf,
    head: PathBuf,
    sleeve_back: PathBuf,
    sleeve_front: PathBuf,
    leg: PathBuf,
    sword: PathBuf,
    moon_overlay: PathBuf,
}

fn paint_wuxia_sprites(dir: &Path) -> WuxiaSprites {
    std::fs::create_dir_all(dir).expect("create sprites dir");
    let ink = [16, 22, 28];

    // 1. 上身青衫汉服（180x140，骨骼沿 +X 方向，y=70 为中轴）
    let torso = dir.join("sprite_torso.png");
    {
        let mut c = NativePaintCanvas::new(180, 140);
        // 主袍体（石青深浅渐变 + 右侧暖金受光）
        c.paint_filled_polygon_gradient(
            &[
                [18.0, 34.0],
                [146.0, 26.0],
                [162.0, 56.0],
                [158.0, 108.0],
                [22.0, 104.0],
            ],
            [62, 104, 120, 255],
            [24, 46, 62, 255],
        )
        // 白色交领中衣 + 金色缘边
        .paint_filled_polygon_gradient(
            &[[152.0, 46.0], [154.0, 92.0], [88.0, 82.0], [108.0, 52.0]],
            [248, 244, 232, 255],
            [206, 202, 192, 255],
        )
        // 朱红织锦腰带 + 鎏金带扣
        .paint_filled_polygon_gradient(
            &[[16.0, 32.0], [46.0, 30.0], [46.0, 108.0], [16.0, 106.0]],
            [196, 52, 44, 255],
            [118, 24, 22, 255],
        )
        .paint_filled_polygon_gradient(
            &[[24.0, 58.0], [40.0, 58.0], [40.0, 82.0], [24.0, 82.0]],
            [244, 212, 128, 255],
            [168, 126, 54, 255],
        )
        // 暖金受光缘 + 书法衣褶墨线
        .paint_tapered_calligraphy_stroke(&[[22.0, 34.0, 0.4], [148.0, 28.0, 0.9]], [238, 216, 168], 4.0, 0.65, 0.1, 11)
        .paint_tapered_calligraphy_stroke(&[[52.0, 46.0, 0.25], [102.0, 58.0, 0.9], [146.0, 48.0, 0.2]], ink, 4.2, 0.85, 0.2, 12)
        .paint_tapered_calligraphy_stroke(&[[52.0, 86.0, 0.25], [104.0, 94.0, 0.85], [148.0, 98.0, 0.2]], ink, 4.0, 0.85, 0.2, 13)
        .paint_tapered_calligraphy_stroke(
            &[[18.0, 34.0, 0.7], [148.0, 26.0, 0.95], [160.0, 106.0, 0.85], [20.0, 104.0, 0.7], [18.0, 34.0, 0.6]],
            ink,
            4.5,
            0.92,
            0.12,
            14,
        );
        c.save_png(&torso).expect("save torso");
    }

    // 2. 飘逸下摆战裙（170x140）
    let skirt = dir.join("sprite_skirt.png");
    {
        let mut c = NativePaintCanvas::new(170, 140);
        c.paint_filled_polygon_gradient(
            &[
                [14.0, 36.0],
                [148.0, 16.0],
                [162.0, 74.0],
                [140.0, 124.0],
                [14.0, 102.0],
            ],
            [44, 76, 92, 255],
            [18, 32, 44, 255],
        )
        // 金边滚边 + 墨韵衣纹
        .paint_tapered_calligraphy_stroke(&[[144.0, 20.0, 0.4], [156.0, 74.0, 0.95], [138.0, 120.0, 0.4]], [222, 192, 118], 5.5, 0.85, 0.1, 21)
        .paint_tapered_calligraphy_stroke(&[[28.0, 56.0, 0.2], [96.0, 44.0, 0.9], [148.0, 38.0, 0.2]], ink, 4.2, 0.82, 0.25, 22)
        .paint_tapered_calligraphy_stroke(&[[28.0, 84.0, 0.2], [96.0, 92.0, 0.9], [144.0, 102.0, 0.2]], ink, 4.2, 0.82, 0.25, 23)
        .paint_tapered_calligraphy_stroke(
            &[[14.0, 36.0, 0.6], [148.0, 16.0, 0.9], [162.0, 74.0, 0.9], [140.0, 124.0, 0.8], [14.0, 102.0, 0.6]],
            ink,
            4.2,
            0.9,
            0.12,
            24,
        );
        c.save_png(&skirt).expect("save skirt");
    }

    // 3. 俊朗国漫水墨头雕（140x140，骨骼沿 +X 向上，+Y 为面部朝向右侧！）
    let head = dir.join("sprite_head.png");
    {
        let mut c = NativePaintCanvas::new(140, 140);
        // 颈部 + 清晰下颌侧脸轮廓
        c.paint_filled_polygon_gradient(
            &[
                [18.0, 54.0],
                [44.0, 44.0],
                [92.0, 42.0],
                [108.0, 68.0],
                [96.0, 102.0],
                [66.0, 108.0],
                [42.0, 98.0],
                [22.0, 84.0],
            ],
            [248, 222, 198, 255],
            [216, 178, 152, 255],
        )
        // 侧脸暖影
        .paint_filled_polygon_gradient(
            &[[38.0, 46.0], [72.0, 46.0], [66.0, 94.0], [34.0, 84.0]],
            [196, 154, 134, 110],
            [176, 136, 118, 90],
        )
        // 飘逸墨发 + 高束发髻 + 鬓发丝
        .paint_filled_polygon_gradient(
            &[
                [30.0, 44.0],
                [88.0, 32.0],
                [114.0, 52.0],
                [106.0, 88.0],
                [82.0, 66.0],
                [48.0, 62.0],
                [22.0, 52.0],
            ],
            [32, 38, 48, 255],
            [14, 16, 22, 255],
        )
        // 高束发髻 + 青玉簪
        .paint_filled_polygon_gradient(
            &[[92.0, 20.0], [122.0, 16.0], [128.0, 42.0], [104.0, 52.0], [86.0, 38.0]],
            [34, 40, 52, 255],
            [14, 16, 22, 255],
        )
        .paint_tapered_calligraphy_stroke(&[[90.0, 12.0, 0.7], [128.0, 54.0, 0.5]], [136, 214, 204], 6.0, 0.95, 0.05, 31)
        // 朱红抹额
        .paint_filled_polygon_gradient(
            &[[68.0, 38.0], [82.0, 38.0], [86.0, 98.0], [72.0, 98.0]],
            [208, 48, 42, 255],
            [138, 24, 22, 255],
        )
        // 剑眉 + 凌厉星目 + 高光点 + 鼻梁微影
        .paint_tapered_calligraphy_stroke(&[[68.0, 82.0, 0.3], [74.0, 98.0, 0.95]], ink, 4.2, 0.95, 0.08, 32)
        .paint_tapered_calligraphy_stroke(&[[56.0, 82.0, 0.4], [61.0, 95.0, 1.0]], ink, 5.2, 0.95, 0.05, 33)
        .paint_radial_glow(60.0, 91.0, 2.8, [255, 252, 242, 240])
        // 飘动鬓发
        .paint_tapered_calligraphy_stroke(&[[80.0, 62.0, 0.8], [52.0, 74.0, 0.6], [28.0, 68.0, 0.15]], ink, 6.5, 0.92, 0.25, 34)
        .paint_tapered_calligraphy_stroke(&[[88.0, 42.0, 0.5], [108.0, 68.0, 0.8], [96.0, 102.0, 0.85], [66.0, 108.0, 0.7]], ink, 3.6, 0.88, 0.1, 35);
        c.save_png(&head).expect("save head");
    }

    // 4. 广袖（前/后臂通用精绘飘逸水袖，140x110）
    let sleeve_back = dir.join("sprite_sleeve_back.png");
    let sleeve_front = dir.join("sprite_sleeve_front.png");
    for (path, c_top, c_bot) in [
        (&sleeve_back, [42, 72, 88, 255], [20, 36, 48, 255]),
        (&sleeve_front, [64, 108, 124, 255], [28, 52, 68, 255]),
    ] {
        let mut c = NativePaintCanvas::new(140, 110);
        c.paint_filled_polygon_gradient(
            &[
                [12.0, 32.0],
                [114.0, 28.0],
                [118.0, 68.0],
                [72.0, 94.0],
                [16.0, 76.0],
            ],
            c_top,
            c_bot,
        )
        // 袖口白边 + 金丝
        .paint_filled_polygon_gradient(
            &[[106.0, 28.0], [118.0, 28.0], [120.0, 68.0], [108.0, 70.0]],
            [244, 238, 224, 255],
            [196, 188, 174, 255],
        )
        // 手掌
        .paint_filled_polygon_gradient(
            &[[116.0, 40.0], [134.0, 44.0], [134.0, 60.0], [116.0, 62.0]],
            [244, 218, 194, 255],
            [208, 172, 148, 255],
        )
        .paint_tapered_calligraphy_stroke(&[[24.0, 48.0, 0.25], [76.0, 64.0, 0.85], [108.0, 56.0, 0.2]], ink, 3.8, 0.8, 0.2, 41)
        .paint_tapered_calligraphy_stroke(
            &[[12.0, 32.0, 0.6], [116.0, 28.0, 0.9], [118.0, 68.0, 0.85], [72.0, 94.0, 0.8], [16.0, 76.0, 0.6]],
            ink,
            4.0,
            0.9,
            0.12,
            42,
        );
        c.save_png(path).expect("save sleeve");
    }

    // 5. 战裤与云纹长靴（140x76）
    let leg = dir.join("sprite_leg.png");
    {
        let mut c = NativePaintCanvas::new(140, 76);
        c.paint_filled_polygon_gradient(
            &[[10.0, 20.0], [118.0, 22.0], [132.0, 54.0], [110.0, 58.0], [10.0, 54.0]],
            [38, 52, 64, 255],
            [16, 22, 28, 255],
        )
        .paint_tapered_calligraphy_stroke(&[[76.0, 22.0, 0.6], [76.0, 56.0, 0.6]], [212, 182, 112], 4.5, 0.85, 0.08, 51)
        .paint_tapered_calligraphy_stroke(
            &[[10.0, 20.0, 0.7], [118.0, 22.0, 0.9], [132.0, 54.0, 0.9], [110.0, 58.0, 0.8], [10.0, 54.0, 0.7]],
            ink,
            3.8,
            0.9,
            0.1,
            52,
        );
        c.save_png(&leg).expect("save leg");
    }

    // 6. 青锋名剑（340x80，鎏金莲花剑格 + 寒玉双面剑脊 + 青光剑气）
    let sword = dir.join("sprite_sword.png");
    {
        let mut c = NativePaintCanvas::new(340, 80);
        // 微微剑气青晕
        c.paint_radial_glow(190.0, 40.0, 125.0, [132, 228, 222, 62])
            // 剑柄（缠墨绳 + 剑首金球）
            .paint_filled_polygon_gradient(
                &[[14.0, 34.0], [64.0, 34.0], [64.0, 46.0], [14.0, 46.0]],
                [64, 46, 36, 255],
                [28, 20, 16, 255],
            )
            // 鎏金莲花剑格
            .paint_filled_polygon_gradient(
                &[[58.0, 18.0], [76.0, 26.0], [76.0, 54.0], [58.0, 62.0], [64.0, 40.0]],
                [248, 218, 134, 255],
                [162, 118, 48, 255],
            )
            // 剑刃上半受光面（冷白青光）
            .paint_filled_polygon_gradient(
                &[[74.0, 30.0], [292.0, 34.0], [332.0, 40.0], [74.0, 40.0]],
                [252, 255, 255, 255],
                [196, 236, 240, 255],
            )
            // 剑刃下半暗面（青钢寒意）
            .paint_filled_polygon_gradient(
                &[[74.0, 40.0], [332.0, 40.0], [292.0, 46.0], [74.0, 50.0]],
                [142, 194, 208, 255],
                [78, 124, 144, 255],
            )
            // 锋利剑脊高光 + 外缘墨线
            .paint_tapered_calligraphy_stroke(&[[76.0, 40.0, 0.85], [322.0, 40.0, 0.2]], [255, 255, 255], 2.8, 0.95, 0.0, 61)
            .paint_tapered_calligraphy_stroke(
                &[[74.0, 30.0, 0.7], [292.0, 34.0, 0.85], [332.0, 40.0, 0.9], [292.0, 46.0, 0.85], [74.0, 50.0, 0.7]],
                [38, 68, 84],
                2.6,
                0.88,
                0.05,
                62,
            );
        c.save_png(&sword).expect("save sword");
    }

    // 7. 精绘桂影月轮透明叠层（供镜头三形变收束后显现真实月海肌理）
    let moon_overlay = dir.join("sprite_textured_moon.png");
    {
        let mut c = NativePaintCanvas::new(W, H);
        c.paint_textured_moon(640.0, 230.0, 84.0, [255, 248, 224], [198, 186, 152], 909);
        c.save_png(&moon_overlay).expect("save moon_overlay");
    }

    WuxiaSprites {
        torso,
        skirt,
        head,
        sleeve_back,
        sleeve_front,
        leg,
        sword,
        moon_overlay,
    }
}

/// 构造 15 骨商业精绘武侠剑客（Sprite 高清原生分件 + SkinnedRibbon 弹簧物理红绸发带与墨色披风）。
fn build_wuxia_swordsman_rig(sp: &WuxiaSprites) -> Rig2D {
    let ink = [16, 22, 28, 255];
    let sash_red = [188, 42, 36, 255];
    let cloak_col = [26, 44, 58, 235];

    let root_x = build_f32_track(vec![
        (0.0, 0.0, Easing::EaseInOutCubic),
        (16.0, -38.0, Easing::EaseInOutCubic),
        (30.0, 168.0, Easing::EaseOutCubic),
        (46.0, 235.0, Easing::EaseInOutCubic),
        (60.0, 255.0, Easing::EaseOutCubic),
        (71.0, 258.0, Easing::Linear),
    ]);
    let root_y = build_f32_track(vec![
        (0.0, 0.0, Easing::EaseInOutCubic),
        (16.0, 24.0, Easing::EaseInOutCubic),
        (28.0, -34.0, Easing::EaseOutCubic),
        (42.0, 14.0, Easing::EaseInOutCubic),
        (56.0, 2.0, Easing::EaseOutCubic),
        (71.0, 4.0, Easing::Linear),
    ]);

    let pelvis = BoneDef::new(
        "pelvis",
        None,
        460.0,
        482.0,
        24.0,
        build_f32_track(vec![
            (0.0, -90.0, Easing::EaseInOutCubic),
            (16.0, -74.0, Easing::EaseInOutCubic),
            (30.0, -64.0, Easing::EaseOutCubic),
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
        92.0,
        build_f32_track(vec![
            (0.0, 8.0, Easing::EaseInOutCubic),
            (16.0, 20.0, Easing::EaseInOutCubic),
            (30.0, 26.0, Easing::EaseOutCubic),
            (46.0, -10.0, Easing::EaseInOutCubic),
            (62.0, 4.0, Easing::EaseOutCubic),
        ]),
    );

    let head = BoneDef::new(
        "head",
        Some("torso"),
        92.0,
        0.0,
        42.0,
        build_f32_track(vec![
            (0.0, -8.0, Easing::EaseInOutCubic),
            (16.0, -16.0, Easing::EaseInOutCubic),
            (30.0, -20.0, Easing::EaseOutCubic),
            (46.0, 8.0, Easing::EaseInOutCubic),
            (62.0, -4.0, Easing::EaseOutCubic),
        ]),
    );

    // 弹簧物理红绸发带 + 飘扬墨青披风（双柔性 SkinnedRibbon！）
    let hb1 = BoneDef::new("headband_1", Some("head"), 20.0, -16.0, 48.0, AnimTrack::constant(-160.0))
        .with_spring(SpringBoneConfig::soft_sway(18.0, 2.3, 77));
    let hb2 = BoneDef::new("headband_2", Some("headband_1"), 48.0, 0.0, 56.0, AnimTrack::constant(-14.0))
        .with_spring(SpringBoneConfig::soft_sway(24.0, 2.8, 88));

    let cloak1 = BoneDef::new("cloak_1", Some("torso"), 78.0, -16.0, 66.0, AnimTrack::constant(-142.0))
        .with_spring(SpringBoneConfig::soft_sway(14.0, 1.7, 91));
    let cloak2 = BoneDef::new("cloak_2", Some("cloak_1"), 66.0, 0.0, 72.0, AnimTrack::constant(-8.0))
        .with_spring(SpringBoneConfig::soft_sway(20.0, 2.1, 92));

    let skirt = BoneDef::new(
        "robe_skirt",
        Some("pelvis"),
        0.0,
        0.0,
        78.0,
        build_f32_track(vec![
            (0.0, 178.0, Easing::EaseInOutCubic),
            (16.0, 194.0, Easing::EaseInOutCubic),
            (30.0, 218.0, Easing::EaseOutCubic),
            (46.0, 172.0, Easing::EaseInOutCubic),
            (62.0, 184.0, Easing::EaseOutCubic),
        ]),
    )
    .with_spring(SpringBoneConfig::soft_sway(12.0, 1.9, 99));

    let thigh_l = BoneDef::new(
        "thigh_l",
        Some("pelvis"),
        -6.0,
        -8.0,
        62.0,
        build_f32_track(vec![
            (0.0, 212.0, Easing::EaseInOutCubic),
            (16.0, 226.0, Easing::EaseInOutCubic),
            (30.0, 236.0, Easing::EaseOutCubic),
            (46.0, 206.0, Easing::EaseInOutCubic),
            (62.0, 214.0, Easing::EaseOutCubic),
        ]),
    );
    let shin_l = BoneDef::new(
        "shin_l",
        Some("thigh_l"),
        62.0,
        0.0,
        60.0,
        build_f32_track(vec![
            (0.0, -28.0, Easing::EaseInOutCubic),
            (16.0, -46.0, Easing::EaseInOutCubic),
            (30.0, -22.0, Easing::EaseOutCubic),
            (46.0, -24.0, Easing::EaseInOutCubic),
            (62.0, -26.0, Easing::EaseOutCubic),
        ]),
    );

    let thigh_r = BoneDef::new(
        "thigh_r",
        Some("pelvis"),
        -6.0,
        8.0,
        62.0,
        build_f32_track(vec![
            (0.0, 146.0, Easing::EaseInOutCubic),
            (16.0, 130.0, Easing::EaseInOutCubic),
            (30.0, 118.0, Easing::EaseOutCubic),
            (46.0, 142.0, Easing::EaseInOutCubic),
            (62.0, 148.0, Easing::EaseOutCubic),
        ]),
    );
    let shin_r = BoneDef::new(
        "shin_r",
        Some("thigh_r"),
        62.0,
        0.0,
        60.0,
        build_f32_track(vec![
            (0.0, 32.0, Easing::EaseInOutCubic),
            (16.0, 48.0, Easing::EaseInOutCubic),
            (30.0, 54.0, Easing::EaseOutCubic),
            (46.0, 34.0, Easing::EaseInOutCubic),
            (62.0, 30.0, Easing::EaseOutCubic),
        ]),
    );

    let uarm_l = BoneDef::new(
        "upper_arm_l",
        Some("torso"),
        76.0,
        -10.0,
        48.0,
        build_f32_track(vec![
            (0.0, -142.0, Easing::EaseInOutCubic),
            (16.0, -120.0, Easing::EaseInOutCubic),
            (30.0, -172.0, Easing::EaseOutCubic),
            (46.0, -135.0, Easing::EaseInOutCubic),
            (62.0, -150.0, Easing::EaseOutCubic),
        ]),
    );
    let farm_l = BoneDef::new(
        "forearm_l",
        Some("upper_arm_l"),
        48.0,
        0.0,
        46.0,
        build_f32_track(vec![
            (0.0, -28.0, Easing::EaseInOutCubic),
            (16.0, -48.0, Easing::EaseInOutCubic),
            (30.0, -18.0, Easing::EaseOutCubic),
            (46.0, -34.0, Easing::EaseInOutCubic),
            (62.0, -22.0, Easing::EaseOutCubic),
        ]),
    );

    let uarm_r = BoneDef::new(
        "upper_arm_r",
        Some("torso"),
        76.0,
        10.0,
        50.0,
        build_f32_track(vec![
            (0.0, 124.0, Easing::EaseInOutCubic),
            (16.0, 168.0, Easing::EaseInOutCubic),
            (28.0, 32.0, Easing::EaseOutCubic),
            (44.0, -38.0, Easing::EaseInOutCubic),
            (54.0, 66.0, Easing::EaseOutCubic),
            (71.0, 72.0, Easing::EaseOutCubic),
        ]),
    );
    let farm_r = BoneDef::new(
        "forearm_r",
        Some("upper_arm_r"),
        50.0,
        0.0,
        48.0,
        build_f32_track(vec![
            (0.0, -32.0, Easing::EaseInOutCubic),
            (16.0, -56.0, Easing::EaseInOutCubic),
            (28.0, 10.0, Easing::EaseOutCubic),
            (44.0, -22.0, Easing::EaseInOutCubic),
            (54.0, 16.0, Easing::EaseOutCubic),
            (71.0, 12.0, Easing::EaseOutCubic),
        ]),
    );
    let sword = BoneDef::new(
        "sword",
        Some("forearm_r"),
        48.0,
        0.0,
        158.0,
        build_f32_track(vec![
            (0.0, -18.0, Easing::EaseInOutCubic),
            (16.0, -44.0, Easing::EaseInOutCubic),
            (28.0, 8.0, Easing::EaseOutCubic),
            (44.0, 26.0, Easing::EaseInOutCubic),
            (54.0, 4.0, Easing::EaseOutCubic),
            (71.0, 6.0, Easing::EaseOutCubic),
        ]),
    );

    let sprite = |path: &Path, w: u32, h: u32, ox: f32, oy: f32, sx: f32, sy: f32, ax: f32, ay: f32| {
        BoneAttachmentShape::Sprite {
            file_path: Some(path.to_string_lossy().into_owned()),
            rgba_b64: None,
            width: w,
            height: h,
            offset_x: ox,
            offset_y: oy,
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
        .with_bone(sword)
        // 飘扬墨青大披风（置于最底，气势十足）
        .with_attachment(
            "cloak_1",
            1,
            BoneAttachmentShape::SkinnedRibbon {
                bone_ids: vec!["cloak_1".into(), "cloak_2".into()],
                width_start: 42.0,
                width_end: 20.0,
                color: cloak_col,
                stroke: Some(ink),
                stroke_width: 1.8,
            },
        )
        // 后臂广袖
        .with_attachment("upper_arm_l", 2, sprite(&sp.sleeve_back, 140, 110, 0.0, 0.0, 0.44, 0.44, 0.14, 0.46))
        .with_attachment("forearm_l", 3, sprite(&sp.sleeve_back, 140, 110, 0.0, 0.0, 0.46, 0.46, 0.14, 0.46))
        // 弹簧红绸发带
        .with_attachment(
            "headband_1",
            4,
            BoneAttachmentShape::SkinnedRibbon {
                bone_ids: vec!["headband_1".into(), "headband_2".into()],
                width_start: 11.0,
                width_end: 3.0,
                color: sash_red,
                stroke: Some(ink),
                stroke_width: 1.4,
            },
        )
        // 后腿 + 云纹靴
        .with_attachment("thigh_l", 6, sprite(&sp.leg, 140, 76, 0.0, 0.0, 0.56, 0.68, 0.10, 0.48))
        .with_attachment("shin_l", 7, sprite(&sp.leg, 140, 76, 0.0, 0.0, 0.56, 0.68, 0.10, 0.48))
        // 飘逸下摆
        .with_attachment("robe_skirt", 8, sprite(&sp.skirt, 170, 140, 0.0, 0.0, 0.62, 0.62, 0.12, 0.50))
        // 前腿 + 云纹靴
        .with_attachment("thigh_r", 9, sprite(&sp.leg, 140, 76, 0.0, 0.0, 0.58, 0.70, 0.10, 0.48))
        .with_attachment("shin_r", 10, sprite(&sp.leg, 140, 76, 0.0, 0.0, 0.58, 0.70, 0.10, 0.48))
        // 精绘青衫上身
        .with_attachment("torso", 12, sprite(&sp.torso, 180, 140, 0.0, 0.0, 0.66, 0.66, 0.14, 0.50))
        // 俊朗水墨头雕
        .with_attachment("head", 15, sprite(&sp.head, 140, 140, 0.0, 0.0, 0.56, 0.56, 0.22, 0.52))
        // 青锋名剑（寒光双面剑刃）
        .with_attachment("sword", 20, sprite(&sp.sword, 340, 80, 0.0, 0.0, 0.68, 0.68, 0.18, 0.50))
        // 前臂广袖
        .with_attachment("upper_arm_r", 22, sprite(&sp.sleeve_front, 140, 110, 0.0, 0.0, 0.46, 0.46, 0.14, 0.46))
        .with_attachment("forearm_r", 23, sprite(&sp.sleeve_front, 140, 110, 0.0, 0.0, 0.48, 0.48, 0.14, 0.46))
}

fn bitmap_track(
    id: &str,
    z: i32,
    path: &Path,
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

fn build_shot1_morph(day_bg: &Path, mid_bamboo: &Path, fg_frame: &Path) -> AnimationProject {
    let mut p = AnimationProject::new("shot1_morph", W, H, FPS, SHOT_FRAMES);
    p.camera = Camera2D {
        x: AnimTrack::from_keyframes(
            640.0,
            vec![
                kf(0.0, 628.0, Easing::EaseInOutCubic),
                kf(71.0, 652.0, Easing::EaseInOutCubic),
            ],
        ),
        y: AnimTrack::constant(360.0),
        zoom: AnimTrack::from_keyframes(
            1.02,
            vec![
                kf(0.0, 1.02, Easing::EaseInOutCubic),
                kf(71.0, 1.07, Easing::EaseInOutCubic),
            ],
        ),
        rotation_deg: AnimTrack::constant(0.0),
        focus_depth: AnimTrack::constant(0.0),
        dof_strength: AnimTrack::constant(0.0),
    };
    p.post_process = PostProcess {
        vignette_strength: 0.18,
        warmth: 0.08,
        contrast: 1.05,
        ..Default::default()
    };

    p.tracks.push(bitmap_track("day_bg", 0, day_bg, 0.35, AnimTrack::constant(Transform2D::default())));

    // 林间晨曦丁达尔体积光束
    p.tracks.push(Track::volumetric_rays(
        "morning_rays",
        6,
        W,
        H,
        960.0,
        -40.0,
        128.0,
        [255, 242, 204, 72],
    ));

    p.tracks.push(bitmap_track(
        "mid_bamboo",
        10,
        mid_bamboo,
        0.7,
        build_tf_track(vec![
            (0.0, Transform2D { tx: -5.0, ..Default::default() }, Easing::EaseInOutQuad),
            (36.0, Transform2D { tx: 6.0, rot_deg: 0.5, ..Default::default() }, Easing::EaseInOutQuad),
            (71.0, Transform2D { tx: -3.0, ..Default::default() }, Easing::EaseInOutQuad),
        ]),
    ));

    p.tracks.push(Track::gobo_shadow_styled(
        "bamboo_gobo",
        14,
        W,
        H,
        GoboPattern::TreeCanopy,
        -24.0,
        98.0,
        0.14,
        14.0,
        [24, 42, 46, 255],
    ));

    // 双层光韵缓动 VectorMorph（外层墨青水晕 + 内层青玉/霜羽主体 + 内核金灵光，告别单色平面色块！）
    let mut morph_aura = VectorMorphBuilder::new(W, H)
        .keyframe_eased(0.0, morph_droplet(640.0, 260.0, 82.0), [42, 108, 114, 92], None, 0.0, Easing::EaseInOutCubic)
        .keyframe_eased(24.0, morph_lotus_petal(640.0, 325.0, 74.0, 128.0), [82, 164, 154, 96], None, 0.0, Easing::EaseInOutCubic)
        .keyframe_eased(52.0, morph_flying_bird(655.0, 295.0, 260.0, 0.78), [224, 242, 234, 110], None, 0.0, Easing::EaseInOutCubic)
        .keyframe_eased(71.0, morph_flying_bird(725.0, 260.0, 275.0, -0.62), [248, 242, 212, 118], None, 0.0, Easing::EaseInOutCubic)
        .build("morph_aura", "水墨灵气外晕", 23);
    morph_aura.effects.blur_px = 10.0;
    p.tracks.push(morph_aura);

    let morph = VectorMorphBuilder::new(W, H)
        .keyframe_eased(0.0, morph_droplet(640.0, 260.0, 62.0), [24, 58, 72, 242], Some([16, 36, 48, 220]), 2.6, Easing::EaseInOutCubic)
        .keyframe_eased(24.0, morph_lotus_petal(640.0, 325.0, 52.0, 106.0), [54, 128, 122, 244], Some([24, 58, 58, 220]), 2.4, Easing::EaseInOutCubic)
        .keyframe_eased(52.0, morph_flying_bird(655.0, 295.0, 232.0, 0.78), [250, 246, 236, 252], Some([28, 42, 52, 235]), 2.6, Easing::EaseInOutCubic)
        .keyframe_eased(71.0, morph_flying_bird(725.0, 260.0, 248.0, -0.62), [254, 250, 240, 254], Some([26, 40, 50, 235]), 2.6, Easing::EaseInOutCubic)
        .outer_glow([252, 244, 210, 255], 16.0, 0.62)
        .build("morph_crane", "水滴化鹤", 25);
    p.tracks.push(morph);

    let mut morph_core = VectorMorphBuilder::new(W, H)
        .keyframe_eased(0.0, morph_droplet(640.0, 268.0, 34.0), [118, 192, 194, 175], None, 0.0, Easing::EaseInOutCubic)
        .keyframe_eased(24.0, morph_lotus_petal(640.0, 325.0, 28.0, 66.0), [182, 234, 222, 185], None, 0.0, Easing::EaseInOutCubic)
        .keyframe_eased(52.0, morph_flying_bird(655.0, 295.0, 145.0, 0.78), [255, 250, 230, 190], None, 0.0, Easing::EaseInOutCubic)
        .keyframe_eased(71.0, morph_flying_bird(725.0, 260.0, 155.0, -0.62), [255, 252, 238, 200], None, 0.0, Easing::EaseInOutCubic)
        .build("morph_core", "灵核高光", 26);
    morph_core.blend_mode = BlendMode::Screen;
    morph_core.effects.blur_px = 3.0;
    p.tracks.push(morph_core);

    p.tracks.push(
        ParticleTrackBuilder::new(W, H)
            .kind(ParticleKind::Petal)
            .count(28)
            .color([48, 82, 70, 185])
            .secondary_color([236, 208, 142, 165])
            .size(4.5, 10.5)
            .speed(24.0)
            .drift(36.0, 12.0)
            .seed(511)
            .build("leaves_1", "leaves_1", 30),
    );

    p.tracks.push(bitmap_track("fg_frame", 40, fg_frame, 1.25, AnimTrack::constant(Transform2D::default())));

    let mut title_v = TextTrackBuilder::new(W, H, "青锋化鹤", 358.0, 92.0)
        .font_path(CJK_FONT)
        .font_size(58.0)
        .color([24, 34, 38, 248])
        .stroke([246, 240, 226, 200], 2.2)
        .align(TextAlign::Center)
        .vertical(true)
        .letter_spacing(10.0)
        .build("title_v", "title_v", 50);
    title_v.screen_space = true;
    title_v.transform = build_tf_track(vec![
        (0.0, Transform2D { opacity: 0.0, ty: 14.0, ..Default::default() }, Easing::EaseOutCubic),
        (16.0, Transform2D { opacity: 1.0, ty: 0.0, ..Default::default() }, Easing::EaseOutCubic),
        (60.0, Transform2D { opacity: 1.0, ..Default::default() }, Easing::EaseInCubic),
        (71.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::Linear),
    ]);
    p.tracks.push(title_v);

    for mut t in make_seal_track("seal_mo", 52, 358.0, 384.0, "墨") {
        t.transform = build_tf_track(vec![
            (0.0, Transform2D { opacity: 0.0, ty: 10.0, ..Default::default() }, Easing::EaseOutCubic),
            (18.0, Transform2D { opacity: 1.0, ty: 0.0, ..Default::default() }, Easing::EaseOutCubic),
            (60.0, Transform2D { opacity: 1.0, ..Default::default() }, Easing::EaseInCubic),
            (71.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::Linear),
        ]);
        p.tracks.push(t);
    }

    p
}

fn build_shot2_wuxia(
    day_bg: &Path,
    mid_bamboo: &Path,
    fg_frame: &Path,
    sprites: &WuxiaSprites,
) -> AnimationProject {
    let mut p = AnimationProject::new("shot2_wuxia", W, H, FPS, SHOT_FRAMES);
    p.camera = Camera2D {
        x: AnimTrack::from_keyframes(
            602.0,
            vec![
                kf(0.0, 602.0, Easing::EaseInOutCubic),
                kf(16.0, 588.0, Easing::EaseInOutCubic),
                kf(32.0, 672.0, Easing::EaseOutCubic),
                kf(54.0, 704.0, Easing::EaseOutCubic),
                kf(71.0, 710.0, Easing::Linear),
            ],
        ),
        y: AnimTrack::from_keyframes(
            378.0,
            vec![
                kf(0.0, 378.0, Easing::EaseInOutCubic),
                kf(28.0, 356.0, Easing::EaseOutCubic),
                kf(54.0, 372.0, Easing::EaseOutCubic),
            ],
        ),
        zoom: AnimTrack::from_keyframes(
            1.10,
            vec![
                kf(0.0, 1.10, Easing::EaseInOutCubic),
                kf(28.0, 1.22, Easing::EaseOutCubic),
                kf(54.0, 1.14, Easing::EaseInOutCubic),
            ],
        ),
        rotation_deg: AnimTrack::constant(0.0),
        focus_depth: AnimTrack::constant(0.0),
        dof_strength: AnimTrack::constant(0.0),
    };
    p.post_process = PostProcess {
        vignette_strength: 0.24,
        warmth: 0.06,
        contrast: 1.08,
        ..Default::default()
    };

    p.tracks.push(bitmap_track("day_bg_2", 0, day_bg, 0.35, AnimTrack::constant(Transform2D::default())));
    p.tracks.push(Track::volumetric_rays(
        "morning_rays_2",
        6,
        W,
        H,
        960.0,
        -40.0,
        128.0,
        [255, 240, 198, 76],
    ));
    p.tracks.push(bitmap_track("mid_bamboo_2", 10, mid_bamboo, 0.72, AnimTrack::constant(Transform2D::default())));
    p.tracks.push(Track::gobo_shadow_styled(
        "bamboo_gobo_2",
        14,
        W,
        H,
        GoboPattern::TreeCanopy,
        -22.0,
        92.0,
        0.14,
        14.0,
        [22, 38, 42, 255],
    ));

    // 脚底接地接触阴影
    p.tracks.push(Track {
        id: "contact_shadow".into(),
        name: "contact_shadow".into(),
        z_index: 20,
        transform: build_tf_track(vec![
            (0.0, Transform2D { tx: 0.0, ..Default::default() }, Easing::EaseInOutCubic),
            (16.0, Transform2D { tx: -38.0, sx: 1.08, ..Default::default() }, Easing::EaseInOutCubic),
            (30.0, Transform2D { tx: 168.0, sx: 0.80, opacity: 0.62, ..Default::default() }, Easing::EaseOutCubic),
            (46.0, Transform2D { tx: 235.0, sx: 1.04, opacity: 0.92, ..Default::default() }, Easing::EaseInOutCubic),
            (60.0, Transform2D { tx: 255.0, sx: 1.0, opacity: 0.95, ..Default::default() }, Easing::EaseOutCubic),
            (71.0, Transform2D { tx: 258.0, ..Default::default() }, Easing::Linear),
        ]),
        content: TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![VectorShape::Ellipse {
                cx: 462.0,
                cy: 604.0,
                rx: 84.0,
                ry: 16.0,
                rot_deg: 0.0,
                fill: [16, 24, 28, 132],
                stroke: None,
                stroke_width: 0.0,
            }],
        },
        effects: LayerEffects {
            blur_px: 6.0,
            ..Default::default()
        },
        ..Default::default()
    });

    p.tracks.push(Track {
        id: "wuxia_rig".into(),
        name: "武侠剑客".into(),
        z_index: 26,
        content: TrackKind::Rigged {
            canvas_w: W,
            canvas_h: H,
            rig: build_wuxia_swordsman_rig(sprites),
        },
        ..Default::default()
    });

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
                origin_uv: [0.57, 0.56],
                lit_color: [255, 252, 232, 255],
                shade_color: [112, 224, 214, 240],
                outline_color: [22, 58, 70, 210],
                count: 4,
                scale: 1.48,
                seed: 701,
            },
        },
        ..Default::default()
    });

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
                origin_uv: [0.61, 0.52],
                lit_color: [255, 244, 186, 255],
                shade_color: [122, 228, 216, 235],
                outline_color: [34, 72, 78, 190],
                count: 16,
                scale: 1.25,
                seed: 702,
            },
        },
        ..Default::default()
    });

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
                origin_uv: [0.65, 0.58],
                lit_color: [255, 250, 224, 255],
                shade_color: [148, 228, 220, 235],
                outline_color: [28, 56, 68, 200],
                count: 4,
                scale: 1.32,
                seed: 703,
            },
        },
        ..Default::default()
    });

    p.tracks.push(
        ParticleTrackBuilder::new(W, H)
            .kind(ParticleKind::Petal)
            .count(36)
            .color([42, 78, 66, 205])
            .secondary_color([232, 198, 128, 175])
            .size(4.5, 11.5)
            .speed(36.0)
            .drift(86.0, 18.0)
            .seed(704)
            .build("leaves_2", "leaves_2", 36),
    );

    p.tracks.push(bitmap_track("fg_frame_2", 42, fg_frame, 1.28, AnimTrack::constant(Transform2D::default())));
    p
}

fn build_shot3_moon(night_bg: &Path, fg_frame: &Path, moon_overlay: &Path) -> AnimationProject {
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
        contrast: 1.06,
        ..Default::default()
    };

    p.tracks.push(bitmap_track("night_bg", 0, night_bg, 0.35, AnimTrack::constant(Transform2D::default())));

    // 鹤归明月：缓动 VectorMorph（飞鹤升空 -> 凝成明月，随后自然淡入精绘桂影月轮）
    let mut morph_moon = VectorMorphBuilder::new(W, H)
        .keyframe_eased(0.0, morph_flying_bird(340.0, 385.0, 215.0, 0.68), [244, 248, 240, 250], Some([168, 208, 218, 200]), 2.2, Easing::EaseInOutCubic)
        .keyframe_eased(24.0, morph_flying_bird(585.0, 265.0, 188.0, -0.52), [252, 248, 232, 252], Some([216, 224, 210, 175]), 1.6, Easing::EaseInOutCubic)
        .keyframe_eased(50.0, morph_full_moon(640.0, 230.0, 84.0), [255, 248, 222, 255], None, 0.0, Easing::EaseInOutCubic)
        .keyframe_eased(71.0, morph_full_moon(640.0, 230.0, 84.0), [255, 248, 222, 255], None, 0.0, Easing::EaseInOutCubic)
        .outer_glow([255, 242, 198, 255], 22.0, 0.65)
        .build("morph_moon", "鹤归明月", 18);
    morph_moon.transform = build_tf_track(vec![
        (0.0, Transform2D { opacity: 1.0, ..Default::default() }, Easing::Linear),
        (46.0, Transform2D { opacity: 1.0, ..Default::default() }, Easing::EaseInOutCubic),
        (56.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::Linear),
    ]);
    p.tracks.push(morph_moon);

    // 精绘桂影月轮（44f→56f 无缝接管形变圆月，展现真实月海与银金光晕）
    p.tracks.push(bitmap_track(
        "textured_moon",
        20,
        moon_overlay,
        0.5,
        build_tf_track(vec![
            (0.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::Linear),
            (44.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::EaseInOutCubic),
            (54.0, Transform2D { opacity: 1.0, ..Default::default() }, Easing::Linear),
        ]),
    ));

    // 湖面月影水波倒影
    p.tracks.push(Track::water_reflection_tinted(
        "moon_water",
        28,
        W,
        H,
        0.72,
        0.52,
        [24, 46, 66, 255],
        6.0,
        1.1,
    ));

    let mut ff = ParticleTrackBuilder::new(W, H)
        .kind(ParticleKind::Bokeh)
        .count(26)
        .color([255, 242, 196, 175])
        .secondary_color([176, 222, 234, 120])
        .size(2.5, 6.5)
        .speed(11.0)
        .drift(10.0, -10.0)
        .seed(808)
        .build("fireflies", "fireflies", 32);
    ff.blend_mode = BlendMode::Screen;
    p.tracks.push(ff);

    p.tracks.push(bitmap_track(
        "fg_frame_3",
        38,
        fg_frame,
        1.2,
        AnimTrack::constant(Transform2D { opacity: 0.72, ..Default::default() }),
    ));

    let mut end_title = TextTrackBuilder::new(W, H, "青 锋 化 鹤", 640.0, 514.0)
        .font_path(CJK_FONT)
        .font_size(56.0)
        .color([254, 248, 232, 255])
        .stroke([14, 26, 40, 215], 2.2)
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
        .color([226, 236, 240, 245])
        .stroke([12, 22, 34, 185], 1.4)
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
    let scenery_dir = PathBuf::from("/tmp/yanshi_native_brush_wuxia_pro");
    let (day_bg, mid_bamboo, fg_frame, night_bg) = paint_native_scenery(&scenery_dir);
    let sprites = paint_wuxia_sprites(&scenery_dir.join("sprites"));

    let s1 = build_shot1_morph(&day_bg, &mid_bamboo, &fg_frame);
    let s2 = build_shot2_wuxia(&day_bg, &mid_bamboo, &fg_frame, &sprites);
    let s3 = build_shot3_moon(&night_bg, &fg_frame, &sprites.moon_overlay);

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
            [14, 26, 40, 255],
        ))
        .with_shot(ShotClip::new("鹤归明月", s3))
        .with_audio(AudioClip {
            path: wav_path.to_string_lossy().into_owned(),
            start_sec: 0.0,
            trim_in_sec: 0.0,
            duration_sec: None,
            volume: 1.0,
            fade_in_sec: 0.15,
            fade_out_sec: 0.35,
            loop_audio: false,
        });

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
