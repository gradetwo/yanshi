//! 《小蝌蚪找妈妈 · 齐白石纯水墨留白》（Authentic Qi Baishi Wet-on-Wet Ink Wash）— 100% 纯偃师原生 9 秒三镜头水墨动画。
//!
//! 零外部位图、零第三方生图，忠实致敬 1960 年上海美术电影制片厂《小蝌蚪找妈妈》美学：
//! 1. **65% 温润生宣留白（计白当黑）**：`apply_xuan_paper_grain` 呈现细腻宣纸纤维，无黑边、无重暗角、无塑料数码渐变；
//! 2. **齐白石墨分五色湿墨晕染（`paint_wet_ink_blotch`）**：泼墨荷叶自带生宣毛细渗化与水痕色素环，配焦墨叶脉与没骨红莲；
//! 3. **真手绘感游动小蝌蚪（`NativePaintCanvas` + `Rig2D::swimming_tail_rig` DQS 网格蒙皮）**：6 只浓淡不一的湿墨小蝌蚪在宣纸空白水面上摆尾成群游动，水波涟漪轻漾；
//! 4. **齐白石写意青蛙妈妈**：没骨青墨蛙背 + 焦墨蹬腿 + 灵动金眼，静坐泼墨荷叶之上呼吸守望。

use std::path::{Path, PathBuf};
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence, render_foley_wav,
    AnimTrack, AnimationProject, AudioClip, Camera2D, Easing, ExportFormat,
    ExportOptions, FoleyCue, FoleyKind, Keyframe, NativePaintCanvas, ParticleKind,
    ParticleTrackBuilder, PostProcess, Rig2D, ShotClip, ShotSequence, TextAlign, TextTrackBuilder,
    Track, TrackKind, Transform2D, TransitionKind, VectorShape,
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

struct QibaishiAssets {
    xuan_paper: PathBuf,
    lotus_cluster: PathBuf,
    lotus_pad_solo: PathBuf,
    mother_frog: PathBuf,
    tadpole_dark: PathBuf,
    tadpole_pale: PathBuf,
    reed_corner: PathBuf,
}

/// 绘制齐白石风格没骨红莲（半透明洋红花瓣 + 尖端胭脂加深 + 鹅黄莲蓬花蕊）。
fn paint_qi_lotus_flower(c: &mut NativePaintCanvas, cx: f32, cy: f32, scale: f32, seed: u64) {
    // 外层展开花瓣（淡胭脂没骨晕染）
    let petals: &[(f32, f32, f32, f32, f32)] = &[
        (-34.0, 4.0, 26.0, 48.0, -48.0),
        (34.0, 4.0, 26.0, 48.0, 48.0),
        (-18.0, -10.0, 24.0, 54.0, -22.0),
        (18.0, -10.0, 24.0, 54.0, 22.0),
        (0.0, -18.0, 24.0, 56.0, 0.0),
    ];
    for (i, &(ox, oy, rx, ry, rot)) in petals.iter().enumerate() {
        c.paint_wet_ink_blotch(
            cx + ox * scale,
            cy + oy * scale,
            rx * scale,
            ry * scale,
            rot,
            [246, 178, 182],
            [196, 56, 72],
            0.78,
            seed + i as u64 * 17,
        );
    }
    // 细腻红脉 + 鹅黄花蕊
    c.paint_wet_ink_blotch(cx, cy + 4.0 * scale, 14.0 * scale, 10.0 * scale, 0.0, [242, 206, 92], [176, 134, 42], 0.85, seed + 99);
    for k in 0..7 {
        let a = (k as f32 - 3.0) * 0.28;
        let sx = cx + a.sin() * 14.0 * scale;
        let sy = cy - 2.0 * scale + a.cos() * 4.0 * scale;
        c.paint_radial_glow(sx, sy - 6.0 * scale, 3.2 * scale, [238, 184, 52, 235]);
    }
}

/// 绘制齐白石风格泼墨大荷叶（多层湿墨晕染 + 中心留白脐眼 + 焦墨放射叶脉）。
fn paint_qi_lotus_leaf(
    c: &mut NativePaintCanvas,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    rot_deg: f32,
    center_col: [u8; 3],
    edge_col: [u8; 3],
    opacity: f32,
    seed: u64,
) {
    // 3 笔叠加泼墨（浓淡相破，自带毛细渗化水痕）
    c.paint_wet_ink_blotch(cx, cy, rx, ry, rot_deg, center_col, edge_col, opacity, seed)
        .paint_wet_ink_blotch(
            cx - rx * 0.22,
            cy + ry * 0.06,
            rx * 0.68,
            ry * 0.78,
            rot_deg - 10.0,
            [center_col[0].saturating_sub(14), center_col[1].saturating_sub(12), center_col[2].saturating_sub(12)],
            edge_col,
            opacity * 0.72,
            seed + 11,
        )
        .paint_wet_ink_blotch(
            cx + rx * 0.24,
            cy - ry * 0.05,
            rx * 0.62,
            ry * 0.74,
            rot_deg + 12.0,
            center_col,
            edge_col,
            opacity * 0.65,
            seed + 23,
        );
    // 中心留白叶脐 + 焦墨放射叶脉
    c.paint_radial_glow(cx, cy - ry * 0.08, 7.5, [238, 234, 218, 195]);
    for v in 0..9 {
        let ang = (v as f32 / 9.0) * std::f32::consts::TAU + 0.15;
        let ex = cx + ang.cos() * rx * 0.84;
        let ey = cy + ang.sin() * ry * 0.82;
        let mx = cx + ang.cos() * rx * 0.44 + 4.0;
        let my = cy + ang.sin() * ry * 0.42 - 3.0;
        c.paint_tapered_calligraphy_stroke(
            &[[cx, cy - ry * 0.06, 0.75], [mx, my, 0.45], [ex, ey, 0.12]],
            [24, 28, 26],
            3.2,
            opacity * 0.82,
            0.25,
            seed + 100 + v as u64,
        );
    }
}

fn paint_qibaishi_assets(dir: &Path) -> QibaishiAssets {
    std::fs::create_dir_all(dir).expect("create qibaishi dir");
    let xuan_paper = dir.join("qi_xuan_paper.png");
    let lotus_cluster = dir.join("qi_lotus_cluster.png");
    let lotus_pad_solo = dir.join("qi_lotus_pad_solo.png");
    let mother_frog = dir.join("qi_mother_frog.png");
    let tadpole_dark = dir.join("qi_tadpole_dark.png");
    let tadpole_pale = dir.join("qi_tadpole_pale.png");
    let reed_corner = dir.join("qi_reed_corner.png");

    // 1. 温润手工生宣纸底（65%+ 留白空间，极细腻纤维与微淡天光水韵）
    {
        let mut c = NativePaintCanvas::new(W, H);
        c.fill_vertical_gradient([247, 243, 232, 255], [240, 235, 222, 255])
            // 极淡的远水清墨微染（似有若无，不破坏留白通透感）
            .paint_wet_ink_blotch(920.0, 220.0, 320.0, 140.0, -8.0, [224, 230, 224], [214, 222, 218], 0.22, 101)
            .paint_wet_ink_blotch(340.0, 560.0, 340.0, 120.0, 5.0, [228, 232, 226], [218, 224, 220], 0.18, 102)
            .apply_xuan_paper_grain(0.09, 103);
        c.save_png(&xuan_paper).expect("save xuan_paper");
    }

    // 2. 右上角齐白石泼墨荷叶与没骨红莲主景（透明底，供微风摇曳）
    {
        let mut c = NativePaintCanvas::new(W, H);
        // 荷梗（遒劲焦墨长笔 + 细微墨刺）
        c.paint_tapered_calligraphy_stroke(&[[925.0, 265.0, 0.7], [960.0, 480.0, 0.85], [1005.0, 720.0, 0.95]], [36, 40, 38], 8.5, 0.82, 0.28, 201)
            .paint_tapered_calligraphy_stroke(&[[1090.0, 165.0, 0.65], [1072.0, 420.0, 0.78], [1088.0, 720.0, 0.9]], [44, 50, 48], 7.0, 0.76, 0.28, 202)
            .paint_tapered_calligraphy_stroke(&[[818.0, 195.0, 0.6], [852.0, 440.0, 0.75], [898.0, 720.0, 0.85]], [58, 66, 62], 6.0, 0.68, 0.28, 203);
        // 后景淡墨大荷叶
        paint_qi_lotus_leaf(&mut c, 1110.0, 210.0, 185.0, 102.0, 14.0, [118, 134, 126], [62, 78, 74], 0.68, 204);
        // 主景浓墨泼墨荷叶
        paint_qi_lotus_leaf(&mut c, 915.0, 255.0, 205.0, 112.0, -12.0, [68, 84, 78], [24, 34, 32], 0.86, 205);
        // 两朵没骨红莲（一盛开一含苞）
        paint_qi_lotus_flower(&mut c, 818.0, 168.0, 0.95, 206);
        paint_qi_lotus_flower(&mut c, 1090.0, 128.0, 0.65, 207);
        c.save_png(&lotus_cluster).expect("save lotus_cluster");
    }

    // 3. 镜头二/三 浮水宽大泼墨荷叶（青蛙妈妈的舞台，置于画面中右，四周大面积宣纸留白）
    {
        let mut c = NativePaintCanvas::new(W, H);
        paint_qi_lotus_leaf(&mut c, 795.0, 415.0, 235.0, 92.0, -4.0, [74, 96, 86], [28, 42, 38], 0.82, 301);
        // 荷叶在水面的极淡倒影水晕
        c.paint_wet_ink_blotch(795.0, 468.0, 210.0, 38.0, -4.0, [188, 198, 192], [172, 184, 178], 0.34, 302);
        c.save_png(&lotus_pad_solo).expect("save lotus_pad_solo");
    }

    // 4. 齐白石没骨写意青蛙妈妈（260x200 透明精绘：青墨背部 + 留白肚皮 + 焦墨蹬腿 + 灵动大眼）
    {
        let mut c = NativePaintCanvas::new(260, 200);
        // 蜷曲后腿（焦墨浓重笔触，极富齐白石笔意）
        c.paint_wet_ink_blotch(178.0, 128.0, 44.0, 28.0, 24.0, [44, 66, 54], [20, 30, 26], 0.92, 401)
            .paint_tapered_calligraphy_stroke(&[[155.0, 148.0, 0.95], [198.0, 162.0, 0.8], [228.0, 152.0, 0.2]], [22, 28, 26], 11.0, 0.94, 0.2, 402)
            .paint_tapered_calligraphy_stroke(&[[196.0, 162.0, 0.7], [226.0, 172.0, 0.15]], [22, 28, 26], 6.0, 0.9, 0.15, 403)
            // 圆润青墨蛙身（没骨湿墨晕染，向左微昂首注视小蝌蚪）
            .paint_wet_ink_blotch(126.0, 108.0, 68.0, 46.0, -18.0, [78, 114, 88], [28, 44, 36], 0.94, 404)
            // 留白米黄肚皮与咽喉
            .paint_wet_ink_blotch(102.0, 134.0, 44.0, 24.0, -8.0, [242, 236, 214], [214, 208, 186], 0.92, 405)
            // 前撑小爪（置于留白肚皮外缘，不遮挡腹白）
            .paint_tapered_calligraphy_stroke(&[[66.0, 130.0, 0.85], [50.0, 160.0, 0.75], [34.0, 166.0, 0.2]], [26, 36, 30], 9.0, 0.92, 0.18, 406)
            .paint_tapered_calligraphy_stroke(&[[50.0, 160.0, 0.65], [44.0, 176.0, 0.15]], [26, 36, 30], 5.5, 0.88, 0.15, 407)
            // 灵动鼓起双眼（浅金眼眶 + 焦墨亮瞳 + 纸白高光点）
            .paint_wet_ink_blotch(78.0, 64.0, 15.0, 14.0, 0.0, [242, 232, 186], [42, 54, 44], 0.96, 408)
            .paint_wet_ink_blotch(104.0, 58.0, 14.0, 13.0, 0.0, [242, 232, 186], [42, 54, 44], 0.96, 409)
            .paint_radial_glow(74.0, 64.0, 7.2, [18, 22, 20, 250])
            .paint_radial_glow(100.0, 58.0, 6.8, [18, 22, 20, 250])
            .paint_radial_glow(72.0, 61.0, 2.6, [255, 252, 244, 255])
            .paint_radial_glow(98.0, 55.0, 2.5, [255, 252, 244, 255])
            // 微笑嘴角墨线 + 背部浓墨斑点
            .paint_tapered_calligraphy_stroke(&[[52.0, 98.0, 0.4], [76.0, 108.0, 0.85], [96.0, 102.0, 0.25]], [24, 30, 26], 3.5, 0.88, 0.1, 410)
            .paint_ink_splatter(138.0, 96.0, 34.0, 10, [20, 28, 24], 411);
        c.save_png(&mother_frog).expect("save mother_frog");
    }

    // 5. 齐白石湿墨小蝌蚪精绘贴图（180x72，头朝右，供 Rig2D::swimming_tail_rig DQS 柔顺摆尾！）
    for (path, head_c, edge_c, tail_c, op) in [
        (&tadpole_dark, [34, 38, 38], [14, 16, 18], [46, 52, 52], 0.96f32),
        (&tadpole_pale, [74, 82, 82], [38, 44, 46], [88, 96, 96], 0.80f32),
    ] {
        let mut c = NativePaintCanvas::new(180, 72);
        // 纤细透明淡墨长尾（从右向左渐变收尖）
        c.paint_tapered_calligraphy_stroke(
            &[[128.0, 36.0, 0.95], [88.0, 35.0, 0.55], [46.0, 37.0, 0.28], [10.0, 36.0, 0.06]],
            tail_c,
            15.0,
            op * 0.72,
            0.12,
            501,
        )
        // 圆润饱满湿墨小脑瓜（自带微弱水光）
        .paint_wet_ink_blotch(142.0, 36.0, 25.0, 18.0, 0.0, head_c, edge_c, op, 502)
        // 头部微润高光点（湿墨灵气）
        .paint_radial_glow(148.0, 30.0, 5.5, [238, 236, 228, 120]);
        c.save_png(path).expect("save tadpole");
    }

    // 6. 左下角极简淡墨水草（几笔写意撇叶，烘托留白空间）
    {
        let mut c = NativePaintCanvas::new(W, H);
        c.paint_tapered_calligraphy_stroke(&[[95.0, 730.0, 0.85], [132.0, 610.0, 0.55], [186.0, 525.0, 0.08]], [66, 78, 72], 9.0, 0.65, 0.25, 601)
            .paint_tapered_calligraphy_stroke(&[[68.0, 730.0, 0.8], [86.0, 580.0, 0.5], [122.0, 470.0, 0.06]], [84, 96, 90], 7.5, 0.52, 0.25, 602)
            .paint_tapered_calligraphy_stroke(&[[145.0, 730.0, 0.75], [192.0, 640.0, 0.45], [248.0, 590.0, 0.06]], [96, 108, 102], 6.5, 0.44, 0.25, 603);
        c.save_png(&reed_corner).expect("save reed_corner");
    }

    QibaishiAssets {
        xuan_paper,
        lotus_cluster,
        lotus_pad_solo,
        mother_frog,
        tadpole_dark,
        tadpole_pale,
        reed_corner,
    }
}

fn bitmap_track(id: &str, z: i32, path: &Path, w: u32, h: u32, parallax: f32, tf: AnimTrack<Transform2D>) -> Track {
    Track {
        id: id.into(),
        name: id.into(),
        z_index: z,
        parallax_factor: parallax,
        transform: tf,
        content: TrackKind::BitmapRgba {
            width: w,
            height: h,
            rgba_b64: String::new(),
            file_path: Some(path.to_string_lossy().into_owned()),
            source_layer_id: None,
        },
        ..Default::default()
    }
}

/// 构造一只通过 DQS 网格蒙皮真实摆尾游动的齐白石小蝌蚪轨道。
#[allow(clippy::too_many_arguments)]
fn make_swimming_tadpole(
    id: &str,
    z: i32,
    sprite_path: &Path,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    scale: f32,
    wave_deg: f32,
    cycles: f32,
    phase: f32,
) -> Track {
    let tw = 152.0 * scale;
    let th = 62.0 * scale;
    let rig = Rig2D::swimming_tail_rig(
        sprite_path.to_string_lossy().into_owned(),
        0.0,
        0.0,
        tw,
        th,
        SHOT_FRAMES,
        true,
        wave_deg,
        cycles,
        phase,
    );
    let ang_deg = (y1 - y0).atan2(x1 - x0).to_degrees();
    let mid_x = (x0 + x1) * 0.5;
    let mid_y = (y0 + y1) * 0.5 + (phase.sin() * 24.0);
    Track {
        id: id.into(),
        name: id.into(),
        z_index: z,
        transform: build_tf_track(vec![
            (0.0, Transform2D { tx: x0, ty: y0, rot_deg: ang_deg - 6.0, ..Default::default() }, Easing::EaseInOutQuad),
            (36.0, Transform2D { tx: mid_x, ty: mid_y, rot_deg: ang_deg + 5.0, ..Default::default() }, Easing::EaseInOutQuad),
            (71.0, Transform2D { tx: x1, ty: y1, rot_deg: ang_deg - 3.0, ..Default::default() }, Easing::EaseOutCubic),
        ]),
        content: TrackKind::Rigged {
            canvas_w: W,
            canvas_h: H,
            rig,
        },
        ..Default::default()
    }
}

/// 构造一圈在宣纸水面上轻盈扩散并淡出的水墨涟漪。
fn make_water_ripple(id: &str, z: i32, cx: f32, cy: f32, start_f: f32, dur_f: f32) -> Track {
    Track {
        id: id.into(),
        name: id.into(),
        z_index: z,
        transform: build_tf_track(vec![
            (0.0, Transform2D { tx: cx, ty: cy, sx: 0.2, sy: 0.2, opacity: 0.0, ..Default::default() }, Easing::Linear),
            (start_f, Transform2D { tx: cx, ty: cy, sx: 0.25, sy: 0.25, opacity: 0.55, ..Default::default() }, Easing::EaseOutCubic),
            (start_f + dur_f, Transform2D { tx: cx, ty: cy, sx: 2.2, sy: 2.2, opacity: 0.0, ..Default::default() }, Easing::EaseOutCubic),
        ]),
        content: TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![VectorShape::Ellipse {
                cx: 0.0,
                cy: 0.0,
                rx: 42.0,
                ry: 16.0,
                rot_deg: 0.0,
                fill: [0, 0, 0, 0],
                stroke: Some([92, 102, 98, 165]),
                stroke_width: 2.0,
            }],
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
                points: vec![[cx - 18.0, cy - 18.0], [cx + 18.0, cy - 18.0], [cx + 18.0, cy + 18.0], [cx - 18.0, cy + 18.0]],
                fill: [182, 42, 36, 224],
                stroke: Some([126, 26, 22, 230]),
                stroke_width: 1.8,
            }],
        },
        ..Default::default()
    };
    let mut txt_t = TextTrackBuilder::new(W, H, ch, cx, cy - 12.0)
        .font_path(CJK_FONT)
        .font_size(23.0)
        .color([248, 243, 232, 255])
        .align(TextAlign::Center)
        .build(format!("{id}_txt"), format!("{id}_txt"), z + 1);
    txt_t.screen_space = true;
    vec![box_t, txt_t]
}

fn build_shot1_pond(a: &QibaishiAssets) -> AnimationProject {
    let mut p = AnimationProject::new("qi_shot1", W, H, FPS, SHOT_FRAMES);
    p.camera = Camera2D {
        x: AnimTrack::from_keyframes(640.0, vec![kf(0.0, 628.0, Easing::EaseInOutCubic), kf(71.0, 650.0, Easing::EaseInOutCubic)]),
        y: AnimTrack::constant(360.0),
        zoom: AnimTrack::from_keyframes(1.00, vec![kf(0.0, 1.00, Easing::EaseInOutCubic), kf(71.0, 1.04, Easing::EaseInOutCubic)]),
        rotation_deg: AnimTrack::constant(0.0),
        focus_depth: AnimTrack::constant(0.0),
        dof_strength: AnimTrack::constant(0.0),
    };
    // 纯净生宣留白：零重暗角，仅微弱自然温润度
    p.post_process = PostProcess {
        vignette_strength: 0.04,
        warmth: 0.03,
        ..Default::default()
    };

    p.tracks.push(bitmap_track("xuan_paper", 0, &a.xuan_paper, W, H, 0.2, AnimTrack::constant(Transform2D::default())));
    p.tracks.push(bitmap_track(
        "reed_corner",
        8,
        &a.reed_corner,
        W,
        H,
        0.85,
        build_tf_track(vec![
            (0.0, Transform2D { rot_deg: -1.0, ..Default::default() }, Easing::EaseInOutQuad),
            (36.0, Transform2D { rot_deg: 1.2, ..Default::default() }, Easing::EaseInOutQuad),
            (71.0, Transform2D { rot_deg: -0.8, ..Default::default() }, Easing::EaseInOutQuad),
        ]),
    ));

    // 水面涟漪
    p.tracks.push(make_water_ripple("rip_1", 12, 420.0, 460.0, 8.0, 42.0));
    p.tracks.push(make_water_ripple("rip_2", 13, 620.0, 390.0, 26.0, 42.0));

    // 5 只齐白石湿墨小蝌蚪成群欢快摆尾游向荷塘（浓淡错落，DQS 真实波动！）
    p.tracks.push(make_swimming_tadpole("tad_1", 18, &a.tadpole_dark, 180.0, 480.0, 560.0, 355.0, 0.92, 22.0, 3.2, 0.0));
    p.tracks.push(make_swimming_tadpole("tad_2", 19, &a.tadpole_dark, 110.0, 540.0, 475.0, 425.0, 0.80, 24.0, 3.5, 1.3));
    p.tracks.push(make_swimming_tadpole("tad_3", 17, &a.tadpole_pale, 250.0, 575.0, 625.0, 455.0, 0.72, 20.0, 3.0, 2.5));
    p.tracks.push(make_swimming_tadpole("tad_4", 20, &a.tadpole_dark, 65.0, 425.0, 420.0, 315.0, 0.76, 25.0, 3.6, 3.7));
    p.tracks.push(make_swimming_tadpole("tad_5", 16, &a.tadpole_pale, 310.0, 445.0, 665.0, 330.0, 0.66, 21.0, 3.1, 4.9));

    // 右上泼墨荷叶与没骨红莲（轻风微拂）
    p.tracks.push(bitmap_track(
        "lotus_cluster",
        25,
        &a.lotus_cluster,
        W,
        H,
        0.75,
        build_tf_track(vec![
            (0.0, Transform2D { tx: 0.0, ty: 0.0, ..Default::default() }, Easing::EaseInOutQuad),
            (36.0, Transform2D { tx: -6.0, ty: 5.0, rot_deg: 0.6, ..Default::default() }, Easing::EaseInOutQuad),
            (71.0, Transform2D { tx: 2.0, ty: -2.0, ..Default::default() }, Easing::EaseInOutQuad),
        ]),
    ));

    // 飘落零星粉荷瓣
    p.tracks.push(
        ParticleTrackBuilder::new(W, H)
            .kind(ParticleKind::Petal)
            .count(10)
            .color([224, 118, 132, 175])
            .secondary_color([244, 186, 192, 155])
            .size(5.0, 10.0)
            .speed(18.0)
            .drift(-24.0, 16.0)
            .seed(111)
            .build("lotus_petals", "lotus_petals", 32),
    );

    // 左上大片留白处的静谧竖排题字与朱印
    let mut title = TextTrackBuilder::new(W, H, "小蝌蚪找妈妈", 142.0, 74.0)
        .font_path(CJK_FONT)
        .font_size(48.0)
        .color([34, 38, 36, 238])
        .align(TextAlign::Center)
        .vertical(true)
        .letter_spacing(8.0)
        .build("qi_title", "qi_title", 50);
    title.screen_space = true;
    title.transform = build_tf_track(vec![
        (0.0, Transform2D { opacity: 0.0, ty: 10.0, ..Default::default() }, Easing::EaseOutCubic),
        (16.0, Transform2D { opacity: 1.0, ty: 0.0, ..Default::default() }, Easing::EaseOutCubic),
        (60.0, Transform2D { opacity: 1.0, ..Default::default() }, Easing::EaseInCubic),
        (71.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::Linear),
    ]);
    p.tracks.push(title);
    for mut t in make_seal_track("seal_bai", 52, 142.0, 442.0, "墨") {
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

fn build_shot2_mama(a: &QibaishiAssets) -> AnimationProject {
    let mut p = AnimationProject::new("qi_shot2", W, H, FPS, SHOT_FRAMES);
    p.camera = Camera2D {
        x: AnimTrack::from_keyframes(632.0, vec![kf(0.0, 632.0, Easing::EaseInOutCubic), kf(71.0, 658.0, Easing::EaseInOutCubic)]),
        y: AnimTrack::constant(360.0),
        zoom: AnimTrack::from_keyframes(1.03, vec![kf(0.0, 1.03, Easing::EaseInOutCubic), kf(71.0, 1.08, Easing::EaseInOutCubic)]),
        rotation_deg: AnimTrack::constant(0.0),
        focus_depth: AnimTrack::constant(0.0),
        dof_strength: AnimTrack::constant(0.0),
    };
    p.post_process = PostProcess {
        vignette_strength: 0.04,
        warmth: 0.03,
        ..Default::default()
    };

    p.tracks.push(bitmap_track("xuan_paper_2", 0, &a.xuan_paper, W, H, 0.2, AnimTrack::constant(Transform2D::default())));

    // 浮水泼墨大荷叶（微微随水起伏）
    p.tracks.push(bitmap_track(
        "lotus_pad",
        10,
        &a.lotus_pad_solo,
        W,
        H,
        0.75,
        build_tf_track(vec![
            (0.0, Transform2D { ty: 0.0, ..Default::default() }, Easing::EaseInOutQuad),
            (36.0, Transform2D { ty: 6.0, ..Default::default() }, Easing::EaseInOutQuad),
            (71.0, Transform2D { ty: 0.0, ..Default::default() }, Easing::EaseInOutQuad),
        ]),
    ));

    // 齐白石写意青蛙妈妈静坐荷叶（伴随自然呼吸起伏与轻点首）
    p.tracks.push(bitmap_track(
        "mother_frog",
        16,
        &a.mother_frog,
        260,
        200,
        0.78,
        build_tf_track(vec![
            (0.0, Transform2D { tx: 675.0, ty: 242.0, sx: 1.0, sy: 1.0, ..Default::default() }, Easing::EaseInOutQuad),
            (22.0, Transform2D { tx: 675.0, ty: 245.0, sx: 1.03, sy: 0.97, ..Default::default() }, Easing::EaseInOutQuad),
            (44.0, Transform2D { tx: 675.0, ty: 240.0, sx: 0.99, sy: 1.02, rot_deg: -2.0, ..Default::default() }, Easing::EaseInOutQuad),
            (71.0, Transform2D { tx: 675.0, ty: 242.0, sx: 1.0, sy: 1.0, ..Default::default() }, Easing::EaseInOutQuad),
        ]),
    ));

    // 水面涟漪
    p.tracks.push(make_water_ripple("rip_m1", 12, 560.0, 490.0, 10.0, 44.0));
    p.tracks.push(make_water_ripple("rip_m2", 13, 420.0, 390.0, 28.0, 40.0));

    // 6 只欢快小蝌蚪从左侧宣纸留白水面汇聚游向青蛙妈妈！
    p.tracks.push(make_swimming_tadpole("tm_1", 22, &a.tadpole_dark, 110.0, 340.0, 495.0, 365.0, 0.94, 24.0, 3.6, 0.2));
    p.tracks.push(make_swimming_tadpole("tm_2", 23, &a.tadpole_dark, 175.0, 460.0, 555.0, 445.0, 0.86, 22.0, 3.3, 1.4));
    p.tracks.push(make_swimming_tadpole("tm_3", 21, &a.tadpole_pale, 75.0, 520.0, 440.0, 505.0, 0.78, 25.0, 3.5, 2.7));
    p.tracks.push(make_swimming_tadpole("tm_4", 24, &a.tadpole_dark, 225.0, 260.0, 540.0, 310.0, 0.74, 23.0, 3.4, 3.9));
    p.tracks.push(make_swimming_tadpole("tm_5", 20, &a.tadpole_pale, 290.0, 575.0, 645.0, 530.0, 0.70, 21.0, 3.1, 5.1));
    p.tracks.push(make_swimming_tadpole("tm_6", 25, &a.tadpole_dark, 45.0, 415.0, 385.0, 415.0, 0.82, 26.0, 3.8, 0.8));

    p.tracks.push(bitmap_track("reed_corner_2", 30, &a.reed_corner, W, H, 0.95, AnimTrack::constant(Transform2D::default())));
    p
}

fn build_shot3_ending(a: &QibaishiAssets) -> AnimationProject {
    let mut p = AnimationProject::new("qi_shot3", W, H, FPS, SHOT_FRAMES);
    p.camera = Camera2D {
        x: AnimTrack::constant(640.0),
        y: AnimTrack::constant(360.0),
        zoom: AnimTrack::from_keyframes(1.06, vec![kf(0.0, 1.06, Easing::EaseInOutCubic), kf(71.0, 1.00, Easing::EaseInOutCubic)]),
        rotation_deg: AnimTrack::constant(0.0),
        focus_depth: AnimTrack::constant(0.0),
        dof_strength: AnimTrack::constant(0.0),
    };
    p.post_process = PostProcess {
        vignette_strength: 0.04,
        warmth: 0.03,
        ..Default::default()
    };

    p.tracks.push(bitmap_track("xuan_paper_3", 0, &a.xuan_paper, W, H, 0.2, AnimTrack::constant(Transform2D::default())));
    p.tracks.push(bitmap_track("lotus_cluster_3", 8, &a.lotus_cluster, W, H, 0.65, AnimTrack::constant(Transform2D { opacity: 0.85, ..Default::default() })));
    p.tracks.push(bitmap_track("lotus_pad_3", 12, &a.lotus_pad_solo, W, H, 0.72, AnimTrack::constant(Transform2D { tx: 45.0, ty: 38.0, ..Default::default() })));
    p.tracks.push(bitmap_track(
        "mother_frog_3",
        16,
        &a.mother_frog,
        260,
        200,
        0.74,
        build_tf_track(vec![
            (0.0, Transform2D { tx: 720.0, ty: 280.0, ..Default::default() }, Easing::EaseInOutQuad),
            (36.0, Transform2D { tx: 720.0, ty: 284.0, sx: 1.02, sy: 0.98, ..Default::default() }, Easing::EaseInOutQuad),
            (71.0, Transform2D { tx: 720.0, ty: 280.0, ..Default::default() }, Easing::EaseInOutQuad),
        ]),
    ));

    // 小蝌蚪围绕荷叶安然嬉戏
    p.tracks.push(make_swimming_tadpole("te_1", 22, &a.tadpole_dark, 485.0, 490.0, 680.0, 520.0, 0.80, 20.0, 3.0, 0.4));
    p.tracks.push(make_swimming_tadpole("te_2", 21, &a.tadpole_pale, 560.0, 555.0, 780.0, 560.0, 0.72, 19.0, 2.8, 1.9));
    p.tracks.push(make_swimming_tadpole("te_3", 23, &a.tadpole_dark, 415.0, 430.0, 610.0, 448.0, 0.76, 22.0, 3.2, 3.4));

    p.tracks.push(make_water_ripple("rip_e1", 14, 650.0, 520.0, 14.0, 46.0));

    // 左中大片宣纸留白处的典雅定版
    let mut end_title = TextTrackBuilder::new(W, H, "小 蝌 蚪 找 妈 妈", 330.0, 258.0)
        .font_path(CJK_FONT)
        .font_size(50.0)
        .color([30, 34, 32, 245])
        .align(TextAlign::Center)
        .letter_spacing(4.0)
        .build("qi_end_title", "qi_end_title", 50);
    end_title.screen_space = true;
    end_title.transform = build_tf_track(vec![
        (0.0, Transform2D { opacity: 0.0, ty: 10.0, ..Default::default() }, Easing::EaseOutCubic),
        (20.0, Transform2D { opacity: 1.0, ty: 0.0, ..Default::default() }, Easing::EaseOutCubic),
    ]);
    p.tracks.push(end_title);

    let mut end_sub = TextTrackBuilder::new(W, H, "Pure Native Wet-on-Wet Ink Wash", 330.0, 346.0)
        .font_path(LAT_FONT)
        .font_size(25.0)
        .color([82, 92, 88, 228])
        .align(TextAlign::Center)
        .letter_spacing(1.0)
        .build("qi_end_sub", "qi_end_sub", 51);
    end_sub.screen_space = true;
    end_sub.transform = build_tf_track(vec![
        (0.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::EaseOutCubic),
        (16.0, Transform2D { opacity: 0.0, ..Default::default() }, Easing::EaseOutCubic),
        (34.0, Transform2D { opacity: 0.9, ..Default::default() }, Easing::EaseOutCubic),
    ]);
    p.tracks.push(end_sub);

    for mut t in make_seal_track("seal_qu", 52, 576.0, 282.0, "趣") {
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
    let assets_dir = PathBuf::from("/tmp/yanshi_qibaishi_tadpoles");
    let assets = paint_qibaishi_assets(&assets_dir);

    let s1 = build_shot1_pond(&assets);
    let s2 = build_shot2_mama(&assets);
    let s3 = build_shot3_ending(&assets);

    for (name, proj) in [("shot1", &s1), ("shot2", &s2), ("shot3", &s3)] {
        let diag = audit_project_diagnostics(proj);
        println!("[qibaishi {name}] grade={} heavy={:?} warnings={:?}", diag.performance_grade, diag.heavy_tracks, diag.layout_warnings);
    }

    let wav_path = assets_dir.join("native_tadpoles_qibaishi_9s.wav");
    let cues = vec![
        FoleyCue { kind: FoleyKind::GuqinPluck, time_sec: 0.25, duration_sec: 2.2, gain: 0.72, pitch: 1.0, pan: -0.2 },
        FoleyCue { kind: FoleyKind::InkSplash, time_sec: 0.75, duration_sec: 0.4, gain: 0.62, pitch: 1.15, pan: -0.3 },
        FoleyCue { kind: FoleyKind::PipaPluck, time_sec: 1.35, duration_sec: 1.2, gain: 0.68, pitch: 1.12, pan: 0.1 },
        FoleyCue { kind: FoleyKind::InkSplash, time_sec: 2.15, duration_sec: 0.4, gain: 0.58, pitch: 0.95, pan: 0.2 },
        FoleyCue { kind: FoleyKind::PipaPluck, time_sec: 3.3, duration_sec: 1.3, gain: 0.74, pitch: 1.25, pan: -0.15 },
        FoleyCue { kind: FoleyKind::InkSplash, time_sec: 4.1, duration_sec: 0.4, gain: 0.65, pitch: 1.08, pan: 0.15 },
        FoleyCue { kind: FoleyKind::GuqinPluck, time_sec: 4.9, duration_sec: 2.0, gain: 0.76, pitch: 1.18, pan: 0.0 },
        FoleyCue { kind: FoleyKind::JadeChime, time_sec: 6.3, duration_sec: 2.2, gain: 0.66, pitch: 1.0, pan: 0.1 },
        FoleyCue { kind: FoleyKind::GuqinPluck, time_sec: 7.2, duration_sec: 2.0, gain: 0.70, pitch: 0.88, pan: -0.1 },
    ];
    render_foley_wav(&cues, 9.0, &wav_path).expect("render qibaishi wav");

    let seq = ShotSequence::new("小蝌蚪找妈妈 · 齐白石纯水墨留白", W, H, FPS)
        .with_shot(ShotClip::new("荷塘初醒", s1).with_transition(TransitionKind::InkWashWipe, 12, [244, 240, 228, 255]))
        .with_shot(ShotClip::new("荷叶寻母", s2).with_transition(TransitionKind::InkWashWipe, 12, [244, 240, 228, 255]))
        .with_shot(ShotClip::new("清荷留白", s3))
        .with_audio(AudioClip {
            path: wav_path.to_string_lossy().into_owned(),
            start_sec: 0.0,
            trim_in_sec: 0.0,
            duration_sec: None,
            volume: 1.0,
            fade_in_sec: 0.2,
            fade_out_sec: 0.45,
            loop_audio: false,
        });

    let mp4_path = out_dir.join("native_tadpoles_qibaishi_9s.mp4");
    let qa_path = out_dir.join("native_tadpoles_qibaishi_9s_seq_qa.png");
    export_qa_sequence_sheet(&seq, &qa_path, 480).expect("export qibaishi qa");
    export_shot_sequence(&seq, &mp4_path, ExportOptions { format: ExportFormat::Mp4H264, crf: 17, ..Default::default() }, None)
        .expect("export qibaishi mp4");
    println!("Exported MP4: {}", mp4_path.display());
    println!("Exported QA:  {}", qa_path.display());
}
