//! 镜头配方卡库（Shot Recipes）与程序化手绘媒介动画预设。
//!
//! 借鉴 `video-shotcraft` 的 10 大类镜头配方卡思想与 `iart-ai/javascript-animation-skills` 的
//! 零外部素材纯代码手绘工作流，提供可直接组合复用的 8 项高频镜头构建器：
//! 1. `text_as_mask`：巨型文字作 Alpha Matte 透出底层流光渐变
//! 2. `spotlight_sweep`：暗场扫光揭示主标
//! 3. `paparazzi_flash`：三连快门闪切特写
//! 4. `axis_rescale_chart`：数据曲线飙升冲轴与柱状动态增长
//! 5. `bento_grid_zoom`：苹果发布会式多格 Bento 卡片错峰推进（带感知缩放）
//! 6. `kinetic_word_tunnel`：按词基线裁切滑出（`WordClipSlideUp`）+ 弧形路径文字（Text on Path）
//! 7. `palette_ripple`：OKLCH 同心主题色涟漪扩散
//! 8. `ink_scroll_reveal`：水墨/水彩/马克笔/油画/铅笔原生媒介 Trim Paths 实时运笔

use std::collections::HashMap;

use crate::camera::Camera2D;
use crate::keyframe::{AnimTrack, Easing, Transform2D};
use crate::atmosphere_and_gauges::GaugeKind;
use crate::rig::{BoneAttachment, BoneAttachmentShape, BoneDef, Rig2D, SpringBoneConfig};
use crate::text_and_fx::{
    CastShadow, DropShadow, LayerEffects, LightSweep, OuterGlow, ParticleKind, RimLight,
    TextAlign, TextStaggerMode, TrackColorAdjust,
};
use crate::timeline::{
    AnimationProject, BlendMode, BrushMedium, ExposureMode, GradientKind, GradientStop, TimelineMarker,
    PaperLockMode, PostProcess, Track, TrackKind, TransitionClip, TransitionKind, VectorShape,
};

fn base_track(
    id: impl Into<String>,
    name: impl Into<String>,
    z_index: i32,
    in_frame: u32,
    out_frame: u32,
    content: TrackKind,
) -> Track {
    Track {
        id: id.into(),
        name: name.into(),
        parent_id: None,
        z_index,
        depth: 0.0,
        parallax_factor: 1.0,
        screen_space: false,
        visible: true,
        blend_mode: BlendMode::SrcOver,
        exposure: ExposureMode::OnOnes,
        transform: AnimTrack::constant(Transform2D::default()),
        in_frame: Some(in_frame),
        out_frame: Some(out_frame),
        motion_path: None,
        reveal_mask: None,
        effects: LayerEffects::default(),
        oscillate: None,
        matte_track_id: None,
        matte_inverted: false,
        matte_feather_px: 0.0,
        matte_mode: Default::default(),
        time_remap: None,
                    wind_warp: None,
        content,
    }
}

/// 配方 1：`text_as_mask` — 巨型镂空文字作 Alpha Matte，底层 OKLCH 流光渐变透过字形显现。
pub fn recipe_text_as_mask(
    prefix: &str,
    w: u32,
    h: u32,
    in_f: u32,
    out_f: u32,
    headline: &str,
    subtitle: &str,
) -> Vec<Track> {
    let wf = w as f32;
    let hf = h as f32;
    let mask_id = format!("{prefix}_mask");

    let mut mask_track = base_track(
        &mask_id,
        "Text Mask Matte",
        5,
        in_f,
        out_f,
        TrackKind::Text {
            canvas_w: w,
            canvas_h: h,
            text: headline.into(),
            x: wf * 0.5,
            y: hf * 0.34,
            font_size: hf * 0.25,
            font_family: Some("sans".into()),
            font_path: None,
            color: [255, 255, 255, 255],
            stroke_color: None,
            stroke_width: 0.0,
            align: TextAlign::Center,
            vertical: false,
            letter_spacing: 10.0,
            line_height: 1.1,
            typewriter: false,
            typewriter_start_frame: 0,
            typewriter_chars_per_sec: 12.0,
            max_width: None,
            stagger_mode: TextStaggerMode::ClipSlideUp,
            stagger_start_frame: in_f + 2,
            stagger_delay_frames: 1.4,
            path_points: None,
                        fill_gradient: None,
                        gradient_angle_deg: 90.0,
                        outer_stroke_color: None,
                        outer_stroke_width: 0.0,
                        skew_x_deg: 0.0,
        },
    );
    mask_track.visible = false;

    let mut fill_track = base_track(
        format!("{prefix}_oklch_fill"),
        "OKLCH Luminous Fill",
        10,
        in_f,
        out_f,
        TrackKind::Gradient {
            canvas_w: w,
            canvas_h: h,
            gradient_kind: GradientKind::LinearOklch,
            angle_deg: 28.0,
            center_x: wf * 0.5,
            center_y: hf * 0.5,
            radius: wf * 0.6,
            stops: vec![
                GradientStop { pos: 0.0, color: [255, 45, 118, 255] },
                GradientStop { pos: 0.5, color: [255, 184, 32, 255] },
                GradientStop { pos: 1.0, color: [0, 218, 255, 255] },
            ],
        },
    );
    fill_track.matte_track_id = Some(mask_id);
    fill_track.effects.perceptual_scale = true;
    fill_track.transform.set_keyframe(
        in_f as f32,
        Transform2D {
            sx: 1.32,
            sy: 1.32,
            pivot_x: wf * 0.5,
            pivot_y: hf * 0.45,
            ..Default::default()
        },
        Easing::PerceptualSpring { bounce: 0.0 },
    );
    fill_track.transform.set_keyframe(
        (in_f + 22).min(out_f) as f32,
        Transform2D {
            sx: 1.0,
            sy: 1.0,
            pivot_x: wf * 0.5,
            pivot_y: hf * 0.45,
            ..Default::default()
        },
        Easing::Linear,
    );

    let sub = base_track(
        format!("{prefix}_sub"),
        "Text Mask Subtitle",
        15,
        in_f + 10,
        out_f,
        TrackKind::Text {
            canvas_w: w,
            canvas_h: h,
            text: subtitle.into(),
            x: wf * 0.5,
            y: hf * 0.67,
            font_size: hf * 0.036,
            font_family: Some("sans".into()),
            font_path: None,
            color: [215, 222, 236, 255],
            stroke_color: None,
            stroke_width: 0.0,
            align: TextAlign::Center,
            vertical: false,
            letter_spacing: 5.0,
            line_height: 1.2,
            typewriter: false,
            typewriter_start_frame: 0,
            typewriter_chars_per_sec: 12.0,
            max_width: None,
            stagger_mode: TextStaggerMode::WordClipSlideUp,
            stagger_start_frame: in_f + 10,
            stagger_delay_frames: 2.5,
            path_points: None,
                        fill_gradient: None,
                        gradient_angle_deg: 90.0,
                        outer_stroke_color: None,
                        outer_stroke_width: 0.0,
                        skew_x_deg: 0.0,
        },
    );

    vec![mask_track, fill_track, sub]
}

/// 配方 2：`kinetic_word_tunnel` — 按词基线裁切滑出 + 弧形路径文字（Text on Path）+ 扫光主标。
pub fn recipe_kinetic_word_tunnel(
    prefix: &str,
    w: u32,
    h: u32,
    in_f: u32,
    out_f: u32,
    headline: &str,
    arc_label: &str,
) -> Vec<Track> {
    let wf = w as f32;
    let hf = h as f32;

    let bg = base_track(
        format!("{prefix}_bg"),
        "OKLCH Studio Backdrop",
        0,
        in_f,
        out_f,
        TrackKind::Gradient {
            canvas_w: w,
            canvas_h: h,
            gradient_kind: GradientKind::RadialOklch,
            angle_deg: 0.0,
            center_x: wf * 0.5,
            center_y: hf * 0.48,
            radius: wf * 0.58,
            stops: vec![
                GradientStop { pos: 0.0, color: [36, 26, 78, 255] },
                GradientStop { pos: 0.6, color: [14, 16, 30, 255] },
                GradientStop { pos: 1.0, color: [5, 6, 12, 255] },
            ],
        },
    );

    // Build smooth upper semicircle arc for Text-on-Path
    let mut arc_pts = Vec::with_capacity(33);
    let r = hf * 0.34;
    for i in 0..=32 {
        let ang = std::f32::consts::PI * (1.16 + 0.68 * (i as f32 / 32.0));
        arc_pts.push([wf * 0.5 + r * ang.cos(), hf * 0.55 + r * ang.sin()]);
    }

    let mut path_txt = base_track(
        format!("{prefix}_arc_text"),
        "Curved Path Typography",
        18,
        in_f + 4,
        out_f,
        TrackKind::Text {
            canvas_w: w,
            canvas_h: h,
            text: arc_label.into(),
            x: wf * 0.5,
            y: hf * 0.2,
            font_size: hf * 0.036,
            font_family: Some("sans".into()),
            font_path: None,
            color: [110, 232, 255, 255],
            stroke_color: None,
            stroke_width: 0.0,
            align: TextAlign::Center,
            vertical: false,
            letter_spacing: 5.0,
            line_height: 1.2,
            typewriter: false,
            typewriter_start_frame: 0,
            typewriter_chars_per_sec: 12.0,
            max_width: None,
            stagger_mode: TextStaggerMode::FadeUp,
            stagger_start_frame: in_f + 4,
            stagger_delay_frames: 0.7,
            path_points: Some(arc_pts),
                        fill_gradient: None,
                        gradient_angle_deg: 90.0,
                        outer_stroke_color: None,
                        outer_stroke_width: 0.0,
                        skew_x_deg: 0.0,
        },
    );
    path_txt.effects.glow = Some(OuterGlow {
        radius_px: 8.0,
        color: [0, 210, 255, 160],
        intensity: 1.2,
    });

    let mut hero = base_track(
        format!("{prefix}_hero"),
        "Clip Slide Headline",
        22,
        in_f,
        out_f,
        TrackKind::Text {
            canvas_w: w,
            canvas_h: h,
            text: headline.into(),
            x: wf * 0.5,
            y: hf * 0.48,
            font_size: hf * 0.095,
            font_family: Some("sans".into()),
            font_path: None,
            color: [255, 255, 255, 255],
            stroke_color: None,
            stroke_width: 0.0,
            align: TextAlign::Center,
            vertical: false,
            letter_spacing: 4.0,
            line_height: 1.18,
            typewriter: false,
            typewriter_start_frame: 0,
            typewriter_chars_per_sec: 12.0,
            max_width: Some(wf * 0.82),
            stagger_mode: TextStaggerMode::WordClipSlideUp,
            stagger_start_frame: in_f + 2,
            stagger_delay_frames: 3.0,
            path_points: None,
                        fill_gradient: None,
                        gradient_angle_deg: 90.0,
                        outer_stroke_color: None,
                        outer_stroke_width: 0.0,
                        skew_x_deg: 0.0,
        },
    );
    hero.effects.light_sweep = Some(LightSweep {
        angle_deg: 24.0,
        width_px: 70.0,
        color: [255, 250, 240, 255],
        intensity: 0.85,
        start_frame: (in_f + 8) as f32,
        end_frame: (out_f - 4) as f32,
        repeat: false,
        luma_threshold: 0.0,
    });

    vec![bg, path_txt, hero]
}

/// 配方 3：`axis_rescale_chart` — 数据柱与折线飙升冲轴（Trim Paths + 弹性柱状图）。
pub fn recipe_axis_rescale_chart(
    prefix: &str,
    w: u32,
    h: u32,
    in_f: u32,
    out_f: u32,
    title: &str,
    metric_label: &str,
) -> Vec<Track> {
    let wf = w as f32;
    let hf = h as f32;
    let mut tracks = Vec::new();

    tracks.push(base_track(
        format!("{prefix}_bg"),
        "Chart Studio BG",
        0,
        in_f,
        out_f,
        TrackKind::Gradient {
            canvas_w: w,
            canvas_h: h,
            gradient_kind: GradientKind::LinearOklch,
            angle_deg: 135.0,
            center_x: wf * 0.5,
            center_y: hf * 0.5,
            radius: wf * 0.7,
            stops: vec![
                GradientStop { pos: 0.0, color: [10, 14, 24, 255] },
                GradientStop { pos: 1.0, color: [18, 28, 46, 255] },
            ],
        },
    ));

    // Chart axes & gridlines
    let x0 = wf * 0.14;
    let x1 = wf * 0.86;
    let y_base = hf * 0.76;
    let y_top = hf * 0.28;
    let mut grid = vec![
        VectorShape::Polyline {
            points: vec![[x0, y_base], [x1, y_base]],
            width_start: 2.5,
            width_end: 2.5,
            color: [120, 134, 158, 220],
        },
        VectorShape::Polyline {
            points: vec![[x0, y_top], [x0, y_base]],
            width_start: 2.5,
            width_end: 2.5,
            color: [120, 134, 158, 220],
        },
    ];
    for i in 1..=3 {
        let gy = y_base - (y_base - y_top) * (i as f32 / 3.0);
        grid.push(VectorShape::Polyline {
            points: vec![[x0, gy], [x1, gy]],
            width_start: 1.2,
            width_end: 1.2,
            color: [56, 68, 92, 130],
        });
    }
    tracks.push(base_track(
        format!("{prefix}_axes"),
        "Chart Axes",
        5,
        in_f,
        out_f,
        TrackKind::StaticShapes {
            canvas_w: w,
            canvas_h: h,
            shapes: grid,
        },
    ));

    // 5 animated bars rising with perceptual spring
    let heights = [0.24f32, 0.36, 0.48, 0.64, 0.94];
    let bar_colors = [
        [68, 138, 255, 255],
        [48, 176, 255, 255],
        [0, 212, 210, 255],
        [100, 232, 132, 255],
        [255, 64, 112, 255],
    ];
    let bar_w = (x1 - x0) / 8.5;
    let step_x = (x1 - x0) / 5.5;
    let mut curve_pts = Vec::with_capacity(5);
    for i in 0..5 {
        let bx = x0 + step_x * (i as f32 + 0.45);
        let bh = (y_base - y_top) * heights[i];
        let by = y_base - bh;
        curve_pts.push([bx + bar_w * 0.5, by - 14.0]);
        let mut bar = base_track(
            format!("{prefix}_bar_{i}"),
            format!("Chart Bar {i}"),
            12 + i as i32,
            in_f,
            out_f,
            TrackKind::StaticShapes {
                canvas_w: w,
                canvas_h: h,
                shapes: vec![VectorShape::RoundedRect {
                    x: bx,
                    y: by,
                    w: bar_w,
                    h: bh,
                    rx: 10.0,
                    fill: bar_colors[i],
                    stroke: None,
                    stroke_width: 0.0,
                }],
            },
        );
        let t0 = (in_f + i as u32 * 3) as f32;
        let t1 = t0 + 14.0;
        bar.transform.set_keyframe(
            t0,
            Transform2D {
                sy: 0.04,
                pivot_x: bx + bar_w * 0.5,
                pivot_y: y_base,
                opacity: 0.2,
                ..Default::default()
            },
            Easing::PerceptualSpring { bounce: 0.28 },
        );
        bar.transform.set_keyframe(
            t1,
            Transform2D {
                sy: 1.0,
                pivot_x: bx + bar_w * 0.5,
                pivot_y: y_base,
                opacity: 1.0,
                ..Default::default()
            },
            Easing::Linear,
        );
        tracks.push(bar);
    }

    // Glowing trend line drawing with Trim Paths
    let mut trend = base_track(
        format!("{prefix}_trend"),
        "Spike Trend Curve",
        24,
        in_f + 4,
        out_f,
        TrackKind::StaticShapes {
            canvas_w: w,
            canvas_h: h,
            shapes: vec![VectorShape::Polyline {
                points: curve_pts,
                width_start: 5.0,
                width_end: 7.0,
                color: [255, 232, 118, 255],
            }],
        },
    );
    trend.effects.trim_start_frame = Some((in_f + 6) as f32);
    trend.effects.trim_end_frame = Some((in_f + 28) as f32);
    trend.effects.glow = Some(OuterGlow {
        radius_px: 8.0,
        color: [255, 200, 64, 180],
        intensity: 1.3,
    });
    tracks.push(trend);

    tracks.push(base_track(
        format!("{prefix}_title"),
        "Chart Title",
        30,
        in_f,
        out_f,
        TrackKind::Text {
            canvas_w: w,
            canvas_h: h,
            text: title.into(),
            x: x0,
            y: hf * 0.12,
            font_size: hf * 0.058,
            font_family: Some("sans".into()),
            font_path: None,
            color: [248, 250, 255, 255],
            stroke_color: None,
            stroke_width: 0.0,
            align: TextAlign::Left,
            vertical: false,
            letter_spacing: 2.0,
            line_height: 1.2,
            typewriter: false,
            typewriter_start_frame: 0,
            typewriter_chars_per_sec: 12.0,
            max_width: None,
            stagger_mode: TextStaggerMode::ClipSlideUp,
            stagger_start_frame: in_f + 1,
            stagger_delay_frames: 0.8,
            path_points: None,
                        fill_gradient: None,
                        gradient_angle_deg: 90.0,
                        outer_stroke_color: None,
                        outer_stroke_width: 0.0,
                        skew_x_deg: 0.0,
        },
    ));

    tracks.push(base_track(
        format!("{prefix}_metric"),
        "Hero Metric Callout",
        32,
        in_f + 16,
        out_f,
        TrackKind::Text {
            canvas_w: w,
            canvas_h: h,
            text: metric_label.into(),
            x: x1,
            y: hf * 0.12,
            font_size: hf * 0.068,
            font_family: Some("sans".into()),
            font_path: None,
            color: [255, 86, 132, 255],
            stroke_color: None,
            stroke_width: 0.0,
            align: TextAlign::Right,
            vertical: false,
            letter_spacing: 2.0,
            line_height: 1.1,
            typewriter: false,
            typewriter_start_frame: 0,
            typewriter_chars_per_sec: 12.0,
            max_width: None,
            stagger_mode: TextStaggerMode::PopScale,
            stagger_start_frame: in_f + 16,
            stagger_delay_frames: 1.2,
            path_points: None,
                        fill_gradient: None,
                        gradient_angle_deg: 90.0,
                        outer_stroke_color: None,
                        outer_stroke_width: 0.0,
                        skew_x_deg: 0.0,
        },
    ));

    tracks
}

/// 配方 4：`bento_grid_zoom` — 苹果式多格 Bento 卡片错峰飞入 + 感知缩放推进。
pub fn recipe_bento_grid_zoom(
    prefix: &str,
    w: u32,
    h: u32,
    in_f: u32,
    out_f: u32,
    cards: [(&str, [u8; 4]); 4],
) -> Vec<Track> {
    let wf = w as f32;
    let hf = h as f32;
    let mut tracks = Vec::new();

    tracks.push(base_track(
        format!("{prefix}_bg"),
        "Bento Pure White BG",
        0,
        in_f,
        out_f,
        TrackKind::Gradient {
            canvas_w: w,
            canvas_h: h,
            gradient_kind: GradientKind::Linear,
            angle_deg: 90.0,
            center_x: wf * 0.5,
            center_y: hf * 0.5,
            radius: wf * 0.7,
            stops: vec![
                GradientStop { pos: 0.0, color: [248, 249, 252, 255] },
                GradientStop { pos: 1.0, color: [232, 236, 244, 255] },
            ],
        },
    ));

    let rects = [
        (wf * 0.10, hf * 0.14, wf * 0.44, hf * 0.34),
        (wf * 0.56, hf * 0.14, wf * 0.34, hf * 0.34),
        (wf * 0.10, hf * 0.52, wf * 0.34, hf * 0.34),
        (wf * 0.46, hf * 0.52, wf * 0.44, hf * 0.34),
    ];

    for (idx, ((label, col), (x, y, cw, ch))) in cards.iter().zip(rects.iter()).enumerate() {
        let mut card = base_track(
            format!("{prefix}_card_{idx}"),
            format!("Bento Card {idx}"),
            10 + idx as i32,
            in_f,
            out_f,
            TrackKind::StaticShapes {
                canvas_w: w,
                canvas_h: h,
                shapes: vec![VectorShape::RoundedRect {
                    x: *x,
                    y: *y,
                    w: *cw,
                    h: *ch,
                    rx: 24.0,
                    fill: *col,
                    stroke: None,
                    stroke_width: 0.0,
                }],
            },
        );
        card.effects.perceptual_scale = true;
        card.effects.drop_shadow = Some(DropShadow {
            dx: 0.0,
            dy: 14.0,
            blur_px: 18.0,
            color: [16, 20, 32, 55],
        });
        let cx = x + cw * 0.5;
        let cy = y + ch * 0.5;
        let t0 = (in_f + idx as u32 * 3) as f32;
        card.transform.set_keyframe(
            t0,
            Transform2D {
                sx: 0.72,
                sy: 0.72,
                ty: 38.0,
                pivot_x: cx,
                pivot_y: cy,
                opacity: 0.0,
                ..Default::default()
            },
            Easing::PerceptualSpring { bounce: 0.18 },
        );
        card.transform.set_keyframe(
            t0 + 14.0,
            Transform2D {
                sx: 1.0,
                sy: 1.0,
                ty: 0.0,
                pivot_x: cx,
                pivot_y: cy,
                opacity: 1.0,
                ..Default::default()
            },
            Easing::Linear,
        );
        tracks.push(card);

        tracks.push(base_track(
            format!("{prefix}_label_{idx}"),
            format!("Bento Label {idx}"),
            20 + idx as i32,
            in_f + idx as u32 * 3 + 4,
            out_f,
            TrackKind::Text {
                canvas_w: w,
                canvas_h: h,
                text: (*label).into(),
                x: cx,
                y: cy - hf * 0.03,
                font_size: hf * 0.048,
                font_family: Some("sans".into()),
                font_path: None,
                color: [255, 255, 255, 255],
                stroke_color: None,
                stroke_width: 0.0,
                align: TextAlign::Center,
                vertical: false,
                letter_spacing: 2.0,
                line_height: 1.15,
                typewriter: false,
                typewriter_start_frame: 0,
                typewriter_chars_per_sec: 12.0,
                max_width: Some(cw * 0.85),
                stagger_mode: TextStaggerMode::ClipSlideUp,
                stagger_start_frame: in_f + idx as u32 * 3 + 4,
                stagger_delay_frames: 0.9,
                path_points: None,
                        fill_gradient: None,
                        gradient_angle_deg: 90.0,
                        outer_stroke_color: None,
                        outer_stroke_width: 0.0,
                        skew_x_deg: 0.0,
            },
        ));
    }

    tracks
}

/// 配方总览预设（1280×720, 24fps, 180 帧 = 7.5s）：
/// 串联 `text_as_mask` + `kinetic_word_tunnel` + `axis_rescale_chart` + `bento_grid_zoom`，
/// 展示 OKLCH 渐变、感知缩放、路径文字、基线裁切滑出、数据变量替换与 4 种电影级转场。
#[must_use]
pub fn build_shot_recipes_showcase_project(width: u32, height: u32, fps: u32) -> AnimationProject {
    let w = width.max(320);
    let h = height.max(240);
    let mut tracks = Vec::new();
    tracks.extend(recipe_text_as_mask(
        "s1",
        w,
        h,
        0,
        44,
        "{{brand}}",
        "OKLCH COLOR · PERCEPTUAL SCALE · MASK REVEAL",
    ));
    tracks.extend(recipe_kinetic_word_tunnel(
        "s2",
        w,
        h,
        45,
        89,
        "KINETIC TYPE IN MOTION",
        "TEXT ON A PATH · WORD CLIP SLIDE UP",
    ));
    tracks.extend(recipe_axis_rescale_chart(
        "s3",
        w,
        h,
        90,
        134,
        "{{chart_title}}",
        "{{metric}}",
    ));
    tracks.extend(recipe_bento_grid_zoom(
        "s4",
        w,
        h,
        135,
        179,
        [
            ("OKLCH", [236, 54, 118, 255]),
            ("TRIM PATHS", [22, 134, 242, 255]),
            ("OTIO & 剪映", [24, 172, 128, 255]),
            ("{{bento_hero}}", [28, 30, 38, 255]),
        ],
    ));

    let mut variables = HashMap::new();
    variables.insert("brand".into(), "YANSHI".into());
    variables.insert("chart_title".into(), "RENDER SPEEDUP".into());
    variables.insert("metric".into(), "+420%".into());
    variables.insert("bento_hero".into(), "RUST NATIVE".into());

    AnimationProject {
        title: "{{brand}} Shot Recipes Showcase".into(),
        width: w,
        height: h,
        fps: fps.max(12),
        total_frames: 180,
        background_rgba: [6, 7, 12, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: Camera2D::centered(w, h),
        post_process: PostProcess {
            bloom_threshold: 0.82,
            bloom_radius: 10,
            bloom_strength: 0.38,
            vignette_strength: 0.14,
            contrast: 1.05,
            saturation: 1.08,
            ..Default::default()
        },
        tracks,
        post_process_keyframes: Vec::new(),
        markers: vec![
            TimelineMarker { kind: "section".into(), frame: 0, label: "Text As Mask".into() },
            TimelineMarker { kind: "section".into(), frame: 45, label: "Kinetic Type & Path".into() },
            TimelineMarker { kind: "section".into(), frame: 90, label: "Axis Rescale Chart".into() },
            TimelineMarker { kind: "section".into(), frame: 135, label: "Bento Grid Zoom".into() },
        ],
        transitions: vec![
            TransitionClip {
                start_frame: 41.0,
                end_frame: 49.0,
                kind: TransitionKind::BlurSlide,
                color: [255, 255, 255, 255],
            },
            TransitionClip {
                start_frame: 86.0,
                end_frame: 94.0,
                kind: TransitionKind::FilmBurn,
                color: [255, 165, 60, 230],
            },
            TransitionClip {
                start_frame: 131.0,
                end_frame: 139.0,
                kind: TransitionKind::ZoomBlur,
                color: [255, 255, 255, 255],
            },
            TransitionClip {
                start_frame: 134.0,
                end_frame: 137.0,
                kind: TransitionKind::FlashCut,
                color: [255, 255, 255, 235],
            },
        ],
        variables,
    }
}

/// 程序化零素材手绘媒介动画预设（1280×720, 24fps, 120 帧 = 5.0s）：
/// 展示 `yanshi` 独家护城河——水墨/水彩/马克笔/油画/铅笔 `BrushStroke` + Trim Paths 实时运笔 + 宣纸肌理 + 线条抖动。
#[must_use]
pub fn build_painterly_procedural_project(width: u32, height: u32, fps: u32) -> AnimationProject {
    let w = width.max(320);
    let h = height.max(240);
    let wf = w as f32;
    let hf = h as f32;
    let mut tracks = Vec::new();

    // Warm Xuan paper studio wash backdrop
    tracks.push(base_track(
        "paper_wash",
        "Xuan Paper Wash",
        0,
        0,
        119,
        TrackKind::Gradient {
            canvas_w: w,
            canvas_h: h,
            gradient_kind: GradientKind::RadialOklch,
            angle_deg: 0.0,
            center_x: wf * 0.52,
            center_y: hf * 0.42,
            radius: wf * 0.72,
            stops: vec![
                GradientStop { pos: 0.0, color: [250, 244, 232, 255] },
                GradientStop { pos: 0.7, color: [238, 229, 210, 255] },
                GradientStop { pos: 1.0, color: [218, 206, 184, 255] },
            ],
        },
    ));

    // 1. Watercolor distant mountain wash (trim 0..38)
    let mut mtn_wc = base_track(
        "wc_mountain",
        "Watercolor Distant Peaks",
        10,
        0,
        119,
        TrackKind::StaticShapes {
            canvas_w: w,
            canvas_h: h,
            shapes: vec![
                VectorShape::BrushStroke {
                    points: vec![
                        [wf * 0.06, hf * 0.66],
                        [wf * 0.24, hf * 0.42],
                        [wf * 0.42, hf * 0.56],
                        [wf * 0.64, hf * 0.34],
                        [wf * 0.84, hf * 0.54],
                        [wf * 0.96, hf * 0.46],
                    ],
                    width: hf * 0.14,
                    color: [74, 126, 148, 220],
                    medium: BrushMedium::Watercolor,
                    seed: 101,
                },
                VectorShape::BrushStroke {
                    points: vec![
                        [wf * 0.12, hf * 0.72],
                        [wf * 0.36, hf * 0.56],
                        [wf * 0.58, hf * 0.64],
                        [wf * 0.88, hf * 0.58],
                    ],
                    width: hf * 0.11,
                    color: [108, 152, 134, 210],
                    medium: BrushMedium::Watercolor,
                    seed: 202,
                },
            ],
        },
    );
    mtn_wc.effects.trim_start_frame = Some(2.0);
    mtn_wc.effects.trim_end_frame = Some(36.0);
    mtn_wc.effects.boil_px = 1.2;
    mtn_wc.effects.boil_fps = 6.0;
    tracks.push(mtn_wc);

    // 2. Warm Oil sun & reflection
    let mut oil_sun = base_track(
        "oil_sun",
        "Oil Impasto Sun",
        14,
        16,
        119,
        TrackKind::StaticShapes {
            canvas_w: w,
            canvas_h: h,
            shapes: vec![VectorShape::BrushStroke {
                points: (0..=24)
                    .map(|i| {
                        let a = std::f32::consts::TAU * (i as f32 / 24.0);
                        [wf * 0.76 + hf * 0.085 * a.cos(), hf * 0.24 + hf * 0.085 * a.sin()]
                    })
                    .collect(),
                width: hf * 0.048,
                color: [226, 78, 52, 245],
                medium: BrushMedium::Oil,
                seed: 303,
            }],
        },
    );
    oil_sun.effects.trim_start_frame = Some(16.0);
    oil_sun.effects.trim_end_frame = Some(40.0);
    tracks.push(oil_sun);

    // 3. Ink foreground pine branch & river wave with 飞白 dry brush
    let mut ink_branch = base_track(
        "ink_branch",
        "Ink Calligraphy Ridge",
        22,
        24,
        119,
        TrackKind::StaticShapes {
            canvas_w: w,
            canvas_h: h,
            shapes: vec![
                VectorShape::BrushStroke {
                    points: vec![
                        [wf * 0.05, hf * 0.78],
                        [wf * 0.28, hf * 0.62],
                        [wf * 0.50, hf * 0.74],
                        [wf * 0.76, hf * 0.66],
                        [wf * 0.95, hf * 0.76],
                    ],
                    width: hf * 0.032,
                    color: [24, 24, 28, 250],
                    medium: BrushMedium::Ink,
                    seed: 404,
                },
                VectorShape::BrushStroke {
                    points: vec![
                        [wf * 0.14, hf * 0.84],
                        [wf * 0.42, hf * 0.80],
                        [wf * 0.68, hf * 0.86],
                        [wf * 0.90, hf * 0.82],
                    ],
                    width: hf * 0.018,
                    color: [44, 48, 54, 220],
                    medium: BrushMedium::Pencil,
                    seed: 505,
                },
            ],
        },
    );
    ink_branch.effects.trim_start_frame = Some(26.0);
    ink_branch.effects.trim_end_frame = Some(64.0);
    ink_branch.effects.boil_px = 1.0;
    ink_branch.effects.boil_fps = 8.0;
    tracks.push(ink_branch);

    // 4. Marker accent boat & seal stamp
    let mut marker_boat = base_track(
        "marker_boat",
        "Marker Paper Boat",
        28,
        46,
        119,
        TrackKind::StaticShapes {
            canvas_w: w,
            canvas_h: h,
            shapes: vec![
                VectorShape::BrushStroke {
                    points: vec![
                        [wf * 0.38, hf * 0.74],
                        [wf * 0.46, hf * 0.78],
                        [wf * 0.56, hf * 0.74],
                        [wf * 0.47, hf * 0.64],
                        [wf * 0.38, hf * 0.74],
                    ],
                    width: hf * 0.022,
                    color: [212, 62, 48, 235],
                    medium: BrushMedium::Marker,
                    seed: 606,
                },
            ],
        },
    );
    marker_boat.effects.trim_start_frame = Some(48.0);
    marker_boat.effects.trim_end_frame = Some(72.0);
    marker_boat.transform.set_keyframe(
        48.0,
        Transform2D { tx: -60.0, ..Default::default() },
        Easing::PerceptualSpring { bounce: 0.0 },
    );
    marker_boat.transform.set_keyframe(
        119.0,
        Transform2D { tx: 90.0, ..Default::default() },
        Easing::Linear,
    );
    tracks.push(marker_boat);

    // 5. Crisp gallery title
    tracks.push(base_track(
        "painterly_title",
        "Gallery Title",
        35,
        58,
        119,
        TrackKind::Text {
            canvas_w: w,
            canvas_h: h,
            text: "PAINTERLY PROCEDURAL".into(),
            x: wf * 0.10,
            y: hf * 0.14,
            font_size: hf * 0.068,
            font_family: Some("sans".into()),
            font_path: None,
            color: [32, 30, 28, 255],
            stroke_color: None,
            stroke_width: 0.0,
            align: TextAlign::Left,
            vertical: false,
            letter_spacing: 4.0,
            line_height: 1.15,
            typewriter: false,
            typewriter_start_frame: 0,
            typewriter_chars_per_sec: 12.0,
            max_width: None,
            stagger_mode: TextStaggerMode::ClipSlideUp,
            stagger_start_frame: 60,
            stagger_delay_frames: 1.0,
            path_points: None,
                        fill_gradient: None,
                        gradient_angle_deg: 90.0,
                        outer_stroke_color: None,
                        outer_stroke_width: 0.0,
                        skew_x_deg: 0.0,
        },
    ));
    tracks.push(base_track(
        "painterly_sub",
        "Mediums Tagline",
        36,
        72,
        119,
        TrackKind::Text {
            canvas_w: w,
            canvas_h: h,
            text: "INK · WATERCOLOR · OIL · MARKER · PENCIL  |  ZERO BITMAP ASSETS".into(),
            x: wf * 0.10,
            y: hf * 0.23,
            font_size: hf * 0.028,
            font_family: Some("sans".into()),
            font_path: None,
            color: [98, 88, 76, 255],
            stroke_color: None,
            stroke_width: 0.0,
            align: TextAlign::Left,
            vertical: false,
            letter_spacing: 3.0,
            line_height: 1.2,
            typewriter: false,
            typewriter_start_frame: 0,
            typewriter_chars_per_sec: 12.0,
            max_width: None,
            stagger_mode: TextStaggerMode::WordClipSlideUp,
            stagger_start_frame: 72,
            stagger_delay_frames: 1.8,
            path_points: None,
                        fill_gradient: None,
                        gradient_angle_deg: 90.0,
                        outer_stroke_color: None,
                        outer_stroke_width: 0.0,
                        skew_x_deg: 0.0,
        },
    ));

    AnimationProject {
        title: "Yanshi Painterly Procedural Story".into(),
        width: w,
        height: h,
        fps: fps.max(12),
        total_frames: 120,
        background_rgba: [244, 238, 224, 255],
        paper_lock: PaperLockMode::ScreenSpace,
        paper_grain_strength: 0.22,
        camera: Camera2D::centered(w, h),
        post_process: PostProcess {
            vignette_strength: 0.12,
            contrast: 1.03,
            saturation: 1.05,
            ..Default::default()
        },
        tracks,
        post_process_keyframes: Vec::new(),
        markers: vec![
            TimelineMarker { kind: "section".into(), frame: 0, label: "Watercolor Peaks".into() },
            TimelineMarker { kind: "section".into(), frame: 26, label: "Ink & Pencil Ridge".into() },
            TimelineMarker { kind: "section".into(), frame: 48, label: "Marker Boat".into() },
            TimelineMarker { kind: "section".into(), frame: 60, label: "Title Reveal".into() },
        ],
        transitions: Vec::new(),
        variables: HashMap::new(),
    }
}

/// 风格配方 9：`recipe_guofeng_darkroom` — 国风暗房烛火轮廓光与香烟飘渺氛围模板。
pub fn recipe_guofeng_darkroom(w: u32, h: u32, fps: u32, total_frames: u32) -> AnimationProject {
    let wf = w as f32;
    let hf = h as f32;
    let total = total_frames.max(24);
    let last = total - 1;
    let mut tracks = Vec::new();

    tracks.push(base_track(
        "gf_bg",
        "Darkroom Wood Gradient",
        0,
        0,
        last,
        TrackKind::Gradient {
            canvas_w: w,
            canvas_h: h,
            gradient_kind: GradientKind::Radial,
            angle_deg: 0.0,
            center_x: 0.28,
            center_y: 0.42,
            radius: 0.85,
            stops: vec![
                GradientStop { pos: 0.0, color: [38, 28, 22, 255] },
                GradientStop { pos: 0.55, color: [18, 16, 20, 255] },
                GradientStop { pos: 1.0, color: [8, 9, 13, 255] },
            ],
        },
    ));

    let mut light_int = AnimTrack::constant(0.85);
    light_int.set_keyframe(0.0, 0.72, Easing::EaseInOutQuad);
    light_int.set_keyframe((total as f32) * 0.45, 1.35, Easing::EaseInOutCubic);
    light_int.set_keyframe(last as f32, 0.88, Easing::EaseInOutQuad);
    let mut light_track = base_track(
        "gf_candle_light",
        "Candle PointLight",
        5,
        0,
        last,
        TrackKind::PointLight {
            canvas_w: w,
            canvas_h: h,
            x: wf * 0.25,
            y: hf * 0.48,
            radius: hf * 0.62,
            color: [255, 178, 86, 255],
            intensity: 1.0,
            intensity_keyframes: Some(light_int),
            flicker_hz: 6.5,
            flicker_amp: 0.16,
            falloff_power: 1.9,
            seed: 42,
        },
    );
    light_track.blend_mode = BlendMode::Screen;
    tracks.push(light_track);

    tracks.push(base_track(
        "gf_incense_smoke",
        "Incense SmokeFlow",
        10,
        0,
        last,
        TrackKind::SmokeFlow {
            canvas_w: w,
            canvas_h: h,
            primary_color: [215, 206, 192, 95],
            secondary_color: [148, 138, 128, 45],
            flow_x: 16.0,
            flow_y: -36.0,
            scale: 84.0,
            turbulence: 1.35,
            density: 1.1,
            region: Some([wf * 0.12, hf * 0.05, wf * 0.48, hf * 0.78]),
            seed: 108,
        },
    ));

    let mut figure = base_track(
        "gf_figure",
        "Ink Silhouette with Dynamic RimLight",
        20,
        0,
        last,
        TrackKind::StaticShapes {
            canvas_w: w,
            canvas_h: h,
            shapes: vec![
                VectorShape::Ellipse {
                    cx: wf * 0.58,
                    cy: hf * 0.62,
                    rx: wf * 0.09,
                    ry: hf * 0.21,
                    rot_deg: -4.0,
                    fill: [28, 30, 38, 255],
                    stroke: None,
                    stroke_width: 0.0,
                },
                VectorShape::Circle {
                    cx: wf * 0.575,
                    cy: hf * 0.36,
                    radius: hf * 0.078,
                    fill: [30, 32, 42, 255],
                    stroke: None,
                    stroke_width: 0.0,
                },
                VectorShape::TaperedStroke {
                    points: vec![
                        [wf * 0.47, hf * 0.80],
                        [wf * 0.52, hf * 0.52],
                        [wf * 0.58, hf * 0.42],
                        [wf * 0.66, hf * 0.56],
                        [wf * 0.69, hf * 0.82],
                    ],
                    widths: vec![4.0, 9.0, 6.0, 10.0, 5.0],
                    color: [20, 22, 28, 255],
                    closed: false,
                    taper_start: 0.18,
                    taper_end: 0.18,
                    roughness: 0.22,
                    seed: 7,
                },
            ],
        },
    );
    figure.effects.rim_light = Some(RimLight {
        angle_deg: 180.0,
        follow_point_light: true,
        color: [255, 214, 132, 255],
        width_px: 8.0,
        intensity: 1.15,
    });
    figure.effects.cast_shadow = Some(CastShadow {
        skew_x: 0.52,
        scale_y: 0.26,
        offset_y: 0.0,
        opacity: 0.48,
        blur_px: 5.0,
        color: [6, 8, 12, 255],
    });
    figure.effects.turbulence_amp = 1.4;
    figure.effects.turbulence_scale = 52.0;
    figure.effects.turbulence_hz = 1.6;
    tracks.push(figure);

    AnimationProject {
        title: "Guofeng Darkroom Atmosphere".into(),
        width: w,
        height: h,
        fps: fps.max(12),
        total_frames: total,
        background_rgba: [10, 11, 15, 255],
        paper_lock: PaperLockMode::ScreenSpace,
        paper_grain_strength: 0.14,
        camera: Camera2D::centered(w, h),
        post_process: PostProcess {
            vignette_strength: 0.42,
            grain_strength: 0.08,
            contrast: 1.08,
            letterbox_ratio: 2.35,
            ..Default::default()
        },
        tracks,
        post_process_keyframes: Vec::new(),
        markers: vec![
            TimelineMarker { kind: "beat".into(), frame: 0, label: "Candle Lit".into() },
            TimelineMarker { kind: "beat".into(), frame: total / 2, label: "Flicker Peak".into() },
        ],
        transitions: Vec::new(),
        variables: HashMap::new(),
    }
}

/// 风格配方 10：`recipe_indie_selective_rain` — 独立电影单色保留（黑雨红巾）+ 弹簧物理围巾模板。
pub fn recipe_indie_selective_rain(w: u32, h: u32, fps: u32, total_frames: u32) -> AnimationProject {
    let wf = w as f32;
    let hf = h as f32;
    let total = total_frames.max(24);
    let last = total - 1;
    let mut tracks = Vec::new();

    tracks.push(base_track(
        "indie_bg",
        "Monochrome Rain Sky",
        0,
        0,
        last,
        TrackKind::Gradient {
            canvas_w: w,
            canvas_h: h,
            gradient_kind: GradientKind::Linear,
            angle_deg: 90.0,
            center_x: 0.5,
            center_y: 0.5,
            radius: 0.8,
            stops: vec![
                GradientStop { pos: 0.0, color: [34, 40, 48, 255] },
                GradientStop { pos: 0.65, color: [68, 76, 86, 255] },
                GradientStop { pos: 1.0, color: [24, 28, 34, 255] },
            ],
        },
    ));

    let mut root_rot = AnimTrack::constant(-8.0);
    root_rot.set_keyframe(0.0, -10.0, Easing::EaseInOutQuad);
    root_rot.set_keyframe((total as f32) * 0.5, 14.0, Easing::EaseInOutQuad);
    root_rot.set_keyframe(last as f32, -10.0, Easing::EaseInOutQuad);
    let rig = Rig2D {
        bones: vec![
            BoneDef {
                id: "neck".into(),
                parent: None,
                local_x: wf * 0.44,
                local_y: hf * 0.46,
                length: wf * 0.08,
                angle_deg: root_rot,
                spring: None,
                    ..Default::default()
            },
            BoneDef {
                id: "scarf_mid".into(),
                parent: Some("neck".into()),
                local_x: wf * 0.08,
                local_y: 0.0,
                length: wf * 0.11,
                angle_deg: AnimTrack::constant(8.0),
                spring: Some(SpringBoneConfig {
                    stiffness: 34.0,
                    damping: 5.5,
                    gravity_y: 10.0,
                    wind_x: 12.0,
                    wind_hz: 2.2,
                    max_angle_deg: 55.0,
                    seed: 11,
                }),
                ..Default::default()
            },
            BoneDef {
                id: "scarf_tip".into(),
                parent: Some("scarf_mid".into()),
                local_x: wf * 0.11,
                local_y: 0.0,
                length: wf * 0.11,
                angle_deg: AnimTrack::constant(6.0),
                spring: Some(SpringBoneConfig {
                    stiffness: 26.0,
                    damping: 4.2,
                    gravity_y: 12.0,
                    wind_x: 18.0,
                    wind_hz: 2.6,
                    max_angle_deg: 65.0,
                    seed: 29,
                }),
                ..Default::default()
            },
        ],
        ik_constraints: Vec::new(),
        fabrik_constraints: Vec::new(),
        foot_locks: Vec::new(),
        pose_library: std::collections::BTreeMap::new(),
        pose_layers: Vec::new(),
        attachments: vec![
            BoneAttachment {
                bone_id: "neck".into(),
                z_order: 2,
            z_order_track: None,
                visual: BoneAttachmentShape::SkinnedRibbon {
                    bone_ids: vec!["neck".into(), "scarf_mid".into(), "scarf_tip".into()],
                    width_start: hf * 0.065,
                    width_end: hf * 0.022,
                    color: [224, 34, 42, 255],
                    stroke: Some([120, 14, 18, 255]),
                    stroke_width: 2.0,
                },
            },
            BoneAttachment {
                bone_id: "neck".into(),
                z_order: 1,
            z_order_track: None,
                visual: BoneAttachmentShape::Circle {
                    offset_x: -wf * 0.02,
                    offset_y: -hf * 0.07,
                    radius: hf * 0.065,
                    color: [22, 24, 28, 255],
                },
            },
        ],
    };
    let mut rig_track = base_track(
        "indie_scarf_rig",
        "Crimson Scarf Spring Rig",
        20,
        0,
        last,
        TrackKind::Rigged {
            canvas_w: w,
            canvas_h: h,
            rig,
        },
    );
    rig_track.effects.cast_shadow = Some(CastShadow {
        skew_x: 0.35,
        scale_y: 0.24,
        offset_y: 0.0,
        opacity: 0.42,
        blur_px: 4.0,
        color: [8, 10, 14, 255],
    });
    tracks.push(rig_track);

    tracks.push(base_track(
        "indie_rain",
        "Slanted Rain Streaks",
        30,
        0,
        last,
        TrackKind::Particles {
            canvas_w: w,
            canvas_h: h,
            particle_kind: ParticleKind::Rain,
            count: 72,
            seed: 99,
            color: [210, 224, 238, 165],
            secondary_color: None,
            min_size: 1.5,
            max_size: 3.0,
            speed_px_per_sec: 540.0,
            drift_x: -140.0,
            drift_y: 0.0,
            region: None,
            sprite_path: None,
            sprite_b64: None,
            spin_deg_per_sec: 0.0,
            gravity_y: 0.0,
            turbulence_amp: 0.0,
            turbulence_freq: 0.0,
        },
    ));

    AnimationProject {
        title: "Indie Selective Color Rain".into(),
        width: w,
        height: h,
        fps: fps.max(12),
        total_frames: total,
        background_rgba: [26, 30, 36, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: Camera2D::centered(w, h),
        post_process: PostProcess {
            selective_hue_deg: Some(0.0),
            selective_hue_tolerance: 26.0,
            contrast: 1.12,
            vignette_strength: 0.35,
            letterbox_ratio: 2.39,
            ..Default::default()
        },
        tracks,
        post_process_keyframes: Vec::new(),
        markers: vec![
            TimelineMarker { kind: "beat".into(), frame: 0, label: "Rain Start".into() },
            TimelineMarker { kind: "beat".into(), frame: total / 2, label: "Wind Gust".into() },
        ],
        transitions: Vec::new(),
        variables: HashMap::new(),
    }
}

/// 风格配方 11：`recipe_riso_synth_panel` — Risograph 复古合成器面板 + 仪表指针 + 摆动跳线模板。
pub fn recipe_riso_synth_panel(w: u32, h: u32, fps: u32, total_frames: u32) -> AnimationProject {
    let wf = w as f32;
    let hf = h as f32;
    let total = total_frames.max(24);
    let last = total - 1;
    let mut tracks = Vec::new();

    let mut panel = base_track(
        "riso_panel",
        "Synth Chassis",
        5,
        0,
        last,
        TrackKind::StaticShapes {
            canvas_w: w,
            canvas_h: h,
            shapes: vec![
                VectorShape::RoundedRect {
                    x: wf * 0.12,
                    y: hf * 0.16,
                    w: wf * 0.76,
                    h: hf * 0.68,
                    rx: 18.0,
                    fill: [236, 228, 210, 255],
                    stroke: Some([36, 44, 62, 255]),
                    stroke_width: 4.0,
                },
                VectorShape::TaperedStroke {
                    points: vec![
                        [wf * 0.16, hf * 0.28],
                        [wf * 0.50, hf * 0.278],
                        [wf * 0.84, hf * 0.28],
                    ],
                    widths: vec![3.0, 4.5, 3.0],
                    color: [224, 72, 54, 255],
                    closed: false,
                    taper_start: 0.1,
                    taper_end: 0.1,
                    roughness: 0.25,
                    seed: 19,
                },
            ],
        },
    );
    panel.effects.color_adjust = Some(TrackColorAdjust {
        brightness: 0.0,
        contrast: 1.04,
        saturation: 1.06,
        hue_shift_deg: 0.0,
    });
    tracks.push(panel);

    let mut vu_val = AnimTrack::constant(0.25);
    vu_val.set_keyframe(0.0, 0.22, Easing::EaseInOutQuad);
    vu_val.set_keyframe((total as f32) * 0.35, 0.86, Easing::EaseInOutCubic);
    vu_val.set_keyframe((total as f32) * 0.70, 0.42, Easing::EaseInOutQuad);
    vu_val.set_keyframe(last as f32, 0.78, Easing::EaseInOutQuad);
    tracks.push(base_track(
        "riso_vu",
        "VU Meter",
        15,
        0,
        last,
        TrackKind::ProceduralGauge {
            canvas_w: w,
            canvas_h: h,
            gauge_kind: GaugeKind::VuMeter,
            x: wf * 0.20,
            y: hf * 0.36,
            width: wf * 0.26,
            height: hf * 0.26,
            value: vu_val,
            primary_color: [32, 42, 64, 255],
            accent_color: [226, 68, 48, 255],
            bg_color: [248, 244, 232, 255],
            outline_color: [36, 44, 62, 255],
            seed: 3,
        },
    ));

    let mut knob_val = AnimTrack::constant(0.15);
    knob_val.set_keyframe(0.0, 0.15, Easing::EaseInOutCubic);
    knob_val.set_keyframe(last as f32, 0.85, Easing::EaseInOutCubic);
    tracks.push(base_track(
        "riso_knob",
        "Filter Cutoff Knob",
        16,
        0,
        last,
        TrackKind::ProceduralGauge {
            canvas_w: w,
            canvas_h: h,
            gauge_kind: GaugeKind::RotaryKnob,
            x: wf * 0.56,
            y: hf * 0.36,
            width: hf * 0.26,
            height: hf * 0.26,
            value: knob_val,
            primary_color: [44, 58, 92, 255],
            accent_color: [242, 184, 52, 255],
            bg_color: [248, 244, 232, 255],
            outline_color: [36, 44, 62, 255],
            seed: 5,
        },
    ));

    tracks.push(base_track(
        "riso_cable",
        "Modular Patch Cable",
        24,
        0,
        last,
        TrackKind::Cable {
            canvas_w: w,
            canvas_h: h,
            x0: wf * 0.24,
            y0: hf * 0.72,
            x1: wf * 0.74,
            y1: hf * 0.70,
            sag_px: hf * 0.14,
            sway_amp: 14.0,
            sway_hz: 1.4,
            thickness: 7.0,
            color: [224, 68, 52, 255],
            outline_color: Some([34, 42, 58, 255]),
            seed: 12,
        },
    ));

    AnimationProject {
        title: "Riso Retro Synth Panel".into(),
        width: w,
        height: h,
        fps: fps.max(12),
        total_frames: total,
        background_rgba: [246, 240, 226, 255],
        paper_lock: PaperLockMode::ScreenSpace,
        paper_grain_strength: 0.24,
        camera: Camera2D::centered(w, h),
        post_process: PostProcess {
            riso_misalign_px: 2.2,
            scanline_strength: 0.14,
            grain_strength: 0.06,
            vignette_strength: 0.16,
            ..Default::default()
        },
        tracks,
        post_process_keyframes: Vec::new(),
        markers: vec![
            TimelineMarker { kind: "beat".into(), frame: 0, label: "Power On".into() },
            TimelineMarker { kind: "beat".into(), frame: total / 2, label: "Peak Signal".into() },
        ],
        transitions: Vec::new(),
        variables: HashMap::new(),
    }
}
