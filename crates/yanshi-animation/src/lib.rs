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

pub mod asset_prep;
pub mod broadcast_cinema;
pub mod part_splitter;
pub mod scene_director;
pub mod traditional_studio;
pub mod camera;
pub mod cel_library;
pub mod heuristic_creative;
pub mod heuristic_optimizer;
pub mod heuristic_production;
pub mod production_pipeline;
pub mod cel_pipeline;
pub mod cel_rig;
pub mod compositor;
mod simd_kernels;
pub mod export;
pub mod foley;
pub mod gait_library;
pub mod ink_motion;
pub mod keyframe;
pub mod media;
pub mod presets;
pub mod mesh_skinning;
pub mod motion_bridge;
pub mod rig;
pub mod skelform;
pub mod spine;
pub mod native_paint;
pub mod svg_import;
pub mod sequencer;
pub mod shot_recipes;
pub mod text_and_fx;
pub mod atmosphere_and_gauges;
pub mod inochi2d;
pub mod npr3d;
pub mod puppet25d;
pub mod pv_kit;
pub mod sakuga;
pub mod warp_and_vfx;

pub use text_and_fx::{CastShadow, ChromaKey, DropShadow, LayerEffects, LightSweep, OuterGlow, ParticleKind, Reflection, RimLight, TextAlign, TextStaggerMode, TrackColorAdjust};
pub mod timeline;

pub use cel_rig::{analyze_wav_visemes, draw_viseme_mouth, apply_box_dof_blur, apply_cinema_grade, eval_blink, render_cel_actor, render_deformed_cel_puppet, render_modular_cutout_rig, solve_2bone_ik, to_aligned_cel, ActorEmotion, CelActorState, CelArchetype, CelDrawBuf, FaceRigOverlay, ModularCutoutRig, ModularRigState, PuppetDeformParams, Viseme};
pub use heuristic_creative::{
    invert_km8_pigment_recipe, km8_mix_srgb, optimize_blink_schedule,
    optimize_calligraphy_layout, optimize_cel_scene_lighting, optimize_timelapse_pacing,
    BlinkScheduleResult, CalligraphyLayoutResult, CelLightingResult, Km8PigmentRecipe,
    TimelapsePacingResult, KM8_PIGMENT_NAMES,
};
pub use scene_director::{
    build_multi_actor_studio_project, extract_wav_visemes, read_wav_mono_f32,
    apply_env_color_harmony, audit_cel_bank_duplicates, sample_ground_profile, GroundWaypoint, audit_tv_episode_qc, measure_opaque_bbox, build_tv_episode_sequence, sample_scene_bg_ambient_rgb,
    synthesize_scene_foley_wav, write_cel_action_spark_png, write_cel_dust_puff_png,
    write_cel_speed_lines_png, write_cel_sweat_drops_png, ActionCelBankSpec, ActorRigSpec, CelCadence, FilmFinishPreset, TvBroadcastQcReport,
    TvCutSpec, TvEpisodeSpec,
    CameraDirectorMode, StudioSceneSpec,
};
pub use part_splitter::{
    auto_split_character_parts, build_articulated_rig_project, build_skinned_rig_project, build_sequenced_skinned_rig_project, build_sequenced_skinned_rig_project_ex, generate_facial_swap_frames, FacialSwapLibrary, build_skinned_rig_project_with_action, parse_action_sequence_spec, ActionSegment, RigActionPreset, render_part_split_contact_sheet,
    extract_scene_layers, inpaint_concentric_rgba, save_split_parts_to_dir, CharacterProfile,
    CharacterSplitResult, ExtractedSceneObject, PartRole, PartSplitConfig, SceneExtractionManifest,
    SplitPartAsset, SplitPartMeta,
};
pub use traditional_studio::{
    apply_1940s_film_gate_rgba, apply_foreground_matte_rgba, audit_animation_qc,
    composite_traditional_cel_rgba, extract_cel_grid_preserve_parts, sample_camera_subpixel_rgba,
    validate_exposure_sheet, AnimationQcReport, ExposureAuditReport, ExposureBeatKind,
    ExposureEntry, ExposureSheet, RegisteredCel, StrideLockedPath, TraditionalCompositeParams,
};
pub use broadcast_cinema::{
    apply_directional_rim_light_rgba, apply_smear_motion_blur_rgba,
    classify_phoneme_visemes_from_pcm, plan_ots_reverse_shot_sequence, quantize_on_twos,
    CinemaCutBeat, CinemaShotType, PhonemeViseme,
};
pub use heuristic_production::{
    optimize_audio_mix_ducking, optimize_cut_continuity, synthesize_expressive_dialogue_track,
    AudioMixCalibrationResult, CutContinuityResult, DialogueEmotion, ExpressiveFaceFrame,
    ExpressiveTrackResult, MixTargetStandard, ShotEndpoint, DialogueViseme,
};
pub use heuristic_optimizer::{
    evaluate_temporal_shot, optimize_audio_beat_alignment, optimize_multi_beat_sync,
    optimize_secondary_spring_chain, optimize_temporal_shot_staging, retarget_motion_reflex,
    retarget_on_terrain, run_preflight_heuristic_suite, simulate_spring_camera_curve,
    simulate_spring_chain_3node, BeatAlignmentResult, BodyProportions, MotionReflexCache,
    MultiBeatSyncResult, PreflightHeuristicSummary, SecondaryMaterial, SecondarySpringResult,
    TemporalShotPlan, TemporalStagingReport,
};
pub use production_pipeline::{audit_cel_hygiene, audit_eyeline_consistency, audit_lane_occlusion, audit_shot_mix_ratio, audit_timeline_coverage, audit_viewport_edge_clip, auto_fix_manifest_hygiene, clean_corner_watermark_rgba, compute_canonical_scale, defringe_cel_white_halo_rgba, interpolate_layered_poses, plan_radio_play_timeline, render_layered_rig_assembly, run_manifest_preflight, solve_layered_hierarchy, CelHygieneReport, DialogueLinePlan, LayeredPart, LayeredPartPose, LayeredPartSpec, LayeredRigBlueprint, ManifestPreflightReport, PoseBlendCurve, RadioPlayTimeline, ScheduledActionWindow, ScheduledDialogueLine, SolvedLayeredPart, WorldRect};
pub use cel_library::{alpha_bbox, audit_beat_continuity, audit_max_hold_duration, composite_wide_shot_mouth_patch, compute_eye_line_flip_x, normalize_cel_to_bbox, render_magenta_qa_sheet, resolve_clip_frame, resolve_socket_world_pos, silhouette_iou, BroadcastShotKind, CameraSpringRig, CelExposureBeat, CelLibraryManifest, CelPlaybackMode, CelSequenceEntry, CelSocket, ResolvedCelFrame, SpringDamper1D};
pub use cel_pipeline::{build_xsheet_path_entries, build_xsheet_waypoints, composite_cel_with_shadow, composite_cel_with_shadow_ex, composite_cel_with_shadow_opts, render_cel_contact_sheet, render_xsheet_sequence, render_xsheet_sequence_opts, CelMultiplaneCamera, CelPropKeyframe, CelPropTrack, key_white_bg_rgba, render_multiplane_scene, synthesize_cel_inbetween, render_multiplane_xsheet, render_xsheet_unique_frames, sample_bg_ambient_rgb, slice_cel_sheet_rgba, AlignedCel, CelCompositeOptions, CelSheetSliceConfig, RenderedXSheetFrames, XSheetEntry};
pub use camera::{Camera2D, CameraFollowConfig, CameraSample, CameraShake};
pub use compositor::{audit_project_diagnostics, audit_project_visual_collisions, AnimationEngine, ProjectDiagnostics};
pub use asset_prep::{audit_image_cutout_artifacts, extract_clean_cutout, extract_clean_cutout_opts, CutoutOptions, extract_ink_wash_layer, auto_color_match_to_background, bleed_seam_padding, clean_enclosed_white_holes, flip_rgba_horizontal, prepare_puppet_parts, sample_bg_env_tint, slice_character_sheet_auto, slice_sprite_sheet_aligned, PuppetPrepReport, SpriteSliceOptions, SpriteSliceResult};
pub use foley::{build_atempo_filter_chain, mix_dialogue_with_ducking, render_foley_wav, time_stretch_wav_pitch_safe, FoleyCue, FoleyKind};
pub use export::{build_jianying_draft_json, build_otio_timeline_json, collect_qa_key_frames, detect_available_hw_encoders, export_animation, export_animation_with_audio, export_qa_contact_sheet, export_qa_sequence_sheet, export_qa_sheet, resolve_video_encoder, AudioClip, ExportError, ExportFormat, ExportOptions, ExportReport, HardwareEncoderMode};
pub use pv_kit::{build_anime_blink_track, build_hair_sway_mesh_warp, build_pv_camera, BeatGrid, PvCameraPreset};
pub use sakuga::{analyze_timing_from_frames, analyze_timing_from_video, apply_smear_frame, add_sakuga_impact_beat, rasterize_cel_fx, rasterize_impact_frame, CelFxKind, CelFxParams, CelSpan, ExposureCadence, ImpactFrameParams, ImpactFrameStyle, SakugaTimingSheet, SmearConfig};
pub use puppet25d::{AnimePortraitAssets, AnimePortraitRigBuilder, ParamBinding, ParamTarget, PartMesh, PartTexture, Puppet25D, PuppetParam, PuppetPart, PuppetPhysics};
pub use inochi2d::{export_inochi2d_inp_bytes, import_inochi2d_file, import_inochi2d_inp_bytes, import_inochi2d_json, Inochi2DImportResult};
pub use npr3d::{build_anime_girl_walk_twirl_meshes, import_glb_vrm_bytes, import_glb_vrm_file, import_npr3d_alpha_sequence, rasterize_npr3d_meshes, rasterize_npr3d_meshes_ex, render_npr3d_clip_frame, sample_gltf_animation_rotations, GltfAnimChannel, GltfAnimPath, GltfAnimationClip, MToonMaterial, Npr3DClipSpec, NprMesh3D, VrmGlbImportResult, VrmSpringChain, VrmSpringJoint};
pub use keyframe::{ExtrapolationMode, oklch_lerp_rgba, Affine2D, AnimTrack, Easing, Interpolate, Keyframe, Transform2D};
pub use mesh_skinning::{
    build_auto_grid_mesh, compute_auto_bone_weights, deform_vertices_dqs, deform_vertices_lbs, rasterize_textured_mesh, subdivide_catmull_rom, SkinnedMeshData,
};
pub use rig::{
    BoneAttachment, BoneAttachmentShape, BoneDef, BonePose, FabrikIkConstraint, FootLockConstraint, FootPlantSpan, PoseCue, PoseLayer, PoseSnapshot, Rig2D, SolvedBone, SpringBoneConfig, TwoBoneIkConstraint,
};
pub use gait_library::{build_biped_gait_poses, build_stylized_biped_rig, import_bvh_2d_sagittal, BipedBoneMap, BipedPalette, Bvh2DImportResult, GaitStyle};
pub use skelform::{convert_skelform_armature, import_skelform_armature_json, SkelFormArmature};
pub use native_paint::NativePaintCanvas;
pub use svg_import::{import_svg_as_tracks, parse_svg_path_d, svg_path_gradient_shapes, svg_path_shapes};
pub use spine::{import_spine_json, import_spine_json_scaled, list_spine_animations, unpack_spine_atlas};
pub use motion_bridge::{build_sprite_bridge_sequence, crop_scale_rgba_parallel, estimate_clean_background, extract_foreground_components, extract_foreground_sprite, interpolate_multi_sprite_bridge, interpolate_sprite_bridge, AnchorMode, ForegroundSprite, MotionBridgeConfig, TransitionBlendMode};
pub use media::{extract_video_frames_cached, load_bitmap_source, load_image_rgba, load_subtitles, parse_ass, parse_srt, LoadedRgba, SubtitleCue};
pub use sequencer::{CrossTransition, CrossTransitionKind, export_shot_sequence, GlobalSubtitleConfig, ShotClip, ShotSequence, ShotSequenceReport};
pub use atmosphere_and_gauges::{CableParams, GaugeKind, GoboPattern, GoboShadowParams, PointLightParams, ProceduralGaugeParams, RainGlassParams, SmokeFlowParams, WaterReflectionParams};
pub use warp_and_vfx::{apply_mesh_warp, apply_perspective_quad, rasterize_volumetric_rays, render_custom_sprite_particles, MeshWarp, MeshWarpKeyframe, PerspectiveQuad, VolumetricRaysParams};
pub use timeline::{
    ComicPanelBuilder, LipSyncTrackBuilder, ParticleTrackBuilder, VectorMorphBuilder, morph_align_phase, morph_circle, morph_resample_polygon, morph_rocket, morph_rounded_rect, morph_star, PostProcessKeyframe, SlotAsset, SlotCue, SpeechBubbleBuilder, SpeechBubbleStyle, SpriteFacing, SubtitleTrackBuilder, TextTrackBuilder, WalkOnGroundPlane,
    decode_base64, encode_base64, AnimationProject, BlendMode, CelFrame, ColorLut3D, ColorLutPreset, ExposureMode, MatteMode,
    GradientKind, GradientStop, InkStrokeClip, Oscillate2D, WindWarp, PostProcess, LoopMode, morph_droplet, morph_flying_bird, morph_full_moon, morph_lotus_petal, morph_seed, MorphKeyframe, MotionPath, OnionSkinConfig, PaperLockMode, RevealKind,
    RevealMask, TimelineMarker, Track, TrackKind, TransitionClip, TransitionKind, VectorShape,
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
                    screen_space: false,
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
                    matte_track_id: None,
                    matte_inverted: false,
                    matte_feather_px: 0.0,
                    matte_mode: Default::default(),
                    time_remap: None,
                    wind_warp: None,
                    content: TrackKind::Group,
                },
                Track {
                    id: "dot".into(),
                    name: "子圆点".into(),
                    parent_id: Some("grp".into()),
                    z_index: 2,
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
            post_process_keyframes: Vec::new(),
            markers: Vec::new(),
            transitions: Vec::new(),
            variables: Default::default(),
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
                screen_space: false,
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
                    matte_track_id: None,
                    matte_inverted: false,
                    matte_feather_px: 0.0,
                    matte_mode: Default::default(),
                    time_remap: None,
                    wind_warp: None,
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
            post_process_keyframes: Vec::new(),
            markers: Vec::new(),
            transitions: Vec::new(),
            variables: Default::default(),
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
            post_process_keyframes: Vec::new(),
            tracks: vec![
                Track {
                    id: "bg_grad".to_owned(),
                    name: "径向聚光".to_owned(),
                    parent_id: None,
                    z_index: 1,
                    depth: -1.0,
                    parallax_factor: 0.5,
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
                    screen_space: false,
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
                    matte_track_id: None,
                    matte_inverted: false,
                    matte_feather_px: 0.0,
                    matte_mode: Default::default(),
                    time_remap: None,
                    wind_warp: None,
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
            transitions: Vec::new(),
            variables: Default::default(),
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
            post_process_keyframes: Vec::new(),
            tracks: vec![
                Track {
                    id: "subject".to_owned(),
                    name: "金属主体".to_owned(),
                    parent_id: None,
                    z_index: 5,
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
                    effects: LayerEffects {
                        light_sweep: Some(LightSweep {
                            angle_deg: 25.0,
                            width_px: 32.0,
                            color: [255, 248, 230, 255],
                            intensity: 0.9,
                            start_frame: 0.0,
                            end_frame: 20.0,
                            repeat: false,
                            luma_threshold: 0.0,
                        }),
                        ..Default::default()
                    },
                    oscillate: None,
                    matte_track_id: None,
                    matte_inverted: false,
                    matte_feather_px: 0.0,
                    matte_mode: Default::default(),
                    time_remap: None,
                    wind_warp: None,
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
                    screen_space: false,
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
                    matte_track_id: None,
                    matte_inverted: false,
                    matte_feather_px: 0.0,
                    matte_mode: Default::default(),
                    time_remap: None,
                    wind_warp: None,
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
            transitions: Vec::new(),
            variables: Default::default(),
        };

        let mut engine = AnimationEngine::new(project);
        let f2 = engine.render_frame(2);
        let f10 = engine.render_frame(10);
        assert_ne!(f2, f10, "动态扫光与胶片颗粒必须产生帧间变化");
        assert_eq!(f10, engine.render_frame_at_readonly(10.0), "并行只读路径必须逐字节一致");
    }

    #[test]
    fn running_sum_blur_conserves_constant_and_spreads_impulse() {
        let w = 32usize;
        let h = 24usize;
        let mut uniform = vec![0.75f32; w * h];
        crate::text_and_fx::running_sum_blur_f32::<1>(&mut uniform, w, h, 5, 3);
        for &v in &uniform {
            assert!((v - 0.75).abs() < 1e-4, "uniform field drifted: {v}");
        }

        let mut impulse = vec![0.0f32; w * h];
        impulse[(h / 2) * w + (w / 2)] = 1.0;
        crate::text_and_fx::running_sum_blur_f32::<1>(&mut impulse, w, h, 3, 2);
        let center = impulse[(h / 2) * w + (w / 2)];
        let neighbor = impulse[(h / 2) * w + (w / 2) + 2];
        assert!(center > neighbor && neighbor > 0.0, "impulse must spread smoothly");
    }

    #[test]
    fn track_matte_reflection_boil_stagger_transition_png_bitmap_and_range_export() {
        // 1. PNG-compressed BitmapRgba parity with raw RGBA
        let bw = 8u32;
        let bh = 8u32;
        let mut raw_rgba = vec![0u8; (bw * bh * 4) as usize];
        for px in raw_rgba.chunks_exact_mut(4) {
            px.copy_from_slice(&[210, 140, 40, 255]);
        }
        let png_bytes = yanshi_render::png::encode_png_fast(bw, bh, &raw_rgba).expect("png");
        let make_bmp_proj = |b64: String| AnimationProject {
            title: "bmp".into(),
            width: 32,
            height: 32,
            fps: 24,
            total_frames: 4,
            background_rgba: [0, 0, 0, 255],
            paper_lock: PaperLockMode::None,
            paper_grain_strength: 0.0,
            camera: Camera2D::centered(32, 32),
            post_process: PostProcess::default(),
            post_process_keyframes: Vec::new(),
            tracks: vec![Track {
                id: "b".into(),
                name: "b".into(),
                parent_id: None,
                z_index: 1,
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
                content: TrackKind::BitmapRgba {
                    width: bw,
                    height: bh,
                    rgba_b64: b64,
                    file_path: None,
                    source_layer_id: None,
                },
            }],
            markers: Vec::new(),
            transitions: Vec::new(),
            variables: Default::default(),
        };
        let mut e_raw = AnimationEngine::new(make_bmp_proj(encode_base64(&raw_rgba)));
        let mut e_png = AnimationEngine::new(make_bmp_proj(encode_base64(&png_bytes)));
        assert_eq!(e_raw.render_frame(0), e_png.render_frame(0), "PNG-compressed BitmapRgba must match raw RGBA");

        // 2. Track Matte + Reflection + Line Boil + Text Stagger + InkWashWipe + Range Export
        let proj = AnimationProject {
            title: "phase8".into(),
            width: 160,
            height: 96,
            fps: 24,
            total_frames: 24,
            background_rgba: [10, 12, 16, 255],
            paper_lock: PaperLockMode::None,
            paper_grain_strength: 0.0,
            camera: Camera2D::centered(160, 96),
            post_process: PostProcess::default(),
            post_process_keyframes: Vec::new(),
            tracks: vec![
                // Hidden matte circle on left half
                Track {
                    id: "matte_shape".into(),
                    name: "matte".into(),
                    parent_id: None,
                    z_index: 1,
                    depth: 0.0,
                    parallax_factor: 1.0,
                    screen_space: false,
                    blend_mode: BlendMode::SrcOver,
                    exposure: ExposureMode::OnOnes,
                    transform: AnimTrack::constant(Transform2D::default()),
                    visible: false,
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
                    content: TrackKind::StaticShapes {
                        canvas_w: 160,
                        canvas_h: 96,
                        shapes: vec![VectorShape::Circle {
                            cx: 40.0,
                            cy: 30.0,
                            radius: 18.0,
                            fill: [255, 255, 255, 255],
                            stroke: None,
                            stroke_width: 0.0,
                        }],
                    },
                },
                // Full-canvas bright red gradient clipped by matte_shape
                Track {
                    id: "matted_fill".into(),
                    name: "matted".into(),
                    parent_id: None,
                    z_index: 2,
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
                    matte_track_id: Some("matte_shape".into()),
                    matte_inverted: false,
                    matte_feather_px: 0.0,
                    matte_mode: Default::default(),
                    time_remap: None,
                    wind_warp: None,
                    content: TrackKind::Gradient {
                        canvas_w: 160,
                        canvas_h: 96,
                        gradient_kind: GradientKind::Linear,
                        angle_deg: 0.0,
                        center_x: 0.5,
                        center_y: 0.5,
                        radius: 0.8,
                        stops: vec![
                            GradientStop { pos: 0.0, color: [240, 40, 40, 255] },
                            GradientStop { pos: 1.0, color: [255, 190, 60, 255] },
                        ],
                    },
                },
                // Hero box with Reflection + Line Boil on right half
                Track {
                    id: "box_refl".into(),
                    name: "box_refl".into(),
                    parent_id: None,
                    z_index: 4,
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
                    effects: LayerEffects {
                        reflection: Some(Reflection {
                            gap_px: 2.0,
                            height_ratio: 0.6,
                            opacity: 0.5,
                            blur_px: 1.0,
                        }),
                        boil_px: 1.5,
                        boil_fps: 8.0,
                        ..Default::default()
                    },
                    oscillate: None,
                    matte_track_id: None,
                    matte_inverted: false,
                    matte_feather_px: 0.0,
                    matte_mode: Default::default(),
                    time_remap: None,
                    wind_warp: None,
                    content: TrackKind::StaticShapes {
                        canvas_w: 160,
                        canvas_h: 96,
                        shapes: vec![VectorShape::RoundedRect {
                            x: 100.0,
                            y: 16.0,
                            w: 36.0,
                            h: 28.0,
                            rx: 4.0,
                            fill: [80, 180, 240, 255],
                            stroke: None,
                            stroke_width: 0.0,
                        }],
                    },
                },
                // Staggered text with auto-wrap
                Track {
                    id: "stagger_txt".into(),
                    name: "stagger_txt".into(),
                    parent_id: None,
                    z_index: 6,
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
                    content: TrackKind::Text {
                        canvas_w: 160,
                        canvas_h: 96,
                        text: "LEICA 光学传奇".into(),
                        x: 12.0,
                        y: 66.0,
                        font_size: 14.0,
                        font_family: Some("sans".into()),
                        font_path: None,
                        color: [245, 245, 248, 255],
                        stroke_color: None,
                        stroke_width: 0.0,
                        align: TextAlign::Left,
                        vertical: false,
                        letter_spacing: 0.0,
                        line_height: 1.2,
                        typewriter: false,
                        typewriter_start_frame: 0,
                        typewriter_chars_per_sec: 12.0,
                        max_width: Some(80.0),
                        stagger_mode: TextStaggerMode::FadeUp,
                        stagger_start_frame: 2,
                        stagger_delay_frames: 1.5,
                        path_points: None,
                        fill_gradient: None,
                        gradient_angle_deg: 90.0,
                        outer_stroke_color: None,
                        outer_stroke_width: 0.0,
                        skew_x_deg: 0.0,
                    },
                },
            ],
            markers: Vec::new(),
            transitions: vec![TransitionClip {
                start_frame: 14.0,
                end_frame: 22.0,
                kind: TransitionKind::InkWashWipe,
                color: [4, 5, 8, 255],
            }],
            variables: Default::default(),
        };

        let mut engine = AnimationEngine::new(proj);
        let f0 = engine.render_frame(0);
        let f6 = engine.render_frame(6);
        let f18 = engine.render_frame(18); // midpoint of InkWashWipe transition

        // Inside matte circle (40, 30) should be bright red/orange; outside (5, 5) should stay dark bg
        let in_off = (30 * 160 + 40) * 4;
        let out_off = (5 * 160 + 5) * 4;
        assert!(f0[in_off] > 180, "inside matte must show matted fill, got {:?}", &f0[in_off..in_off + 4]);
        assert!(f0[out_off] < 30, "outside matte must stay dark bg, got {:?}", &f0[out_off..out_off + 4]);

        // Below box_refl (x=118, y=50) should have blue reflection pixels (> bg blue 16)
        let refl_off = (50 * 160 + 118) * 4;
        assert!(f0[refl_off + 2] > 35, "mirror reflection must appear below box, got {:?}", &f0[refl_off..refl_off + 4]);

        // Boil + text stagger should differ between frame 0 and frame 6
        assert_ne!(f0, f6, "line boil + text stagger must evolve across frames");
        // Verify staggered text actually paints bright pixels in bottom-left region (y=66..92, x=10..95) at f6
        let mut stagger_bright = 0usize;
        for y in 64..94usize {
            for x in 10..95usize {
                let o = (y * 160 + x) * 4;
                if f6[o] > 120 && f6[o + 1] > 120 && f6[o + 2] > 120 {
                    stagger_bright += 1;
                }
            }
        }
        assert!(stagger_bright > 15, "staggered text must paint visible pixels, got {stagger_bright}");
        // InkWashWipe midpoint (f18) must darken the matted red circle
        assert!(f18[in_off] < f0[in_off], "InkWashWipe transition must cover scene at midpoint");
        assert_eq!(f6, engine.render_frame_at_readonly(6.0), "readonly parallel path parity");

        // Range export: frames 4..=7 -> exactly 4 PNGs
        let tmp_dir = std::env::temp_dir().join("yanshi_p8_range_export_test");
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let rep = export_animation(
            &mut engine,
            &tmp_dir,
            ExportOptions {
                format: ExportFormat::PngSequence,
                start_frame: Some(4),
                end_frame: Some(7),
                ..Default::default()
            },
        )
        .expect("range export");
        assert_eq!(rep.frames_rendered, 4);
        assert!(!tmp_dir.join("frame_000004.png").exists());
        assert!(tmp_dir.join("frame_000005.png").exists());
        assert!(tmp_dir.join("frame_000008.png").exists());
        assert!(!tmp_dir.join("frame_000009.png").exists());
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn perceptual_spring_trim_paths_motion_blur_and_diagnostics() {
        // 1. PerceptualSpring & Bounce boundary + behavior checks
        let s_apple = Easing::PerceptualSpring { bounce: 0.0 };
        let s_bouncy = Easing::PerceptualSpring { bounce: 0.5 };
        assert_eq!(s_apple.eval(0.0), 0.0);
        assert_eq!(s_apple.eval(1.0), 1.0);
        assert!(s_apple.eval(0.5) > 0.7 && s_apple.eval(0.5) <= 1.02);
        let peak_bouncy = (1..40)
            .map(|i| s_bouncy.eval(i as f32 / 40.0))
            .fold(0.0_f32, f32::max);
        assert!(peak_bouncy > 1.05, "bouncy spring must overshoot, peak={peak_bouncy}");
        assert_eq!(Easing::Bounce.eval(0.0), 0.0);
        assert_eq!(Easing::Bounce.eval(1.0), 1.0);
        assert!(Easing::Bounce.eval(0.5) > 0.5);

        let make_track = |id: &str, content: TrackKind| -> Track {
            Track {
                id: id.into(),
                name: id.into(),
                parent_id: None,
                z_index: 0,
                depth: 0.0,
                parallax_factor: 1.0,
                screen_space: false,
                visible: true,
                blend_mode: BlendMode::SrcOver,
                exposure: ExposureMode::OnOnes,
                transform: AnimTrack::constant(Transform2D::default()),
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
        };

        // 2. Trim Paths (Polyline + Ring) + Cinema Shutter Motion Blur + Diagnostics
        let mut t_poly = make_track(
            "trim_line",
            TrackKind::StaticShapes {
                canvas_w: 160,
                canvas_h: 100,
                shapes: vec![VectorShape::Polyline {
                    points: vec![[10.0, 30.0], [150.0, 30.0]],
                    width_start: 6.0,
                    width_end: 6.0,
                    color: [255, 255, 255, 255],
                }],
            },
        );
        t_poly.effects.trim_start_frame = Some(0.0);
        t_poly.effects.trim_end_frame = Some(10.0);

        let mut t_ring = make_track(
            "trim_ring",
            TrackKind::StaticShapes {
                canvas_w: 160,
                canvas_h: 100,
                shapes: vec![VectorShape::Ring {
                    cx: 80.0,
                    cy: 60.0,
                    radius: 24.0,
                    thickness: 5.0,
                    start_deg: 0.0,
                    end_deg: 360.0,
                    fill: [0, 220, 255, 255],
                }],
            },
        );
        t_ring.effects.trim_start_frame = Some(0.0);
        t_ring.effects.trim_end_frame = Some(10.0);

        let mut t_blur = make_track(
            "fast_box",
            TrackKind::StaticShapes {
                canvas_w: 160,
                canvas_h: 100,
                shapes: vec![VectorShape::RoundedRect {
                    x: 10.0,
                    y: 70.0,
                    w: 16.0,
                    h: 16.0,
                    rx: 0.0,
                    fill: [255, 60, 60, 255],
                    stroke: None,
                    stroke_width: 0.0,
                }],
            },
        );
        t_blur.transform.set_keyframe(0.0, Transform2D::default(), Easing::Linear);
        t_blur.transform.set_keyframe(
            10.0,
            Transform2D { tx: 100.0, ..Default::default() },
            Easing::Linear,
        );
        t_blur.effects.motion_blur_shutter = 0.6;

        let t_neg = make_track(
            "neg_shape",
            TrackKind::StaticShapes {
                canvas_w: 160,
                canvas_h: 100,
                shapes: vec![VectorShape::Circle {
                    cx: -20.0,
                    cy: 20.0,
                    radius: 8.0,
                    fill: [255, 0, 0, 255],
                    stroke: None,
                    stroke_width: 0.0,
                }],
            },
        );

        let make_text = |id: &str, text: &str, x: f32, y: f32| -> Track {
            make_track(
                id,
                TrackKind::Text {
                    canvas_w: 160,
                    canvas_h: 100,
                    text: text.into(),
                    x,
                    y,
                    font_size: 20.0,
                    font_family: Some("sans".into()),
                    font_path: None,
                    color: [255, 255, 255, 255],
                    stroke_color: None,
                    stroke_width: 0.0,
                    align: TextAlign::Left,
                    vertical: false,
                    letter_spacing: 0.0,
                    line_height: 1.2,
                    typewriter: false,
                    typewriter_start_frame: 0,
                    typewriter_chars_per_sec: 12.0,
                    max_width: None,
                    stagger_mode: TextStaggerMode::None,
                    stagger_start_frame: 0,
                    stagger_delay_frames: 0.0,
                    path_points: None,
                        fill_gradient: None,
                        gradient_angle_deg: 90.0,
                        outer_stroke_color: None,
                        outer_stroke_width: 0.0,
                        skew_x_deg: 0.0,
                },
            )
        };
        let t_txt1 = make_text("txt_a", "HELLO", 40.0, 40.0);
        let t_txt2 = make_text("txt_b", "WORLD", 45.0, 42.0);

        let proj = AnimationProject {
            title: "pro_motion_test".into(),
            width: 160,
            height: 100,
            fps: 24,
            total_frames: 12,
            background_rgba: [0, 0, 0, 255],
            paper_lock: PaperLockMode::None,
            paper_grain_strength: 0.0,
            camera: Camera2D::centered(160, 100),
            post_process: PostProcess::default(),
            post_process_keyframes: Vec::new(),
            tracks: vec![t_poly, t_ring, t_blur, t_neg, t_txt1, t_txt2],
            markers: Vec::new(),
            transitions: Vec::new(),
            variables: Default::default(),
        };

        let diag = audit_project_diagnostics(&proj);
        assert!(
            diag.heavy_tracks.iter().any(|s| s.contains("fast_box")),
            "heavy_tracks must flag shutter motion blur: {:?}",
            diag.heavy_tracks
        );
        assert!(
            diag.layout_warnings.iter().any(|w| w.contains("neg_shape")),
            "layout_warnings must catch negative local coords: {:?}",
            diag.layout_warnings
        );
        assert!(
            diag.layout_warnings.iter().any(|w| w.contains("txt_a") && w.contains("txt_b")),
            "layout_warnings must catch overlapping text: {:?}",
            diag.layout_warnings
        );

        let mut engine = AnimationEngine::new(proj);
        let f1 = engine.render_frame(1);
        let f5 = engine.render_frame(5);
        let f10 = engine.render_frame(10);

        let right_off = (30 * 160 + 130) * 4;
        assert!(f1[right_off] < 20, "trim path at f1 should not reach x=130");
        assert!(f10[right_off] > 200, "trim path at f10 must reach x=130");

        let mut red_span = 0usize;
        for x in 40..100usize {
            let o = (78 * 160 + x) * 4;
            if f5[o] > 30 && f5[o] > f5[o + 1].saturating_mul(2) {
                red_span += 1;
            }
        }
        assert!(red_span >= 18, "shutter motion blur should widen red span beyond 16px, got {red_span}");
    }

    #[test]
    fn shotcraft_remotion_iart_full_suite() {
        // 1. Perceptual Scale: area-linear midpoint between 0.0 and 2.0 is sqrt(2) ≈ 1.414 (not 1.0)
        let a = Transform2D { sx: 0.0, sy: 0.0, ..Default::default() };
        let b = Transform2D { sx: 2.0, sy: 2.0, ..Default::default() };
        let mid = a.lerp_perceptual_scale(&b, 0.5);
        assert!((mid.sx - std::f32::consts::SQRT_2).abs() < 0.02, "perceptual scale mid={}", mid.sx);

        // 2. OKLCH color interpolation between saturated red and cyan stays vibrant (not muddy grey)
        let mid_oklch = oklch_lerp_rgba([255, 0, 80, 255], [0, 220, 255, 255], 0.5);
        let max_ch = mid_oklch[0].max(mid_oklch[1]).max(mid_oklch[2]);
        let min_ch = mid_oklch[0].min(mid_oklch[1]).min(mid_oklch[2]);
        assert!(max_ch - min_ch > 80, "OKLCH midpoint must remain vibrant, got {:?}", mid_oklch);

        // 3. Shot recipes showcase project + variable substitution + cinema transitions + OTIO/JianYing export
        let mut proj = shot_recipes::build_shot_recipes_showcase_project(320, 180, 24);
        proj.variables.insert("brand".into(), "ACME".into());
        let mut engine = AnimationEngine::new(proj);
        assert!(engine.project().title.contains("ACME"), "variables must substitute title");

        // Render 4 distinct shots + transition midpoints
        let f12 = engine.render_frame(12);   // text_as_mask
        let f45 = engine.render_frame(45);   // BlurSlide transition
        let f68 = engine.render_frame(68);   // kinetic_word_tunnel + Text on Path
        let f90 = engine.render_frame(90);   // FilmBurn transition
        let f112 = engine.render_frame(112); // axis_rescale_chart
        let f160 = engine.render_frame(160); // bento_grid_zoom
        assert_ne!(f12, f68);
        assert_ne!(f68, f112);
        assert_ne!(f112, f160);
        assert_ne!(f45, f90);

        // Export OTIO & JianYing draft JSON
        let tmp_otio = std::env::temp_dir().join("yanshi_suite_test.otio");
        let tmp_jy = std::env::temp_dir().join("yanshi_suite_jy");
        let _ = std::fs::remove_file(&tmp_otio);
        let _ = std::fs::remove_dir_all(&tmp_jy);

        export_animation(
            &mut engine,
            &tmp_otio,
            ExportOptions { format: ExportFormat::OpenTimelineIo, ..Default::default() },
        ).expect("otio export");
        let otio_txt = std::fs::read_to_string(&tmp_otio).expect("read otio");
        assert!(otio_txt.contains("Timeline.1"));

        export_animation(
            &mut engine,
            &tmp_jy,
            ExportOptions { format: ExportFormat::JianYingDraft, ..Default::default() },
        ).expect("jianying export");
        let jy_txt = std::fs::read_to_string(tmp_jy.join("draft_content.json")).expect("read jy");
        assert!(jy_txt.contains("yanshi_jianying_draft"));
        assert!(jy_txt.contains("track_text_main"));
        let _ = std::fs::remove_file(&tmp_otio);
        let _ = std::fs::remove_dir_all(&tmp_jy);

        // 4. Painterly procedural BrushStroke (Ink/Watercolor/Oil/Marker/Pencil) + Trim Paths
        let p_proj = shot_recipes::build_painterly_procedural_project(320, 180, 24);
        let mut p_eng = AnimationEngine::new(p_proj);
        let pf0 = p_eng.render_frame(0);
        let pf80 = p_eng.render_frame(80);
        assert_ne!(pf0, pf80, "painterly trim paths must paint strokes over time");
    }

    #[test]
    fn keyframe_reuse_combinators_copy_repeat_mirror_and_remap() {
        let mut tr = AnimTrack::from_keyframes(
            0.0f32,
            vec![
                Keyframe { frame: 0.0, value: 0.0, easing: Easing::Linear },
                Keyframe { frame: 6.0, value: 100.0, easing: Easing::Linear },
            ],
        );
        tr.repeat_cycle(0.0, 6.0, 2, true);
        // Ping-pong: 0->0, 6->100, 12->0, 18->100
        assert!((tr.sample(0.0) - 0.0).abs() < 0.1);
        assert!((tr.sample(6.0) - 100.0).abs() < 0.1);
        assert!((tr.sample(12.0) - 0.0).abs() < 0.1);
        assert!((tr.sample(18.0) - 100.0).abs() < 0.1);

        tr.copy_range_to(0.0, 6.0, 30.0);
        assert!((tr.sample(36.0) - 100.0).abs() < 0.1);

        tr.remap_time_range(30.0, 36.0, 12.0);
        assert!((tr.sample(36.0) - 50.0).abs() < 0.5);
        assert!((tr.sample(42.0) - 100.0).abs() < 0.1);
    }

    #[test]
    fn symbol_def_and_multi_instance_reuse_renders_independent_transforms_and_frame_override() {
        let dot_track = Track {
            id: "dot".into(),
            name: "dot".into(),
            z_index: 1,
            transform: AnimTrack::from_keyframes(
                Transform2D::default(),
                vec![
                    Keyframe {
                        frame: 0.0,
                        value: Transform2D { tx: 10.0, ty: 20.0, ..Default::default() },
                        easing: Easing::Linear,
                    },
                    Keyframe {
                        frame: 10.0,
                        value: Transform2D { tx: 50.0, ty: 20.0, ..Default::default() },
                        easing: Easing::Linear,
                    },
                ],
            ),
            content: TrackKind::StaticShapes {
                canvas_w: 64,
                canvas_h: 64,
                shapes: vec![VectorShape::Circle {
                    cx: 0.0,
                    cy: 0.0,
                    radius: 8.0,
                    fill: [240, 60, 40, 255],
                    stroke: None,
                    stroke_width: 0.0,
                }],
            },
            ..Default::default()
        };

        let proj = AnimationProject {
            title: "symbol_reuse_test".into(),
            width: 160,
            height: 96,
            fps: 24,
            total_frames: 24,
            background_rgba: [255, 255, 255, 255],
            paper_lock: PaperLockMode::None,
            paper_grain_strength: 0.0,
            camera: Camera2D::centered(160, 96),
            tracks: vec![
                Track {
                    id: "sym_dot".into(),
                    name: "sym_dot".into(),
                    z_index: 0,
                    content: TrackKind::SymbolDef {
                        canvas_w: 64,
                        canvas_h: 64,
                        duration_frames: 10,
                        tracks: vec![dot_track],
                    },
                    ..Default::default()
                },
                // Instance A: normal loop at top-left
                Track {
                    id: "inst_a".into(),
                    name: "inst_a".into(),
                    z_index: 1,
                    transform: AnimTrack::constant(Transform2D { tx: 0.0, ty: 0.0, ..Default::default() }),
                    content: TrackKind::SymbolInstance {
                        symbol_id: "sym_dot".into(),
                        time_offset: 0.0,
                        speed_scale: 1.0,
                        loop_mode: LoopMode::Loop,
                        frame_override: None,
                    },
                    ..Default::default()
                },
                // Instance B: frozen on internal frame 10 (dot at x=50) placed at x=+80
                Track {
                    id: "inst_b".into(),
                    name: "inst_b".into(),
                    z_index: 2,
                    transform: AnimTrack::constant(Transform2D { tx: 80.0, ty: 10.0, ..Default::default() }),
                    content: TrackKind::SymbolInstance {
                        symbol_id: "sym_dot".into(),
                        time_offset: 0.0,
                        speed_scale: 1.0,
                        loop_mode: LoopMode::HoldLast,
                        frame_override: Some(AnimTrack::constant(10.0)),
                    },
                    ..Default::default()
                },
            ],
            markers: Vec::new(),
            post_process: PostProcess::default(),
            post_process_keyframes: Vec::new(),
            transitions: Vec::new(),
            variables: std::collections::HashMap::new(),
        };

        let mut engine = AnimationEngine::new(proj);
        let f0 = engine.render_frame(0);
        // Instance A at frame 0 -> red dot around (10, 20)
        let pa = ((20 * 160 + 10) * 4) as usize;
        assert!(f0[pa] > 200 && f0[pa + 1] < 100, "inst_a pixel={:?}", &f0[pa..pa+4]);
        // Instance B frozen at internal frame 10 -> red dot around (80+50=130, 10+20=30)
        let pb = ((30 * 160 + 130) * 4) as usize;
        assert!(f0[pb] > 200 && f0[pb + 1] < 100, "inst_b pixel={:?}", &f0[pb..pb+4]);
    }
}
