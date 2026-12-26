//! `yanshi-animation` — 偃师通用 2D 动画与水墨视频引擎。
//!
//! 覆盖能力：
//! - 时间轴、曝光表（1拍1 / 1拍2 / 1拍3）、赛璐璐逐帧（Cel）与洋葱皮（Onion Skin）；
//! - 元素与元素组（`TrackKind::Group` + `parent_id`）的层级平移、旋转、缩放、轴心与不透明度关键帧；
//! - 缓动曲线（阶跃 / 线性 / 二次 / 三次 / 三次贝塞尔 / 阻尼弹簧）；
//! - 2D 层级骨骼（FK）与 2-Bone 解析逆运动学（IK）；
//! - 矢量路径形变补间（自动重采样对齐）；
//! - 2D 虚拟摄影机与多平面景深视差（Multiplane Parallax + DOF）；
//! - 真物理水墨演化（接入 `yanshi-ink-physics` 渐进书写 + 实时湿墨晕染 + 宣纸锁屏防闪烁）；
//! - 多格式交付（MP4 H.264 / WebM VP9 Alpha / ProRes 4444 Alpha / GIF / APNG / PNG 序列）。

pub mod camera;
pub mod compositor;
pub mod export;
pub mod ink_motion;
pub mod keyframe;
pub mod presets;
pub mod rig;
pub mod text_and_fx;

pub use text_and_fx::{DropShadow, LayerEffects, LightSweep, OuterGlow, ParticleKind, TextAlign};
pub mod timeline;

pub use camera::{Camera2D, CameraSample};
pub use compositor::AnimationEngine;
pub use export::{export_animation, ExportError, ExportFormat, ExportOptions, ExportReport};
pub use keyframe::{Affine2D, AnimTrack, Easing, Interpolate, Keyframe, Transform2D};
pub use rig::{
    BoneAttachment, BoneAttachmentShape, BoneDef, Rig2D, SolvedBone, TwoBoneIkConstraint,
};
pub use timeline::{
    decode_base64, encode_base64, AnimationProject, BlendMode, CelFrame, ExposureMode,
    GradientKind, GradientStop, InkStrokeClip, Oscillate2D, PostProcess, LoopMode, MorphKeyframe, MotionPath, OnionSkinConfig, PaperLockMode, RevealKind,
    RevealMask, TimelineMarker, Track, TrackKind, VectorShape,
};

#[cfg(test)]
mod integration_tests {
    use super::*;

    #[test]
    fn tadpoles_preset_roundtrips_json_and_renders_moving_frames() {
        let proj = presets::tadpoles_looking_for_mama(320, 180, 24, 24);
        let json = proj.to_json_pretty().expect("serialize project");
        let parsed = AnimationProject::from_json_str(&json).expect("deserialize project");
        assert_eq!(parsed.tracks.len(), proj.tracks.len());

        let mut engine = AnimationEngine::new(parsed);
        let f0 = engine.render_frame(0);
        let f12 = engine.render_frame(12);
        let f23 = engine.render_frame(23);
        assert_eq!(f0.len(), 320 * 180 * 4);
        assert_ne!(f0, f12, "帧 0 与帧 12 应当有可见动画变化");
        assert_ne!(f12, f23, "帧 12 与帧 23 应当有可见动画变化");
    }

    #[test]
    fn product_ad_and_cartoon_presets_render_cleanly() {
        for proj in [
            presets::product_ad_showcase(320, 180, 24, 24),
            presets::cartoon_rig_bounce(320, 180, 24, 24),
        ] {
            let mut engine = AnimationEngine::new(proj);
            let f0 = engine.render_frame(0);
            let f18 = engine.render_frame(18);
            assert_eq!(f0.len(), 320 * 180 * 4);
            assert_ne!(f0, f18);
        }
    }

    #[test]
    fn group_transform_propagates_translation_and_rotation_to_children() {
        let mut group_tf = AnimTrack::constant(Transform2D::default());
        group_tf.set_keyframe(
            0.0,
            Transform2D {
                tx: 0.0,
                ty: 0.0,
                ..Default::default()
            },
            Easing::Linear,
        );
        group_tf.set_keyframe(
            10.0,
            Transform2D {
                tx: 40.0,
                ty: 0.0,
                rot_deg: 25.0,
                pivot_x: 64.0,
                pivot_y: 64.0,
                ..Default::default()
            },
            Easing::Linear,
        );

        let proj = AnimationProject {
            title: "group_test".into(),
            width: 128,
            height: 128,
            fps: 24,
            total_frames: 12,
            background_rgba: [255, 255, 255, 255],
            paper_lock: PaperLockMode::None,
            paper_grain_strength: 0.0,
            camera: Camera2D::centered(128, 128),
            tracks: vec![
                Track {
                    id: "grp".into(),
                    name: "群组".into(),
                    parent_id: None,
                    z_index: 1,
                    depth: 0.0,
                    parallax_factor: 1.0,
                    blend_mode: BlendMode::SrcOver,
                    exposure: ExposureMode::OnOnes,
                    transform: group_tf,
                    visible: true,
                    in_frame: None,
                    out_frame: None,
                    motion_path: None,
                    reveal_mask: None,
                    effects: LayerEffects::default(),
                    oscillate: None,
                    content: TrackKind::Group,
                },
                Track {
                    id: "dot".into(),
                    name: "子圆点".into(),
                    parent_id: Some("grp".into()),
                    z_index: 2,
                    depth: 0.0,
                    parallax_factor: 1.0,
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
                    content: TrackKind::StaticShapes {
                        canvas_w: 128,
                        canvas_h: 128,
                        shapes: vec![VectorShape::Circle {
                            cx: 40.0,
                            cy: 64.0,
                            radius: 10.0,
                            fill: [20, 20, 20, 255],
                            stroke: None,
                            stroke_width: 0.0,
                        }],
                    },
                },
            ],
            post_process: PostProcess::default(),
            markers: Vec::new(),
        };

        let mut engine = AnimationEngine::new(proj);
        let f0 = engine.render_frame(0);
        let f10 = engine.render_frame(10);
        assert_ne!(f0, f10, "父元素组平移旋转必须驱动子元素位移");
    }

    #[test]
    fn reveal_mask_motion_path_trim_window_and_contact_sheet_work() {
        let mut reveal_track = AnimTrack::constant(0.0f32);
        reveal_track.set_keyframe(0.0, 0.0, Easing::Linear);
        reveal_track.set_keyframe(10.0, 1.0, Easing::Linear);

        let project = AnimationProject {
            title: "进阶特性测试".to_owned(),
            width: 160,
            height: 90,
            fps: 24,
            total_frames: 12,
            background_rgba: [255, 255, 255, 255],
            paper_lock: PaperLockMode::None,
            paper_grain_strength: 0.0,
            camera: Camera2D::centered(160, 90),
            tracks: vec![Track {
                id: "card".to_owned(),
                name: "揭幕卡片".to_owned(),
                parent_id: None,
                z_index: 10,
                depth: 0.0,
                parallax_factor: 1.0,
                blend_mode: BlendMode::SrcOver,
                exposure: ExposureMode::OnOnes,
                transform: AnimTrack::constant(Transform2D::default()),
                visible: true,
                in_frame: Some(1),
                out_frame: Some(10),
                motion_path: Some(MotionPath {
                    points: vec![[0.0, 0.0], [15.0, -8.0], [30.0, 0.0]],
                    start_frame: 1.0,
                    end_frame: 10.0,
                    easing: Easing::EaseInOutCubic,
                    auto_orient: true,
                    orient_offset_deg: 0.0,
                    loop_path: false,
                }),
                reveal_mask: Some(RevealMask {
                    kind: RevealKind::ScrollUnroll,
                    progress: reveal_track,
                    feather_px: 8.0,
                    invert: false,
                }),
                effects: LayerEffects::default(),
                oscillate: None,
                content: TrackKind::StaticShapes {
                    canvas_w: 160,
                    canvas_h: 90,
                    shapes: vec![VectorShape::Polygon {
                        points: vec![[30.0, 20.0], [130.0, 20.0], [130.0, 70.0], [30.0, 70.0]],
                        fill: [20, 40, 80, 255],
                        stroke: None,
                        stroke_width: 0.0,
                    }],
                },
            }],
            post_process: PostProcess::default(),
            markers: Vec::new(),
        };

        let mut engine = AnimationEngine::new(project);
        let f0 = engine.render_frame(0);
        let f5 = engine.render_frame(5);
        let f10 = engine.render_frame(10);
        let f11 = engine.render_frame(11);

        let dark_px = |buf: &[u8]| buf.chunks_exact(4).filter(|p| p[0] < 120).count();
        // Frame 0 and 11 are outside [in_frame=1, out_frame=10] -> completely hidden
        assert_eq!(dark_px(&f0), 0);
        assert_eq!(dark_px(&f11), 0);
        // Frame 5 partially unrolled, frame 10 more unrolled than frame 5
        assert!(dark_px(&f5) > 200);
        assert!(dark_px(&f10) > dark_px(&f5));

        // Contact sheet renders cleanly
        let (sw, sh, sheet) = engine.render_contact_sheet(6, 3, 80);
        assert!(sw > 240 && sh > 80);
        assert_eq!(sheet.len(), (sw * sh * 4) as usize);
    }

    #[test]
    fn phase6_gradient_ring_oscillate_postprocess_negative_coords_and_readonly_parity() {
        let project = AnimationProject {
            title: "phase6_unit".to_owned(),
            width: 160,
            height: 90,
            fps: 24,
            total_frames: 24,
            background_rgba: [10, 12, 18, 255],
            paper_lock: PaperLockMode::None,
            paper_grain_strength: 0.0,
            camera: Camera2D::centered(160, 90),
            post_process: PostProcess {
                vignette_strength: 0.35,
                vignette_softness: 0.65,
                contrast: 1.08,
                saturation: 1.05,
                warmth: 0.08,
                shake_amplitude: 2.0,
                shake_frequency: 4.0,
                shake_seed: 7,
                ..Default::default()
            },
            tracks: vec![
                Track {
                    id: "bg_grad".to_owned(),
                    name: "径向聚光".to_owned(),
                    parent_id: None,
                    z_index: 1,
                    depth: -1.0,
                    parallax_factor: 0.5,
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
                    content: TrackKind::Gradient {
                        canvas_w: 160,
                        canvas_h: 90,
                        gradient_kind: GradientKind::Radial,
                        angle_deg: 90.0,
                        center_x: 0.5,
                        center_y: 0.5,
                        radius: 0.6,
                        stops: vec![
                            GradientStop { pos: 0.0, color: [50, 70, 95, 255] },
                            GradientStop { pos: 1.0, color: [10, 12, 18, 255] },
                        ],
                    },
                },
                Track {
                    id: "halo_ring".to_owned(),
                    name: "旋转光环与负坐标回归".to_owned(),
                    parent_id: None,
                    z_index: 5,
                    depth: 0.0,
                    parallax_factor: 1.0,
                    blend_mode: BlendMode::SrcOver,
                    exposure: ExposureMode::OnOnes,
                    transform: AnimTrack::constant(Transform2D {
                        pivot_x: 80.0,
                        pivot_y: 45.0,
                        ..Default::default()
                    }),
                    visible: true,
                    in_frame: None,
                    out_frame: None,
                    motion_path: None,
                    reveal_mask: None,
                    effects: LayerEffects::default(),
                    oscillate: Some(Oscillate2D {
                        ty_amp: 3.0,
                        ty_hz: 1.0,
                        spin_deg_per_sec: 120.0,
                        ..Default::default()
                    }),
                    content: TrackKind::StaticShapes {
                        canvas_w: 160,
                        canvas_h: 90,
                        shapes: vec![
                            // Negative-coord polygon regression test (must not hang or panic)
                            VectorShape::Polygon {
                                points: vec![[-40.0, -20.0], [15.0, -10.0], [10.0, 20.0], [-30.0, 15.0]],
                                fill: [200, 160, 80, 200],
                                stroke: None,
                                stroke_width: 0.0,
                            },
                            VectorShape::Ring {
                                cx: 80.0,
                                cy: 45.0,
                                radius: 26.0,
                                thickness: 4.0,
                                start_deg: 0.0,
                                end_deg: 240.0,
                                fill: [235, 195, 110, 255],
                            },
                        ],
                    },
                },
            ],
            markers: Vec::new(),
        };

        // Round-trip JSON serialization
        let json = project.to_json_pretty().expect("serialize phase6");
        let parsed = AnimationProject::from_json_str(&json).expect("deserialize phase6");
        assert!((parsed.post_process.vignette_strength - 0.35).abs() < 1e-5);

        let mut engine = AnimationEngine::new(parsed);
        let f0 = engine.render_frame(0);
        let f8 = engine.render_frame(8);
        assert_ne!(f0, f8, "oscillate + shake 必须产生帧间变化");

        // Verify readonly parallel path matches single-threaded render_frame bit-for-bit
        let f8_ro = engine.render_frame_at_readonly(8.0);
        assert_eq!(f8, f8_ro, "并行只读渲染路径必须与单帧渲染逐字节一致");

        // Contact sheet with frame badges renders cleanly
        let (sw, sh, sheet) = engine.render_contact_sheet(4, 2, 80);
        assert!(sw >= 160 && sh >= 90);
        assert_eq!(sheet.len(), (sw * sh * 4) as usize);
    }

    #[test]
    fn phase7_light_sweep_cinema_postprocess_and_blend_modes_work() {
        let project = AnimationProject {
            title: "phase7_cinema".to_owned(),
            width: 160,
            height: 90,
            fps: 24,
            total_frames: 24,
            background_rgba: [12, 14, 20, 255],
            paper_lock: PaperLockMode::None,
            paper_grain_strength: 0.0,
            camera: Camera2D::centered(160, 90),
            post_process: PostProcess {
                vignette_strength: 0.3,
                bloom_strength: 0.45,
                bloom_threshold: 0.65,
                bloom_radius: 6,
                grain_strength: 0.02,
                chromatic_aberration: 1.0,
                filmic_tone_map: true,
                ..Default::default()
            },
            tracks: vec![
                Track {
                    id: "subject".to_owned(),
                    name: "金属主体".to_owned(),
                    parent_id: None,
                    z_index: 5,
                    depth: 0.0,
                    parallax_factor: 1.0,
                    blend_mode: BlendMode::SrcOver,
                    exposure: ExposureMode::OnOnes,
                    transform: AnimTrack::constant(Transform2D::default()),
                    visible: true,
                    in_frame: None,
                    out_frame: None,
                    motion_path: None,
                    reveal_mask: None,
                    effects: LayerEffects {
                        light_sweep: Some(LightSweep {
                            angle_deg: 25.0,
                            width_px: 32.0,
                            color: [255, 248, 230, 255],
                            intensity: 0.9,
                            start_frame: 0.0,
                            end_frame: 20.0,
                            repeat: false,
                        }),
                        ..Default::default()
                    },
                    oscillate: None,
                    content: TrackKind::StaticShapes {
                        canvas_w: 160,
                        canvas_h: 90,
                        shapes: vec![VectorShape::RoundedRect {
                            x: 40.0,
                            y: 20.0,
                            w: 80.0,
                            h: 50.0,
                            rx: 8.0,
                            fill: [60, 65, 78, 255],
                            stroke: None,
                            stroke_width: 0.0,
                        }],
                    },
                },
                Track {
                    id: "flare".to_owned(),
                    name: "叠加光晕".to_owned(),
                    parent_id: None,
                    z_index: 8,
                    depth: 0.0,
                    parallax_factor: 1.0,
                    blend_mode: BlendMode::Add,
                    exposure: ExposureMode::OnOnes,
                    transform: AnimTrack::constant(Transform2D::default()),
                    visible: true,
                    in_frame: None,
                    out_frame: None,
                    motion_path: None,
                    reveal_mask: None,
                    effects: LayerEffects::default(),
                    oscillate: None,
                    content: TrackKind::StaticShapes {
                        canvas_w: 160,
                        canvas_h: 90,
                        shapes: vec![VectorShape::Circle {
                            cx: 80.0,
                            cy: 45.0,
                            radius: 14.0,
                            fill: [220, 40, 45, 160],
                            stroke: None,
                            stroke_width: 0.0,
                        }],
                    },
                },
            ],
            markers: Vec::new(),
        };

        let mut engine = AnimationEngine::new(project);
        let f2 = engine.render_frame(2);
        let f10 = engine.render_frame(10);
        assert_ne!(f2, f10, "动态扫光与胶片颗粒必须产生帧间变化");
        assert_eq!(f10, engine.render_frame_at_readonly(10.0), "并行只读路径必须逐字节一致");
    }
}
