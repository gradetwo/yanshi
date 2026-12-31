//! 100% 纯偃师原生能力创作 · 零外部图片（《鹤影清秋 · NATIVE SVG CRANE & MOON》 9 秒 3 镜头 1280×720）。
//!
//! 全部画面、角色、关键帧与光影 100% 由偃师原生引擎生成（不加载任何外部 JPG/PNG）：
//! - 原生 SVG 分层导入（`import_svg_as_tracks`）：`<linearGradient>` / `<radialGradient>` 渐变多边形 + `<g id="...">` 自动构建 `TrackKind::Group` 多层视差场景（秋夜渐变天幕、满月光晕、远中近三叠青绿远山、古亭剪影、垂枝古松）
//! - 8 帧手绘 SVG 贝塞尔关键帧原画（`TrackKind::CelSequence` 封装为 `SymbolDef` 元件，多 `SymbolInstance` 实例化）：丹顶鹤完整扇翅周期（上扬→顶点→强力下拍→滑翔→回升），沿弧线 `MotionPath` 掠月翩飞
//! - 偃师真实物理湿墨（`TrackKind::InkPhysics`）：`yanshi-ink-physics` 实时在生宣上运笔晕染出湖畔摇曳墨芦
//! - 动态湖面水波倒影（`Track::water_reflection_tinted`）+ 古松 `WindWarp` 随风轻拂 + 飘落红枫叶与月华微尘 + `GuqinPluck` / `WaterRipple` / `JadeChime` 原声配乐

use std::path::PathBuf;
use yanshi_animation::{
    audit_project_diagnostics, export_qa_sequence_sheet, export_shot_sequence,
    import_svg_as_tracks, render_foley_wav, svg_path_gradient_shapes, svg_path_shapes, AnimTrack,
    AnimationProject, BlendMode, DropShadow, Easing, ExportFormat, ExportOptions,
    FoleyCue, FoleyKind, InkStrokeClip, Keyframe, LayerEffects, LoopMode, MotionPath,
    PaperLockMode, ParticleKind, ParticleTrackBuilder, PostProcess, ShotClip, ShotSequence,
    TextAlign, TextStaggerMode, TextTrackBuilder, Track, TrackKind, Transform2D, TransitionKind,
    VectorShape, WindWarp,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const SHOT_FRAMES: u32 = 72;

const FONT_SERIF_CJK: &str = "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc";
const FONT_PLAYFAIR_ITALIC: &str = "/usr/share/fonts/truetype/remy-style-packs/PlayfairDisplay-Italic.ttf";

/// 纯原生 SVG 绘成的秋江月夜多层次景深场景（零外部图片）。
/// 每个 `<g id="...">` 在导入后直接成为可挂关键帧/风场/视差的 `TrackKind::Group`。
const AUTUMN_SCENE_SVG: &str = r##"
<svg viewBox="0 0 1280 720">
  <defs>
    <linearGradient id="skyGrad" x1="0%" y1="0%" x2="0%" y2="100%">
      <stop offset="0%" stop-color="#13223a"/>
      <stop offset="46%" stop-color="#264566"/>
      <stop offset="76%" stop-color="#7c8f8e"/>
      <stop offset="100%" stop-color="#e2c391"/>
    </linearGradient>
    <radialGradient id="moonGlow" cx="50%" cy="50%" r="50%">
      <stop offset="0%" stop-color="#fff8e2" stop-opacity="0.96"/>
      <stop offset="32%" stop-color="#fce2a6" stop-opacity="0.58"/>
      <stop offset="68%" stop-color="#e5b36d" stop-opacity="0.20"/>
      <stop offset="100%" stop-color="#d89d58" stop-opacity="0.0"/>
    </radialGradient>
    <radialGradient id="moonDisc" cx="42%" cy="38%" r="58%">
      <stop offset="0%" stop-color="#fffdf2"/>
      <stop offset="70%" stop-color="#f9e6b8"/>
      <stop offset="100%" stop-color="#e8c37c"/>
    </radialGradient>
    <linearGradient id="farMtn" x1="0%" y1="0%" x2="0%" y2="100%">
      <stop offset="0%" stop-color="#35556c"/>
      <stop offset="100%" stop-color="#7b9694"/>
    </linearGradient>
    <linearGradient id="midMtn" x1="0%" y1="0%" x2="0%" y2="100%">
      <stop offset="0%" stop-color="#1f3b4d"/>
      <stop offset="100%" stop-color="#486b6e"/>
    </linearGradient>
    <linearGradient id="nearHill" x1="0%" y1="0%" x2="0%" y2="100%">
      <stop offset="0%" stop-color="#162834"/>
      <stop offset="100%" stop-color="#274048"/>
    </linearGradient>
    <linearGradient id="mistGrad" x1="0%" y1="0%" x2="0%" y2="100%">
      <stop offset="0%" stop-color="#f3e6cc" stop-opacity="0.0"/>
      <stop offset="50%" stop-color="#f3e6cc" stop-opacity="0.34"/>
      <stop offset="100%" stop-color="#f3e6cc" stop-opacity="0.0"/>
    </linearGradient>
    <linearGradient id="lakeGrad" x1="0%" y1="0%" x2="0%" y2="100%">
      <stop offset="0%" stop-color="#4b6472"/>
      <stop offset="45%" stop-color="#273e50"/>
      <stop offset="100%" stop-color="#132232"/>
    </linearGradient>
  </defs>

  <g id="sky_bg">
    <rect x="0" y="0" width="1280" height="540" fill="url(#skyGrad)"/>
    <rect x="0" y="518" width="1280" height="202" fill="url(#lakeGrad)"/>
  </g>

  <g id="moon_group">
    <circle cx="875" cy="215" r="235" fill="url(#moonGlow)"/>
    <circle cx="875" cy="215" r="88" fill="url(#moonDisc)"/>
    <!-- 云带轻掩月缘 -->
    <path d="M 740 250 C 795 234, 855 244, 920 236 C 975 229, 1020 242, 1060 252 C 1010 264, 935 256, 865 262 C 805 267, 765 260, 740 250 Z" fill="#f3dfc0" fill-opacity="0.32"/>
  </g>

  <g id="far_mountains">
    <path d="M -80 525 L -80 390 C 60 335, 165 280, 290 318 C 395 350, 495 255, 635 288 C 765 318, 865 375, 995 322 C 1110 274, 1215 310, 1360 355 L 1360 525 Z" fill="url(#farMtn)"/>
  </g>

  <g id="mist_band_far">
    <path d="M -60 440 C 180 412, 420 458, 690 426 C 920 400, 1120 448, 1340 420 L 1340 505 L -60 505 Z" fill="url(#mistGrad)"/>
  </g>

  <g id="mid_mountains">
    <path d="M -80 525 L -80 432 C 95 362, 235 340, 385 402 C 510 454, 650 428, 795 452 C 955 478, 1075 376, 1215 385 C 1275 389, 1320 410, 1360 426 L 1360 525 Z" fill="url(#midMtn)"/>
  </g>

  <g id="pagoda_hill">
    <path d="M -40 525 L -40 462 C 65 426, 180 418, 295 456 C 375 482, 455 505, 535 525 Z" fill="url(#nearHill)"/>
    <!-- 山巅唐风六角亭剪影 -->
    <path d="M 162 436 L 162 406 L 194 406 L 194 436 Z" fill="#13222d"/>
    <path d="M 142 408 C 160 404, 170 396, 178 386 C 186 396, 196 404, 214 408 C 198 411, 158 411, 142 408 Z" fill="#0f1c26"/>
    <path d="M 151 391 C 164 388, 172 380, 178 371 C 184 380, 192 388, 205 391 Z" fill="#0f1c26"/>
    <!-- 亭中暖黄孤灯 -->
    <circle cx="178" cy="418" r="5.5" fill="#ffd98a" fill-opacity="0.95"/>
    <circle cx="178" cy="418" r="14" fill="#ffb854" fill-opacity="0.30"/>
  </g>

  <g id="pine_branch">
    <!-- 左上角探出画面的劲松苍枝 -->
    <path d="M -30 48 C 45 78, 118 96, 205 90 C 262 86, 308 106, 352 128 C 304 122, 256 105, 198 112 C 118 122, 44 106, -30 82 Z" fill="#101d26"/>
    <path d="M 122 102 C 155 128, 185 156, 232 162 C 182 168, 144 144, 108 112 Z" fill="#101d26"/>
    <!-- 松针团簇（层叠剪影） -->
    <ellipse cx="128" cy="76" rx="58" ry="22" fill="#152b34"/>
    <ellipse cx="215" cy="84" rx="64" ry="24" fill="#18323b"/>
    <ellipse cx="315" cy="116" rx="52" ry="19" fill="#142931"/>
    <ellipse cx="216" cy="156" rx="48" ry="17" fill="#152b34"/>
    <ellipse cx="64" cy="112" rx="50" ry="18" fill="#12242c"/>
  </g>
</svg>
"##;

/// 手绘 8 帧丹顶鹤扇翅周期原画（100% 纯 SVG 贝塞尔路径 + 渐变羽翼，无外部位图）。
/// 坐标空间：`300×240`，鹤身朝右飞翔。
fn crane_wing_cel_frame(phase_idx: usize) -> Vec<VectorShape> {
    // 8 个扇翅关键帧控制点：近翼翼尖 y、远翼翼尖 y、躯干微伏 dy
    const WING_POSE: [(f32, f32, f32, f32); 8] = [
        // (near_tip_x, near_tip_y, far_tip_y, body_dy)
        (118.0, 26.0, 38.0, 5.0),   // 0: 高扬起拍顶点
        (134.0, 48.0, 56.0, 2.0),   // 1: 下拍起始
        (146.0, 92.0, 82.0, -2.0),  // 2: 强力中段下拍
        (126.0, 168.0, 142.0, -6.0),// 3: 下拍最低点（产生升力）
        (108.0, 182.0, 152.0, -4.0),// 4: 收翅回弹
        (122.0, 128.0, 114.0, 0.0), // 5: 平展滑翔
        (130.0, 78.0, 74.0, 3.0),   // 6: 轻盈上扬
        (122.0, 42.0, 48.0, 5.0),   // 7: 蓄力高举
    ];
    let (ntx, nty, fty, bdy) = WING_POSE[phase_idx % 8];
    let cy = 114.0 + bdy;

    let mut shapes = Vec::new();

    // 1. 远侧翅膀（略带冷灰蓝影调以区隔前后层次）
    let far_wing_d = format!(
        "M 142 {:.1} C 138 {:.1}, {:.1} {:.1}, {:.1} {:.1} C {:.1} {:.1}, 178 {:.1}, 168 {:.1} Z",
        cy - 4.0,
        (cy + fty) * 0.5 - 12.0,
        ntx + 12.0,
        fty + 6.0,
        ntx + 18.0,
        fty,
        ntx + 48.0,
        fty + 16.0,
        (cy + fty) * 0.5 + 4.0,
        cy + 2.0
    );
    shapes.extend(svg_path_gradient_shapes(
        &far_wing_d,
        [150.0, cy],
        [ntx + 18.0, fty],
        false,
        vec![
            (0.0, [214, 222, 226, 245]),
            (0.72, [228, 232, 232, 240]),
            (1.0, [34, 42, 50, 245]), // 丹顶鹤标志性玄黑飞羽翼尖
        ],
        Some([34, 42, 50, 160]),
        1.2,
    ));

    // 2. 修长黑脚向后平伸
    let leg_d = format!(
        "M 108 {:.1} L 34 {:.1} M 112 {:.1} L 40 {:.1}",
        cy + 6.0,
        cy + 14.0,
        cy + 9.0,
        cy + 19.0
    );
    shapes.extend(svg_path_shapes(&leg_d, None, Some([28, 32, 38, 235]), 2.6));

    // 3. 优雅流线躯干 + 颈部 + 头部（象牙暖白渐变）
    let body_d = format!(
        "M 96 {:.1} C 118 {:.1}, 166 {:.1}, 196 {:.1} C 222 {:.1}, 244 {:.1}, 262 {:.1} \
         C 254 {:.1}, 232 {:.1}, 202 {:.1} C 174 {:.1}, 130 {:.1}, 102 {:.1} Z",
        cy + 4.0,
        cy - 14.0,
        cy - 16.0,
        cy - 4.0,
        cy - 10.0,
        cy - 16.0,
        cy - 12.0,
        cy - 3.0,
        cy - 1.0,
        cy + 8.0,
        cy + 16.0,
        cy + 16.0,
        cy + 8.0
    );
    shapes.extend(svg_path_gradient_shapes(
        &body_d,
        [160.0, cy - 14.0],
        [160.0, cy + 16.0],
        false,
        vec![
            (0.0, [254, 250, 240, 255]),
            (0.65, [242, 236, 224, 255]),
            (1.0, [202, 198, 192, 255]),
        ],
        Some([46, 52, 58, 150]),
        1.2,
    ));

    // 4. 黑色尾羽簇 + 颈侧玄墨饰带 + 朱砂丹顶 + 细长鹤喙
    let tail_d = format!(
        "M 94 {:.1} C 82 {:.1}, 76 {:.1}, 72 {:.1} C 84 {:.1}, 96 {:.1}, 108 {:.1} Z",
        cy + 2.0,
        cy - 6.0,
        cy + 4.0,
        cy + 10.0,
        cy + 14.0,
        cy + 12.0,
        cy + 6.0
    );
    shapes.extend(svg_path_shapes(&tail_d, Some([28, 34, 42, 248]), None, 0.0));

    let neck_stripe_d = format!(
        "M 210 {:.1} Q 232 {:.1}, 250 {:.1} Q 232 {:.1}, 206 {:.1} Z",
        cy - 2.0,
        cy - 8.0,
        cy - 8.0,
        cy - 2.0,
        cy + 4.0
    );
    shapes.extend(svg_path_shapes(&neck_stripe_d, Some([30, 36, 44, 242]), None, 0.0));

    // 丹顶朱红一点
    shapes.push(VectorShape::Ellipse {
        cx: 256.0,
        cy: cy - 13.5,
        rx: 4.5,
        ry: 2.6,
        rot_deg: -8.0,
        fill: [216, 42, 32, 255],
        stroke: None,
        stroke_width: 0.0,
    });
    // 尖锐鹤喙
    let beak_d = format!(
        "M 260 {:.1} L 286 {:.1} L 259 {:.1} Z",
        cy - 12.0,
        cy - 9.0,
        cy - 7.0
    );
    shapes.extend(svg_path_shapes(&beak_d, Some([198, 154, 72, 255]), None, 0.0));

    // 5. 近侧主羽翼（宽阔弧形 + 末端墨羽渐变）
    let near_wing_d = format!(
        "M 134 {:.1} C 122 {:.1}, {:.1} {:.1}, {:.1} {:.1} C {:.1} {:.1}, 168 {:.1}, 178 {:.1} \
         C 162 {:.1}, 146 {:.1}, 134 {:.1} Z",
        cy + 1.0,
        (cy + nty) * 0.5,
        ntx - 16.0,
        nty + 10.0,
        ntx,
        nty,
        ntx + 36.0,
        nty + 18.0,
        (cy + nty) * 0.5 + 8.0,
        cy + 2.0,
        cy + 8.0,
        cy + 7.0,
        cy + 1.0
    );
    shapes.extend(svg_path_gradient_shapes(
        &near_wing_d,
        [152.0, cy],
        [ntx, nty],
        false,
        vec![
            (0.0, [255, 252, 244, 255]),
            (0.68, [242, 238, 228, 255]),
            (0.88, [68, 76, 84, 255]),
            (1.0, [22, 28, 36, 255]),
        ],
        Some([36, 42, 50, 175]),
        1.4,
    ));

    shapes
}

fn crane_symbol_def_track(id: &str) -> Track {
    let cels = (0..8)
        .map(|i| yanshi_animation::CelFrame {
            hold: 3, // 8 × 3 = 24 帧（1 秒一个优雅完整的扇翅周期）
            shapes: crane_wing_cel_frame(i),
        })
        .collect();
    let cel_track = Track {
        id: format!("{id}_cel"),
        name: format!("{id}_cel"),
        z_index: 1,
        content: TrackKind::CelSequence {
            canvas_w: 300,
            canvas_h: 240,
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
            canvas_w: 300,
            canvas_h: 240,
            duration_frames: 24,
            tracks: vec![cel_track],
        },
        ..Default::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn crane_instance_track(
    id: &str,
    symbol_id: &str,
    z_index: i32,
    scale: f32,
    time_offset: f32,
    speed_scale: f32,
    path_points: Vec<[f32; 2]>,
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
        pivot_x: 150.0,
        pivot_y: 120.0,
        opacity,
    };
    Track {
        id: id.into(),
        name: id.into(),
        z_index,
        transform: AnimTrack::constant(tf),
        motion_path: Some(MotionPath {
            points: path_points,
            start_frame: 0.0,
            end_frame: (SHOT_FRAMES - 1) as f32,
            easing: Easing::EaseInOutCubic,
            auto_orient: true,
            orient_offset_deg: 0.0,
            loop_path: false,
        }),
        effects: LayerEffects {
            drop_shadow: Some(DropShadow {
                dx: 2.0,
                dy: 5.0,
                blur_px: 4.0,
                color: [14, 24, 38, 68],
            }),
            ..Default::default()
        },
        content: TrackKind::SymbolInstance {
            symbol_id: symbol_id.into(),
            time_offset,
            speed_scale,
            loop_mode: LoopMode::Loop,
            frame_override: None,
        },
        ..Default::default()
    }
}

/// 将导入的 SVG 场景分组注入视差平移与微风摆动（充分发挥偃师 `TrackKind::Group` 层级威力）。
fn build_parallax_svg_scene(pan_x: f32, zoom_s0: f32, zoom_s1: f32) -> Vec<Track> {
    let mut tracks = import_svg_as_tracks(AUTUMN_SCENE_SVG, W, H, 0).expect("import autumn svg");
    for t in &mut tracks {
        match t.id.as_str() {
            "moon_group" => {
                let mut tf0 = t.transform.default_value;
                tf0.pivot_x = 875.0;
                tf0.pivot_y = 215.0;
                tf0.sx = zoom_s0;
                tf0.sy = zoom_s0;
                let mut tf1 = tf0;
                tf1.tx = pan_x * 0.12;
                tf1.sx = zoom_s1;
                tf1.sy = zoom_s1;
                t.transform = AnimTrack {
                    default_value: tf0,
                    extrapolation: Default::default(),
                    keyframes: vec![
                        Keyframe::new(0.0, tf0, Easing::EaseInOutCubic),
                        Keyframe::new((SHOT_FRAMES - 1) as f32, tf1, Easing::EaseInOutCubic),
                    ],
                };
            }
            "far_mountains" => {
                let tf0 = Transform2D::default();
                let mut tf1 = tf0;
                tf1.tx = pan_x * 0.25;
                t.transform = AnimTrack {
                    default_value: tf0,
                    extrapolation: Default::default(),
                    keyframes: vec![
                        Keyframe::new(0.0, tf0, Easing::EaseInOutCubic),
                        Keyframe::new((SHOT_FRAMES - 1) as f32, tf1, Easing::EaseInOutCubic),
                    ],
                };
            }
            "mist_band_far" => {
                let tf0 = Transform2D::default();
                let mut tf1 = tf0;
                tf1.tx = -pan_x * 0.45;
                t.transform = AnimTrack {
                    default_value: tf0,
                    extrapolation: Default::default(),
                    keyframes: vec![
                        Keyframe::new(0.0, tf0, Easing::EaseInOutCubic),
                        Keyframe::new((SHOT_FRAMES - 1) as f32, tf1, Easing::EaseInOutCubic),
                    ],
                };
            }
            "mid_mountains" => {
                let tf0 = Transform2D::default();
                let mut tf1 = tf0;
                tf1.tx = pan_x * 0.50;
                t.transform = AnimTrack {
                    default_value: tf0,
                    extrapolation: Default::default(),
                    keyframes: vec![
                        Keyframe::new(0.0, tf0, Easing::EaseInOutCubic),
                        Keyframe::new((SHOT_FRAMES - 1) as f32, tf1, Easing::EaseInOutCubic),
                    ],
                };
            }
            "pagoda_hill" => {
                let tf0 = Transform2D::default();
                let mut tf1 = tf0;
                tf1.tx = pan_x * 0.72;
                t.transform = AnimTrack {
                    default_value: tf0,
                    extrapolation: Default::default(),
                    keyframes: vec![
                        Keyframe::new(0.0, tf0, Easing::EaseInOutCubic),
                        Keyframe::new((SHOT_FRAMES - 1) as f32, tf1, Easing::EaseInOutCubic),
                    ],
                };
            }
            "pine_branch" => {
                let mut tf0 = Transform2D::default();
                tf0.pivot_x = 0.0;
                tf0.pivot_y = 72.0;
                let mut tf_mid = tf0;
                tf_mid.rot_deg = 2.4;
                let mut tf1 = tf0;
                tf1.rot_deg = -1.2;
                t.transform = AnimTrack {
                    default_value: tf0,
                    extrapolation: Default::default(),
                    keyframes: vec![
                        Keyframe::new(0.0, tf0, Easing::EaseInOutCubic),
                        Keyframe::new(36.0, tf_mid, Easing::EaseInOutCubic),
                        Keyframe::new((SHOT_FRAMES - 1) as f32, tf1, Easing::EaseInOutCubic),
                    ],
                };
                t.wind_warp = Some(WindWarp {
                    amp_x: 2.5,
                    amp_y: 3.0,
                    spatial_freq: 0.015,
                    speed_hz: 0.65,
                    ..Default::default()
                });
            }
            _ => {}
        }
    }
    tracks
}

fn autumn_post_process() -> PostProcess {
    let mut pp = PostProcess::default();
    pp.vignette_strength = 0.24;
    pp.vignette_softness = 0.74;
    pp.warmth = 0.03;
    pp.contrast = 1.05;
    pp.saturation = 1.04;
    pp.bloom_strength = 0.14;
    pp.bloom_threshold = 0.76;
    pp.grain_strength = 0.018;
    pp
}

fn autumn_leaves_track(id: &str, z: i32, seed: u64) -> Track {
    ParticleTrackBuilder::new(W, H)
        .kind(ParticleKind::Petal)
        .count(20)
        .color([212, 82, 52, 185])
        .secondary_color([236, 174, 78, 165])
        .size(3.5, 8.0)
        .speed(18.0)
        .drift(30.0, 14.0)
        .seed(seed)
        .build(id, id, z)
}

fn moonlight_dust_track(id: &str, z: i32, seed: u64) -> Track {
    ParticleTrackBuilder::new(W, H)
        .kind(ParticleKind::Bokeh)
        .count(20)
        .color([255, 240, 188, 125])
        .secondary_color([176, 212, 224, 92])
        .size(2.0, 4.8)
        .speed(10.0)
        .drift(14.0, -8.0)
        .seed(seed)
        .build(id, id, z)
}

fn build_shot1_cranes_over_moon() -> AnimationProject {
    let mut tracks = build_parallax_svg_scene(-36.0, 1.0, 1.05);
    tracks.push(crane_symbol_def_track("crane_sym"));
    tracks.push(Track::smoke_flow(
        "s1_lake_mist",
        18,
        W,
        H,
        [232, 224, 206, 36],
        [182, 198, 206, 22],
        0.26,
        Some([0.0, 420.0, W as f32, 160.0]),
    ));
    // 伴飞远鹤（缩小尺度 + 相位错开）
    tracks.push(crane_instance_track(
        "s1_crane_far",
        "crane_sym",
        22,
        0.54,
        11.0,
        0.92,
        vec![[240.0, 295.0], [560.0, 222.0], [850.0, 178.0]],
        0.86,
    ));
    // 主丹顶鹤掠过满月（优雅扇翅滑翔）
    tracks.push(crane_instance_track(
        "s1_crane_hero",
        "crane_sym",
        24,
        0.95,
        0.0,
        1.0,
        vec![[80.0, 340.0], [450.0, 232.0], [790.0, 215.0]],
        1.0,
    ));
    // 秋江波光倒影（反射满月、古亭与飞鹤）
    tracks.push(Track::water_reflection_tinted(
        "s1_water_refl",
        30,
        W,
        H,
        0.72,
        0.62,
        [28, 48, 66, 128],
        7.5,
        0.85,
    ));
    tracks.push(autumn_leaves_track("s1_leaves", 34, 601));
    tracks.push(moonlight_dust_track("s1_dust", 35, 602));
    // 右侧清朗夜空竖排片名
    tracks.push(
        TextTrackBuilder::new(W, H, "鹤影清秋", 1152.0, 74.0)
            .font_size(50.0)
            .font_path(FONT_SERIF_CJK)
            .color([248, 240, 220, 242])
            .vertical(true)
            .letter_spacing(12.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 6, 3.8)
            .build("s1_title", "s1_title", 40),
    );
    tracks.push(
        TextTrackBuilder::new(W, H, "纯原生矢量 · 丹顶掠月", 1090.0, 108.0)
            .font_size(19.0)
            .font_path(FONT_SERIF_CJK)
            .color([226, 210, 178, 218])
            .vertical(true)
            .letter_spacing(5.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 18, 2.2)
            .build("s1_sub", "s1_sub", 40),
    );
    tracks.extend(Track::vermilion_seal_tracks(
        "s1_seal", 42, W, H, 1074.0, 396.0, 32.0, "秋", 28,
    ));

    let mut proj = AnimationProject::new("native_crane_s1", W, H, FPS, SHOT_FRAMES)
        .with_background([19, 34, 58, 255])
        .with_tracks(tracks)
        .with_post_process(autumn_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.06;
    proj
}

fn build_shot2_ink_reeds_closeup() -> AnimationProject {
    let mut tracks = build_parallax_svg_scene(-54.0, 1.06, 1.14);
    tracks.push(crane_symbol_def_track("crane_sym2"));
    // 偃师真实物理湿墨引擎（yanshi-ink-physics）实时运笔绘出湖畔摇曳墨芦
    let reed_clips = vec![
        InkStrokeClip {
            start_frame: 2,
            draw_frames: 24,
            points: vec![
                [980.0, 710.0, 0.85],
                [998.0, 610.0, 0.70],
                [1028.0, 520.0, 0.50],
                [1066.0, 445.0, 0.25],
            ],
            size_px: 14.0,
            brush_name: "maobi-langhao".into(),
            tip_rgb: [18, 26, 34],
            belly_rgb: [36, 52, 64],
            tip_ink: 0.85, belly_ink: 0.48, water: 0.42, pigment_type: "carbon".into(), evolve_steps: 2,
            ..Default::default()
        },
        InkStrokeClip {
            start_frame: 8,
            draw_frames: 26,
            points: vec![
                [1085.0, 715.0, 0.90],
                [1072.0, 600.0, 0.68],
                [1048.0, 498.0, 0.46],
                [1014.0, 418.0, 0.20],
            ],
            size_px: 16.0,
            brush_name: "maobi-langhao".into(),
            tip_rgb: [14, 22, 30],
            belly_rgb: [32, 48, 58],
            tip_ink: 0.90, belly_ink: 0.52, water: 0.48, pigment_type: "carbon".into(), evolve_steps: 2,
            ..Default::default()
        },
        InkStrokeClip {
            start_frame: 14,
            draw_frames: 22,
            points: vec![
                [1155.0, 712.0, 0.82],
                [1140.0, 615.0, 0.62],
                [1112.0, 535.0, 0.38],
                [1088.0, 472.0, 0.18],
            ],
            size_px: 13.0,
            brush_name: "maobi-langhao".into(),
            tip_rgb: [16, 24, 32],
            belly_rgb: [38, 56, 66],
            tip_ink: 0.84, belly_ink: 0.46, water: 0.44, pigment_type: "carbon".into(), evolve_steps: 2,
            ..Default::default()
        },
    ];
    tracks.push(Track {
        id: "s2_ink_reeds".into(),
        name: "s2_ink_reeds".into(),
        z_index: 33,
        blend_mode: BlendMode::SrcOver,
        wind_warp: Some(WindWarp {
            amp_x: 4.0,
            amp_y: 1.5,
            spatial_freq: 0.012,
            speed_hz: 0.8,
            ..Default::default()
        }),
        content: TrackKind::InkPhysics {
            canvas_w: W,
            canvas_h: H,
            seed: 2026,
            paper_kind: "xuan_semi_sized".into(),
            live_wet_bloom: true,
            bloom_substeps_per_frame: 2,
            advection_px_per_frame: [0.0, 0.0],
            strokes: reed_clips,
        },
        ..Default::default()
    });

    // 近景大丹顶鹤迎月振翅
    tracks.push(crane_instance_track(
        "s2_crane_close",
        "crane_sym2",
        24,
        1.28,
        4.0,
        1.08,
        vec![[180.0, 278.0], [540.0, 206.0], [875.0, 232.0]],
        1.0,
    ));
    tracks.push(Track::water_reflection_tinted(
        "s2_water_refl",
        30,
        W,
        H,
        0.72,
        0.65,
        [24, 44, 62, 134],
        8.5,
        0.95,
    ));
    tracks.push(autumn_leaves_track("s2_leaves", 35, 611));
    tracks.push(moonlight_dust_track("s2_dust", 36, 612));
    tracks.push(
        TextTrackBuilder::new(W, H, "寒潭鹤影 · 湿墨生芦", 640.0, 646.0)
            .font_size(24.0)
            .font_path(FONT_SERIF_CJK)
            .color([244, 236, 214, 232])
            .align(TextAlign::Center)
            .letter_spacing(6.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 8, 2.0)
            .build("s2_caption", "s2_caption", 40),
    );

    let mut proj = AnimationProject::new("native_crane_s2", W, H, FPS, SHOT_FRAMES)
        .with_background([19, 34, 58, 255])
        .with_tracks(tracks)
        .with_post_process(autumn_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.06;
    proj
}

fn build_shot3_moon_endcard() -> AnimationProject {
    let mut tracks = build_parallax_svg_scene(28.0, 1.04, 1.0);
    tracks.push(crane_symbol_def_track("crane_sym3"));
    tracks.push(Track::smoke_flow(
        "s3_mist",
        18,
        W,
        H,
        [236, 226, 204, 34],
        [184, 202, 210, 20],
        0.22,
        Some([0.0, 425.0, W as f32, 155.0]),
    ));
    // 双鹤归云（在画面左中偏上翩然掠过，留出右侧满月与题字呼吸空间）
    tracks.push(crane_instance_track(
        "s3_crane_1",
        "crane_sym3",
        24,
        0.88,
        2.0,
        0.95,
        vec![[95.0, 260.0], [340.0, 198.0], [585.0, 165.0]],
        1.0,
    ));
    tracks.push(crane_instance_track(
        "s3_crane_2",
        "crane_sym3",
        22,
        0.56,
        14.0,
        0.90,
        vec![[155.0, 335.0], [360.0, 282.0], [545.0, 252.0]],
        0.85,
    ));
    tracks.push(Track::water_reflection_tinted(
        "s3_water_refl",
        30,
        W,
        H,
        0.72,
        0.60,
        [28, 48, 66, 128],
        7.0,
        0.80,
    ));
    tracks.push(autumn_leaves_track("s3_leaves", 34, 621));
    tracks.push(moonlight_dust_track("s3_dust", 35, 622));

    tracks.push(
        TextTrackBuilder::new(W, H, "清 秋 鹤 影", 955.0, 348.0)
            .font_size(52.0)
            .font_path(FONT_SERIF_CJK)
            .color([252, 244, 224, 244])
            .align(TextAlign::Center)
            .letter_spacing(10.0)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 8, 3.0)
            .build("s3_title", "s3_title", 40),
    );
    tracks.push(
        TextTrackBuilder::new(W, H, "Pure Yanshi Native SVG & Ink Physics", 955.0, 426.0)
            .font_size(20.0)
            .font_path(FONT_PLAYFAIR_ITALIC)
            .color([226, 212, 182, 226])
            .align(TextAlign::Center)
            .letter_spacing(1.5)
            .screen_space(true)
            .stagger(TextStaggerMode::FadeUp, 20, 1.5)
            .build("s3_en", "s3_en", 40),
    );
    tracks.extend(Track::vermilion_seal_tracks(
        "s3_seal", 42, W, H, 938.0, 472.0, 34.0, "鹤", 30,
    ));

    let mut proj = AnimationProject::new("native_crane_s3", W, H, FPS, SHOT_FRAMES)
        .with_background([19, 34, 58, 255])
        .with_tracks(tracks)
        .with_post_process(autumn_post_process());
    proj.paper_lock = PaperLockMode::ScreenSpace;
    proj.paper_grain_strength = 0.06;
    proj
}

fn build_autumn_audio() -> yanshi_animation::AudioClip {
    let wav = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/intermediate/native_svg_crane_moon_9s.wav",
    );
    let cues = vec![
        FoleyCue::new(FoleyKind::GuqinPluck, 0.20).pitch(1.00).gain(0.48),
        FoleyCue::new(FoleyKind::WaterRipple, 0.85).gain(0.32),
        FoleyCue::new(FoleyKind::GuqinPluck, 1.45).pitch(1.125).gain(0.45),
        FoleyCue::new(FoleyKind::JadeChime, 2.30).pitch(1.00).gain(0.32),
        FoleyCue::new(FoleyKind::GuqinPluck, 3.25).pitch(1.333).gain(0.48),
        FoleyCue::new(FoleyKind::WaterRipple, 4.10).gain(0.36),
        FoleyCue::new(FoleyKind::GuqinPluck, 4.85).pitch(1.125).gain(0.44),
        FoleyCue::new(FoleyKind::GuqinPluck, 6.20).pitch(1.50).gain(0.50),
        FoleyCue::new(FoleyKind::JadeChime, 7.15).pitch(1.00).gain(0.42),
        FoleyCue::new(FoleyKind::WaterRipple, 7.90).gain(0.28),
    ];
    render_foley_wav(&cues, 9.0, &wav).expect("render crane moon audio")
}

fn main() {
    let s1 = build_shot1_cranes_over_moon();
    let s2 = build_shot2_ink_reeds_closeup();
    let s3 = build_shot3_moon_endcard();

    for (name, p) in [("s1", &s1), ("s2", &s2), ("s3", &s3)] {
        let diag = audit_project_diagnostics(p);
        if !diag.layout_warnings.is_empty() {
            eprintln!("[native_svg_crane_moon {name}] diagnostics: {:?}", diag.layout_warnings);
        }
    }

    let audio = build_autumn_audio();
    let seq = ShotSequence::new("鹤影清秋 · Native SVG Crane & Moon", W, H, FPS)
        .with_shot(ShotClip::new("丹顶掠月", s1).with_transition(
            TransitionKind::InkWashWipe,
            12,
            [19, 34, 58, 255],
        ))
        .with_shot(ShotClip::new("寒潭湿墨芦", s2).with_transition(
            TransitionKind::InkWashWipe,
            12,
            [19, 34, 58, 255],
        ))
        .with_shot(ShotClip::new("清秋定版", s3))
        .with_audio(audio);

    let out_dir = PathBuf::from("/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output");
    let _ = std::fs::create_dir_all(&out_dir);
    let out_mp4 = out_dir.join("native_svg_crane_moon_9s.mp4");
    let out_qa = out_dir.join("native_svg_crane_moon_9s_seq_qa.png");

    export_qa_sequence_sheet(&seq, &out_qa, 480).expect("export crane QA sheet");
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
    .expect("export crane MP4");

    println!("Rendered Native SVG Crane & Moon: {}", out_mp4.display());
    println!("Rendered QA contact sheet: {}", out_qa.display());
}
