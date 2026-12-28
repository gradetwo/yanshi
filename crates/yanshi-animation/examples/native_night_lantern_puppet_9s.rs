//! 纯原生多层绘制资产 + Puppet25D + Rig2D 骨骼 Seam-Lock + 自动 Foley 9 秒三镜头动画：《夜泊灯影》
//!
//! 全片 100% 使用偃师原生能力制作（零外部图片），完整串联：
//! 1. `NativePaintCanvas` 多层宣纸肌理、青绿山水、水墨竹影、工笔人物 9 个平滑曲线部件与宫灯贴图；
//! 2. `Puppet25D::add_layer_part_rgba`（内置 `bleed_seam_padding` 防白缝）+ 呼吸/眨眼/转头/风动物理；
//! 3. `Rig2D` 三段骨骼（上臂→前臂→手）+ 原生绘制 `BoneAttachmentShape::Sprite`（垂坠广袖重力对齐）；
//! 4. 跨层共享骨骼 Seam-Lock（`Track::attach_to_bone("lantern_arm_rig", "hand")`）零漂移锁定宫灯、暖光晕与流苏；
//! 5. `ShotSequence::auto_generate_foley_cues` 自动转场与氛围音效 + 古琴/玉磬点缀；
//! 6. 自动运行 `audit_project_diagnostics` + `audit_project_visual_collisions` 并输出带 HUD 的 QA 联系表。

use std::path::{Path, PathBuf};
use yanshi_animation::{
    audit_project_diagnostics, audit_project_visual_collisions, bleed_seam_padding, encode_base64,
    export_qa_sequence_sheet, export_shot_sequence, render_foley_wav, AnimTrack, AnimationProject,
    AudioClip, BlendMode, BoneAttachmentShape, BoneDef, Camera2D, Easing, ExportOptions, FoleyCue,
    FoleyKind, Keyframe, NativePaintCanvas, ParamBinding, ParticleKind, ParticleTrackBuilder,
    Puppet25D, PuppetParam, PuppetPhysics, Rig2D, ShotClip, ShotSequence, TextTrackBuilder, Track,
    TrackKind, Transform2D, TransitionKind,
};

const W: u32 = 1920;
const H: u32 = 1080;
const FPS: u32 = 24;

fn out_dir() -> PathBuf {
    let p = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&p).ok();
    p
}

fn cache_dir() -> PathBuf {
    let p = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/intermediate/night_lantern_assets",
    );
    std::fs::create_dir_all(&p).ok();
    p
}

fn rgba_to_png_b64(mut rgba: Vec<u8>, w: u32, h: u32, bleed_px: u32) -> String {
    if bleed_px > 0 {
        bleed_seam_padding(&mut rgba, w, h, bleed_px);
    }
    let png = yanshi_render::png::encode_png(w, h, &rgba).expect("encode_png");
    encode_base64(&png)
}

/// Catmull-Rom 闭合平滑曲线采样：把稀疏控制点升级为圆润无折角的工笔有机轮廓。
fn smooth_closed_poly(ctrl: &[[f32; 2]], steps_per_seg: usize) -> Vec<[f32; 2]> {
    let n = ctrl.len();
    if n < 3 {
        return ctrl.to_vec();
    }
    let mut out = Vec::with_capacity(n * steps_per_seg);
    for i in 0..n {
        let p0 = ctrl[(i + n - 1) % n];
        let p1 = ctrl[i];
        let p2 = ctrl[(i + 1) % n];
        let p3 = ctrl[(i + 2) % n];
        for s in 0..steps_per_seg {
            let t = s as f32 / steps_per_seg as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let x = 0.5
                * ((2.0 * p1[0])
                    + (-p0[0] + p2[0]) * t
                    + (2.0 * p0[0] - 5.0 * p1[0] + 4.0 * p2[0] - p3[0]) * t2
                    + (-p0[0] + 3.0 * p1[0] - 3.0 * p2[0] + p3[0]) * t3);
            let y = 0.5
                * ((2.0 * p1[1])
                    + (-p0[1] + p2[1]) * t
                    + (2.0 * p0[1] - 5.0 * p1[1] + 4.0 * p2[1] - p3[1]) * t2
                    + (-p0[1] + 3.0 * p1[1] - 3.0 * p2[1] + p3[1]) * t3);
            out.push([x, y]);
        }
    }
    out
}

/// Catmull-Rom 开放平滑曲线采样，用于流畅的衣褶、发丝、眉眼与竹叶线描。
fn smooth_open_curve(ctrl: &[[f32; 2]], steps_per_seg: usize) -> Vec<[f32; 2]> {
    let n = ctrl.len();
    if n < 3 {
        return ctrl.to_vec();
    }
    let mut out = Vec::with_capacity((n - 1) * steps_per_seg + 1);
    for i in 0..(n - 1) {
        let p0 = if i == 0 { ctrl[0] } else { ctrl[i - 1] };
        let p1 = ctrl[i];
        let p2 = ctrl[i + 1];
        let p3 = if i + 2 >= n { ctrl[n - 1] } else { ctrl[i + 2] };
        for s in 0..steps_per_seg {
            let t = s as f32 / steps_per_seg as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let x = 0.5
                * ((2.0 * p1[0])
                    + (-p0[0] + p2[0]) * t
                    + (2.0 * p0[0] - 5.0 * p1[0] + 4.0 * p2[0] - p3[0]) * t2
                    + (-p0[0] + 3.0 * p1[0] - 3.0 * p2[0] + p3[0]) * t3);
            let y = 0.5
                * ((2.0 * p1[1])
                    + (-p0[1] + p2[1]) * t
                    + (2.0 * p0[1] - 5.0 * p1[1] + 4.0 * p2[1] - p3[1]) * t2
                    + (-p0[1] + 3.0 * p1[1] - 3.0 * p2[1] + p3[1]) * t3);
            out.push([x, y]);
        }
    }
    out.push(ctrl[n - 1]);
    out
}

fn paint_stroke(
    c: &mut NativePaintCanvas,
    pts: &[[f32; 2]],
    rgba: [u8; 4],
    start_w: f32,
    end_w: f32,
    dry_brush: f32,
    seed: u64,
) {
    if pts.len() < 2 {
        return;
    }
    let dense = if pts.len() >= 3 {
        smooth_open_curve(pts, 6)
    } else {
        pts.to_vec()
    };
    let max_w = start_w.max(end_w).max(1.0);
    let n = (dense.len() - 1) as f32;
    let p3: Vec<[f32; 3]> = dense
        .iter()
        .enumerate()
        .map(|(i, &[x, y])| {
            let t = i as f32 / n;
            let w = start_w + (end_w - start_w) * t;
            let press = (w / max_w).clamp(0.15, 1.0);
            [x, y, press]
        })
        .collect();
    c.paint_tapered_calligraphy_stroke(
        &p3,
        [rgba[0], rgba[1], rgba[2]],
        max_w,
        (rgba[3] as f32 / 255.0).clamp(0.05, 1.0),
        dry_brush,
        seed,
    );
}

fn ellipse_poly(cx: f32, cy: f32, rx: f32, ry: f32, segs: usize) -> Vec<[f32; 2]> {
    (0..segs)
        .map(|i| {
            let a = std::f32::consts::TAU * (i as f32) / (segs as f32);
            [cx + rx * a.cos(), cy + ry * a.sin()]
        })
        .collect()
}

fn rounded_face_poly(cx: f32, cy: f32, rx: f32, ry: f32) -> Vec<[f32; 2]> {
    let mut pts = Vec::with_capacity(64);
    for i in 0..64 {
        let a = std::f32::consts::TAU * (i as f32) / 64.0;
        let cos_a = a.cos();
        let sin_a = a.sin();
        let jaw_taper = if sin_a > 0.0 {
            1.0 - 0.28 * sin_a.powf(1.45)
        } else {
            1.0 + 0.02 * (-sin_a)
        };
        let asym = if cos_a < 0.0 { 0.93 } else { 1.02 };
        let x = cx + rx * cos_a * jaw_taper * asym;
        let y = cy + ry * sin_a * if sin_a > 0.0 { 1.06 } else { 0.96 };
        pts.push([x, y]);
    }
    pts
}

// ============================================================================
// 1. 场景多层原生绘制资产（z_index <= 0 标记为背景层，避免干扰前景文字碰撞审计）
// ============================================================================

fn paint_night_sky_and_moon(path: &Path, moon_x: f32, moon_y: f32, moon_r: f32) -> Track {
    let mut c = NativePaintCanvas::new(W, H);
    c.fill_vertical_gradient([10, 20, 34, 255], [30, 56, 68, 255]);
    c.apply_xuan_paper_grain(0.055, 1088);
    c.paint_radial_glow(moon_x, moon_y, moon_r * 4.4, [215, 224, 198, 48]);
    c.paint_radial_glow(moon_x, moon_y, moon_r * 2.2, [246, 232, 188, 88]);
    c.paint_textured_moon(
        moon_x,
        moon_y,
        moon_r,
        [250, 238, 202],
        [204, 194, 164],
        2026,
    );
    c.to_bitmap_track("bg_sky_moon", -20, path, BlendMode::SrcOver, 1.0)
        .expect("sky track")
}

fn paint_far_mountains(path: &Path) -> Track {
    let mut c = NativePaintCanvas::new(W, H);
    c.paint_ink_mountain_ridge(
        605.0,
        195.0,
        [20, 42, 54],
        [44, 76, 84],
        [152, 182, 178],
        245.0,
        0.90,
        314,
    );
    c.paint_mist_sea(555.0, 210.0, [196, 212, 210, 52], 711);
    c.paint_ink_mountain_ridge(
        680.0,
        150.0,
        [13, 28, 40],
        [28, 52, 62],
        [116, 150, 152],
        205.0,
        0.96,
        882,
    );
    c.paint_mist_sea(668.0, 185.0, [182, 204, 204, 66], 919);
    c.to_bitmap_track("bg_mountains", -10, path, BlendMode::SrcOver, 1.0)
        .expect("mountains track")
}

fn paint_river_and_pavilion_bank(path: &Path) -> Track {
    let mut c = NativePaintCanvas::new(W, H);
    // 江水渐变底面 + 柔和山脚水汽衔接
    let river_poly = vec![
        [0.0, 738.0],
        [W as f32, 738.0],
        [W as f32, H as f32],
        [0.0, H as f32],
    ];
    c.paint_filled_polygon_gradient(&river_poly, [18, 38, 50, 245], [7, 15, 24, 255]);
    c.paint_mist_sea(712.0, 74.0, [168, 194, 196, 44], 944);

    // 丝滑水墨月光倒影（柔光椭圆波纹层叠 + 高斯微晕，彻底替代颗粒点状噪纹）
    let mut refl = NativePaintCanvas::new(W, H);
    refl.paint_radial_glow(1365.0, 860.0, 190.0, [242, 224, 174, 42]);
    for i in 0..22 {
        let t = i as f32 / 21.0;
        let y = 758.0 + t * 275.0;
        let rx = (118.0 * (1.0 - t * 0.52) + ((i * 29) % 24) as f32).max(26.0);
        let ry = 2.6 + t * 3.0;
        let cx = 1365.0 + (((i * 47) % 30) as f32 - 15.0) * (0.4 + t);
        let alpha = (95.0 * (1.0 - t * 0.62)) as u8;
        let wave = ellipse_poly(cx, y, rx, ry, 24);
        refl.paint_filled_polygon_gradient(
            &wave,
            [248, 232, 184, alpha],
            [218, 196, 148, alpha / 3],
        );
    }
    refl.blur(2.4);
    // 将柔化波纹合并进江水画布
    let r_px = refl.to_rgba8();
    let base_px = c.to_rgba8();
    let mut merged = base_px;
    for idx in (0..merged.len()).step_by(4) {
        let sa = r_px[idx + 3] as f32 / 255.0;
        if sa > 0.001 {
            for ch in 0..3 {
                let dst = merged[idx + ch] as f32;
                let src = r_px[idx + ch] as f32;
                merged[idx + ch] = (dst * (1.0 - sa) + src * sa).clamp(0.0, 255.0) as u8;
            }
            merged[idx + 3] = merged[idx + 3].max(r_px[idx + 3]);
        }
    }
    // 用合成好的水面像素重建画布再叠加岸坡与孤舟
    let mut c2 = NativePaintCanvas::new(W, H);
    // 直接绘入岸坡与乌篷小舟到独立前景画布，再用 merged 合成
    let bank = smooth_closed_poly(
        &[
            [-10.0, 755.0],
            [260.0, 764.0],
            [495.0, 796.0],
            [595.0, 825.0],
            [450.0, 862.0],
            [-10.0, 882.0],
        ],
        8,
    );
    c2.paint_filled_polygon_gradient(&bank, [12, 24, 32, 248], [6, 12, 18, 255]);

    // 乌篷小舟（平滑弧形船身 + 船篷 + 船头灯笼与水面柔倒影）
    let boat_hull = smooth_closed_poly(
        &[
            [525.0, 818.0],
            [610.0, 834.0],
            [740.0, 834.0],
            [826.0, 812.0],
            [792.0, 850.0],
            [660.0, 856.0],
            [562.0, 850.0],
        ],
        6,
    );
    c2.paint_filled_polygon_gradient(&boat_hull, [26, 30, 38, 252], [10, 14, 20, 255]);
    let boat_canopy = smooth_closed_poly(
        &[
            [618.0, 834.0],
            [632.0, 794.0],
            [672.0, 784.0],
            [708.0, 794.0],
            [722.0, 834.0],
        ],
        6,
    );
    c2.paint_filled_polygon_gradient(&boat_canopy, [36, 44, 52, 252], [16, 20, 26, 255]);
    // 船头温暖孤灯
    c2.paint_radial_glow(790.0, 800.0, 68.0, [248, 166, 72, 132]);
    c2.paint_radial_glow(790.0, 800.0, 14.0, [255, 244, 204, 242]);
    for k in 0..5 {
        let y = 865.0 + k as f32 * 14.0;
        let w = 28.0 - k as f32 * 3.5;
        let wave = ellipse_poly(790.0, y, w, 3.2, 16);
        c2.paint_filled_polygon_gradient(&wave, [246, 162, 68, 72 - k as u8 * 10], [238, 132, 52, 16]);
    }

    let fg_px = c2.to_rgba8();
    for idx in (0..merged.len()).step_by(4) {
        let sa = fg_px[idx + 3] as f32 / 255.0;
        if sa > 0.001 {
            for ch in 0..3 {
                let dst = merged[idx + ch] as f32;
                let src = fg_px[idx + ch] as f32;
                merged[idx + ch] = (dst * (1.0 - sa) + src * sa).clamp(0.0, 255.0) as u8;
            }
            merged[idx + 3] = merged[idx + 3].max(fg_px[idx + 3]);
        }
    }
    let png = yanshi_render::png::encode_png(W, H, &merged).expect("encode river png");
    std::fs::write(path, png).expect("write river png");

    Track {
        id: "bg_river_boat".into(),
        name: "bg_river_boat".into(),
        z_index: -5,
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

fn paint_bamboo_foreground(path: &Path, right_side_only: bool) -> Track {
    let mut c = NativePaintCanvas::new(W, H);
    let dark_ink = [10, 22, 28, 232];
    let mid_ink = [20, 42, 48, 210];

    let stalks_left: Vec<Vec<[f32; 2]>> = vec![
        vec![[95.0, 1080.0], [118.0, 740.0], [150.0, 390.0], [195.0, 40.0]],
        vec![[210.0, 1080.0], [225.0, 770.0], [250.0, 460.0], [285.0, 150.0]],
    ];
    if !right_side_only {
        for (idx, pts) in stalks_left.iter().enumerate() {
            let w0 = if idx == 0 { 16.0 } else { 11.0 };
            paint_stroke(&mut c, pts, dark_ink, w0, w0 * 0.45, 0.12, 500 + idx as u64);
            for (g_idx, &(bx, by, dir)) in [
                (146.0, 420.0, 1.0),
                (165.0, 290.0, 1.0),
                (130.0, 560.0, -0.7),
                (245.0, 510.0, 1.0),
                (268.0, 310.0, 1.0),
            ]
            .iter()
            .enumerate()
            {
                for k in 0..4 {
                    let ang = (-0.35 + k as f32 * 0.28) * dir;
                    let len = 85.0 + (k as f32) * 18.0;
                    let leaf = [
                        [bx, by],
                        [bx + dir * len * 0.45 * ang.cos(), by + len * 0.35 * ang.sin() + 10.0],
                        [bx + dir * len * ang.cos(), by + len * 0.72 * ang.sin() + 26.0],
                    ];
                    paint_stroke(&mut c, &leaf, mid_ink, 11.0, 1.4, 0.10, 600 + (g_idx * 4 + k) as u64);
                }
            }
        }
    }

    let stalk_r = [[1810.0, 1080.0], [1780.0, 720.0], [1738.0, 360.0], [1695.0, 30.0]];
    paint_stroke(&mut c, &stalk_r, dark_ink, 15.0, 6.0, 0.12, 700);
    for (g_idx, &(bx, by)) in [(1752.0, 460.0), (1720.0, 260.0), (1772.0, 650.0)].iter().enumerate() {
        for k in 0..4 {
            let ang = 0.25 + k as f32 * 0.24;
            let len = 95.0 + k as f32 * 16.0;
            let leaf = [
                [bx, by],
                [bx - len * 0.5 * ang.cos(), by + len * 0.25 * ang.sin() + 12.0],
                [bx - len * ang.cos(), by + len * 0.65 * ang.sin() + 28.0],
            ];
            paint_stroke(&mut c, &leaf, mid_ink, 10.5, 1.4, 0.10, 750 + (g_idx * 4 + k) as u64);
        }
    }

    c.to_bitmap_track("fg_bamboo", 80, path, BlendMode::SrcOver, 0.90)
        .expect("bamboo track")
}

fn paint_vermilion_seal(path: &Path) -> Track {
    let mut c = NativePaintCanvas::new(140, 140);
    let vermilion = [196, 56, 44, 236];
    let border = [
        [18.0, 18.0],
        [122.0, 18.0],
        [122.0, 122.0],
        [18.0, 122.0],
        [18.0, 18.0],
    ];
    paint_stroke(&mut c, &border, vermilion, 7.5, 6.5, 0.22, 801);
    paint_stroke(&mut c, &[[42.0, 38.0], [42.0, 102.0]], vermilion, 6.0, 5.0, 0.18, 802);
    paint_stroke(&mut c, &[[42.0, 68.0], [98.0, 68.0]], vermilion, 5.5, 5.0, 0.18, 803);
    paint_stroke(&mut c, &[[72.0, 38.0], [72.0, 102.0]], vermilion, 6.0, 5.0, 0.18, 804);
    paint_stroke(&mut c, &[[98.0, 42.0], [98.0, 98.0]], vermilion, 5.5, 5.0, 0.18, 805);
    paint_stroke(&mut c, &[[42.0, 42.0], [98.0, 42.0]], vermilion, 5.0, 4.5, 0.18, 806);
    paint_stroke(&mut c, &[[44.0, 98.0], [96.0, 98.0]], vermilion, 5.0, 4.5, 0.18, 807);
    c.to_bitmap_track("seal_stamp", 92, path, BlendMode::SrcOver, 0.92)
        .expect("seal track")
}

// ============================================================================
// 2. 人物多层原生绘制资产（全平滑曲线 9 部件 Puppet25D：青衣提灯少女）
// ============================================================================

fn build_maiden_puppet(duration_sec: f32, blink_secs: &[f32]) -> Puppet25D {
    let cw = 760u32;
    let ch = 920u32;
    let mut puppet = Puppet25D::new("song_lantern_maiden", cw, ch);
    puppet.origin = [cw as f32 * 0.5, ch as f32 * 0.5];

    // 1) 后发（柔和流线长垂墨发）
    {
        let mut c = NativePaintCanvas::new(360, 540);
        let poly = smooth_closed_poly(
            &[
                [122.0, 42.0],
                [180.0, 28.0],
                [244.0, 44.0],
                [288.0, 185.0],
                [310.0, 380.0],
                [282.0, 496.0],
                [190.0, 520.0],
                [98.0, 495.0],
                [66.0, 370.0],
                [82.0, 180.0],
            ],
            8,
        );
        c.paint_filled_polygon_gradient(&poly, [18, 25, 36, 255], [10, 15, 24, 255]);
        for i in 0..6 {
            let x = 98.0 + i as f32 * 33.0;
            paint_stroke(
                &mut c,
                &[[x, 70.0], [x - 10.0, 280.0], [x - 18.0, 495.0]],
                [46, 68, 84, 130],
                5.0,
                1.4,
                0.08,
                1000 + i as u64,
            );
        }
        puppet.add_layer_part_rgba("back_hair", None, 10.0, c.to_rgba8(), 360, 540, 4, 6, 4);
        puppet.parts.last_mut().unwrap().base_offset = [12.0, -52.0];
    }

    // 2) 外披斗篷后摆（圆润溜肩轮廓）
    {
        let mut c = NativePaintCanvas::new(500, 520);
        let cloak = smooth_closed_poly(
            &[
                [175.0, 38.0],
                [250.0, 26.0],
                [325.0, 38.0],
                [410.0, 150.0],
                [458.0, 360.0],
                [468.0, 505.0],
                [32.0, 505.0],
                [48.0, 350.0],
                [95.0, 150.0],
            ],
            8,
        );
        c.paint_filled_polygon_gradient(&cloak, [22, 46, 58, 255], [12, 26, 36, 255]);
        puppet.add_layer_part_rgba("cloak_back", None, 15.0, c.to_rgba8(), 500, 520, 4, 4, 4);
        puppet.parts.last_mut().unwrap().base_offset = [8.0, 185.0];
    }

    // 3) 宋制青绿交领襦裙（圆润溜肩 + 柔和衣领 + 暖灯受光）
    {
        let mut c = NativePaintCanvas::new(460, 520);
        let body = smooth_closed_poly(
            &[
                [170.0, 42.0],
                [230.0, 34.0],
                [290.0, 42.0],
                [348.0, 118.0],
                [382.0, 310.0],
                [394.0, 506.0],
                [66.0, 506.0],
                [78.0, 310.0],
                [112.0, 118.0],
            ],
            8,
        );
        c.paint_filled_polygon_gradient(&body, [72, 118, 122, 255], [32, 64, 74, 255]);
        // 左侧面向宫灯的温暖琥珀受光面
        c.paint_radial_glow(115.0, 200.0, 175.0, [246, 184, 106, 94]);
        // 交领中衣（柔和弧线衣襟）
        let collar_l = smooth_closed_poly(
            &[[176.0, 38.0], [216.0, 40.0], [254.0, 154.0], [220.0, 168.0], [186.0, 102.0]],
            6,
        );
        let collar_r = smooth_closed_poly(
            &[[284.0, 38.0], [246.0, 40.0], [202.0, 158.0], [238.0, 172.0], [274.0, 102.0]],
            6,
        );
        c.paint_filled_polygon_gradient(&collar_l, [238, 228, 208, 255], [188, 182, 164, 255]);
        c.paint_filled_polygon_gradient(&collar_r, [220, 212, 194, 255], [164, 164, 152, 255]);
        // 高腰齐胸襦裙丝带（略带弧度的圆润腰带）
        let sash = smooth_closed_poly(
            &[
                [108.0, 196.0],
                [230.0, 202.0],
                [352.0, 196.0],
                [356.0, 230.0],
                [230.0, 236.0],
                [104.0, 230.0],
            ],
            6,
        );
        c.paint_filled_polygon_gradient(&sash, [212, 172, 112, 255], [150, 110, 68, 255]);
        paint_stroke(&mut c, &[[190.0, 224.0], [172.0, 360.0], [158.0, 488.0]], [188, 62, 52, 235], 10.5, 6.5, 0.05, 1101);
        paint_stroke(&mut c, &[[214.0, 224.0], [204.0, 348.0], [198.0, 468.0]], [158, 46, 40, 225], 8.5, 5.0, 0.05, 1102);
        for (i, &(x0, x1)) in [(130.0, 108.0), (242.0, 238.0), (314.0, 340.0)].iter().enumerate() {
            paint_stroke(
                &mut c,
                &[[x0, 238.0], [(x0 + x1) * 0.5, 370.0], [x1, 495.0]],
                [20, 44, 52, 150],
                3.8,
                1.6,
                0.08,
                1110 + i as u64,
            );
        }
        puppet.add_layer_part_rgba("torso_robe", None, 20.0, c.to_rgba8(), 460, 520, 4, 5, 4);
        puppet.parts.last_mut().unwrap().base_offset = [0.0, 182.0];
    }

    // 4) 纤细颈部与柔和下颌投影（挂于 torso_robe）
    {
        let mut c = NativePaintCanvas::new(110, 110);
        let neck = smooth_closed_poly(
            &[[38.0, 14.0], [72.0, 14.0], [78.0, 96.0], [55.0, 104.0], [32.0, 96.0]],
            6,
        );
        c.paint_filled_polygon_gradient(&neck, [242, 214, 190, 255], [220, 188, 164, 255]);
        let shadow = ellipse_poly(55.0, 34.0, 20.0, 15.0, 24);
        c.paint_filled_polygon_gradient(&shadow, [168, 126, 110, 125], [168, 126, 110, 18]);
        puppet.add_layer_part_rgba(
            "neck",
            Some("torso_robe".into()),
            28.0,
            c.to_rgba8(),
            110,
            110,
            2,
            2,
            3,
        );
        puppet.parts.last_mut().unwrap().base_offset = [0.0, -214.0];
    }

    // 5) 脸部工笔底色（柔和温润鹅蛋脸、暖灯侧光、淡桃红腮红、点绛唇）
    {
        let mut c = NativePaintCanvas::new(260, 280);
        let face = rounded_face_poly(130.0, 142.0, 70.0, 88.0);
        c.paint_filled_polygon_gradient(&face, [250, 232, 210, 255], [232, 204, 182, 255]);
        c.paint_radial_glow(88.0, 150.0, 56.0, [255, 224, 174, 78]);
        c.paint_radial_glow(96.0, 162.0, 24.0, [236, 148, 136, 72]);
        c.paint_radial_glow(160.0, 164.0, 22.0, [224, 138, 128, 56]);
        paint_stroke(&mut c, &[[122.0, 134.0], [118.0, 158.0], [123.0, 164.0]], [184, 146, 128, 132], 2.2, 1.3, 0.04, 1201);
        let upper_lip = smooth_closed_poly(&[[110.0, 188.0], [122.0, 183.0], [134.0, 188.0], [122.0, 191.0]], 5);
        let lower_lip = smooth_closed_poly(&[[112.0, 189.0], [132.0, 189.0], [126.0, 197.0], [118.0, 197.0]], 5);
        c.paint_filled_polygon_gradient(&upper_lip, [196, 86, 82, 235], [168, 64, 64, 235]);
        c.paint_filled_polygon_gradient(&lower_lip, [214, 102, 96, 225], [184, 76, 74, 225]);

        puppet.add_layer_part_rgba(
            "head_face",
            Some("torso_robe".into()),
            30.0,
            c.to_rgba8(),
            260,
            280,
            3,
            3,
            4,
        );
        puppet.parts.last_mut().unwrap().base_offset = [0.0, -304.0];
    }

    // 6) 眼睛与远山眉（支持 scale_y_mul 干净眨眼）
    {
        let mut c = NativePaintCanvas::new(190, 90);
        for (idx, &(ex, rx)) in [(62.0f32, 17.0f32), (124.0f32, 18.5f32)].iter().enumerate() {
            let ey = 52.0;
            let sclera = ellipse_poly(ex, ey, rx, 9.0, 24);
            c.paint_filled_polygon_gradient(&sclera, [246, 244, 238, 250], [224, 224, 220, 250]);
            let iris = ellipse_poly(ex - 2.0, ey + 0.5, 8.6, 8.6, 24);
            c.paint_filled_polygon_gradient(&iris, [24, 34, 46, 255], [56, 78, 88, 255]);
            let pupil = ellipse_poly(ex - 2.2, ey + 0.8, 4.3, 4.3, 16);
            c.paint_filled_polygon_gradient(&pupil, [10, 14, 20, 255], [10, 14, 20, 255]);
            c.paint_radial_glow(ex - 5.2, ey - 2.6, 3.6, [255, 246, 220, 250]);
            c.paint_radial_glow(ex + 2.2, ey + 3.0, 2.2, [246, 204, 142, 195]);
            paint_stroke(
                &mut c,
                &[[ex - rx - 2.0, ey + 1.0], [ex, ey - 9.6], [ex + rx + 3.5, ey - 2.0]],
                [24, 26, 32, 248],
                4.0,
                1.8,
                0.02,
                1300 + idx as u64,
            );
            paint_stroke(
                &mut c,
                &[[ex - rx - 3.0, ey - 20.0], [ex - 1.0, ey - 26.0], [ex + rx + 4.0, ey - 21.0]],
                [42, 48, 56, 215],
                3.2,
                1.3,
                0.04,
                1310 + idx as u64,
            );
        }
        puppet.add_layer_part_rgba(
            "eyes_open",
            Some("head_face".into()),
            36.0,
            c.to_rgba8(),
            190,
            90,
            2,
            2,
            3,
        );
        puppet.parts.last_mut().unwrap().base_offset = [-4.0, -10.0];
    }

    // 7) 前额刘海与圆润垂鬓（柔和流线轮廓，自然包覆双颊）
    {
        let mut c = NativePaintCanvas::new(280, 280);
        let hair_top = smooth_closed_poly(
            &[
                [54.0, 114.0],
                [70.0, 48.0],
                [140.0, 24.0],
                [210.0, 48.0],
                [230.0, 122.0],
                [222.0, 210.0],
                [206.0, 244.0],
                [194.0, 205.0],
                [196.0, 114.0],
                [142.0, 82.0],
                [86.0, 112.0],
                [82.0, 202.0],
                [68.0, 236.0],
                [56.0, 198.0],
            ],
            7,
        );
        c.paint_filled_polygon_gradient(&hair_top, [20, 28, 40, 255], [12, 18, 28, 255]);
        for (i, &(x0, x1, y1)) in [(106.0, 94.0, 120.0), (134.0, 126.0, 114.0), (162.0, 174.0, 118.0)].iter().enumerate() {
            paint_stroke(
                &mut c,
                &[[x0, 62.0], [(x0 + x1) * 0.5, 92.0], [x1, y1]],
                [18, 26, 38, 245],
                7.2,
                1.4,
                0.04,
                1400 + i as u64,
            );
        }
        paint_stroke(&mut c, &[[84.0, 56.0], [142.0, 42.0], [200.0, 58.0]], [96, 134, 148, 125], 4.2, 1.5, 0.06, 1410);
        puppet.add_layer_part_rgba(
            "front_bangs",
            Some("head_face".into()),
            42.0,
            c.to_rgba8(),
            280,
            280,
            3,
            3,
            4,
        );
        puppet.parts.last_mut().unwrap().base_offset = [0.0, -14.0];
    }

    // 8) 宋制高髻、玉簪与朱砂发带
    {
        let mut c = NativePaintCanvas::new(240, 160);
        let bun = ellipse_poly(124.0, 82.0, 46.0, 36.0, 32);
        c.paint_filled_polygon_gradient(&bun, [22, 30, 42, 255], [12, 18, 28, 255]);
        paint_stroke(&mut c, &[[44.0, 90.0], [200.0, 62.0]], [218, 182, 108, 248], 4.8, 2.8, 0.03, 1501);
        let jade = ellipse_poly(196.0, 63.0, 10.5, 10.5, 20);
        c.paint_filled_polygon_gradient(&jade, [132, 206, 178, 255], [64, 138, 118, 255]);
        paint_stroke(&mut c, &[[158.0, 88.0], [194.0, 116.0], [222.0, 146.0]], [192, 56, 46, 240], 8.5, 3.8, 0.04, 1502);
        puppet.add_layer_part_rgba(
            "hair_bun",
            Some("head_face".into()),
            46.0,
            c.to_rgba8(),
            240,
            160,
            2,
            2,
            3,
        );
        puppet.parts.last_mut().unwrap().base_offset = [6.0, -116.0];
    }

    // 9) 左侧圆润垂袖（无棱角平滑丝绸感）
    {
        let mut c = NativePaintCanvas::new(210, 360);
        let sleeve = smooth_closed_poly(
            &[
                [66.0, 22.0],
                [128.0, 28.0],
                [170.0, 130.0],
                [184.0, 265.0],
                [160.0, 338.0],
                [82.0, 344.0],
                [38.0, 250.0],
                [42.0, 120.0],
            ],
            8,
        );
        c.paint_filled_polygon_gradient(&sleeve, [60, 104, 110, 255], [26, 54, 66, 255]);
        paint_stroke(&mut c, &[[64.0, 34.0], [42.0, 185.0], [72.0, 334.0]], [18, 36, 44, 190], 2.8, 1.8, 0.05, 1601);
        puppet.add_layer_part_rgba(
            "left_sleeve",
            Some("torso_robe".into()),
            48.0,
            c.to_rgba8(),
            210,
            360,
            3,
            4,
            4,
        );
        puppet.parts.last_mut().unwrap().base_offset = [142.0, 26.0];
    }

    // ---- 绑定 Puppet25D 表演参数 ----
    let mut breath = PuppetParam::new_1d("breath", 0.0, 1.0, 0.0, vec![0.0, 1.0]);
    breath.bindings.push(ParamBinding::translate_y("torso_robe", vec![0.0, -7.5]));
    breath.bindings.push(ParamBinding::scale_y_mul("torso_robe", vec![1.0, 1.012]));
    breath.bindings.push(ParamBinding::rotate_deg("left_sleeve", vec![0.0, 2.4]));
    puppet.add_param(breath);

    let mut blink = PuppetParam::new_1d("eye_blink", 0.0, 1.0, 1.0, vec![0.0, 1.0]);
    blink.bindings.push(ParamBinding::scale_y_mul("eyes_open", vec![0.06, 1.0]));
    puppet.add_param(blink);

    let mut head_yaw = PuppetParam::new_1d("head_yaw", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    head_yaw.bindings.push(ParamBinding::translate_x("head_face", vec![-10.0, 0.0, 10.0]));
    head_yaw.bindings.push(ParamBinding::translate_x("eyes_open", vec![-6.0, 0.0, 6.0]));
    head_yaw.bindings.push(ParamBinding::translate_x("front_bangs", vec![-4.0, 0.0, 4.0]));
    head_yaw.bindings.push(ParamBinding::rotate_deg("head_face", vec![-4.2, 0.0, 4.2]));
    puppet.add_param(head_yaw);

    let mut breeze = PuppetParam::new_1d("breeze", -1.0, 1.0, 0.0, vec![-1.0, 0.0, 1.0]);
    breeze.bindings.push(ParamBinding::rotate_deg("back_hair", vec![-4.5, 0.0, 4.5]));
    breeze.bindings.push(ParamBinding::rotate_deg("front_bangs", vec![-2.5, 0.0, 2.5]));
    breeze.bindings.push(ParamBinding::rotate_deg("hair_bun", vec![-1.8, 0.0, 1.8]));
    breeze.bindings.push(ParamBinding::rotate_deg("left_sleeve", vec![-3.2, 0.0, 3.2]));
    puppet.add_param(breeze);

    puppet.add_physics(PuppetPhysics {
        id: "hair_sway".into(),
        driver_part_id: "head_face".into(),
        output_param_id: "breeze".into(),
        stiffness: 14.0,
        damping: 3.0,
        inertia_gain: 0.75,
        wind_strength: 0.35,
        wind_freq_hz: 0.55,
        wind_phase_rad: 0.4,
    });

    puppet.add_breath_cycle(duration_sec, FPS as f32, 3.2);
    for &sec in blink_secs {
        puppet.blink_at(sec, FPS as f32);
    }
    puppet.set_param_keyframe("head_yaw", 0, -0.45, Easing::EaseInOutCubic);
    puppet.set_param_keyframe("head_yaw", (duration_sec * 0.45 * FPS as f32) as u32, -0.75, Easing::EaseInOutCubic);
    puppet.set_param_keyframe("head_yaw", (duration_sec * 0.92 * FPS as f32) as u32, 0.20, Easing::EaseInOutCubic);

    puppet
}

// ============================================================================
// 3. Rig2D 提灯手臂（广袖自然重力下垂 + 圆润关节）+ 跨层 Seam-Lock 宫灯/暖光/流苏
// ============================================================================

fn paint_upper_sleeve_sprite() -> (String, u32, u32) {
    // 骨骼朝左旋转 ~160°，局部 -Y 对应世界下方！因此广袖垂摆绘在局部上方 (小 Y)，旋转后自然重力下垂！
    let (w, h) = (168, 128);
    let mut c = NativePaintCanvas::new(w, h);
    let poly = smooth_closed_poly(
        &[
            [14.0, 74.0],
            [24.0, 34.0],
            [90.0, 22.0],
            [152.0, 44.0],
            [156.0, 92.0],
            [96.0, 102.0],
            [22.0, 98.0],
        ],
        8,
    );
    c.paint_filled_polygon_gradient(&poly, [36, 70, 80, 255], [70, 116, 120, 255]);
    c.paint_radial_glow(118.0, 62.0, 56.0, [244, 180, 98, 72]);
    (rgba_to_png_b64(c.to_rgba8(), w, h, 3), w, h)
}

fn paint_forearm_wide_sleeve_sprite() -> (String, u32, u32) {
    // 骨骼朝左旋转 ~178°，局部 -Y（y < 110）旋转后即为世界正下方！广袖垂摆平滑下垂！
    let (w, h) = (182, 168);
    let mut c = NativePaintCanvas::new(w, h);
    let poly = smooth_closed_poly(
        &[
            [14.0, 118.0],
            [16.0, 62.0],
            [52.0, 18.0],
            [126.0, 14.0],
            [164.0, 66.0],
            [168.0, 122.0],
            [114.0, 134.0],
            [36.0, 132.0],
        ],
        8,
    );
    c.paint_filled_polygon_gradient(&poly, [28, 58, 70, 255], [76, 124, 128, 255]);
    c.paint_radial_glow(140.0, 88.0, 62.0, [252, 194, 108, 110]);
    paint_stroke(&mut c, &[[20.0, 126.0], [160.0, 124.0]], [20, 38, 46, 190], 2.8, 2.0, 0.04, 1711);
    paint_stroke(&mut c, &[[162.0, 66.0], [122.0, 18.0], [46.0, 22.0]], [18, 34, 42, 195], 2.8, 1.8, 0.04, 1712);
    (rgba_to_png_b64(c.to_rgba8(), w, h, 3), w, h)
}

fn paint_hand_sprite() -> (String, u32, u32) {
    let (w, h) = (64, 52);
    let mut c = NativePaintCanvas::new(w, h);
    let palm = ellipse_poly(30.0, 26.0, 19.0, 12.0, 24);
    c.paint_filled_polygon_gradient(&palm, [252, 228, 198, 255], [224, 190, 162, 255]);
    paint_stroke(&mut c, &[[16.0, 20.0], [44.0, 20.0], [48.0, 28.0], [42.0, 34.0]], [148, 106, 86, 165], 2.0, 1.3, 0.03, 1721);
    (rgba_to_png_b64(c.to_rgba8(), w, h, 2), w, h)
}

fn build_rigged_arm_and_seam_locked_lantern(
    shoulder_x: f32,
    shoulder_y: f32,
    total_frames: u32,
    cache: &Path,
) -> (Track, Vec<Track>) {
    let (upper_b64, uw, uh) = paint_upper_sleeve_sprite();
    let (fore_b64, fw, fh) = paint_forearm_wide_sleeve_sprite();
    let (hand_b64, hw, hh) = paint_hand_sprite();

    let f_mid = (total_frames as f32) * 0.55;
    let f_end = (total_frames - 1) as f32;

    let upper_rot = AnimTrack::from_keyframes(
        152.0,
        vec![
            Keyframe { frame: 0.0, value: 152.0, easing: Easing::EaseInOutCubic },
            Keyframe { frame: f_mid, value: 168.0, easing: Easing::EaseInOutCubic },
            Keyframe { frame: f_end, value: 162.0, easing: Easing::EaseInOutCubic },
        ],
    );
    let fore_rot = AnimTrack::from_keyframes(
        26.0,
        vec![
            Keyframe { frame: 0.0, value: 26.0, easing: Easing::EaseInOutCubic },
            Keyframe { frame: f_mid, value: 14.0, easing: Easing::EaseInOutCubic },
            Keyframe { frame: f_end, value: 18.0, easing: Easing::EaseInOutCubic },
        ],
    );
    let hand_rot = AnimTrack::from_keyframes(
        -178.0,
        vec![
            Keyframe { frame: 0.0, value: -178.0, easing: Easing::EaseInOutCubic },
            Keyframe { frame: f_mid, value: -182.0, easing: Easing::EaseInOutCubic },
            Keyframe { frame: f_end, value: -180.0, easing: Easing::EaseInOutCubic },
        ],
    );

    let rig = Rig2D::new()
        .with_bone(BoneDef::new("upper_arm", None, shoulder_x, shoulder_y, 128.0, upper_rot))
        .with_bone(BoneDef::new("forearm", Some("upper_arm"), 128.0, 0.0, 142.0, fore_rot))
        .with_bone(BoneDef::new("hand", Some("forearm"), 142.0, 0.0, 32.0, hand_rot))
        .with_attachment(
            "upper_arm",
            10,
            BoneAttachmentShape::Sprite {
                file_path: None,
                rgba_b64: Some(upper_b64),
                width: uw,
                height: uh,
                offset_x: 0.0,
                offset_y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                anchor_x: 0.12,
                anchor_y: 0.62,
                rot_offset_deg: 0.0,
            },
        )
        .with_attachment(
            "forearm",
            15,
            BoneAttachmentShape::Sprite {
                file_path: None,
                rgba_b64: Some(fore_b64),
                width: fw,
                height: fh,
                offset_x: 0.0,
                offset_y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                anchor_x: 0.10,
                anchor_y: 0.72,
                rot_offset_deg: 0.0,
            },
        )
        .with_attachment(
            "hand",
            20,
            BoneAttachmentShape::Sprite {
                file_path: None,
                rgba_b64: Some(hand_b64),
                width: hw,
                height: hh,
                offset_x: 0.0,
                offset_y: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                anchor_x: 0.20,
                anchor_y: 0.50,
                rot_offset_deg: 0.0,
            },
        );

    let arm_track = Track {
        id: "lantern_arm_rig".into(),
        name: "lantern_arm_rig".into(),
        z_index: 55,
        content: TrackKind::Rigged {
            canvas_w: W,
            canvas_h: H,
            rig,
        },
        ..Default::default()
    };

    // --- 跨层 Seam-Lock 资产 1：原生工笔宫灯（锁定到 lantern_arm_rig::hand）---
    let lantern_png = cache.join("palace_lantern.png");
    {
        let mut c = NativePaintCanvas::new(220, 320);
        paint_stroke(&mut c, &[[110.0, 12.0], [110.0, 74.0]], [62, 42, 28, 250], 4.5, 4.0, 0.04, 1801);
        let cap = smooth_closed_poly(&[[66.0, 76.0], [110.0, 70.0], [154.0, 76.0], [166.0, 94.0], [54.0, 94.0]], 5);
        let base = smooth_closed_poly(&[[60.0, 266.0], [160.0, 266.0], [146.0, 286.0], [110.0, 290.0], [74.0, 286.0]], 5);
        c.paint_filled_polygon_gradient(&cap, [68, 42, 26, 255], [38, 22, 14, 255]);
        c.paint_filled_polygon_gradient(&base, [58, 36, 22, 255], [34, 20, 12, 255]);
        let silk = smooth_closed_poly(
            &[
                [64.0, 94.0],
                [156.0, 94.0],
                [174.0, 178.0],
                [154.0, 266.0],
                [66.0, 266.0],
                [46.0, 178.0],
            ],
            6,
        );
        c.paint_filled_polygon_gradient(&silk, [252, 212, 124, 252], [228, 126, 48, 252]);
        c.paint_radial_glow(110.0, 184.0, 62.0, [255, 248, 214, 215]);
        c.paint_radial_glow(110.0, 188.0, 22.0, [255, 255, 240, 245]);
        paint_stroke(&mut c, &[[74.0, 232.0], [104.0, 192.0], [140.0, 152.0]], [92, 46, 28, 175], 3.8, 1.6, 0.08, 1802);
        paint_stroke(&mut c, &[[106.0, 190.0], [134.0, 188.0]], [92, 46, 28, 160], 2.4, 1.2, 0.08, 1803);
        for &(mx, my) in &[(118.0, 166.0), (138.0, 154.0), (96.0, 180.0)] {
            c.paint_radial_glow(mx, my, 7.0, [196, 58, 42, 185]);
        }
        for (i, &(x0, x1, x2)) in [(64.0, 46.0, 66.0), (110.0, 110.0, 110.0), (156.0, 174.0, 154.0)].iter().enumerate() {
            paint_stroke(&mut c, &[[x0, 94.0], [x1, 178.0], [x2, 266.0]], [54, 32, 18, 235], 4.0, 3.8, 0.04, 1810 + i as u64);
        }
        c.save_png(&lantern_png).expect("save lantern");
    }
    let lantern_tf = |rot: f32| Transform2D {
        tx: -110.0,
        ty: 4.0,
        pivot_x: 110.0,
        pivot_y: 12.0,
        rot_deg: rot,
        ..Default::default()
    };
    let lantern_track = Track {
        id: "lantern_body".into(),
        name: "lantern_body".into(),
        z_index: 60,
        transform: AnimTrack::from_keyframes(
            lantern_tf(-4.5),
            vec![
                Keyframe { frame: 0.0, value: lantern_tf(-4.5), easing: Easing::EaseInOutCubic },
                Keyframe { frame: f_mid, value: lantern_tf(4.0), easing: Easing::EaseInOutCubic },
                Keyframe { frame: f_end, value: lantern_tf(-2.0), easing: Easing::EaseInOutCubic },
            ],
        ),
        content: TrackKind::BitmapRgba {
            width: 220,
            height: 320,
            rgba_b64: String::new(),
            file_path: Some(lantern_png.to_string_lossy().into_owned()),
            source_layer_id: None,
        },
        ..Default::default()
    }
    .attach_to_bone("lantern_arm_rig", "hand");

    // --- 跨层 Seam-Lock 资产 2：朱砂丝绸流苏（锁定到 hand，独立摆动）---
    let tassel_png = cache.join("lantern_tassel.png");
    {
        let mut c = NativePaintCanvas::new(80, 150);
        let bead = ellipse_poly(40.0, 18.0, 9.5, 9.5, 20);
        c.paint_filled_polygon_gradient(&bead, [238, 194, 102, 255], [166, 118, 48, 255]);
        for i in 0..7 {
            let spread = (i as f32 - 3.0) * 4.2;
            paint_stroke(
                &mut c,
                &[[40.0, 26.0], [40.0 + spread * 0.6, 86.0], [40.0 + spread, 140.0]],
                [198, 46, 42, 240],
                5.5,
                2.2,
                0.04,
                1900 + i as u64,
            );
        }
        c.save_png(&tassel_png).expect("save tassel");
    }
    let tassel_tf = |rot: f32| Transform2D {
        tx: -40.0,
        ty: 282.0,
        pivot_x: 40.0,
        pivot_y: 12.0,
        rot_deg: rot,
        ..Default::default()
    };
    let tassel_track = Track {
        id: "lantern_tassel".into(),
        name: "lantern_tassel".into(),
        z_index: 58,
        transform: AnimTrack::from_keyframes(
            tassel_tf(-8.0),
            vec![
                Keyframe { frame: 0.0, value: tassel_tf(-8.0), easing: Easing::EaseInOutCubic },
                Keyframe { frame: f_mid * 0.7, value: tassel_tf(9.0), easing: Easing::EaseInOutCubic },
                Keyframe { frame: f_end, value: tassel_tf(-4.5), easing: Easing::EaseInOutCubic },
            ],
        ),
        content: TrackKind::BitmapRgba {
            width: 80,
            height: 150,
            rgba_b64: String::new(),
            file_path: Some(tassel_png.to_string_lossy().into_owned()),
            source_layer_id: None,
        },
        ..Default::default()
    }
    .attach_to_bone("lantern_arm_rig", "hand");

    // --- 跨层 Seam-Lock 资产 3：Additive 暖光晕（锁定到 hand）---
    let glow_png = cache.join("lantern_glow.png");
    {
        let mut c = NativePaintCanvas::new(560, 560);
        c.paint_radial_glow(280.0, 280.0, 265.0, [246, 162, 68, 92]);
        c.paint_radial_glow(280.0, 280.0, 125.0, [255, 224, 146, 118]);
        c.save_png(&glow_png).expect("save glow");
    }
    let glow_track = Track {
        id: "lantern_glow".into(),
        name: "lantern_glow".into(),
        z_index: 65,
        blend_mode: BlendMode::Add,
        transform: AnimTrack::constant(Transform2D {
            tx: -280.0,
            ty: -94.0,
            opacity: 0.88,
            ..Default::default()
        }),
        content: TrackKind::BitmapRgba {
            width: 560,
            height: 560,
            rgba_b64: String::new(),
            file_path: Some(glow_png.to_string_lossy().into_owned()),
            source_layer_id: None,
        },
        ..Default::default()
    }
    .attach_to_bone("lantern_arm_rig", "hand");

    (arm_track, vec![tassel_track, lantern_track, glow_track])
}

fn build_fireflies(id: &str, z: i32, seed: u64, count: u32) -> Track {
    ParticleTrackBuilder::new(W, H)
        .kind(ParticleKind::Bokeh)
        .count(count)
        .color([255, 224, 138, 155])
        .secondary_color([246, 154, 72, 105])
        .size(2.2, 6.2)
        .speed(14.0)
        .drift(10.0, -18.0)
        .seed(seed)
        .build(id, id, z)
}

// ============================================================================
// 4. 三镜头编排 + 自动 Foley + 诊断/碰撞审计 + MP4 & QA 联系表导出
// ============================================================================

fn main() {
    let out = out_dir();
    let cache = cache_dir();

    let sky_wide = paint_night_sky_and_moon(&cache.join("sky_wide.png"), 1365.0, 255.0, 74.0);
    let sky_portrait = paint_night_sky_and_moon(&cache.join("sky_portrait.png"), 380.0, 225.0, 88.0);
    let mountains = paint_far_mountains(&cache.join("mountains.png"));
    let river = paint_river_and_pavilion_bank(&cache.join("river.png"));
    let bamboo_both = paint_bamboo_foreground(&cache.join("bamboo_both.png"), false);
    let bamboo_right = paint_bamboo_foreground(&cache.join("bamboo_right.png"), true);
    let seal = paint_vermilion_seal(&cache.join("seal.png"));

    // ---------------- Shot 1: 月夜青绿江景全景 (3.0s = 72f) ----------------
    let mut s1 = AnimationProject::new("s1_misty_moonlight", W, H, FPS, 72);
    s1.camera = Camera2D::with_offset_keyframes(
        W,
        H,
        AnimTrack::from_keyframes(
            0.0,
            vec![
                Keyframe { frame: 0.0, value: -18.0, easing: Easing::EaseInOutCubic },
                Keyframe { frame: 71.0, value: 18.0, easing: Easing::EaseInOutCubic },
            ],
        ),
        AnimTrack::constant(0.0),
    );
    s1.camera.zoom = AnimTrack::from_keyframes(
        1.02,
        vec![
            Keyframe { frame: 0.0, value: 1.02, easing: Easing::EaseInOutCubic },
            Keyframe { frame: 71.0, value: 1.08, easing: Easing::EaseInOutCubic },
        ],
    );
    s1.tracks.push(sky_wide);
    s1.tracks.push(mountains.clone());
    s1.tracks.push(river);
    s1.tracks.push(build_fireflies("fireflies_s1", 40, 101, 26));
    s1.tracks.push(bamboo_both);

    let mut title_s1 = TextTrackBuilder::new(W, H, "夜 泊 灯 影", 480.0, 235.0)
        .font_size(68.0)
        .color([246, 236, 206, 240])
        .drop_shadow([8, 16, 24, 165], 2.0, 3.0, 3.0)
        .build("title_s1", "title_s1", 95);
    title_s1.screen_space = true;
    title_s1.transform = AnimTrack::from_keyframes(
        Transform2D { opacity: 0.0, ..Default::default() },
        vec![
            Keyframe { frame: 0.0, value: Transform2D { opacity: 0.0, ..Default::default() }, easing: Easing::EaseOutCubic },
            Keyframe { frame: 18.0, value: Transform2D { opacity: 0.96, ..Default::default() }, easing: Easing::EaseInOutCubic },
            Keyframe { frame: 58.0, value: Transform2D { opacity: 0.96, ..Default::default() }, easing: Easing::EaseInCubic },
            Keyframe { frame: 71.0, value: Transform2D { opacity: 0.0, ..Default::default() }, easing: Easing::EaseOutCubic },
        ],
    );
    s1.tracks.push(title_s1);

    // ---------------- Shot 2: 提灯少女中景表演 (3.5s = 84f) ----------------
    let mut s2 = AnimationProject::new("s2_lantern_maiden", W, H, FPS, 84);
    s2.camera = Camera2D::centered(W, H);
    s2.camera.zoom = AnimTrack::from_keyframes(
        1.02,
        vec![
            Keyframe { frame: 0.0, value: 1.02, easing: Easing::EaseInOutCubic },
            Keyframe { frame: 83.0, value: 1.07, easing: Easing::EaseInOutCubic },
        ],
    );
    s2.tracks.push(sky_portrait.clone());
    s2.tracks.push(mountains.clone());
    s2.tracks.push(build_fireflies("fireflies_s2", 25, 202, 30));

    let maiden_s2 = build_maiden_puppet(3.5, &[1.15, 2.75]);
    let mut maiden_track_s2 = maiden_s2.to_track("maiden_puppet", "maiden_puppet", 45);
    maiden_track_s2.transform = AnimTrack::constant(Transform2D {
        tx: 740.0,
        ty: 175.0,
        ..Default::default()
    });
    s2.tracks.push(maiden_track_s2);

    let (arm_s2, locked_s2) = build_rigged_arm_and_seam_locked_lantern(1028.0, 663.0, 84, &cache);
    s2.tracks.push(arm_s2);
    s2.tracks.extend(locked_s2);
    s2.tracks.push(bamboo_right.clone());

    // ---------------- Shot 3: 诗意近景特写 + 朱文印 + 题诗 (2.5s = 60f) ----------------
    let mut s3 = AnimationProject::new("s3_poetic_finale", W, H, FPS, 60);
    s3.camera = Camera2D::centered(W, H);
    // 真正拉近成半身/面部+宫灯特写，与 Shot 2 形成明显景别对比
    s3.camera.x = AnimTrack::constant(885.0);
    s3.camera.y = AnimTrack::constant(525.0);
    s3.camera.zoom = AnimTrack::from_keyframes(
        1.36,
        vec![
            Keyframe { frame: 0.0, value: 1.36, easing: Easing::EaseInOutCubic },
            Keyframe { frame: 59.0, value: 1.46, easing: Easing::EaseInOutCubic },
        ],
    );
    s3.tracks.push(sky_portrait);
    s3.tracks.push(mountains);
    s3.tracks.push(build_fireflies("fireflies_s3", 25, 303, 24));

    let maiden_s3 = build_maiden_puppet(2.5, &[1.05]);
    let mut maiden_track_s3 = maiden_s3.to_track("maiden_puppet", "maiden_puppet", 45);
    maiden_track_s3.transform = AnimTrack::constant(Transform2D {
        tx: 740.0,
        ty: 175.0,
        ..Default::default()
    });
    s3.tracks.push(maiden_track_s3);

    let (arm_s3, locked_s3) = build_rigged_arm_and_seam_locked_lantern(1028.0, 663.0, 60, &cache);
    s3.tracks.push(arm_s3);
    s3.tracks.extend(locked_s3);
    s3.tracks.push(bamboo_right);

    // 左侧开阔夜空区放置朱文印章与收尾诗句（零视觉碰撞）
    let seal_tf = |op: f32| Transform2D {
        tx: 130.0,
        ty: 430.0,
        sx: 0.64,
        sy: 0.64,
        opacity: op,
        ..Default::default()
    };
    let mut seal_s3 = seal;
    seal_s3.screen_space = true;
    seal_s3.transform = AnimTrack::from_keyframes(
        seal_tf(0.0),
        vec![
            Keyframe { frame: 0.0, value: seal_tf(0.0), easing: Easing::EaseOutCubic },
            Keyframe { frame: 18.0, value: seal_tf(0.92), easing: Easing::EaseOutCubic },
        ],
    );
    s3.tracks.push(seal_s3);

    let mut poem_s3 = TextTrackBuilder::new(W, H, "一灯照夜水，满袖载清风", 430.0, 485.0)
        .font_size(36.0)
        .color([246, 236, 206, 242])
        .drop_shadow([8, 16, 24, 185], 1.5, 2.0, 2.5)
        .build("poem_s3", "poem_s3", 95);
    poem_s3.screen_space = true;
    poem_s3.transform = AnimTrack::from_keyframes(
        Transform2D { opacity: 0.0, ..Default::default() },
        vec![
            Keyframe { frame: 0.0, value: Transform2D { opacity: 0.0, ..Default::default() }, easing: Easing::EaseOutCubic },
            Keyframe { frame: 16.0, value: Transform2D { opacity: 0.96, ..Default::default() }, easing: Easing::EaseOutCubic },
        ],
    );
    s3.tracks.push(poem_s3);

    // ---- 逐镜头自动化体检（布局诊断 + 像素级文字遮挡碰撞审计）----
    for shot in [&s1, &s2, &s3] {
        let diag = audit_project_diagnostics(shot);
        let col = audit_project_visual_collisions(shot);
        println!(
            "[AUDIT {}] layout_warnings={} visual_collisions={}",
            shot.title,
            diag.layout_warnings.len(),
            col.len()
        );
        for w in &diag.layout_warnings {
            println!("  [LAYOUT WARN] {w}");
        }
        for w in &col {
            println!("  [COLLISION WARN] {w}");
        }
    }

    // ---- 组装 ShotSequence + 自动转场/氛围 Foley + 古琴玉磬点缀 ----
    let seq = ShotSequence::new("夜泊灯影_NativePuppetSeamLock", W, H, FPS)
        .with_shot(
            ShotClip::new("s1_misty_moonlight", s1).with_transition(
                TransitionKind::InkWashWipe,
                14,
                [12, 22, 32, 255],
            ),
        )
        .with_shot(
            ShotClip::new("s2_lantern_maiden", s2).with_transition(
                TransitionKind::GlowDissolve,
                12,
                [10, 18, 28, 255],
            ),
        )
        .with_shot(ShotClip::new("s3_poetic_finale", s3));

    let mut cues = seq.auto_generate_foley_cues(Some(FoleyKind::BambooWind));
    println!("[AUTO FOLEY] generated {} cues:", cues.len());
    for c in &cues {
        println!("  - {:?} @ {:.2}s (dur={:?})", c.kind, c.time_sec, c.duration_sec);
    }
    cues.extend([
        FoleyCue::new(FoleyKind::GuqinPluck, 0.35).pitch(0.92).gain(0.42),
        FoleyCue::new(FoleyKind::WaterRipple, 1.45).gain(0.28),
        FoleyCue::new(FoleyKind::GuqinPluck, 3.25).pitch(1.08).gain(0.44),
        FoleyCue::new(FoleyKind::JadeChime, 5.10).pitch(1.00).gain(0.32),
        FoleyCue::new(FoleyKind::GuqinPluck, 6.85).pitch(0.84).gain(0.42),
        FoleyCue::new(FoleyKind::JadeChime, 7.95).pitch(1.12).gain(0.28),
    ]);

    let wav_path = cache.join("native_night_lantern_puppet_9s.wav");
    render_foley_wav(&cues, 9.2, &wav_path).expect("render_foley_wav");

    let seq = seq.with_audio(AudioClip {
        path: wav_path.to_string_lossy().into_owned(),
        start_sec: 0.0,
        trim_in_sec: 0.0,
        duration_sec: None,
        volume: 0.88,
        fade_in_sec: 0.25,
        fade_out_sec: 0.65,
        loop_audio: false,
    });

    // ---- 导出带 HUD 标签的 QA 联系表 + 1920x1080 24fps MP4 ----
    let qa_png = out.join("native_night_lantern_puppet_9s_qa_sheet.png");
    let mp4_path = out.join("native_night_lantern_puppet_9s.mp4");

    let t0 = std::time::Instant::now();
    let tiles = export_qa_sequence_sheet(&seq, &qa_png, 480).expect("export_qa_sequence_sheet");
    println!(
        "[QA SHEET] exported {} tiles to {} in {:.2}s",
        tiles.len(),
        qa_png.display(),
        t0.elapsed().as_secs_f32()
    );

    let t1 = std::time::Instant::now();
    let report = export_shot_sequence(&seq, &mp4_path, ExportOptions::default(), None)
        .expect("export_shot_sequence");
    println!(
        "[MP4] exported {} frames ({} shots) to {} in {:.2}s",
        report.total_frames,
        report.total_shots,
        mp4_path.display(),
        t1.elapsed().as_secs_f32()
    );
}
