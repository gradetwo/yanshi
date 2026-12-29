use std::path::PathBuf;
use std::time::Instant;

use yanshi_animation::{
    export_animation, AnimTrack, AnimationEngine, AnimationProject, BlendMode, Camera2D, Easing,
    ExportFormat, ExportOptions, ExposureMode, GaugeKind, GradientKind, GradientStop, Keyframe,
    LayerEffects, PaperLockMode, ParticleKind, PostProcess, PostProcessKeyframe, TextAlign, Track,
    TrackKind, Transform2D, VectorShape,
};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;
const FONT_CJK: &str = "Noto Sans CJK SC";

fn make_project(title: &str, total_frames: u32, bg: [u8; 4]) -> AnimationProject {
    AnimationProject {
        title: title.to_owned(),
        width: W,
        height: H,
        fps: FPS,
        total_frames,
        background_rgba: bg,
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: Camera2D::centered(W, H),
        tracks: Vec::new(),
        markers: Vec::new(),
        post_process: PostProcess::default(),
        post_process_keyframes: Vec::new(),
        transitions: Vec::new(),
        variables: Default::default(),
    }
}

fn make_track(id: &str, z_index: i32, content: TrackKind) -> Track {
    Track {
        id: id.to_owned(),
        name: id.to_owned(),
        parent_id: None,
        z_index,
        depth: 0.0,
        parallax_factor: 1.0,
        screen_space: false,
        blend_mode: BlendMode::SrcOver,
        exposure: ExposureMode::OnOnes,
        transform: AnimTrack::constant(Transform2D::default()),
        visible: true,
        in_frame: None,
        out_frame: None,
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

fn rect_shape(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    fill: [u8; 4],
    stroke: Option<[u8; 4]>,
    stroke_width: f32,
) -> VectorShape {
    VectorShape::Polygon {
        points: vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]],
        fill,
        stroke,
        stroke_width,
    }
}

/// Demo V1: Guofeng dark-room ghost atmosphere (PointLight candlelight + SmokeFlow + turbulence ghost)
fn build_demo_v1() -> AnimationProject {
    let total = 72u32;
    let mut proj = make_project("Demo_V1_Guofeng_Ghost", total, [18, 22, 24, 255]);
    proj.camera.zoom = AnimTrack {
        default_value: 1.0,
        keyframes: vec![
            Keyframe { frame: 0.0, value: 1.0, easing: Easing::EaseInOutCubic },
            Keyframe { frame: 71.0, value: 1.07, easing: Easing::EaseInOutCubic },
        ],
    };

    // 1. Dark courtyard night interior backdrop + wooden lattice window
    let mut room_shapes = vec![
        // Deep jade night outside window
        rect_shape(160.0, 90.0, 960.0, 390.0, [22, 38, 44, 255], Some([12, 10, 8, 255]), 8.0),
        // Dark wood floor
        rect_shape(0.0, 480.0, 1280.0, 240.0, [34, 24, 18, 255], None, 0.0),
    ];
    // Traditional Chinese lattice mullions
    for ix in 0..=8 {
        let x = 160.0 + ix as f32 * 120.0;
        room_shapes.push(rect_shape(x - 6.0, 90.0, 12.0, 390.0, [36, 26, 18, 255], None, 0.0));
    }
    for iy in 0..=3 {
        let y = 90.0 + iy as f32 * 130.0;
        room_shapes.push(rect_shape(160.0, y - 6.0, 960.0, 12.0, [36, 26, 18, 255], None, 0.0));
    }
    // Wooden altar table & candle sticks on right
    room_shapes.push(rect_shape(920.0, 440.0, 240.0, 160.0, [48, 30, 18, 255], Some([18, 12, 8, 255]), 4.0));
    room_shapes.push(rect_shape(1015.0, 370.0, 18.0, 72.0, [215, 58, 42, 255], Some([24, 14, 10, 255]), 2.5));
    room_shapes.push(rect_shape(1065.0, 390.0, 16.0, 52.0, [215, 58, 42, 255], Some([24, 14, 10, 255]), 2.5));
    proj.tracks.push(make_track(
        "room_interior",
        1,
        TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: room_shapes,
        },
    ));

    // 2. Swirling turquoise-jade ghostly mist across the hall
    let mut t_smoke_jade = make_track(
        "jade_spirit_smoke",
        6,
        TrackKind::SmokeFlow {
            canvas_w: W,
            canvas_h: H,
            primary_color: [38, 152, 162, 175],
            secondary_color: [185, 232, 228, 195],
            flow_x: 75.0,
            flow_y: -18.0,
            scale: 110.0,
            turbulence: 1.45,
            density: 1.05,
            region: Some([0.0, 120.0, 1280.0, 520.0]),
            seed: 108,
        },
    );
    t_smoke_jade.blend_mode = BlendMode::Screen;
    proj.tracks.push(t_smoke_jade);

    // 3. Ethereal floating ghost ribbon with organic turbulence displacement
    let mut t_ghost = make_track(
        "turbulent_spirit",
        10,
        TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![
                VectorShape::Polygon {
                    points: vec![
                        [340.0, 240.0],
                        [490.0, 185.0],
                        [690.0, 220.0],
                        [840.0, 285.0],
                        [660.0, 335.0],
                        [460.0, 355.0],
                        [290.0, 315.0],
                    ],
                    fill: [215, 238, 235, 215],
                    stroke: Some([28, 38, 42, 220]),
                    stroke_width: 4.0,
                },
                VectorShape::Polygon {
                    points: vec![
                        [420.0, 260.0],
                        [610.0, 230.0],
                        [760.0, 275.0],
                        [590.0, 305.0],
                    ],
                    fill: [210, 48, 52, 200],
                    stroke: None,
                    stroke_width: 0.0,
                },
            ],
        },
    );
    t_ghost.transform = AnimTrack {
        default_value: Transform2D::default(),
        keyframes: vec![
            Keyframe { frame: 0.0, value: Transform2D { tx: -60.0, ty: 12.0, ..Default::default() }, easing: Easing::EaseInOutCubic },
            Keyframe { frame: 71.0, value: Transform2D { tx: 110.0, ty: -22.0, ..Default::default() }, easing: Easing::EaseInOutCubic },
        ],
    };
    t_ghost.effects = LayerEffects {
        turbulence_amp: 14.0,
        turbulence_scale: 64.0,
        turbulence_hz: 1.8,
        ..Default::default()
    };
    proj.tracks.push(t_ghost);

    // 4. Crimson silk mist swirling near lower-left
    let mut t_smoke_red = make_track(
        "crimson_smoke",
        14,
        TrackKind::SmokeFlow {
            canvas_w: W,
            canvas_h: H,
            primary_color: [195, 36, 32, 160],
            secondary_color: [255, 118, 62, 170],
            flow_x: -55.0,
            flow_y: -30.0,
            scale: 88.0,
            turbulence: 1.6,
            density: 0.85,
            region: Some([40.0, 260.0, 620.0, 420.0]),
            seed: 404,
        },
    );
    t_smoke_red.blend_mode = BlendMode::Add;
    proj.tracks.push(t_smoke_red);

    // 5. Practical flickering candlelight PointLights on altar + warm hearth glow
    let mut t_candle1 = make_track(
        "candle_light_1",
        20,
        TrackKind::PointLight {
            canvas_w: W,
            canvas_h: H,
            x: 1024.0,
            y: 358.0,
            radius: 360.0,
            color: [255, 178, 72, 235],
            intensity: 1.35,
            intensity_keyframes: None,
            flicker_hz: 7.5,
            flicker_amp: 0.22,
            falloff_power: 2.1,
            seed: 11,
        },
    );
    t_candle1.blend_mode = BlendMode::Add;
    proj.tracks.push(t_candle1);

    let mut t_candle2 = make_track(
        "candle_light_2",
        21,
        TrackKind::PointLight {
            canvas_w: W,
            canvas_h: H,
            x: 1073.0,
            y: 378.0,
            radius: 260.0,
            color: [255, 128, 48, 210],
            intensity: 1.1,
            intensity_keyframes: None,
            flicker_hz: 9.2,
            flicker_amp: 0.25,
            falloff_power: 2.3,
            seed: 29,
        },
    );
    t_candle2.blend_mode = BlendMode::Add;
    proj.tracks.push(t_candle2);

    // 6. Top-right minimalist corner stamp + clean cinematic subtitle
    proj.tracks.push(make_track(
        "corner_stamp",
        40,
        TrackKind::Text {
            canvas_w: W,
            canvas_h: H,
            text: "YANSHI.".to_owned(),
            x: W as f32 - 34.0,
            y: 44.0,
            font_size: 24.0,
            font_family: Some(FONT_CJK.to_owned()),
            font_path: None,
            color: [255, 198, 72, 240],
            stroke_color: Some([12, 10, 8, 255]),
            stroke_width: 2.0,
            align: TextAlign::Right,
            vertical: false,
            letter_spacing: 2.0,
            line_height: 1.0,
            typewriter: false,
            typewriter_start_frame: 0,
            typewriter_chars_per_sec: 12.0,
            max_width: None,
            stagger_mode: Default::default(),
            stagger_start_frame: 0,
            stagger_delay_frames: 1.0,
            path_points: None,
            fill_gradient: None,
            gradient_angle_deg: 90.0,
            outer_stroke_color: None,
            outer_stroke_width: 0.0,
            skew_x_deg: 0.0,
        },
    ));

    proj.tracks.push(make_track(
        "sub_v1",
        50,
        TrackKind::Subtitle {
            canvas_w: W,
            canvas_h: H,
            srt_path: None,
            srt_content: Some(
                "1\n00:00:00,050 --> 00:00:01,500\n这宅子闹鬼 · 摇曳烛火与幽冥鬼雾\nFlickering Candlelight PointLight + Domain-Warped SmokeFlow\n\n2\n00:00:01,550 --> 00:00:02,950\n湍流位移鬼影飘浮 · 国风暗室氛围直出\nTurbulence Displacement Ghost + Guofeng Atmospheric Grading\n"
                    .to_owned(),
            ),
            font_size: 28.0,
            secondary_font_size: 18.0,
            font_family: Some(FONT_CJK.to_owned()),
            font_path: None,
            color: [248, 242, 232, 255],
            secondary_color: [215, 206, 190, 235],
            stroke_color: Some([10, 8, 6, 255]),
            stroke_width: 3.0,
            bg_box_color: None,
            bottom_margin_px: 26.0,
            line_spacing: 1.25,
        },
    ));

    proj.post_process = PostProcess {
        vignette_strength: 0.42,
        contrast: 1.08,
        warmth: 0.14,
        bloom_strength: 0.26,
        grain_strength: 0.045,
        ..Default::default()
    };

    proj
}

/// Demo V2: Indie hand-drawn commuter & Sisyphus (Selective Color Pop orange beanie + Rain + ComicImpact + RadialBlur + ProgressBar)
fn build_demo_v2() -> AnimationProject {
    let total = 96u32;
    let mut proj = make_project("Demo_V2_Indie_Selective_Rain", total, [68, 92, 110, 255]);

    // Part A (frames 0..52): Rainy mountain slope with colorful background that gets selectively desaturated EXCEPT the orange beanie!
    let mut sky = make_track(
        "mountain_sky",
        1,
        TrackKind::Gradient {
            canvas_w: W,
            canvas_h: H,
            gradient_kind: GradientKind::LinearOklch,
            angle_deg: 180.0,
            center_x: 0.5,
            center_y: 0.5,
            radius: 0.8,
            stops: vec![
                GradientStop { pos: 0.0, color: [52, 96, 138, 255] },
                GradientStop { pos: 0.65, color: [110, 148, 168, 255] },
                GradientStop { pos: 1.0, color: [86, 128, 112, 255] },
            ],
        },
    );
    sky.out_frame = Some(52);
    proj.tracks.push(sky);

    // Background mountains & steep black Sisyphus slope + paper boulder + protagonist with vivid ORANGE beanie
    let mut slope = make_track(
        "sisyphus_scene",
        5,
        TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![
                // Distant blue-green peaks (will be desaturated by selective_hue_deg=24!)
                VectorShape::Polygon {
                    points: vec![[0.0, 520.0], [260.0, 250.0], [540.0, 520.0]],
                    fill: [46, 108, 116, 255],
                    stroke: None,
                    stroke_width: 0.0,
                },
                VectorShape::Polygon {
                    points: vec![[680.0, 520.0], [980.0, 210.0], [1280.0, 520.0]],
                    fill: [52, 92, 132, 255],
                    stroke: None,
                    stroke_width: 0.0,
                },
                // Steep dark mountain slope
                VectorShape::Polygon {
                    points: vec![[0.0, 720.0], [1280.0, 320.0], [1280.0, 720.0]],
                    fill: [22, 26, 30, 255],
                    stroke: Some([10, 12, 14, 255]),
                    stroke_width: 4.0,
                },
            ],
        },
    );
    slope.out_frame = Some(52);
    proj.tracks.push(slope);

    // Moving protagonist (blue jacket + vivid ORANGE beanie [255, 112, 22]) pushing boulder up slope
    let mut pusher = make_track(
        "orange_beanie_pusher",
        10,
        TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![
                // Paper boulder
                VectorShape::Circle {
                    cx: 560.0,
                    cy: 430.0,
                    radius: 96.0,
                    fill: [182, 198, 214, 255],
                    stroke: Some([36, 44, 54, 255]),
                    stroke_width: 4.0,
                },
                // Protagonist body (vivid blue jacket -> will desaturate to slate!)
                VectorShape::Polygon {
                    points: vec![[415.0, 535.0], [452.0, 468.0], [488.0, 488.0], [448.0, 558.0]],
                    fill: [42, 124, 218, 255],
                    stroke: Some([18, 20, 24, 255]),
                    stroke_width: 3.5,
                },
                // Protagonist head
                VectorShape::Circle {
                    cx: 468.0,
                    cy: 454.0,
                    radius: 19.0,
                    fill: [226, 192, 172, 255],
                    stroke: Some([18, 20, 24, 255]),
                    stroke_width: 2.5,
                },
                // VIVID ORANGE BEANIE (Hue ~24 deg -> PRESERVED by selective_hue_deg!)
                VectorShape::Circle {
                    cx: 462.0,
                    cy: 444.0,
                    radius: 22.0,
                    fill: [255, 108, 18, 255],
                    stroke: Some([48, 20, 8, 255]),
                    stroke_width: 3.0,
                },
            ],
        },
    );
    pusher.out_frame = Some(52);
    pusher.transform = AnimTrack {
        default_value: Transform2D::default(),
        keyframes: vec![
            Keyframe { frame: 0.0, value: Transform2D { tx: -60.0, ty: 20.0, ..Default::default() }, easing: Easing::Linear },
            Keyframe { frame: 52.0, value: Transform2D { tx: 140.0, ty: -44.0, ..Default::default() }, easing: Easing::Linear },
        ],
    };
    proj.tracks.push(pusher);

    // Heavy slanted downpour rain streaks
    let mut t_rain = make_track(
        "heavy_rain",
        18,
        TrackKind::Particles {
            canvas_w: W,
            canvas_h: H,
            particle_kind: ParticleKind::Rain,
            count: 220,
            color: [215, 232, 245, 215],
            secondary_color: Some([170, 198, 220, 170]),
            min_size: 7.0,
            max_size: 16.0,
            speed_px_per_sec: 860.0,
            drift_x: -220.0,
            drift_y: 0.0,
            region: Some([0.0, 0.0, W as f32, H as f32]),
            seed: 77,
            sprite_path: None,
            sprite_b64: None,
            spin_deg_per_sec: 0.0,
            gravity_y: 0.0,
            turbulence_amp: 0.0,
            turbulence_freq: 0.0,
        },
    );
    t_rain.out_frame = Some(52);
    proj.tracks.push(t_rain);

    // Part B (frames 53..95): Stark white doorway rush with black ComicImpact lines + Radial Zoom Blur + ProgressBar
    let mut b_bg = make_track(
        "doorway_bg",
        2,
        TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![
                rect_shape(0.0, 0.0, 1280.0, 720.0, [242, 240, 234, 255], None, 0.0),
                rect_shape(420.0, 110.0, 440.0, 500.0, [255, 254, 250, 255], Some([24, 24, 28, 255]), 8.0),
                // Runner silhouette with orange beanie rushing into light
                VectorShape::Circle { cx: 640.0, cy: 360.0, radius: 52.0, fill: [255, 110, 20, 255], stroke: Some([18, 16, 16, 255]), stroke_width: 5.0 },
                rect_shape(580.0, 410.0, 120.0, 160.0, [32, 36, 42, 255], Some([14, 14, 16, 255]), 5.0),
            ],
        },
    );
    b_bg.in_frame = Some(53);
    proj.tracks.push(b_bg);

    let mut t_impact = make_track(
        "comic_impact_lines",
        16,
        TrackKind::Particles {
            canvas_w: W,
            canvas_h: H,
            particle_kind: ParticleKind::ComicImpact,
            count: 110,
            color: [16, 16, 20, 255],
            secondary_color: Some([44, 44, 52, 230]),
            min_size: 10.0,
            max_size: 22.0,
            speed_px_per_sec: 400.0,
            drift_x: 0.0,
            drift_y: 0.0,
            region: Some([0.0, 0.0, W as f32, H as f32]),
            seed: 512,
            sprite_path: None,
            sprite_b64: None,
            spin_deg_per_sec: 0.0,
            gravity_y: 0.0,
            turbulence_amp: 0.0,
            turbulence_freq: 0.0,
        },
    );
    t_impact.in_frame = Some(53);
    proj.tracks.push(t_impact);

    // Minimalist monitor loading progress bar overlay
    let mut t_bar = make_track(
        "loading_bar",
        24,
        TrackKind::ProceduralGauge {
            canvas_w: W,
            canvas_h: H,
            gauge_kind: GaugeKind::ProgressBar,
            x: 420.0,
            y: 54.0,
            width: 440.0,
            height: 36.0,
            value: AnimTrack {
                default_value: 0.2,
                keyframes: vec![
                    Keyframe { frame: 53.0, value: 0.15, easing: Easing::EaseInOutCubic },
                    Keyframe { frame: 95.0, value: 0.92, easing: Easing::EaseInOutCubic },
                ],
            },
            primary_color: [22, 22, 26, 255],
            accent_color: [255, 110, 20, 255],
            bg_color: [242, 238, 226, 255],
            outline_color: [16, 16, 20, 255],
            seed: 1,
        },
    );
    t_bar.in_frame = Some(53);
    proj.tracks.push(t_bar);

    proj.tracks.push(make_track(
        "sub_v2",
        50,
        TrackKind::Subtitle {
            canvas_w: W,
            canvas_h: H,
            srt_path: None,
            srt_content: Some(
                "1\n00:00:00,050 --> 00:00:02,150\n选择性留色（全局灰调唯留橙色毛线帽）+ 斜向暴雨粒子\nSelective Color Pop (Orange Hue Preserved) + Slanted Rain Streaks\n\n2\n00:00:02,200 --> 00:00:03,950\n黑白漫画尖刺冲击线 + 径向缩放模糊 + 程序化进度条\nComicImpact Spikes + Radial Zoom Blur + Procedural ProgressBar\n"
                    .to_owned(),
            ),
            font_size: 27.0,
            secondary_font_size: 18.0,
            font_family: Some(FONT_CJK.to_owned()),
            font_path: None,
            color: [255, 255, 255, 255],
            secondary_color: [255, 210, 165, 255],
            stroke_color: Some([10, 12, 16, 255]),
            stroke_width: 3.5,
            bg_box_color: Some([10, 12, 16, 165]),
            bottom_margin_px: 18.0,
            line_spacing: 1.22,
        },
    ));

    // Keyframed PostProcess: Part A selective orange pop -> Part B radial zoom blur!
    proj.post_process_keyframes = vec![
        PostProcessKeyframe {
            frame: 0.0,
            value: PostProcess {
                selective_hue_deg: Some(24.0),
                selective_hue_tolerance: 26.0,
                selective_bg_saturation: 0.08,
                vignette_strength: 0.28,
                grain_strength: 0.05,
                ..Default::default()
            },
            easing: Easing::Step,
        },
        PostProcessKeyframe {
            frame: 52.0,
            value: PostProcess {
                selective_hue_deg: Some(24.0),
                selective_hue_tolerance: 26.0,
                selective_bg_saturation: 0.08,
                vignette_strength: 0.28,
                grain_strength: 0.05,
                ..Default::default()
            },
            easing: Easing::Step,
        },
        PostProcessKeyframe {
            frame: 53.0,
            value: PostProcess {
                selective_hue_deg: None,
                radial_blur_strength: 0.72,
                radial_blur_center: [0.5, 0.5],
                contrast: 1.15,
                grain_strength: 0.05,
                ..Default::default()
            },
            easing: Easing::EaseOutQuad,
        },
        PostProcessKeyframe {
            frame: 95.0,
            value: PostProcess {
                selective_hue_deg: None,
                radial_blur_strength: 0.35,
                radial_blur_center: [0.5, 0.5],
                contrast: 1.12,
                grain_strength: 0.05,
                ..Default::default()
            },
            easing: Easing::Linear,
        },
    ];

    proj
}

/// Demo V3: Retro Risograph modular synth & black cat (VU Meter + Rotary Knob + Oscilloscope + Hanging Cables + Analog Dust Specks + OnTwos)
fn build_demo_v3() -> AnimationProject {
    let total = 96u32;
    let mut proj = make_project("Demo_V3_Riso_Synth", total, [22, 20, 18, 255]);

    // 1. Coral-red modular synth console deck at bottom
    let mut console = make_track(
        "synth_console",
        2,
        TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![
                rect_shape(60.0, 290.0, 1160.0, 340.0, [222, 92, 88, 255], Some([16, 14, 12, 255]), 6.0),
                rect_shape(84.0, 314.0, 1112.0, 292.0, [238, 226, 200, 255], Some([16, 14, 12, 255]), 4.0),
            ],
        },
    );
    console.exposure = ExposureMode::OnTwos;
    proj.tracks.push(console);

    // 2. Fuzzy wide-eyed black cat peering over the modular synth (with subtle hand-drawn line boil + OnTwos)
    let mut cat = make_track(
        "riso_black_cat",
        6,
        TrackKind::StaticShapes {
            canvas_w: W,
            canvas_h: H,
            shapes: vec![
                // Ears
                VectorShape::Polygon { points: vec![[515.0, 130.0], [542.0, 52.0], [588.0, 115.0]], fill: [18, 16, 14, 255], stroke: Some([238, 226, 200, 180]), stroke_width: 2.5 },
                VectorShape::Polygon { points: vec![[692.0, 115.0], [738.0, 52.0], [765.0, 130.0]], fill: [18, 16, 14, 255], stroke: Some([238, 226, 200, 180]), stroke_width: 2.5 },
                // Fuzzy head & shoulders
                VectorShape::Circle { cx: 640.0, cy: 195.0, radius: 118.0, fill: [18, 16, 14, 255], stroke: Some([238, 226, 200, 160]), stroke_width: 3.0 },
                // Big cream-white eyes
                VectorShape::Circle { cx: 592.0, cy: 184.0, radius: 34.0, fill: [242, 232, 208, 255], stroke: Some([12, 10, 8, 255]), stroke_width: 4.0 },
                VectorShape::Circle { cx: 688.0, cy: 184.0, radius: 34.0, fill: [242, 232, 208, 255], stroke: Some([12, 10, 8, 255]), stroke_width: 4.0 },
                // Pupils
                VectorShape::Circle { cx: 594.0, cy: 186.0, radius: 13.0, fill: [16, 14, 12, 255], stroke: None, stroke_width: 0.0 },
                VectorShape::Circle { cx: 690.0, cy: 186.0, radius: 13.0, fill: [16, 14, 12, 255], stroke: None, stroke_width: 0.0 },
                // Small surprised mouth
                rect_shape(624.0, 236.0, 32.0, 8.0, [242, 232, 208, 255], None, 0.0),
            ],
        },
    );
    cat.exposure = ExposureMode::OnTwos;
    cat.effects.boil_px = 1.8;
    cat.effects.boil_fps = 10.0;
    cat.transform = AnimTrack {
        default_value: Transform2D::default(),
        keyframes: vec![
            Keyframe { frame: 0.0, value: Transform2D { ty: 10.0, ..Default::default() }, easing: Easing::EaseInOutCubic },
            Keyframe { frame: 48.0, value: Transform2D { ty: -14.0, ..Default::default() }, easing: Easing::EaseInOutCubic },
            Keyframe { frame: 95.0, value: Transform2D { ty: 10.0, ..Default::default() }, easing: Easing::EaseInOutCubic },
        ],
    };
    proj.tracks.push(cat);

    // 3. Procedural VU Meter (left module)
    let mut vu = make_track(
        "vu_meter",
        12,
        TrackKind::ProceduralGauge {
            canvas_w: W,
            canvas_h: H,
            gauge_kind: GaugeKind::VuMeter,
            x: 112.0,
            y: 342.0,
            width: 340.0,
            height: 224.0,
            value: AnimTrack {
                default_value: 0.2,
                keyframes: vec![
                    Keyframe { frame: 0.0, value: 0.18, easing: Easing::EaseInOutCubic },
                    Keyframe { frame: 24.0, value: 0.88, easing: Easing::Spring { stiffness: 220.0, damping: 14.0 } },
                    Keyframe { frame: 48.0, value: 0.42, easing: Easing::EaseInOutCubic },
                    Keyframe { frame: 72.0, value: 0.96, easing: Easing::Spring { stiffness: 260.0, damping: 12.0 } },
                    Keyframe { frame: 95.0, value: 0.62, easing: Easing::EaseInOutCubic },
                ],
            },
            primary_color: [24, 22, 20, 255],
            accent_color: [224, 72, 66, 255],
            bg_color: [244, 234, 210, 255],
            outline_color: [18, 16, 14, 255],
            seed: 1,
        },
    );
    vu.exposure = ExposureMode::OnTwos;
    proj.tracks.push(vu);

    // 4. Procedural Rotary Synth Knob (center module)
    let mut knob = make_track(
        "rotary_knob",
        12,
        TrackKind::ProceduralGauge {
            canvas_w: W,
            canvas_h: H,
            gauge_kind: GaugeKind::RotaryKnob,
            x: 500.0,
            y: 334.0,
            width: 240.0,
            height: 240.0,
            value: AnimTrack {
                default_value: 0.1,
                keyframes: vec![
                    Keyframe { frame: 0.0, value: 0.12, easing: Easing::EaseInOutCubic },
                    Keyframe { frame: 50.0, value: 0.92, easing: Easing::EaseInOutCubic },
                    Keyframe { frame: 95.0, value: 0.35, easing: Easing::EaseInOutCubic },
                ],
            },
            primary_color: [178, 182, 178, 255],
            accent_color: [224, 72, 66, 255],
            bg_color: [244, 234, 210, 255],
            outline_color: [18, 16, 14, 255],
            seed: 2,
        },
    );
    knob.exposure = ExposureMode::OnTwos;
    proj.tracks.push(knob);

    // 5. Procedural CRT Oscilloscope (right module)
    let mut scope = make_track(
        "oscilloscope",
        12,
        TrackKind::ProceduralGauge {
            canvas_w: W,
            canvas_h: H,
            gauge_kind: GaugeKind::Oscilloscope,
            x: 786.0,
            y: 342.0,
            width: 382.0,
            height: 224.0,
            value: AnimTrack {
                default_value: 0.4,
                keyframes: vec![
                    Keyframe { frame: 0.0, value: 0.25, easing: Easing::EaseInOutCubic },
                    Keyframe { frame: 48.0, value: 0.95, easing: Easing::EaseInOutCubic },
                    Keyframe { frame: 95.0, value: 0.50, easing: Easing::EaseInOutCubic },
                ],
            },
            primary_color: [238, 226, 200, 255],
            accent_color: [242, 108, 92, 255],
            bg_color: [22, 20, 18, 255],
            outline_color: [16, 14, 12, 255],
            seed: 3,
        },
    );
    scope.exposure = ExposureMode::OnTwos;
    proj.tracks.push(scope);

    // 6. Hanging swaying modular patch cables across the console
    let cables = [
        (430.0, 380.0, 792.0, 410.0, 125.0, 14.0, 1.1, [224, 76, 70, 255], 11u64),
        (450.0, 520.0, 784.0, 540.0, 95.0, 10.0, 0.85, [238, 226, 200, 255], 22u64),
        (135.0, 550.0, 520.0, 548.0, 88.0, 12.0, 1.3, [232, 182, 72, 255], 33u64),
    ];
    for (idx, (x0, y0, x1, y1, sag, sway, hz, col, seed)) in cables.iter().enumerate() {
        let mut tc = make_track(
            &format!("patch_cable_{idx}"),
            20,
            TrackKind::Cable {
                canvas_w: W,
                canvas_h: H,
                x0: *x0,
                y0: *y0,
                x1: *x1,
                y1: *y1,
                sag_px: *sag,
                sway_amp: *sway,
                sway_hz: *hz,
                thickness: 6.5,
                color: *col,
                outline_color: Some([16, 14, 12, 255]),
                seed: *seed,
            },
        );
        tc.exposure = ExposureMode::OnTwos;
        proj.tracks.push(tc);
    }

    proj.tracks.push(make_track(
        "sub_v3",
        50,
        TrackKind::Subtitle {
            canvas_w: W,
            canvas_h: H,
            srt_path: None,
            srt_content: Some(
                "1\n00:00:00,050 --> 00:00:02,000\n程序化复古仪表（VU 表 + 旋钮 + CRT 示波器）+ 物理悬链线跳线\nProcedural Gauges (VU Meter + Knob + Scope) + Swaying Patch Cables\n\n2\n00:00:02,050 --> 00:00:03,950\n丝网印拍二节奏 + 复古胶片灰尘斑点 + 线稿沸腾质感\nOnTwos Cadence + Analog Dust Specks + Hand-Drawn Line Boil\n"
                    .to_owned(),
            ),
            font_size: 26.0,
            secondary_font_size: 17.0,
            font_family: Some(FONT_CJK.to_owned()),
            font_path: None,
            color: [244, 234, 210, 255],
            secondary_color: [232, 140, 128, 255],
            stroke_color: Some([12, 10, 8, 255]),
            stroke_width: 3.0,
            bg_box_color: Some([14, 12, 10, 185]),
            bottom_margin_px: 14.0,
            line_spacing: 1.2,
        },
    ));

    // Retro analog dust specks + subtle warm film grain
    proj.post_process = PostProcess {
        dust_specks_strength: 0.78,
        grain_strength: 0.06,
        vignette_strength: 0.22,
        ..Default::default()
    };

    proj
}

fn main() {
    let out_dir = std::env::var("YANSHI_SHOWCASE_OUT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("yanshi_showcase_three_styles"));
    std::fs::create_dir_all(&out_dir).unwrap();

    let opts = ExportOptions {
        format: ExportFormat::Mp4H264,
        scale: 1.0,
        crf: 20,
        fast_png: true,
        ..Default::default()
    };

    for (name, proj) in [
        ("demo_v1_guofeng_ghost.mp4", build_demo_v1()),
        ("demo_v2_indie_selective_rain.mp4", build_demo_v2()),
        ("demo_v3_riso_synth.mp4", build_demo_v3()),
    ] {
        let t0 = Instant::now();
        let mut engine = AnimationEngine::new(proj);
        let out = out_dir.join(name);
        let rep = export_animation(&mut engine, &out, opts.clone()).expect("export demo");
        println!(
            "[{}] {}x{} @ {}fps ({} frames) in {}ms",
            name,
            rep.output_width,
            rep.output_height,
            rep.fps,
            rep.frames_rendered,
            t0.elapsed().as_millis()
        );
    }
}
