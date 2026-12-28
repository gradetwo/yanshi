//! 100% 纯偃师原生能力创作 · 零外部图片（《元夕灯影 · NATIVE VECTOR LANTERN FESTIVAL》 9 秒 3 镜头 1280×720）。
//!
//! 全部建筑、扁舟、船夫划桨、悬灯钟摆、孔明灯群与水面倒影 100% 由偃师原生能力创作（零外部 JPG/PNG）：
//! - 原生 SVG 分层架构（`import_svg_as_tracks`）：暮夜渐变天幕、宋代拱桥、沿岸重檐画楼与暖窗剪影
//! - 完整父子分组层级骨骼（`TrackKind::Group` 嵌套继承）：
//!   - `boat_root`（木舟沿江滑行 + 水波微晃 `rot_deg`/`ty`）
//!     ├── `bow_lantern`（船头挑杆红灯笼，挂接次级物理相位延迟钟摆摇曳！）
//!     └── `boatman_oar`（蓑笠船夫与船桨周期性划水运动！）
//! - 可复用动态元件库（`SymbolDef` / `SymbolInstance`）：8 盏渐变孔明灯（内部烛火逐帧明灭）分层升空
//! - `CelFxKind::CelSparks` 元夕烟花绽放 + `PointLight` 暖金灯晕 + `Track::water_reflection_tinted` 秦淮河灯影波光 + 琵琶/檀板/大锣/水韵原声配乐

use std::path::PathBuf;
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence,
    import_svg_as_tracks, render_foley_wav, svg_path_gradient_shapes, svg_path_shapes, AnimTrack,
    AnimationProject, BlendMode, CelFxKind, CelFxParams, CelFrame, Easing,
    ExportFormat, ExportOptions, FoleyCue, FoleyKind, Keyframe, LoopMode, MotionPath,
    PaperLockMode, ParticleKind, ParticleTrackBuilder, PostProcess, ShotClip, ShotSequence,
    TextAlign, TextStaggerMode, TextTrackBuilder, Track, TrackKind, Transform2D, TransitionKind,
    VectorShape,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72;

const FONT_SERIF_CJK: &str = "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc";
const FONT_PLAYFAIR_ITALIC: &str = "/usr/share/fonts/truetype/remy-style-packs/PlayfairDisplay-Italic.ttf";

/// 纯原生 SVG 宋韵元夕河岸建筑与拱桥夜景（零外部图片）。
const LANTERN_CITY_SVG: &str = r##"
<svg viewBox="0 0 1280 720">
  <defs>
    <linearGradient id="nightSky" x1="0%" y1="0%" x2="0%" y2="100%">
      <stop offset="0%" stop-color="#0d1328"/>
      <stop offset="48%" stop-color="#1e2444"/>
      <stop offset="82%" stop-color="#4e3548"/>
      <stop offset="100%" stop-color="#8b4d42"/>
    </linearGradient>
    <radialGradient id="cityGlow" cx="50%" cy="62%" r="55%">
      <stop offset="0%" stop-color="#ffaa4c" stop-opacity="0.34"/>
      <stop offset="58%" stop-color="#d85c34" stop-opacity="0.14"/>
      <stop offset="100%" stop-color="#1e2444" stop-opacity="0.0"/>
    </radialGradient>
    <linearGradient id="riverGrad" x1="0%" y1="0%" x2="0%" y2="100%">
      <stop offset="0%" stop-color="#2c2438"/>
      <stop offset="50%" stop-color="#16182c"/>
      <stop offset="100%" stop-color="#0a0d1c"/>
    </linearGradient>
    <linearGradient id="farHill" x1="0%" y1="0%" x2="0%" y2="100%">
      <stop offset="0%" stop-color="#23243e"/>
      <stop offset="100%" stop-color="#15172a"/>
    </linearGradient>
  </defs>

  <g id="night_sky">
    <rect x="0" y="0" width="1280" height="495" fill="url(#nightSky)"/>
    <circle cx="640" cy="460" r="460" fill="url(#cityGlow)"/>
    <rect x="0" y="492" width="1280" height="228" fill="url(#riverGrad)"/>
    <!-- 弯弯娥眉月 -->
    <path d="M 240 86 C 212 98, 206 138, 232 158 C 252 172, 278 166, 288 152 C 264 156, 244 144, 240 124 C 236 106, 242 92, 240 86 Z" fill="#ffefc4"/>
  </g>

  <g id="far_city_ridge">
    <path d="M -60 495 L -60 408 C 110 368, 250 382, 410 412 C 570 442, 740 374, 930 398 C 1090 418, 1210 376, 1340 392 L 1340 495 Z" fill="url(#farHill)"/>
  </g>

  <g id="pavilion_bank">
    <!-- 左侧宋式重檐画楼剪影 -->
    <rect x="28" y="382" width="150" height="114" fill="#131424"/>
    <path d="M 8 386 C 36 376, 56 364, 103 344 C 150 364, 170 376, 198 386 Z" fill="#0d0e1c"/>
    <path d="M 32 348 C 56 340, 74 328, 103 312 C 132 328, 150 340, 174 348 Z" fill="#0d0e1c"/>
    <!-- 画楼暖金窗格 -->
    <rect x="52" y="402" width="22" height="28" rx="3" fill="#ffbe58" fill-opacity="0.92"/>
    <rect x="92" y="402" width="22" height="28" rx="3" fill="#ffcf72" fill-opacity="0.95"/>
    <rect x="132" y="402" width="22" height="28" rx="3" fill="#ffbe58" fill-opacity="0.90"/>
    <rect x="74" y="446" width="58" height="36" rx="4" fill="#e87a38" fill-opacity="0.72"/>

    <!-- 右侧江畔楼阁 -->
    <rect x="1085" y="394" width="168" height="102" fill="#131424"/>
    <path d="M 1062 398 C 1095 388, 1122 374, 1168 354 C 1214 374, 1240 388, 1272 398 Z" fill="#0d0e1c"/>
    <rect x="1114" y="414" width="24" height="28" rx="3" fill="#ffca68" fill-opacity="0.92"/>
    <rect x="1156" y="414" width="24" height="28" rx="3" fill="#ffae48" fill-opacity="0.88"/>
    <rect x="1198" y="414" width="24" height="28" rx="3" fill="#ffca68" fill-opacity="0.92"/>

    <!-- 远景石拱桥 -->
    <path d="M 410 495 L 410 462 C 515 418, 635 418, 740 462 L 740 495 L 675 495 C 655 456, 495 456, 475 495 Z" fill="#17192c"/>
    <!-- 桥栏暖色灯珠 -->
    <circle cx="485" cy="444" r="4.5" fill="#ffd278"/>
    <circle cx="535" cy="432" r="4.5" fill="#ffd278"/>
    <circle cx="575" cy="428" r="5.0" fill="#ffe298"/>
    <circle cx="615" cy="432" r="4.5" fill="#ffd278"/>
    <circle cx="665" cy="444" r="4.5" fill="#ffd278"/>
  </g>
</svg>
"##;

/// 构建完整层级嵌套的扁舟分组树（`boat_root` → `bow_lantern` 次级钟摆 + `boatman_oar` 划桨）：
/// 100% 纯原生矢量 + `TrackKind::Group` 父子变换继承！
fn build_boat_hierarchy_tracks(
    prefix: &str,
    z_base: i32,
    start_x: f32,
    end_x: f32,
    base_y: f32,
    scale: f32,
) -> Vec<Track> {
    const BW: u32 = 440;
    const BH: u32 = 260;
    const OX: f32 = 220.0;
    const OY: f32 = 140.0;

    let root_id = format!("{prefix}_boat_root");
    let hull_id = format!("{prefix}_boat_hull");
    let lantern_grp_id = format!("{prefix}_bow_lantern_grp");
    let lantern_shp_id = format!("{prefix}_bow_lantern_shp");
    let oar_grp_id = format!("{prefix}_oar_grp");
    let oar_shp_id = format!("{prefix}_oar_shp");

    // 1. 父组 `boat_root`：沿河滑行 + 柔和波浪起伏与微倾
    let mut root_kfs = Vec::new();
    for step in 0..=8 {
        let frac = step as f32 / 8.0;
        let frame = frac * (SHOT_FRAMES - 1) as f32;
        let x = start_x + (end_x - start_x) * frac - OX;
        let wave_phase = frac * std::f32::consts::TAU * 2.0;
        let y = base_y + wave_phase.sin() * 5.5 - OY;
        let rot = (wave_phase + 0.6).cos() * 2.2;
        root_kfs.push(Keyframe::new(
            frame,
            Transform2D {
                tx: x,
                ty: y,
                sx: scale,
                sy: scale,
                rot_deg: rot,
                skew_x_deg: 0.0,
                skew_y_deg: 0.0,
                pivot_x: OX,
                pivot_y: OY,
                opacity: 1.0,
            },
            Easing::Linear,
        ));
    }
    let root_track = Track {
        id: root_id.clone(),
        name: root_id.clone(),
        z_index: z_base,
        transform: AnimTrack {
            default_value: root_kfs[0].value,
            keyframes: root_kfs,
        },
        content: TrackKind::Group,
        ..Default::default()
    };

    // 2. 船身、竹篷、挑灯长竿、蓑笠船夫（全部位于 [0..BW, 0..BH] 正坐标空间，杜绝裁切）
    let mut hull_shapes = Vec::new();
    hull_shapes.extend(svg_path_gradient_shapes(
        "M 80 148 C 120 172, 320 172, 372 136 C 350 178, 306 188, 220 188 C 132 188, 96 176, 80 148 Z",
        [220.0, 136.0],
        [220.0, 188.0],
        false,
        vec![
            (0.0, [92, 50, 38, 255]),
            (0.55, [52, 28, 26, 255]),
            (1.0, [24, 14, 18, 255]),
        ],
        Some([14, 10, 14, 240]),
        1.8,
    ));
    hull_shapes.extend(svg_path_gradient_shapes(
        "M 178 154 C 184 102, 264 102, 272 154 Z",
        [225.0, 104.0],
        [225.0, 154.0],
        false,
        vec![
            (0.0, [74, 48, 40, 255]),
            (1.0, [30, 20, 24, 255]),
        ],
        Some([14, 12, 18, 220]),
        1.5,
    ));
    hull_shapes.push(VectorShape::Ellipse {
        cx: 226.0,
        cy: 144.0,
        rx: 20.0,
        ry: 10.0,
        rot_deg: 0.0,
        fill: [255, 196, 92, 220],
        stroke: None,
        stroke_width: 0.0,
    });
    // 船头弯竹灯竿（探出至 [376, 86]）
    hull_shapes.extend(svg_path_shapes(
        "M 338 144 C 352 112, 362 92, 376 86",
        None,
        Some([42, 28, 22, 255]),
        3.6,
    ));
    // 船尾蓑笠船夫剪影
    hull_shapes.extend(svg_path_shapes(
        "M 128 156 C 126 132, 144 114, 152 116 C 162 118, 164 136, 158 156 Z",
        Some([20, 18, 26, 255]),
        None,
        0.0,
    ));
    hull_shapes.extend(svg_path_shapes(
        "M 118 120 L 146 102 L 174 120 Q 146 125, 118 120 Z",
        Some([36, 28, 26, 255]),
        Some([14, 12, 16, 220]),
        1.2,
    ));

    let hull_track = Track {
        id: hull_id.clone(),
        name: hull_id,
        parent_id: Some(root_id.clone()),
        z_index: z_base + 1,
        content: TrackKind::StaticShapes {
            canvas_w: BW,
            canvas_h: BH,
            shapes: hull_shapes,
        },
        ..Default::default()
    };

    // 3. 子组 `bow_lantern_grp`：挂在船头竹竿 [376, 86]，相位延迟钟摆摇摆！
    let mut lant_kfs = Vec::new();
    for step in 0..=8 {
        let frac = step as f32 / 8.0;
        let frame = frac * (SHOT_FRAMES - 1) as f32;
        let swing = (frac * std::f32::consts::TAU * 2.0 - 0.9).sin() * 16.0;
        lant_kfs.push(Keyframe::new(
            frame,
            Transform2D {
                tx: 0.0,
                ty: 0.0,
                sx: 1.0,
                sy: 1.0,
                rot_deg: swing,
                skew_x_deg: 0.0,
                skew_y_deg: 0.0,
                pivot_x: 376.0,
                pivot_y: 86.0,
                opacity: 1.0,
            },
            Easing::Linear,
        ));
    }
    let lantern_grp = Track {
        id: lantern_grp_id.clone(),
        name: lantern_grp_id.clone(),
        parent_id: Some(root_id.clone()),
        z_index: z_base + 2,
        transform: AnimTrack {
            default_value: lant_kfs[0].value,
            keyframes: lant_kfs,
        },
        content: TrackKind::Group,
        ..Default::default()
    };
    let mut lantern_shapes = Vec::new();
    lantern_shapes.extend(svg_path_gradient_shapes(
        "M 330 118 A 46 46 0 1 0 422 118 A 46 46 0 1 0 330 118 Z",
        [376.0, 118.0],
        [422.0, 118.0],
        true,
        vec![
            (0.0, [255, 208, 102, 185]),
            (0.55, [242, 118, 48, 76]),
            (1.0, [242, 92, 36, 0]),
        ],
        None,
        0.0,
    ));
    lantern_shapes.push(VectorShape::Polyline {
        points: vec![[376.0, 86.0], [376.0, 102.0]],
        width_start: 1.8,
        width_end: 1.8,
        color: [42, 26, 20, 240],
    });
    lantern_shapes.extend(svg_path_gradient_shapes(
        "M 366 102 C 358 110, 358 128, 366 136 L 386 136 C 394 128, 394 110, 386 102 Z",
        [376.0, 118.0],
        [394.0, 118.0],
        true,
        vec![
            (0.0, [255, 240, 156, 255]),
            (0.52, [244, 118, 44, 255]),
            (1.0, [178, 38, 24, 255]),
        ],
        Some([76, 22, 16, 210]),
        1.2,
    ));
    lantern_shapes.push(VectorShape::Polyline {
        points: vec![[376.0, 136.0], [376.0, 152.0]],
        width_start: 2.6,
        width_end: 1.6,
        color: [218, 50, 36, 245],
    });

    let lantern_shp = Track {
        id: lantern_shp_id.clone(),
        name: lantern_shp_id,
        parent_id: Some(lantern_grp_id),
        z_index: z_base + 3,
        content: TrackKind::StaticShapes {
            canvas_w: BW,
            canvas_h: BH,
            shapes: lantern_shapes,
        },
        ..Default::default()
    };

    // 4. 子组 `oar_grp`：围绕船夫手部 [148, 138] 周期性摇橹划水！
    let mut oar_kfs = Vec::new();
    for step in 0..=8 {
        let frac = step as f32 / 8.0;
        let frame = frac * (SHOT_FRAMES - 1) as f32;
        let stroke_deg = (frac * std::f32::consts::TAU * 2.0).sin() * 24.0;
        oar_kfs.push(Keyframe::new(
            frame,
            Transform2D {
                tx: 0.0,
                ty: 0.0,
                sx: 1.0,
                sy: 1.0,
                rot_deg: stroke_deg,
                skew_x_deg: 0.0,
                skew_y_deg: 0.0,
                pivot_x: 148.0,
                pivot_y: 138.0,
                opacity: 1.0,
            },
            Easing::Linear,
        ));
    }
    let oar_grp = Track {
        id: oar_grp_id.clone(),
        name: oar_grp_id.clone(),
        parent_id: Some(root_id),
        z_index: z_base + 4,
        transform: AnimTrack {
            default_value: oar_kfs[0].value,
            keyframes: oar_kfs,
        },
        content: TrackKind::Group,
        ..Default::default()
    };
    let oar_shp = Track {
        id: oar_shp_id.clone(),
        name: oar_shp_id,
        parent_id: Some(oar_grp_id),
        z_index: z_base + 5,
        content: TrackKind::StaticShapes {
            canvas_w: BW,
            canvas_h: BH,
            shapes: vec![
                VectorShape::Polyline {
                    points: vec![[158.0, 130.0], [102.0, 192.0]],
                    width_start: 3.4,
                    width_end: 4.6,
                    color: [46, 30, 24, 245],
                },
                VectorShape::Ellipse {
                    cx: 100.0,
                    cy: 194.0,
                    rx: 12.0,
                    ry: 4.5,
                    rot_deg: -48.0,
                    fill: [54, 36, 28, 248],
                    stroke: None,
                    stroke_width: 0.0,
                },
            ],
        },
        ..Default::default()
    };

    vec![root_track, hull_track, lantern_grp, lantern_shp, oar_grp, oar_shp]
}

/// 可复用孔明灯动态元件（内部 4 帧烛火呼吸明灭，`SymbolDef` 供多盏天灯实例化）。
fn sky_lantern_symbol_def(id: &str) -> Track {
    let make_cel = |glow_alpha: u8, core_r: f32| -> Vec<VectorShape> {
        let mut s = Vec::new();
        // 暖橙光晕
        s.extend(svg_path_gradient_shapes(
            "M 10 56 A 46 46 0 1 0 102 56 A 46 46 0 1 0 10 56 Z",
            [56.0, 56.0],
            [102.0, 56.0],
            true,
            vec![
                (0.0, [255, 206, 98, glow_alpha]),
                (0.58, [242, 118, 42, glow_alpha / 3]),
                (1.0, [242, 88, 32, 0]),
            ],
            None,
            0.0,
        ));
        // 孔明灯纸罩梯形曲面（底部烛光亮、顶部暖红）
        s.extend(svg_path_gradient_shapes(
            "M 38 26 C 46 18, 66 18, 74 26 L 68 72 L 44 72 Z",
            [56.0, 72.0],
            [56.0, 20.0],
            false,
            vec![
                (0.0, [255, 244, 178, 255]),
                (0.45, [252, 152, 56, 250]),
                (1.0, [196, 54, 34, 246]),
            ],
            Some([112, 32, 20, 180]),
            1.1,
        ));
        // 底部跳跃火芯
        s.push(VectorShape::Circle {
            cx: 56.0,
            cy: 68.0,
            radius: core_r,
            fill: [255, 252, 224, 255],
            stroke: None,
            stroke_width: 0.0,
        });
        s
    };

    let cels = vec![
        CelFrame { hold: 4, shapes: make_cel(155, 4.2) },
        CelFrame { hold: 4, shapes: make_cel(185, 5.2) },
        CelFrame { hold: 4, shapes: make_cel(168, 4.6) },
        CelFrame { hold: 4, shapes: make_cel(142, 3.8) },
    ];
    let cel_track = Track {
        id: format!("{id}_cel"),
        name: format!("{id}_cel"),
        z_index: 1,
        content: TrackKind::CelSequence {
            canvas_w: 112,
            canvas_h: 112,
            loop_mode: LoopMode::Loop,
            cels,
        },
        ..Default::default()
    };
    Track {
        id: id.into(),
        name: id.into(),
        z_index: -10,
        content: TrackKind::SymbolDef {
            canvas_w: 112,
            canvas_h: 112,
            duration_frames: 16,
            tracks: vec![cel_track],
        },
        ..Default::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn lantern_instance(
    id: &str,
    sym: &str,
    z: i32,
    scale: f32,
    time_offset: f32,
    pts: Vec<[f32; 2]>,
    opacity: f32,
) -> Track {
    let tf = Transform2D {
        tx: 0.0,
        ty: 0.0,
        sx: scale,
        sy: scale,
        rot_deg: 0.0,
        skew_x_deg: 0.0,
        skew_y_deg: 0.0,
        pivot_x: 56.0,
        pivot_y: 56.0,
        opacity,
    };
    Track {
        id: id.into(),
        name: id.into(),
        z_index: z,
        transform: AnimTrack::constant(tf),
        motion_path: Some(MotionPath {
            points: pts,
            start_frame: 0.0,
            end_frame: (SHOT_FRAMES - 1) as f32,
            easing: Easing::EaseInOutCubic,
            auto_orient: false,
            orient_offset_deg: 0.0,
            loop_path: false,
        }),
        content: TrackKind::SymbolInstance {
            symbol_id: sym.into(),
            time_offset,
            speed_scale: 1.0,
            loop_mode: LoopMode::Loop,
            frame_override: None,
        },
        ..Default::default()
    }
}

fn lantern_post_process() -> PostProcess {
    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.28;
    pp.vignette_softness = 0.72;
    pp.warmth = 0.06;
    pp.contrast = 1.07;
    pp.saturation = 1.08;
    pp.bloom_strength = 0.18;
    pp.bloom_threshold = 0.72;
    pp.grain_strength = 0.018;
    pp
}

fn glowing_embers(id: &str, z: i32, seed: u64) -> Track {
    ParticleTrackBuilder::new(W, H)
        .kind(ParticleKind::Bokeh)
        .count(28)
        .color([255, 214, 118, 145])
        .secondary_color([248, 134, 62, 105])
        .size(2.0, 5.5)
        .speed(16.0)
        .drift(12.0, -24.0)
        .seed(seed)
        .build(id, id, z)
}

fn build_parallax_city(pan_x: f32) -> Vec<Track> {
    let mut tracks = import_svg_as_tracks(LANTERN_CITY_SVG, W, H, 0).expect("import city svg");
    for t in &mut tracks {
        let factor = match t.id.as_str() {
            "far_city_ridge" => 0.25,
            "pavilion_bank" => 0.55,
            _ => continue,
        };
        let tf0 = Transform2D::default();
        let mut tf1 = tf0;
        tf1.tx = pan_x * factor;
        t.transform = AnimTrack {
            default_value: tf0,
            keyframes: vec![
                Keyframe::new(0.0, tf0, Easing::EaseInOutCubic),
                Keyframe::new((SHOT_FRAMES - 1) as f32, tf1, Easing::EaseInOutCubic),
            ],
        };
    }
    tracks
}

fn build_shot1_river_departure() -> AnimationProject {
    let mut tracks = build_parallax_city(-34.0);
    tracks.push(sky_lantern_symbol_def("sky_lant"));
    // 升空孔明灯群（远中近三层景深）
    let fleet = [
        ("s1_l1", 10, 0.36, 0.0, vec![[280.0, 340.0], [298.0, 235.0], [320.0, 135.0]], 0.78),
        ("s1_l2", 11, 0.44, 5.0, vec![[515.0, 320.0], [500.0, 215.0], [485.0, 115.0]], 0.86),
        ("s1_l3", 12, 0.52, 9.0, vec![[760.0, 355.0], [782.0, 245.0], [805.0, 145.0]], 0.92),
        ("s1_l4", 13, 0.38, 13.0, vec![[920.0, 315.0], [902.0, 218.0], [886.0, 128.0]], 0.80),
        ("s1_l5", 16, 0.72, 3.0, vec![[375.0, 385.0], [402.0, 255.0], [430.0, 120.0]], 1.0),
        ("s1_l6", 17, 0.68, 7.0, vec![[660.0, 395.0], [642.0, 265.0], [625.0, 135.0]], 1.0),
    ];
    for (id, z, sc, off, pts, op) in fleet {
        tracks.push(lantern_instance(id, "sky_lant", z, sc, off, pts, op));
    }

    // 层级嵌套乌篷船（父组滑行摇晃 + 船头灯笼钟摆 + 船夫摇橹）
    tracks.extend(build_boat_hierarchy_tracks("s1", 20, 240.0, 620.0, 476.0, 1.02));
    // 秦淮河灯影倒影
    tracks.push(Track::water_reflection_tinted(
        "s1_river_refl",
        30,
        W,
        H,
        0.69,
        0.68,
        [24, 22, 42, 138],
        8.5,
        0.90,
    ));
    tracks.push(glowing_embers("s1_embers", 34, 711));
    // 右侧夜空竖排片名
    tracks.push(
        TextTrackBuilder::new(W, H, "元夕灯影", 1152.0, 74.0)
            .font_size(50.0)
            .font_path(FONT_SERIF_CJK)
            .color([255, 236, 186, 244])
            .vertical(true)
            .letter_spacing(12.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 6, 3.8)
            .build("s1_title", "s1_title", 40),
    );
    tracks.push(
        TextTrackBuilder::new(W, H, "层级分组 · 扁舟摇橹", 1090.0, 86.0)
            .font_size(19.0)
            .font_path(FONT_SERIF_CJK)
            .color([236, 198, 138, 220])
            .vertical(true)
            .letter_spacing(5.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 18, 2.2)
            .build("s1_sub", "s1_sub", 40),
    );
    tracks.extend(Track::vermilion_seal_tracks(
        "s1_seal", 42, W, H, 1018.0, 260.0, 32.0, "灯", 28,
    ));

    let mut proj = AnimationProject::new("native_lantern_s1", W, H, FPS, SHOT_FRAMES)
        .with_background([13, 19, 40, 255])
        .with_tracks(tracks)
        .with_post_process(lantern_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.05;
    proj
}

fn build_shot2_fireworks_celebration() -> AnimationProject {
    let mut tracks = build_parallax_city(-50.0);
    tracks.push(sky_lantern_symbol_def("sky_lant2"));

    // 璀璨元夕烟花（原生 CelFxKind::CelSparks 双发礼花）
    let fw1 = CelFxParams {
        canvas_w: W,
        canvas_h: H,
        kind: CelFxKind::CelSparks,
        start_frame: 6,
        duration_frames: 48,
        origin_uv: [0.34, 0.26],
        lit_color: [255, 232, 136, 245],
        shade_color: [246, 118, 52, 225],
        outline_color: [168, 42, 28, 195],
        count: 22,
        scale: 1.15,
        seed: 721,
    };
    let fw2 = CelFxParams {
        canvas_w: W,
        canvas_h: H,
        kind: CelFxKind::CelSparks,
        start_frame: 22,
        duration_frames: 46,
        origin_uv: [0.68, 0.22],
        lit_color: [255, 212, 148, 245],
        shade_color: [232, 86, 72, 225],
        outline_color: [142, 34, 38, 190],
        count: 20,
        scale: 1.05,
        seed: 722,
    };
    tracks.push(Track {
        id: "s2_fw1".into(),
        name: "s2_fw1".into(),
        z_index: 9,
        blend_mode: BlendMode::Add,
        content: TrackKind::CelFx { params: fw1 },
        ..Default::default()
    });
    tracks.push(Track {
        id: "s2_fw2".into(),
        name: "s2_fw2".into(),
        z_index: 9,
        blend_mode: BlendMode::Add,
        content: TrackKind::CelFx { params: fw2 },
        ..Default::default()
    });
    tracks.push(Track::point_light(
        "s2_fw_glow",
        8,
        W,
        H,
        560.0,
        195.0,
        420.0,
        [255, 198, 102, 255],
        0.22,
    ));

    let fleet = [
        ("s2_l1", 12, 0.48, 2.0, vec![[220.0, 360.0], [242.0, 248.0], [268.0, 140.0]], 0.90),
        ("s2_l2", 14, 0.64, 6.0, vec![[580.0, 370.0], [562.0, 252.0], [545.0, 140.0]], 0.96),
        ("s2_l3", 16, 0.80, 10.0, vec![[865.0, 385.0], [892.0, 255.0], [918.0, 130.0]], 1.0),
    ];
    for (id, z, sc, off, pts, op) in fleet {
        tracks.push(lantern_instance(id, "sky_lant2", z, sc, off, pts, op));
    }

    // 中景特写乌篷船穿越拱桥灯影
    tracks.extend(build_boat_hierarchy_tracks("s2", 20, 320.0, 760.0, 480.0, 1.18));
    tracks.push(Track::water_reflection_tinted(
        "s2_river_refl",
        30,
        W,
        H,
        0.69,
        0.72,
        [28, 22, 42, 132],
        9.5,
        1.05,
    ));
    tracks.push(glowing_embers("s2_embers", 34, 723));
    tracks.push(
        TextTrackBuilder::new(W, H, "东风夜放花千树 · 扁舟穿桥", 640.0, 646.0)
            .font_size(24.0)
            .font_path(FONT_SERIF_CJK)
            .color([255, 236, 192, 236])
            .align(TextAlign::Center)
            .letter_spacing(6.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 8, 2.0)
            .build("s2_caption", "s2_caption", 40),
    );

    let mut proj = AnimationProject::new("native_lantern_s2", W, H, FPS, SHOT_FRAMES)
        .with_background([13, 19, 40, 255])
        .with_tracks(tracks)
        .with_post_process(lantern_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.05;
    proj
}

fn build_shot3_lantern_endcard() -> AnimationProject {
    let mut tracks = build_parallax_city(24.0);
    tracks.push(sky_lantern_symbol_def("sky_lant3"));

    // 左侧天际群灯冉冉升起，右侧留白定版
    let fleet = [
        ("s3_l1", 12, 0.42, 1.0, vec![[175.0, 350.0], [192.0, 238.0], [210.0, 130.0]], 0.85),
        ("s3_l2", 14, 0.58, 5.0, vec![[360.0, 365.0], [346.0, 245.0], [332.0, 132.0]], 0.94),
        ("s3_l3", 16, 0.78, 9.0, vec![[510.0, 390.0], [532.0, 255.0], [556.0, 126.0]], 1.0),
        ("s3_l4", 13, 0.46, 12.0, vec![[655.0, 345.0], [642.0, 238.0], [628.0, 135.0]], 0.86),
    ];
    for (id, z, sc, off, pts, op) in fleet {
        tracks.push(lantern_instance(id, "sky_lant3", z, sc, off, pts, op));
    }

    tracks.extend(build_boat_hierarchy_tracks("s3", 20, 175.0, 445.0, 478.0, 1.04));
    tracks.push(Track::water_reflection_tinted(
        "s3_river_refl",
        30,
        W,
        H,
        0.69,
        0.66,
        [24, 22, 42, 138],
        8.0,
        0.85,
    ));
    tracks.push(glowing_embers("s3_embers", 34, 731));

    tracks.push(
        TextTrackBuilder::new(W, H, "灯 火 阑 珊", 955.0, 226.0)
            .font_size(54.0)
            .font_path(FONT_SERIF_CJK)
            .color([255, 238, 192, 244])
            .align(TextAlign::Center)
            .letter_spacing(10.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 8, 3.0)
            .build("s3_title", "s3_title", 40),
    );
    tracks.push(
        TextTrackBuilder::new(W, H, "Pure Yanshi Native SVG & Group Rigging", 955.0, 306.0)
            .font_size(20.0)
            .font_path(FONT_PLAYFAIR_ITALIC)
            .color([238, 198, 140, 228])
            .align(TextAlign::Center)
            .letter_spacing(1.5)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 20, 1.5)
            .build("s3_en", "s3_en", 40),
    );
    tracks.extend(Track::vermilion_seal_tracks(
        "s3_seal", 42, W, H, 938.0, 356.0, 36.0, "夕", 30,
    ));

    let mut proj = AnimationProject::new("native_lantern_s3", W, H, FPS, SHOT_FRAMES)
        .with_background([13, 19, 40, 255])
        .with_tracks(tracks)
        .with_post_process(lantern_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.05;
    proj
}

fn build_festival_audio() -> yanshi_animation::AudioClip {
    let wav = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/intermediate/native_lantern_river_9s.wav",
    );
    let cues = vec![
        FoleyCue::new(FoleyKind::PipaPluck, 0.15).pitch(1.00).gain(0.46),
        FoleyCue::new(FoleyKind::WaterRipple, 0.65).gain(0.36),
        FoleyCue::new(FoleyKind::PipaPluck, 1.10).pitch(1.18).gain(0.44),
        FoleyCue::new(FoleyKind::ClapperWood, 1.75).gain(0.42),
        FoleyCue::new(FoleyKind::JadeChime, 2.35).pitch(1.00).gain(0.34),
        // Shot 2: 烟花绽放 + 喜庆锣鼓琵琶
        FoleyCue::new(FoleyKind::PekingGong, 3.25).pitch(1.08).gain(0.42),
        FoleyCue::new(FoleyKind::PipaPluck, 3.65).pitch(1.33).gain(0.46),
        FoleyCue::new(FoleyKind::ClapperWood, 4.10).gain(0.44),
        FoleyCue::new(FoleyKind::PekingGong, 4.45).pitch(1.16).gain(0.38),
        FoleyCue::new(FoleyKind::WaterRipple, 5.10).gain(0.34),
        // Shot 3: 温馨收尾
        FoleyCue::new(FoleyKind::PipaPluck, 6.20).pitch(1.125).gain(0.44),
        FoleyCue::new(FoleyKind::JadeChime, 7.10).pitch(1.00).gain(0.42),
        FoleyCue::new(FoleyKind::WaterRipple, 7.85).gain(0.30),
    ];
    render_foley_wav(&cues, 9.0, &wav).expect("render lantern river audio")
}

fn main() {
    let s1 = build_shot1_river_departure();
    let s2 = build_shot2_fireworks_celebration();
    let s3 = build_shot3_lantern_endcard();

    for (name, p) in [("s1", &s1), ("s2", &s2), ("s3", &s3)] {
        let diag = audit_project_diagnostics(p);
        if !diag.layout_warnings.is_empty() {
            eprintln!("[native_lantern_river {name}] diagnostics: {:?}", diag.layout_warnings);
        }
    }

    let audio = build_festival_audio();
    let seq = ShotSequence::new("元夕灯影 · Native Vector Lantern Festival", W, H, FPS)
        .with_shot(ShotClip::new("秦淮放灯", s1).with_transition(
            TransitionKind::InkWashWipe,
            12,
            [13, 19, 40, 255],
        ))
        .with_shot(ShotClip::new("花千树烟火", s2).with_transition(
            TransitionKind::InkWashWipe,
            12,
            [13, 19, 40, 255],
        ))
        .with_shot(ShotClip::new("灯火阑珊定版", s3))
        .with_audio(audio);

    let out_dir = PathBuf::from("/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output");
    let _ = std::fs::create_dir_all(&out_dir);
    let out_mp4 = out_dir.join("native_lantern_river_9s.mp4");
    let out_qa = out_dir.join("native_lantern_river_9s_seq_qa.png");

    export_qa_sequence_sheet(&seq, &out_qa, 480).expect("export lantern QA sheet");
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
    .expect("export lantern MP4");

    println!("Rendered Native Lantern Festival: {}", out_mp4.display());
    println!("Rendered QA contact sheet: {}", out_qa.display());
}
