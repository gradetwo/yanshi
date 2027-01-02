//! 帧合成器：层级元素组变换、抗锯齿矢量光栅化、矢量变形插值、2D 骨骼渲染、
//! 水墨物理合成、宣纸锁屏纹理、多平面景深模糊与洋葱皮预览。

use crate::oklch_lerp_rgba;
use crate::text_and_fx::{TextAlign, 
    apply_layer_effects_in_place, apply_light_sweep_in_place, apply_line_boil_in_place,
    apply_rim_light_in_place, apply_scene_light_wrap_in_place,
    rasterize_particles_rgba, rasterize_subtitle_rgba, rasterize_text_rgba, running_sum_blur_f32, ParticleKind,
    ParticleRenderParams, TextRenderParams, TextStaggerMode,
};

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::ink_motion::InkTrackRuntime;
use crate::media::{
    extract_video_frames_cached, load_bitmap_source, load_image_rgba, load_subtitles,
    resolve_sequence_paths, select_sequence_index, SubtitleCue,
};
use crate::atmosphere_and_gauges::{apply_turbulence_displace, rasterize_gobo_shadow, GoboShadowParams, rasterize_cable, rasterize_point_light, rasterize_procedural_gauge, rasterize_rain_glass, rasterize_smoke_flow, rasterize_water_reflection, CableParams, PointLightParams, ProceduralGaugeParams, RainGlassParams, SmokeFlowParams, WaterReflectionParams};
use crate::warp_and_vfx::{
    apply_mesh_warp, apply_perspective_quad, rasterize_volumetric_rays,
    render_custom_sprite_particles, VolumetricRaysParams,
};
use crate::keyframe::{Affine2D, Interpolate};
use crate::rig::{BoneAttachmentShape, Rig2D};
use crate::timeline::{BrushMedium, 
    AnimationProject, BlendMode, CelFrame, GradientKind, GradientStop, LoopMode, MorphKeyframe,
    OnionSkinConfig, PaperLockMode, PostProcess, RevealKind, RevealMask, SlotAsset, Track, TrackKind,
    TransitionClip, TransitionKind,
    VectorShape,
};

/// 动画运行期合成引擎（持有静态图层缓存与水墨物理状态机）。
pub struct AnimationEngine {
    project: AnimationProject,
    /// 静态图层缓存（含已预烘焙的静态图层特效）：`track_id -> (w, h, rgba8)`。
    static_cache: BTreeMap<String, (u32, u32, Vec<u8>)>,
    /// 静态图层非透明紧致包围盒：`track_id -> (x0, y0, x1, y1)`（跳过大面积空白像素）。
    static_bboxes: BTreeMap<String, (u32, u32, u32, u32)>,
    /// 已在 `static_cache` 中预烘焙过 `LayerEffects` 的轨道集合。
    prebaked_effects: BTreeSet<String>,
    /// 已在 `static_cache` 或 `sequence_prebaked` 中预烘焙过恒定景深模糊的轨道集合。
    prebaked_dof: BTreeSet<String>,
    /// 位图序列去重预烘焙缓存（`track_id -> (path -> (w, h, rgba8, bbox))`），对静态特效与恒定景深仅计算一次。
    sequence_prebaked: BTreeMap<String, HashMap<String, (u32, u32, Vec<u8>, Option<(u32, u32, u32, u32)>)>>,
    /// 水墨物理轨道运行期状态：`track_id -> InkTrackRuntime`。
    ink_runtimes: BTreeMap<String, InkTrackRuntime>,
    /// 预计算的屏幕空间宣纸底纸缓冲（`PaperLockMode::ScreenSpace` 零闪烁复用）。
    screen_paper_rgba: Option<Vec<u8>>,
    /// 预解析的位图序列与视频抽帧路径表：`track_id -> Vec<frame_path>`。
    sequence_paths: BTreeMap<String, Vec<String>>,
    /// 预解析的双语字幕时间轴：`track_id -> Vec<SubtitleCue>`。
    subtitle_cues: BTreeMap<String, Vec<SubtitleCue>>,
    /// 嵌套预合成子引擎：`track_id -> AnimationEngine`。
    precomp_engines: BTreeMap<String, AnimationEngine>,
    /// 可复用元件子引擎库：`symbol_id -> (duration_frames, AnimationEngine)`。
    symbol_engines: BTreeMap<String, (u32, AnimationEngine)>,
    /// 静态底层预合并缓存（连续的纯静态底层轨道 + 背景预烘焙为一张画布，逐帧 memcpy 零合成开销）。
    flattened_base: Option<Vec<u8>>,
    /// 已并入 `flattened_base` 的轨道 ID 集合。
    flattened_track_ids: BTreeSet<String>,
    /// 2.5D 人偶部件贴图缓存。
    puppet_tex_cache: std::sync::Mutex<HashMap<String, std::sync::Arc<crate::media::LoadedRgba>>>,
}

impl AnimationEngine {
    /// 基于 `AnimationProject` 初始化合成引擎并预烘焙静态层与宣纸底纸。
    #[must_use]
    pub fn new(mut project: AnimationProject) -> Self {
        project.apply_variables();
        let mut static_cache = BTreeMap::new();
        let mut static_bboxes = BTreeMap::new();
        let mut prebaked_effects = BTreeSet::new();
        let mut prebaked_dof = BTreeSet::new();
        let mut sequence_prebaked: BTreeMap<String, HashMap<String, (u32, u32, Vec<u8>, Option<(u32, u32, u32, u32)>)>> = BTreeMap::new();
        let dof_is_constant = project.camera.focus_depth.keyframes.is_empty()
            && project.camera.dof_strength.keyframes.is_empty()
            && project.post_process_keyframes.is_empty();
        let cam0_const = project.camera.sample(0.0);
        let pp0_const = project.post_process.clone();
        let mut ink_runtimes = BTreeMap::new();
        let mut sequence_paths = BTreeMap::new();
        let mut subtitle_cues = BTreeMap::new();
        let mut precomp_engines = BTreeMap::new();
        let mut symbol_engines = BTreeMap::new();

        for track in &project.tracks {
            match &track.content {
                TrackKind::BitmapRgba {
                    width,
                    height,
                    rgba_b64,
                    file_path,
                    ..
                } => {
                    let (mut bw, mut bh, mut buf) = if let Some(img) = load_bitmap_source(
                        file_path.as_deref(),
                        Some(rgba_b64.as_str()),
                        *width,
                        *height,
                    ) {
                        (img.width, img.height, img.pixels.clone())
                    } else {
                        let expected = (*width as usize)
                            .saturating_mul(*height as usize)
                            .saturating_mul(4);
                        (*width, *height, vec![0u8; expected])
                    };
                    if bw == 0 || bh == 0 {
                        bw = (*width).max(1);
                        bh = (*height).max(1);
                        buf.resize((bw as usize) * (bh as usize) * 4, 0);
                    }
                    if track.effects.has_static_effects() {
                        // 为紧裁切的 BitmapRgba 自动向右/向下留出投影与倒影安全区（左上角原点不变，绝不偏移角色坐标！）
                        let mut pad_r = 0u32;
                        let mut pad_b = 0u32;
                        if let Some(cs) = track.effects.cast_shadow {
                            let blur_pad = cs.blur_px.max(0.0) * 3.0 + 16.0;
                            let b_need = (bh as f32 * cs.scale_y.clamp(0.06, 0.9) + cs.offset_y.max(0.0) + blur_pad).ceil() as u32;
                            let r_need = if cs.skew_x > 0.0 {
                                (bh as f32 * cs.skew_x.clamp(0.0, 2.5) + blur_pad).ceil() as u32
                            } else {
                                blur_pad.ceil() as u32
                            };
                            pad_b = pad_b.max(b_need);
                            pad_r = pad_r.max(r_need);
                        }
                        if let Some(refl) = track.effects.reflection {
                            let b_need = (bh as f32 * refl.height_ratio.clamp(0.05, 1.0) + refl.gap_px.max(0.0) + refl.blur_px.max(0.0) * 3.0 + 16.0).ceil() as u32;
                            pad_b = pad_b.max(b_need);
                        }
                        if pad_r > 0 || pad_b > 0 {
                            let new_w = bw.saturating_add(pad_r.min(bw.max(64) * 2));
                            let new_h = bh.saturating_add(pad_b.min(bh.max(64) * 2));
                            let mut padded = vec![0u8; (new_w as usize) * (new_h as usize) * 4];
                            let src_stride = (bw as usize) * 4;
                            let dst_stride = (new_w as usize) * 4;
                            for y in 0..(bh as usize) {
                                padded[y * dst_stride..y * dst_stride + src_stride]
                                    .copy_from_slice(&buf[y * src_stride..(y + 1) * src_stride]);
                            }
                            bw = new_w;
                            bh = new_h;
                            buf = padded;
                        }
                        apply_layer_effects_in_place(&mut buf, bw, bh, &track.effects);
                        prebaked_effects.insert(track.id.clone());
                    }
                    if dof_is_constant {
                        let cam_r = cam0_const.dof_blur_radius(track.depth);
                        let pp_r = if pp0_const.dof_strength > 0.01 {
                            ((track.depth - pp0_const.dof_focus_depth).abs() * pp0_const.dof_strength).min(24.0)
                        } else {
                            0.0
                        };
                        let blur_r = cam_r.max(pp_r);
                        if blur_r >= 0.75 {
                            box_blur_rgba_in_place(&mut buf, bw, bh, blur_r.round() as usize);
                        }
                        prebaked_dof.insert(track.id.clone());
                    }
                    if let Some(bb) = compute_alpha_bbox(&buf, bw, bh) {
                        static_bboxes.insert(track.id.clone(), bb);
                    }
                    static_cache.insert(track.id.clone(), (bw, bh, buf));
                }
                TrackKind::BitmapSequence {
                    canvas_w,
                    canvas_h,
                    frames_dir,
                    frame_paths,
                    ..
                } => {
                    let resolved = resolve_sequence_paths(frames_dir.as_deref(), frame_paths);
                    let can_prebake_seq = track.wind_warp.is_none()
                        && track.effects.light_sweep.is_none()
                        && track.effects.boil_px < 0.1
                        && track.effects.mesh_warp.is_none()
                        && track.effects.turbulence_amp.abs() < 0.05
                        && track.effects.perspective.is_none()
                        && track.effects.rim_light.map_or(true, |r| !r.follow_point_light);
                    if can_prebake_seq && !resolved.is_empty() {
                        let mut unique_paths: Vec<String> = Vec::new();
                        let mut seen = BTreeSet::new();
                        for p in &resolved {
                            if seen.insert(p.clone()) {
                                unique_paths.push(p.clone());
                            }
                        }
                        // Only prebake sequences with reasonable unique frame count (<= 128 unique cels)
                        if unique_paths.len() <= 128 {
                            let cw = *canvas_w;
                            let ch = *canvas_h;
                            let fx = track.effects.clone();
                            let rim_opt = fx.rim_light;
                            let blur_r = if dof_is_constant {
                                let cam_r = cam0_const.dof_blur_radius(track.depth);
                                let pp_r = if pp0_const.dof_strength > 0.01 {
                                    ((track.depth - pp0_const.dof_focus_depth).abs() * pp0_const.dof_strength).min(24.0)
                                } else {
                                    0.0
                                };
                                cam_r.max(pp_r)
                            } else {
                                0.0
                            };
                            let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).min(unique_paths.len()).max(1);
                            let chunk_sz = unique_paths.len().div_ceil(threads);
                            let mut baked_list: Vec<(String, (u32, u32, Vec<u8>, Option<(u32, u32, u32, u32)>))> = Vec::with_capacity(unique_paths.len());
                            std::thread::scope(|scope| {
                                let mut handles = Vec::new();
                                for ch_paths in unique_paths.chunks(chunk_sz) {
                                    let fx_ref = &fx;
                                    handles.push(scope.spawn(move || {
                                        let mut local = Vec::with_capacity(ch_paths.len());
                                        for p in ch_paths {
                                            if let Ok(img) = load_image_rgba(p) {
                                                let mut buf = vec![0u8; (cw as usize) * (ch as usize) * 4];
                                                blit_fit_rgba(&mut buf, cw, ch, &img.pixels, img.width, img.height);
                                                if fx_ref.has_static_effects() {
                                                    apply_layer_effects_in_place(&mut buf, cw, ch, fx_ref);
                                                }
                                                if let Some(rim) = rim_opt {
                                                    apply_rim_light_in_place(&mut buf, cw, ch, rim, None);
                                                }
                                                if blur_r >= 0.75 {
                                                    box_blur_rgba_in_place(&mut buf, cw, ch, blur_r.round() as usize);
                                                }
                                                let bb = compute_alpha_bbox(&buf, cw, ch);
                                                local.push((p.clone(), (cw, ch, buf, bb)));
                                            }
                                        }
                                        local
                                    }));
                                }
                                for h in handles {
                                    if let Ok(list) = h.join() {
                                        baked_list.extend(list);
                                    }
                                }
                            });
                            let mut map = HashMap::with_capacity(baked_list.len());
                            for (k, v) in baked_list {
                                map.insert(k, v);
                            }
                            if !map.is_empty() {
                                sequence_prebaked.insert(track.id.clone(), map);
                                prebaked_effects.insert(track.id.clone());
                                if dof_is_constant {
                                    prebaked_dof.insert(track.id.clone());
                                }
                            }
                        }
                    }
                    sequence_paths.insert(track.id.clone(), resolved);
                }
                TrackKind::VideoClip {
                    path,
                    trim_in_sec,
                    source_fps,
                    ..
                } => {
                    let target_fps = source_fps.unwrap_or(project.fps).max(1);
                    let max_f = project.total_frames.max(240).min(3600);
                    if let Ok(frames) = extract_video_frames_cached(path, target_fps, *trim_in_sec, max_f) {
                        sequence_paths.insert(track.id.clone(), frames);
                    }
                }
                TrackKind::Subtitle {
                    srt_path,
                    srt_content,
                    ..
                } => {
                    let cues = load_subtitles(srt_path.as_deref(), srt_content.as_deref());
                    subtitle_cues.insert(track.id.clone(), cues);
                }
                TrackKind::Precomp { project: sub_proj, .. } => {
                    precomp_engines.insert(track.id.clone(), AnimationEngine::new((**sub_proj).clone()));
                }
                TrackKind::SymbolDef {
                    canvas_w,
                    canvas_h,
                    duration_frames,
                    tracks: sym_tracks,
                } => {
                    let sym_proj = AnimationProject {
                        title: format!("symbol:{}", track.id),
                        width: (*canvas_w).max(1),
                        height: (*canvas_h).max(1),
                        fps: project.fps,
                        total_frames: (*duration_frames).max(1),
                        background_rgba: [0, 0, 0, 0],
                        paper_lock: PaperLockMode::None,
                        paper_grain_strength: 0.0,
                        camera: crate::camera::Camera2D::centered((*canvas_w).max(1), (*canvas_h).max(1)),
                        tracks: sym_tracks.clone(),
                        markers: Vec::new(),
                        post_process: crate::timeline::PostProcess::default(),
                        post_process_keyframes: Vec::new(),
                        transitions: Vec::new(),
                        variables: project.variables.clone(),
                    };
                    symbol_engines.insert(
                        track.id.clone(),
                        ((*duration_frames).max(1), AnimationEngine::new(sym_proj)),
                    );
                }
                TrackKind::StaticShapes {
                    canvas_w,
                    canvas_h,
                    shapes,
                } if !track.effects.has_trim_path() => {
                    let mut buf = vec![0u8; (*canvas_w as usize) * (*canvas_h as usize) * 4];
                    for shape in shapes {
                        rasterize_shape(&mut buf, *canvas_w, *canvas_h, shape);
                    }
                    if track.effects.has_static_effects() {
                        apply_layer_effects_in_place(&mut buf, *canvas_w, *canvas_h, &track.effects);
                        prebaked_effects.insert(track.id.clone());
                    }
                    if let Some(bb) = compute_alpha_bbox(&buf, *canvas_w, *canvas_h) {
                        static_bboxes.insert(track.id.clone(), bb);
                    }
                    static_cache.insert(track.id.clone(), (*canvas_w, *canvas_h, buf));
                }
                TrackKind::Text {
                    canvas_w,
                    canvas_h,
                    text,
                    x,
                    y,
                    font_size,
                    font_family,
                    font_path,
                    color,
                    stroke_color,
                    stroke_width,
                    align,
                    vertical,
                    letter_spacing,
                    line_height,
                    typewriter: false,
                    typewriter_start_frame,
                    typewriter_chars_per_sec,
                    max_width,
                    stagger_mode: TextStaggerMode::None,
                    stagger_start_frame,
                    stagger_delay_frames,
                    path_points,
                    fill_gradient,
                    gradient_angle_deg,
                    outer_stroke_color,
                    outer_stroke_width,
                    skew_x_deg,
                } => {
                    // 非打字机静态文字：启动时一次性预烘焙字形 + 图层特效，避免每帧重复光栅化与高斯模糊
                    let mut buf = vec![0u8; (*canvas_w as usize) * (*canvas_h as usize) * 4];
                    rasterize_text_rgba(
                        &mut buf,
                        *canvas_w,
                        *canvas_h,
                        &TextRenderParams {
                            text,
                            x: *x,
                            y: *y,
                            font_size: *font_size,
                            font_family: font_family.as_deref(),
                            font_path: font_path.as_deref(),
                            color: *color,
                            stroke_color: *stroke_color,
                            stroke_width: *stroke_width,
                            fill_gradient: fill_gradient.as_deref(),
                            gradient_angle_deg: *gradient_angle_deg,
                            outer_stroke_color: *outer_stroke_color,
                            outer_stroke_width: *outer_stroke_width,
                            skew_x_deg: *skew_x_deg,
                            align: *align,
                            vertical: *vertical,
                            letter_spacing: *letter_spacing,
                            line_height: *line_height,
                            typewriter: false,
                            typewriter_start_frame: *typewriter_start_frame,
                            typewriter_chars_per_sec: *typewriter_chars_per_sec,
                            max_width: *max_width,
                            stagger_mode: TextStaggerMode::None,
                            stagger_start_frame: *stagger_start_frame,
                            stagger_delay_frames: *stagger_delay_frames,
                            path_points: path_points.as_deref(),
                            frame: 0.0,
                            fps: project.fps,
                        },
                    );
                    if track.effects.has_static_effects() {
                        apply_layer_effects_in_place(&mut buf, *canvas_w, *canvas_h, &track.effects);
                        prebaked_effects.insert(track.id.clone());
                    }
                    if let Some(bb) = compute_alpha_bbox(&buf, *canvas_w, *canvas_h) {
                        static_bboxes.insert(track.id.clone(), bb);
                    }
                    static_cache.insert(track.id.clone(), (*canvas_w, *canvas_h, buf));
                }
                TrackKind::InkPhysics {
                    canvas_w,
                    canvas_h,
                    seed,
                    paper_kind,
                    live_wet_bloom,
                    bloom_substeps_per_frame,
                    advection_px_per_frame,
                    strokes,
                } => {
                    let rt = InkTrackRuntime::new(
                        *canvas_w,
                        *canvas_h,
                        *seed,
                        paper_kind,
                        *live_wet_bloom,
                        *bloom_substeps_per_frame,
                        *advection_px_per_frame,
                        strokes.clone(),
                    );
                    ink_runtimes.insert(track.id.clone(), rt);
                }
                TrackKind::Gradient {
                    canvas_w,
                    canvas_h,
                    gradient_kind,
                    angle_deg,
                    center_x,
                    center_y,
                    radius,
                    stops,
                } => {
                    let mut buf = vec![0u8; (*canvas_w as usize) * (*canvas_h as usize) * 4];
                    rasterize_gradient_rgba(
                        &mut buf,
                        *canvas_w,
                        *canvas_h,
                        *gradient_kind,
                        *angle_deg,
                        *center_x,
                        *center_y,
                        *radius,
                        stops,
                    );
                    if track.effects.has_static_effects() {
                        apply_layer_effects_in_place(&mut buf, *canvas_w, *canvas_h, &track.effects);
                        prebaked_effects.insert(track.id.clone());
                    }
                    if let Some(bb) = compute_alpha_bbox(&buf, *canvas_w, *canvas_h) {
                        static_bboxes.insert(track.id.clone(), bb);
                    }
                    static_cache.insert(track.id.clone(), (*canvas_w, *canvas_h, buf));
                }
                TrackKind::Group
                | TrackKind::CelSequence { .. }
                | TrackKind::VectorMorph { .. }
                | TrackKind::Rigged { .. }
            | TrackKind::SymbolInstance { .. }
                | TrackKind::Text { .. }
                | TrackKind::StaticShapes { .. }
                | TrackKind::Particles { .. }
                | TrackKind::SlotSwitch { .. }
                | TrackKind::PointLight { .. }
                | TrackKind::SmokeFlow { .. }
                | TrackKind::ProceduralGauge { .. }
                | TrackKind::Cable { .. }
                | TrackKind::Puppet25D { .. }
                | TrackKind::Npr3DClip { .. }
                | TrackKind::ImpactFrame { .. }
                | TrackKind::CelFx { .. }
                | TrackKind::GoboShadow { .. }
                | TrackKind::VolumetricRays { .. }
                | TrackKind::RainGlass { .. }
                | TrackKind::WaterReflection { .. } => {}
            }
        }

        let screen_paper_rgba = if project.paper_lock == PaperLockMode::ScreenSpace {
            Some(generate_xuan_paper_rgba(
                project.width,
                project.height,
                project.background_rgba,
                project.paper_grain_strength,
                0.0,
                0.0,
            ))
        } else {
            None
        };

        let mut engine = Self {
            project,
            static_cache,
            static_bboxes,
            prebaked_effects,
            prebaked_dof,
            sequence_prebaked,
            ink_runtimes,
            screen_paper_rgba,
            sequence_paths,
            subtitle_cues,
            precomp_engines,
            symbol_engines,
            flattened_base: None,
            flattened_track_ids: BTreeSet::new(),
            puppet_tex_cache: std::sync::Mutex::new(HashMap::new()),
        };
        engine.try_bake_static_bottom_layers();
        engine
    }

    /// 静态底层预合并优化：在摄影机静止、无世界空间底纸、无全局抖动时，
    /// 将 z 序最底部连续的纯静态轨道与背景一次性预合成到 `flattened_base`，每帧只需一次 `memcpy`。
    fn try_bake_static_bottom_layers(&mut self) {
        if self.project.paper_lock == PaperLockMode::WorldSpace {
            return;
        }
        let cam_def = &self.project.camera;
        let cam_static = cam_def.x.keyframes.len() <= 1
            && cam_def.y.keyframes.len() <= 1
            && cam_def.zoom.keyframes.len() <= 1
            && cam_def.rotation_deg.keyframes.len() <= 1
            && cam_def.focus_depth.keyframes.len() <= 1
            && cam_def.dof_strength.keyframes.len() <= 1;
        if !cam_static {
            return;
        }
        if self.project.post_process.shake_amplitude > 0.01
            || self
                .project
                .post_process_keyframes
                .iter()
                .any(|k| k.value.shake_amplitude > 0.01)
        {
            return;
        }

        let w = self.project.width;
        let h = self.project.height;
        if w == 0 || h == 0 {
            return;
        }
        let total = self.project.total_frames.max(1);
        let cam = cam_def.sample(0.0);
        let fps = self.project.fps.max(1) as f32;

        let track_map: BTreeMap<&str, &Track> = self
            .project
            .tracks
            .iter()
            .map(|t| (t.id.as_str(), t))
            .collect();

        let is_track_static_eligible = |t: &Track| -> bool {
            if !t.visible {
                return false;
            }
            if !self.static_cache.contains_key(&t.id) {
                return false;
            }
            if t.in_frame.unwrap_or(0) > 0 {
                return false;
            }
            if let Some(out_f) = t.out_frame {
                if out_f + 1 < total {
                    return false;
                }
            }
            if t.reveal_mask.is_some()
                || t.matte_track_id.is_some()
                || t.motion_path.is_some()
                || t.oscillate.is_some()
            {
                return false;
            }
            if t.effects.light_sweep.is_some()
                || t.effects.boil_px >= 0.1
                || t.effects.mesh_warp.is_some()
                || t.effects.turbulence_amp.abs() >= 0.05
                || t.effects.perspective.is_some()
                || t.effects.motion_blur_shutter >= 0.01
                || t.effects.rim_light.map_or(false, |r| r.follow_point_light)
            {
                return false;
            }
            let has_pp_dof = self.project.post_process.dof_strength > 0.01
                || self.project.post_process_keyframes.iter().any(|k| k.value.dof_strength > 0.01);
            if cam.dof_blur_radius(t.depth) >= 0.75 || (has_pp_dof && t.depth.abs() > 0.01) {
                return false;
            }
            // 检查自身及所有祖先的变换/不透明度/可见性/晃动是否全程静止
            let mut cur: Option<&Track> = Some(t);
            let mut depth_guard = 0usize;
            while let Some(node) = cur {
                if depth_guard > 16 {
                    return false;
                }
                depth_guard += 1;
                if !node.visible
                    || node.motion_path.is_some()
                    || node.oscillate.is_some()
                    || node.in_frame.unwrap_or(0) > 0
                    || node.out_frame.map_or(false, |o| o + 1 < total)
                    || node.transform.keyframes.len() > 1
                {
                    return false;
                }
                cur = node
                    .parent_id
                    .as_deref()
                    .and_then(|pid| track_map.get(pid).copied());
            }
            true
        };

        let mut order: Vec<usize> = (0..self.project.tracks.len()).collect();
        order.sort_by_key(|&idx| (self.project.tracks[idx].z_index, idx));

        let mut eligible_indices = Vec::new();
        for idx in order {
            let track = &self.project.tracks[idx];
            if matches!(track.content, TrackKind::Group | TrackKind::SymbolDef { .. }) {
                continue;
            }
            if is_track_static_eligible(track) {
                eligible_indices.push(idx);
            } else {
                // 保持严格 z 序：遇到第一个动态轨道即停止向后合并
                break;
            }
        }
        if eligible_indices.is_empty() {
            return;
        }

        let mut base = match self.project.paper_lock {
            PaperLockMode::ScreenSpace => self
                .screen_paper_rgba
                .clone()
                .unwrap_or_else(|| fill_solid_rgba(w, h, self.project.background_rgba)),
            PaperLockMode::None => fill_solid_rgba(w, h, self.project.background_rgba),
            PaperLockMode::WorldSpace => return,
        };

        let mut world_eval: BTreeMap<String, (Affine2D, f32, bool)> = BTreeMap::new();
        for track in &self.project.tracks {
            eval_track_hierarchy(track.id.as_str(), 0.0, fps, &track_map, &mut world_eval, 0);
        }

        let mut baked_ids = BTreeSet::new();
        for idx in eligible_indices {
            let track = &self.project.tracks[idx];
            let Some(&(world_affine, eff_opacity, eff_visible)) = world_eval.get(&track.id) else {
                continue;
            };
            if !eff_visible || eff_opacity <= 0.002 {
                baked_ids.insert(track.id.clone());
                continue;
            }
            let Some((cw, ch, buf)) = self.static_cache.get(&track.id) else {
                continue;
            };
            let bb = self.static_bboxes.get(&track.id).copied();
            if bb.is_none() {
                baked_ids.insert(track.id.clone());
                continue;
            }
            let cam_affine = if track.screen_space { Affine2D::identity() } else { cam.world_to_screen(w, h, track.parallax_factor) };
            let final_affine = cam_affine.then_after(world_affine);
            composite_affine_layer(
                &mut base,
                w,
                h,
                buf,
                *cw,
                *ch,
                bb,
                final_affine,
                eff_opacity,
                track.blend_mode,
            );
            baked_ids.insert(track.id.clone());
        }

        if !baked_ids.is_empty() {
            self.flattened_base = Some(base);
            self.flattened_track_ids = baked_ids;
        }
    }

    #[must_use]
    pub fn project(&self) -> &AnimationProject {
        &self.project
    }

    /// 工程是否包含有状态水墨物理轨道（无水墨物理时可完全只读并行渲染多帧）。
    #[must_use]
    pub fn has_ink_physics(&self) -> bool {
        !self.ink_runtimes.is_empty()
    }

    /// 渲染第 `frame` 帧的 RGBA8 画面（长度 = `width * height * 4`）。
    pub fn render_frame(&mut self, frame: u32) -> Vec<u8> {
        self.render_frame_at(frame as f32)
    }

    /// 渲染带子帧运动模糊的第 `frame` 帧（`samples` 建议 3..=6，`shutter_angle_deg` 电影标准为 180°）。
    /// 不含水墨物理状态时自动走多核并行子帧渲染快路径。
    pub fn render_frame_motion_blur(
        &mut self,
        frame: u32,
        samples: u32,
        shutter_angle_deg: f32,
    ) -> Vec<u8> {
        if !self.has_ink_physics() {
            return self.render_frame_motion_blur_readonly(frame, samples, shutter_angle_deg);
        }
        let n = samples.clamp(1, 8);
        if n <= 1 || shutter_angle_deg <= 1.0 {
            return self.render_frame(frame);
        }
        let shutter = shutter_angle_deg.clamp(1.0, 360.0) / 360.0;
        let half = shutter * 0.5;
        let len = (self.project.width as usize) * (self.project.height as usize) * 4;
        let mut acc = vec![0u32; len];
        for s in 0..n {
            let u = s as f32 / (n - 1) as f32;
            let t = (frame as f32 - half + u * shutter).max(0.0);
            let sub = self.render_frame_at(t);
            for (dst, &src) in acc.iter_mut().zip(sub.iter()) {
                *dst += src as u32;
            }
        }
        let half_n = n / 2;
        acc.into_iter()
            .map(|v| ((v + half_n) / n).min(255) as u8)
            .collect()
    }

    /// 只读多核并行版运动模糊渲染（`std::thread::scope` 并发渲染所有子帧并整数归约）。
    #[must_use]
    pub fn render_frame_motion_blur_readonly(
        &self,
        frame: u32,
        samples: u32,
        shutter_angle_deg: f32,
    ) -> Vec<u8> {
        let n = samples.clamp(1, 8);
        if n <= 1 || shutter_angle_deg <= 1.0 {
            return self.render_frame_at_readonly(frame as f32);
        }
        let shutter = shutter_angle_deg.clamp(1.0, 360.0) / 360.0;
        let half = shutter * 0.5;
        let len = (self.project.width as usize) * (self.project.height as usize) * 4;
        let subframes: Vec<Vec<u8>> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..n)
                .map(|s| {
                    let u = s as f32 / (n - 1) as f32;
                    let t = (frame as f32 - half + u * shutter).max(0.0);
                    scope.spawn(move || self.render_frame_at_readonly(t))
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_else(|_| vec![0u8; len]))
                .collect()
        });
        let mut out = vec![0u8; len];
        let half_n = n / 2;
        for i in 0..len {
            let mut sum = 0u32;
            for sub in &subframes {
                sum += sub[i] as u32;
            }
            out[i] = ((sum + half_n) / n).min(255) as u8;
        }
        out
    }

    /// 在任意连续浮点时刻 `frame_f` 以只读方式渲染 RGBA8 画面（可安全跨线程并行调用；不含 `InkPhysics` 推进）。
    #[must_use]
    pub fn render_frame_at_readonly(&self, frame_f: f32) -> Vec<u8> {
        let mut buf = Vec::new();
        self.render_frame_at_impl_into(frame_f, None, &mut buf);
        buf
    }

    /// 零 `mmap` 复用调用方 `out` 缓冲渲染单帧 RGBA8（消除高频 3.7MB `mmap`/`munmap` 与缺页中断）。
    pub fn render_frame_at_readonly_into(&self, frame_f: f32, out: &mut Vec<u8>) {
        self.render_frame_at_impl_into(frame_f, None, out);
    }

    /// 在任意连续浮点时刻 `frame_f` 渲染 RGBA8 画面（支持子帧运动模糊采样与多水墨轨道并行物理推进）。
    pub fn render_frame_at(&mut self, frame_f: f32) -> Vec<u8> {
        // 拆借 ink_runtimes，并在存在多条独立水墨物理轨道时跨核并行推进到目标帧，
        // 随后在核心合成循环中 O(1) 复用已推进的透明墨迹缓冲。
        let mut runtimes = std::mem::take(&mut self.ink_runtimes);
        if runtimes.len() > 1 {
            let target_frame = frame_f.max(0.0).round() as u32;
            std::thread::scope(|scope| {
                for rt in runtimes.values_mut() {
                    scope.spawn(move || {
                        let _ = rt.advance_to_frame(target_frame);
                    });
                }
            });
        }
        let out = self.render_frame_at_impl(frame_f, Some(&mut runtimes));
        self.ink_runtimes = runtimes;
        out
    }

    fn render_frame_at_impl(
        &self,
        frame_f: f32,
        ink_runtimes: Option<&mut BTreeMap<String, InkTrackRuntime>>,
    ) -> Vec<u8> {
        let mut buf = Vec::new();
        self.render_frame_at_impl_into(frame_f, ink_runtimes, &mut buf);
        buf
    }

    fn render_frame_at_impl_into(
        &self,
        frame_f: f32,
        mut ink_runtimes: Option<&mut BTreeMap<String, InkTrackRuntime>>,
        mut out: &mut Vec<u8>,
    ) {
        let frame = frame_f.max(0.0).round() as u32;
        let w = self.project.width;
        let h = self.project.height;
        let fps = self.project.fps.max(1) as f32;
        let mut cam = self.project.camera.sample(frame_f);
        let track_map_for_follow: Option<BTreeMap<&str, &Track>> = self.project.camera.follow.as_ref().map(|_| {
            self.project
                .tracks
                .iter()
                .map(|t| (t.id.as_str(), t))
                .collect()
        });
        if let (Some(follow_cfg), Some(tmap)) = (self.project.camera.follow.as_ref(), track_map_for_follow.as_ref()) {
            if tmap.contains_key(follow_cfg.target_track_id.as_str()) {
                let damp = follow_cfg.damping.clamp(0.0, 0.95);
                let (fx, fy) = if damp <= 0.01 {
                    let mut tmp_cache = BTreeMap::new();
                    let (aff, _, _) = eval_track_hierarchy(
                        follow_cfg.target_track_id.as_str(),
                        frame_f,
                        fps,
                        tmap,
                        &mut tmp_cache,
                        0,
                    );
                    (aff.tx, aff.ty)
                } else {
                    // 确定性指数滑动平均（向过去回溯最多 16 帧），无状态且并行安全
                    let mut sum_x = 0.0_f32;
                    let mut sum_y = 0.0_f32;
                    let mut w_sum = 0.0_f32;
                    let mut w_cur = 1.0_f32;
                    for k in 0..16u32 {
                        let sf = (frame_f - k as f32).max(0.0);
                        let mut tmp_cache = BTreeMap::new();
                        let (aff, _, _) = eval_track_hierarchy(
                            follow_cfg.target_track_id.as_str(),
                            sf,
                            fps,
                            tmap,
                            &mut tmp_cache,
                            0,
                        );
                        sum_x += aff.tx * w_cur;
                        sum_y += aff.ty * w_cur;
                        w_sum += w_cur;
                        w_cur *= damp;
                        if sf <= 0.0 || w_cur < 1e-3 {
                            break;
                        }
                    }
                    if w_sum > 1e-6 { (sum_x / w_sum, sum_y / w_sum) } else { (cam.x, cam.y) }
                };
                cam.apply_follow_target(fx, fy, follow_cfg);
            }
        }
        let active_pp = self
            .project
            .post_process
            .sample_at(&self.project.post_process_keyframes, frame_f);
        if active_pp.shake_amplitude > 0.01 {
            let (sx, sy) = sample_camera_shake(frame_f / fps, &active_pp);
            cam.x += sx;
            cam.y += sy;
        }

        // 1. 初始化底纸 / 背景（复用调用方 `out` 缓冲，零 `mmap`/缺页开销）
        let need_bytes = (w as usize) * (h as usize) * 4;
        if let Some(base) = &self.flattened_base {
            if out.len() != base.len() {
                out.resize(base.len(), 0);
            }
            out.copy_from_slice(base);
        } else {
            match self.project.paper_lock {
                PaperLockMode::ScreenSpace => {
                    if let Some(paper) = &self.screen_paper_rgba {
                        if out.len() != paper.len() {
                            out.resize(paper.len(), 0);
                        }
                        out.copy_from_slice(paper);
                    } else {
                        if out.len() != need_bytes {
                            out.resize(need_bytes, 0);
                        }
                        let bg = self.project.background_rgba;
                        for px in out.chunks_exact_mut(4) {
                            px.copy_from_slice(&bg);
                        }
                    }
                }
                PaperLockMode::WorldSpace => {
                    let generated = generate_xuan_paper_rgba(
                        w,
                        h,
                        self.project.background_rgba,
                        self.project.paper_grain_strength,
                        cam.x - w as f32 * 0.5,
                        cam.y - h as f32 * 0.5,
                    );
                    if out.len() != generated.len() {
                        out.resize(generated.len(), 0);
                    }
                    out.copy_from_slice(&generated);
                }
                PaperLockMode::None => {
                    if out.len() != need_bytes {
                        out.resize(need_bytes, 0);
                    }
                    let bg = self.project.background_rgba;
                    for px in out.chunks_exact_mut(4) {
                        px.copy_from_slice(&bg);
                    }
                }
            }
        }

        // 2. 递归求值所有轨道与元素组的层级世界变换、不透明度与可见性
        let track_map: BTreeMap<&str, &Track> = self
            .project
            .tracks
            .iter()
            .map(|t| (t.id.as_str(), t))
            .collect();
        let mut world_eval: BTreeMap<String, (Affine2D, f32, bool)> = BTreeMap::new();
        let mut deferred_subtitles = Vec::new();
        let mut scratch_buf: Vec<u8> = Vec::new();
        let mut scratch_dirty: Option<(u32, u32, u32, u32)> = None;
        for track in &self.project.tracks {
            eval_track_hierarchy(
                track.id.as_str(),
                frame_f,
                fps,
                &track_map,
                &mut world_eval,
                0,
            );
        }

        // 2.5 定位当前帧最亮的有效 PointLight 世界坐标，供 RimLight::follow_point_light 实时追踪
        let mut primary_light_world: Option<(f32, f32, f32)> = None;
        for track in &self.project.tracks {
            if let TrackKind::PointLight {
                x,
                y,
                intensity,
                intensity_keyframes,
                ..
            } = &track.content
            {
                if let Some(&(pl_affine, pl_op, pl_vis)) = world_eval.get(&track.id) {
                    if pl_vis && pl_op > 0.01 {
                        let qf = track.exposure.quantize_frame(frame) as f32;
                        let eff_i = intensity_keyframes
                            .as_ref()
                            .map(|tr| tr.sample(qf))
                            .unwrap_or(*intensity)
                            * pl_op;
                        if eff_i > 0.01
                            && primary_light_world.map_or(true, |(_, _, best)| eff_i > best)
                        {
                            let (wx, wy) = pl_affine.transform_point(*x, *y);
                            primary_light_world = Some((wx, wy, eff_i));
                        }
                    }
                }
            }
        }

        // 3. 按 z_index 升序合成可见的非 Group 轨道
        let mut order: Vec<usize> = (0..self.project.tracks.len()).collect();
        order.sort_by_key(|&idx| (self.project.tracks[idx].z_index, idx));

        for idx in order {
            let track = &self.project.tracks[idx];
            if matches!(track.content, TrackKind::Group | TrackKind::SymbolDef { .. })
                || self.flattened_track_ids.contains(&track.id)
            {
                continue;
            }
            let Some(&(world_affine, eff_opacity, eff_visible)) = world_eval.get(&track.id) else {
                continue;
            };
            if !eff_visible || eff_opacity <= 0.002 {
                continue;
            }

            let q_frame_f = track.effective_frame(frame_f);
            let q_frame = q_frame_f.max(0.0).round() as u32;
            let cam_affine = if track.screen_space { Affine2D::identity() } else { cam.world_to_screen(w, h, track.parallax_factor) };

            // 屏幕空间直绘快路径：PointLight 无额外层特效/变形/遮罩/景深时直接按世界变换后屏幕中心光栅化，
            // 彻底消除局部画布边缘硬裁切，并跳过一次全图双线性仿射采样！
            if let TrackKind::PointLight {
                x,
                y,
                radius,
                color,
                intensity,
                intensity_keyframes,
                flicker_hz,
                flicker_amp,
                falloff_power,
                seed,
                ..
            } = &track.content
            {
                let blur_r = cam.dof_blur_radius(track.depth);
                let direct_ok = !track.effects.has_static_effects()
                    && track.effects.light_sweep.is_none()
                    && track.effects.boil_px < 0.1
                    && track.effects.mesh_warp.is_none()
                    && track.effects.turbulence_amp.abs() < 0.05
                    && track.effects.perspective.is_none()
                    && track.effects.motion_blur_shutter < 0.01
                    && track.effects.rim_light.is_none()
                    && track.reveal_mask.is_none()
                    && track.matte_track_id.is_none()
                    && blur_r < 0.75;
                if direct_ok {
                    let final_affine = cam_affine.then_after(world_affine);
                    let (sx, sy) = final_affine.transform_point(*x, *y);
                    let scale_avg = ((final_affine.a.hypot(final_affine.c)
                        + final_affine.b.hypot(final_affine.d))
                        * 0.5)
                        .max(0.05);
                    let sr = (*radius * scale_avg).max(2.0);
                    prepare_scratch_buf(&mut scratch_buf, &mut scratch_dirty, w, h);
                    let eff_intensity = intensity_keyframes
                        .as_ref()
                        .map(|tr| tr.sample(q_frame_f))
                        .unwrap_or(*intensity);
                    rasterize_point_light(
                        &mut scratch_buf,
                        w,
                        h,
                        &PointLightParams {
                            x: sx,
                            y: sy,
                            radius: sr,
                            color: *color,
                            intensity: eff_intensity,
                            flicker_hz: *flicker_hz,
                            flicker_amp: *flicker_amp,
                            falloff_power: *falloff_power,
                            seed: *seed,
                        },
                        q_frame_f,
                        self.project.fps,
                    );
                    let max_r = (sr * (1.06 + flicker_amp.abs() * 0.12)).max(4.0) + 2.0;
                    let bx0 = (sx - max_r).floor().max(0.0).min(w as f32) as u32;
                    let by0 = (sy - max_r).floor().max(0.0).min(h as f32) as u32;
                    let bx1 = (sx + max_r).ceil().max(0.0).min(w as f32) as u32;
                    let by1 = (sy + max_r).ceil().max(0.0).min(h as f32) as u32;
                    let bbox = if bx0 < bx1 && by0 < by1 {
                        Some((bx0, by0, bx1, by1))
                    } else {
                        None
                    };
                    scratch_dirty = bbox;
                    if bbox.is_some() {
                        composite_affine_layer(
                            &mut out,
                            w,
                            h,
                            &scratch_buf,
                            w,
                            h,
                            bbox,
                            Affine2D::identity(),
                            eff_opacity,
                            track.blend_mode,
                        );
                    }
                    continue;
                }
            }

            let (src_w, src_h, mut layer_buf, extra_offset, cached_bbox) = match &track.content {
                TrackKind::Group | TrackKind::SymbolDef { .. } => continue,
                TrackKind::StaticShapes {
                    canvas_w,
                    canvas_h,
                    shapes,
                } if track.effects.has_trim_path() => {
                    let progress = track.effects.eval_trim_progress(q_frame_f);
                    if progress <= 0.0005 {
                        continue;
                    }
                    prepare_scratch_buf(&mut scratch_buf, &mut scratch_dirty, *canvas_w, *canvas_h);
                    for shape in shapes {
                        if let Some(trimmed) = trim_vector_shape(shape, progress) {
                            rasterize_shape(&mut scratch_buf, *canvas_w, *canvas_h, &trimmed);
                        }
                    }
                    scratch_dirty = None;
                    (*canvas_w, *canvas_h, Cow::Borrowed(scratch_buf.as_slice()), (0.0f32, 0.0f32), None)
                }
                TrackKind::BitmapRgba { .. }
                | TrackKind::StaticShapes { .. }
                | TrackKind::Gradient { .. } => {
                    let Some((cw, ch, buf)) = self.static_cache.get(&track.id) else {
                        continue;
                    };
                    let bb = self.static_bboxes.get(&track.id).copied();
                    if bb.is_none() {
                        continue;
                    }
                    if let Some(warp) = track.wind_warp {
                        let t_sec = q_frame as f32 / self.project.fps.max(1) as f32;
                        let warped = apply_wind_warp(buf, *cw, *ch, &warp, t_sec);
                        (*cw, *ch, Cow::Owned(warped), (0.0f32, 0.0f32), None)
                    } else {
                        (*cw, *ch, Cow::Borrowed(buf.as_slice()), (0.0f32, 0.0f32), bb)
                    }
                }
                TrackKind::Text {
                    typewriter: false,
                    stagger_mode: TextStaggerMode::None,
                    ..
                } => {
                    let Some((cw, ch, buf)) = self.static_cache.get(&track.id) else {
                        continue;
                    };
                    let bb = self.static_bboxes.get(&track.id).copied();
                    if bb.is_none() {
                        continue;
                    }
                    (*cw, *ch, Cow::Borrowed(buf.as_slice()), (0.0f32, 0.0f32), bb)
                }
                TrackKind::CelSequence {
                    canvas_w,
                    canvas_h,
                    loop_mode,
                    cels,
                } => {
                    prepare_scratch_buf(&mut scratch_buf, &mut scratch_dirty, *canvas_w, *canvas_h);
                    if let Some(cel) = select_cel(cels, q_frame, *loop_mode) {
                        for shape in &cel.shapes {
                            rasterize_shape(&mut scratch_buf, *canvas_w, *canvas_h, shape);
                        }
                    }
                    scratch_dirty = None;
                    (*canvas_w, *canvas_h, Cow::Borrowed(scratch_buf.as_slice()), (0.0, 0.0), None)
                }
                TrackKind::VectorMorph {
                    canvas_w,
                    canvas_h,
                    closed,
                    keyframes,
                } => {
                    prepare_scratch_buf(&mut scratch_buf, &mut scratch_dirty, *canvas_w, *canvas_h);
                    if let Some((pts, fill, stroke, sw)) = sample_morph(keyframes, q_frame_f, *closed) {
                        if *closed {
                            rasterize_polygon(
                                &mut scratch_buf, *canvas_w, *canvas_h, &pts, fill, stroke, sw,
                            );
                        } else {
                            let col = stroke.unwrap_or(fill);
                            rasterize_polyline(
                                &mut scratch_buf,
                                *canvas_w,
                                *canvas_h,
                                &pts,
                                sw.max(1.5),
                                sw.max(1.5),
                                col,
                            );
                        }
                    }
                    scratch_dirty = None;
                    (*canvas_w, *canvas_h, Cow::Borrowed(scratch_buf.as_slice()), (0.0, 0.0), None)
                }
                TrackKind::Rigged {
                    canvas_w,
                    canvas_h,
                    rig,
                } => {
                    prepare_scratch_buf(&mut scratch_buf, &mut scratch_dirty, *canvas_w, *canvas_h);
                    rasterize_rig(&mut scratch_buf, *canvas_w, *canvas_h, rig, q_frame_f, fps);
                    scratch_dirty = None;
                    (*canvas_w, *canvas_h, Cow::Borrowed(scratch_buf.as_slice()), (0.0, 0.0), None)
                }
                TrackKind::InkPhysics { .. } => {
                    let Some(rt) = ink_runtimes.as_deref_mut().and_then(|m| m.get_mut(&track.id))
                    else {
                        continue;
                    };
                    let adv = rt.advection_offset(q_frame);
                    let cw = rt.canvas_w;
                    let ch = rt.canvas_h;
                    let buf = rt.advance_to_frame(q_frame).to_vec();
                    (cw, ch, Cow::Owned(buf), adv, None)
                }
                TrackKind::Text {
                    canvas_w,
                    canvas_h,
                    text,
                    x,
                    y,
                    font_size,
                    font_family,
                    font_path,
                    color,
                    stroke_color,
                    stroke_width,
                    align,
                    vertical,
                    letter_spacing,
                    line_height,
                    typewriter,
                    typewriter_start_frame,
                    typewriter_chars_per_sec,
                    max_width,
                    stagger_mode,
                    stagger_start_frame,
                    stagger_delay_frames,
                    path_points,
                    fill_gradient,
                    gradient_angle_deg,
                    outer_stroke_color,
                    outer_stroke_width,
                    skew_x_deg,
                } => {
                    prepare_scratch_buf(&mut scratch_buf, &mut scratch_dirty, *canvas_w, *canvas_h);
                    rasterize_text_rgba(
                        &mut scratch_buf,
                        *canvas_w,
                        *canvas_h,
                        &TextRenderParams {
                            text,
                            x: *x,
                            y: *y,
                            font_size: *font_size,
                            font_family: font_family.as_deref(),
                            font_path: font_path.as_deref(),
                            color: *color,
                            stroke_color: *stroke_color,
                            stroke_width: *stroke_width,
                            fill_gradient: fill_gradient.as_deref(),
                            gradient_angle_deg: *gradient_angle_deg,
                            outer_stroke_color: *outer_stroke_color,
                            outer_stroke_width: *outer_stroke_width,
                            skew_x_deg: *skew_x_deg,
                            align: *align,
                            vertical: *vertical,
                            letter_spacing: *letter_spacing,
                            line_height: *line_height,
                            typewriter: *typewriter,
                            typewriter_start_frame: *typewriter_start_frame,
                            typewriter_chars_per_sec: *typewriter_chars_per_sec,
                            max_width: *max_width,
                            stagger_mode: *stagger_mode,
                            stagger_start_frame: *stagger_start_frame,
                            stagger_delay_frames: *stagger_delay_frames,
                            path_points: path_points.as_deref(),
                            frame: q_frame_f,
                            fps: self.project.fps,
                        },
                    );
                    scratch_dirty = None;
                    (*canvas_w, *canvas_h, Cow::Borrowed(scratch_buf.as_slice()), (0.0, 0.0), None)
                }
                TrackKind::Particles {
                    canvas_w,
                    canvas_h,
                    particle_kind,
                    seed,
                    count,
                    color,
                    secondary_color,
                    min_size,
                    max_size,
                    speed_px_per_sec,
                    drift_x,
                    drift_y,
                    region,
                    sprite_path,
                    sprite_b64,
                    spin_deg_per_sec,
                    gravity_y,
                    turbulence_amp,
                    turbulence_freq,
                } => {
                    prepare_scratch_buf(&mut scratch_buf, &mut scratch_dirty, *canvas_w, *canvas_h);
                    if *particle_kind == ParticleKind::CustomSprite {
                        if let Some(sp) = load_bitmap_source(
                            sprite_path.as_deref(),
                            sprite_b64.as_deref(),
                            0,
                            0,
                        ) {
                            render_custom_sprite_particles(
                                &mut scratch_buf,
                                *canvas_w,
                                *canvas_h,
                                &sp,
                                *seed,
                                *count,
                                *min_size,
                                *max_size,
                                *speed_px_per_sec,
                                *drift_x,
                                *drift_y,
                                *spin_deg_per_sec,
                                *region,
                                q_frame_f,
                                self.project.fps,
                            );
                        }
                    } else {
                        rasterize_particles_rgba(
                            &mut scratch_buf,
                            *canvas_w,
                            *canvas_h,
                            &ParticleRenderParams {
                                kind: *particle_kind,
                                seed: *seed,
                                count: *count,
                                color: *color,
                                secondary_color: *secondary_color,
                                min_size: *min_size,
                                max_size: *max_size,
                                speed_px_per_sec: *speed_px_per_sec,
                                drift_x: *drift_x,
                                drift_y: *drift_y,
                                gravity_y: *gravity_y,
                                turbulence_amp: *turbulence_amp,
                                turbulence_freq: *turbulence_freq,
                                region: *region,
                                frame: q_frame_f,
                                fps: self.project.fps,
                            },
                        );
                    }
                    scratch_dirty = None;
                    (*canvas_w, *canvas_h, Cow::Borrowed(scratch_buf.as_slice()), (0.0, 0.0), None)
                }
                TrackKind::BitmapSequence {
                    canvas_w,
                    canvas_h,
                    hold,
                    loop_mode,
                    start_frame_offset,
                    time_remap,
                    ..
                } => {
                    let mut prebaked_hit = None;
                    if let Some(paths) = self.sequence_paths.get(&track.id) {
                        let (eff_frame, eff_hold, eff_off) = match time_remap {
                            Some(tr) => (tr.sample(q_frame_f).max(0.0).round() as u32, 1u32, 0u32),
                            None => (q_frame, *hold, *start_frame_offset),
                        };
                        if let Some(idx) = select_sequence_index(
                            paths.len(),
                            eff_frame,
                            eff_hold,
                            eff_off,
                            *loop_mode,
                        ) {
                            if let Some(baked_map) = self.sequence_prebaked.get(&track.id) {
                                if let Some((bw, bh, buf, bb)) = baked_map.get(&paths[idx]) {
                                    prebaked_hit = Some((*bw, *bh, Cow::Borrowed(buf.as_slice()), (0.0, 0.0), *bb));
                                }
                            }
                            if prebaked_hit.is_none() {
                                prepare_scratch_buf(&mut scratch_buf, &mut scratch_dirty, *canvas_w, *canvas_h);
                                if let Ok(img) = load_image_rgba(&paths[idx]) {
                                    blit_fit_rgba(&mut scratch_buf, *canvas_w, *canvas_h, &img.pixels, img.width, img.height);
                                }
                                scratch_dirty = None;
                            }
                        }
                    }
                    if let Some(hit) = prebaked_hit {
                        hit
                    } else if let Some(warp) = track.wind_warp {
                        let t_sec = q_frame as f32 / self.project.fps.max(1) as f32;
                        let warped = apply_wind_warp(scratch_buf.as_slice(), *canvas_w, *canvas_h, &warp, t_sec);
                        (*canvas_w, *canvas_h, Cow::Owned(warped), (0.0, 0.0), None)
                    } else {
                        (*canvas_w, *canvas_h, Cow::Borrowed(scratch_buf.as_slice()), (0.0, 0.0), None)
                    }
                }
                TrackKind::VideoClip {
                    canvas_w,
                    canvas_h,
                    speed,
                    loop_mode,
                    time_remap,
                    ..
                } => {
                    prepare_scratch_buf(&mut scratch_buf, &mut scratch_dirty, *canvas_w, *canvas_h);
                    if let Some(paths) = self.sequence_paths.get(&track.id) {
                        let local_f = (q_frame_f - track.in_frame.unwrap_or(0) as f32).max(0.0);
                        let src_idx_f = match time_remap {
                            Some(tr) => tr.sample(q_frame_f).max(0.0).round() as u32,
                            None => (local_f * speed.max(0.05)).floor() as u32,
                        };
                        if let Some(idx) = select_sequence_index(paths.len(), src_idx_f, 1, 0, *loop_mode) {
                            if let Ok(img) = load_image_rgba(&paths[idx]) {
                                blit_fit_rgba(&mut scratch_buf, *canvas_w, *canvas_h, &img.pixels, img.width, img.height);
                            }
                        }
                    }
                    scratch_dirty = None;
                    (*canvas_w, *canvas_h, Cow::Borrowed(scratch_buf.as_slice()), (0.0, 0.0), None)
                }
                TrackKind::SlotSwitch {
                    canvas_w,
                    canvas_h,
                    slots,
                    cues,
                    default_slot,
                } => {
                    prepare_scratch_buf(&mut scratch_buf, &mut scratch_dirty, *canvas_w, *canvas_h);
                    let active_slot = cues
                        .iter()
                        .filter(|c| c.frame <= q_frame_f + 1e-4)
                        .max_by(|a, b| a.frame.total_cmp(&b.frame))
                        .map(|c| c.slot.as_str())
                        .or(default_slot.as_deref());
                    if let Some(slot_name) = active_slot {
                        if let Some(asset) = slots.get(slot_name) {
                            match asset {
                                SlotAsset::Shapes { shapes } => {
                                    for shape in shapes {
                                        rasterize_shape(&mut scratch_buf, *canvas_w, *canvas_h, shape);
                                    }
                                }
                                SlotAsset::Bitmap {
                                    file_path,
                                    rgba_b64,
                                    width,
                                    height,
                                } => {
                                    if let Some(img) = load_bitmap_source(
                                        file_path.as_deref(),
                                        rgba_b64.as_deref(),
                                        *width,
                                        *height,
                                    ) {
                                        blit_fit_rgba(&mut scratch_buf, *canvas_w, *canvas_h, &img.pixels, img.width, img.height);
                                    }
                                }
                            }
                        }
                    }
                    scratch_dirty = None;
                    (*canvas_w, *canvas_h, Cow::Borrowed(scratch_buf.as_slice()), (0.0, 0.0), None)
                }
                TrackKind::Precomp {
                    canvas_w,
                    canvas_h,
                    time_offset,
                    time_scale,
                    clip_rect,
                    ..
                } => {
                    prepare_scratch_buf(&mut scratch_buf, &mut scratch_dirty, *canvas_w, *canvas_h);
                    if let Some(sub_eng) = self.precomp_engines.get(&track.id) {
                        let sub_frame = ((q_frame_f - *time_offset) * *time_scale).max(0.0);
                        let sub_rgba = sub_eng.render_frame_at_readonly(sub_frame);
                        let sw = sub_eng.project().width;
                        let sh = sub_eng.project().height;
                        blit_fit_rgba(&mut scratch_buf, *canvas_w, *canvas_h, &sub_rgba, sw, sh);
                        if let Some([cx, cy, cw, ch]) = clip_rect {
                            let x0 = (*cx).max(0.0) as u32;
                            let y0 = (*cy).max(0.0) as u32;
                            let x1 = (*cx + *cw).min(*canvas_w as f32) as u32;
                            let y1 = (*cy + *ch).min(*canvas_h as f32) as u32;
                            for yy in 0..*canvas_h {
                                for xx in 0..*canvas_w {
                                    if xx < x0 || xx >= x1 || yy < y0 || yy >= y1 {
                                        let o = ((yy * *canvas_w + xx) * 4) as usize;
                                        scratch_buf[o + 3] = 0;
                                    }
                                }
                            }
                        }
                    }
                    scratch_dirty = None;
                    (*canvas_w, *canvas_h, Cow::Borrowed(scratch_buf.as_slice()), (0.0, 0.0), None)
                }
                TrackKind::SymbolInstance {
                    symbol_id,
                    time_offset,
                    speed_scale,
                    loop_mode,
                    frame_override,
                } => {
                    let Some((dur, sym_eng)) = self.symbol_engines.get(symbol_id) else {
                        continue;
                    };
                    let dur_f = (*dur).max(1) as f32;
                    let raw_f = if let Some(ov) = frame_override {
                        ov.sample(q_frame_f)
                    } else {
                        (q_frame_f - *time_offset) * *speed_scale
                    };
                    let mapped_f = match loop_mode {
                        LoopMode::HoldLast => raw_f.clamp(0.0, (dur_f - 1.0).max(0.0)),
                        LoopMode::Loop => raw_f.rem_euclid(dur_f),
                        LoopMode::PingPong => {
                            let span = (dur_f - 1.0).max(1.0);
                            let cyc = raw_f.rem_euclid(span * 2.0);
                            if cyc <= span {
                                cyc
                            } else {
                                span * 2.0 - cyc
                            }
                        }
                    };
                    let sw = sym_eng.project().width;
                    let sh = sym_eng.project().height;
                    let sym_rgba = sym_eng.render_frame_at_readonly(mapped_f);
                    (sw, sh, Cow::Owned(sym_rgba), (0.0, 0.0), None)
                }
                TrackKind::PointLight {
                    canvas_w,
                    canvas_h,
                    x,
                    y,
                    radius,
                    color,
                    intensity,
                    intensity_keyframes,
                    flicker_hz,
                    flicker_amp,
                    falloff_power,
                    seed,
                } => {
                    prepare_scratch_buf(&mut scratch_buf, &mut scratch_dirty, *canvas_w, *canvas_h);
                    let eff_intensity = intensity_keyframes
                        .as_ref()
                        .map(|tr| tr.sample(q_frame_f))
                        .unwrap_or(*intensity);
                    rasterize_point_light(
                        &mut scratch_buf,
                        *canvas_w,
                        *canvas_h,
                        &PointLightParams {
                            x: *x,
                            y: *y,
                            radius: *radius,
                            color: *color,
                            intensity: eff_intensity,
                            flicker_hz: *flicker_hz,
                            flicker_amp: *flicker_amp,
                            falloff_power: *falloff_power,
                            seed: *seed,
                        },
                        q_frame_f,
                        self.project.fps,
                    );
                    let max_r = (*radius * (1.06 + flicker_amp.abs() * 0.12)).max(4.0) + 2.0;
                    let bx0 = (x - max_r).floor().max(0.0).min(*canvas_w as f32) as u32;
                    let by0 = (y - max_r).floor().max(0.0).min(*canvas_h as f32) as u32;
                    let bx1 = (x + max_r).ceil().max(0.0).min(*canvas_w as f32) as u32;
                    let by1 = (y + max_r).ceil().max(0.0).min(*canvas_h as f32) as u32;
                    let bbox = if bx0 < bx1 && by0 < by1 { Some((bx0, by0, bx1, by1)) } else { None };
                    scratch_dirty = bbox;
                    (*canvas_w, *canvas_h, Cow::Borrowed(scratch_buf.as_slice()), (0.0, 0.0), bbox)
                }
                TrackKind::SmokeFlow {
                    canvas_w,
                    canvas_h,
                    primary_color,
                    secondary_color,
                    flow_x,
                    flow_y,
                    scale,
                    turbulence,
                    density,
                    region,
                    seed,
                } => {
                    prepare_scratch_buf(&mut scratch_buf, &mut scratch_dirty, *canvas_w, *canvas_h);
                    rasterize_smoke_flow(
                        &mut scratch_buf,
                        *canvas_w,
                        *canvas_h,
                        &SmokeFlowParams {
                            primary_color: *primary_color,
                            secondary_color: *secondary_color,
                            flow_x: *flow_x,
                            flow_y: *flow_y,
                            scale: *scale,
                            turbulence: *turbulence,
                            density: *density,
                            region: *region,
                            seed: *seed,
                        },
                        q_frame_f,
                        self.project.fps,
                    );
                    let bbox = region.and_then(|[rx, ry, rw, rh]| {
                        let bx0 = rx.floor().max(0.0).min(*canvas_w as f32) as u32;
                        let by0 = ry.floor().max(0.0).min(*canvas_h as f32) as u32;
                        let bx1 = (rx + rw.max(1.0)).ceil().max(0.0).min(*canvas_w as f32) as u32;
                        let by1 = (ry + rh.max(1.0)).ceil().max(0.0).min(*canvas_h as f32) as u32;
                        if bx0 < bx1 && by0 < by1 { Some((bx0, by0, bx1, by1)) } else { None }
                    });
                    scratch_dirty = bbox;
                    (*canvas_w, *canvas_h, Cow::Borrowed(scratch_buf.as_slice()), (0.0, 0.0), bbox)
                }
                TrackKind::ProceduralGauge {
                    canvas_w,
                    canvas_h,
                    gauge_kind,
                    x,
                    y,
                    width,
                    height,
                    value,
                    primary_color,
                    accent_color,
                    bg_color,
                    outline_color,
                    seed,
                } => {
                    prepare_scratch_buf(&mut scratch_buf, &mut scratch_dirty, *canvas_w, *canvas_h);
                    let v = value.sample(q_frame_f);
                    rasterize_procedural_gauge(
                        &mut scratch_buf,
                        *canvas_w,
                        *canvas_h,
                        &ProceduralGaugeParams {
                            gauge_kind: *gauge_kind,
                            x: *x,
                            y: *y,
                            width: *width,
                            height: *height,
                            primary_color: *primary_color,
                            accent_color: *accent_color,
                            bg_color: *bg_color,
                            outline_color: *outline_color,
                            seed: *seed,
                        },
                        v,
                        q_frame_f,
                        self.project.fps,
                    );
                    let pad = 16.0;
                    let bx0 = (x - pad).floor().max(0.0).min(*canvas_w as f32) as u32;
                    let by0 = (y - pad).floor().max(0.0).min(*canvas_h as f32) as u32;
                    let bx1 = (x + width + pad).ceil().max(0.0).min(*canvas_w as f32) as u32;
                    let by1 = (y + height + pad).ceil().max(0.0).min(*canvas_h as f32) as u32;
                    let bbox = if bx0 < bx1 && by0 < by1 { Some((bx0, by0, bx1, by1)) } else { None };
                    scratch_dirty = bbox;
                    (*canvas_w, *canvas_h, Cow::Borrowed(scratch_buf.as_slice()), (0.0, 0.0), bbox)
                }
                TrackKind::Cable {
                    canvas_w,
                    canvas_h,
                    x0,
                    y0,
                    x1,
                    y1,
                    sag_px,
                    sway_amp,
                    sway_hz,
                    thickness,
                    color,
                    outline_color,
                    seed,
                } => {
                    prepare_scratch_buf(&mut scratch_buf, &mut scratch_dirty, *canvas_w, *canvas_h);
                    rasterize_cable(
                        &mut scratch_buf,
                        *canvas_w,
                        *canvas_h,
                        &CableParams {
                            x0: *x0,
                            y0: *y0,
                            x1: *x1,
                            y1: *y1,
                            sag_px: *sag_px,
                            sway_amp: *sway_amp,
                            sway_hz: *sway_hz,
                            thickness: *thickness,
                            color: *color,
                            outline_color: *outline_color,
                            seed: *seed,
                        },
                        q_frame_f,
                        self.project.fps,
                    );
                    let pad = thickness.max(4.0) * 2.0 + sway_amp.abs() + 18.0;
                    let min_x = x0.min(*x1) - pad;
                    let max_x = x0.max(*x1) + pad;
                    let min_y = y0.min(*y1).min((y0 + y1) * 0.5 + sag_px) - pad;
                    let max_y = y0.max(*y1).max((y0 + y1) * 0.5 + sag_px) + pad;
                    let bx0 = min_x.floor().max(0.0).min(*canvas_w as f32) as u32;
                    let by0 = min_y.floor().max(0.0).min(*canvas_h as f32) as u32;
                    let bx1 = max_x.ceil().max(0.0).min(*canvas_w as f32) as u32;
                    let by1 = max_y.ceil().max(0.0).min(*canvas_h as f32) as u32;
                    let bbox = if bx0 < bx1 && by0 < by1 { Some((bx0, by0, bx1, by1)) } else { None };
                    scratch_dirty = bbox;
                    (*canvas_w, *canvas_h, Cow::Borrowed(scratch_buf.as_slice()), (0.0, 0.0), bbox)
                }
                TrackKind::Puppet25D { puppet } => {
                    let pw = puppet.canvas_w;
                    let ph = puppet.canvas_h;
                    let rendered = puppet.render_frame(frame, self.project.fps as f32, &mut self.puppet_tex_cache.lock().unwrap());
                    let bbox = compute_alpha_bbox(&rendered, pw, ph);
                    (pw, ph, Cow::Owned(rendered), (0.0, 0.0), bbox)
                }
                TrackKind::Npr3DClip { spec } => {
                    let pw = spec.canvas_w;
                    let ph = spec.canvas_h;
                    let rendered = crate::npr3d::render_npr3d_clip_frame(spec, frame, self.project.fps as f32);
                    let bbox = compute_alpha_bbox(&rendered, pw, ph);
                    (pw, ph, Cow::Owned(rendered), (0.0, 0.0), bbox)
                }
                TrackKind::ImpactFrame { params } => {
                    let pw = params.canvas_w;
                    let ph = params.canvas_h;
                    let mut buf = vec![0u8; (pw as usize) * (ph as usize) * 4];
                    let active = crate::sakuga::rasterize_impact_frame(&mut buf, params, frame);
                    let bbox = if active { Some((0, 0, pw, ph)) } else { None };
                    (pw, ph, Cow::Owned(buf), (0.0, 0.0), bbox)
                }
                TrackKind::CelFx { params } => {
                    let pw = params.canvas_w;
                    let ph = params.canvas_h;
                    let mut buf = vec![0u8; (pw as usize) * (ph as usize) * 4];
                    crate::sakuga::rasterize_cel_fx(&mut buf, params, frame);
                    let bbox = compute_alpha_bbox(&buf, pw, ph);
                    (pw, ph, Cow::Owned(buf), (0.0, 0.0), bbox)
                }
                TrackKind::GoboShadow {
                    canvas_w,
                    canvas_h,
                    pattern,
                    angle_deg,
                    spacing_px,
                    bar_width_px,
                    softness_px,
                    shadow_color,
                    drift_speed,
                } => {
                    let needed = (*canvas_w as usize) * (*canvas_h as usize) * 4;
                    if scratch_buf.len() != needed {
                        scratch_buf.resize(needed, 0);
                    }
                    rasterize_gobo_shadow(
                        &mut scratch_buf,
                        *canvas_w,
                        *canvas_h,
                        GoboShadowParams {
                            pattern: *pattern,
                            angle_deg: *angle_deg,
                            spacing_px: *spacing_px,
                            bar_width_px: *bar_width_px,
                            softness_px: *softness_px,
                            shadow_color: *shadow_color,
                            drift_speed: *drift_speed,
                            time_sec: q_frame_f / self.project.fps.max(1) as f32,
                        },
                    );
                    scratch_dirty = None;
                    (*canvas_w, *canvas_h, Cow::Borrowed(scratch_buf.as_slice()), (0.0, 0.0), None)
                }
                TrackKind::VolumetricRays {
                    canvas_w,
                    canvas_h,
                    origin_x,
                    origin_y,
                    angle_deg,
                    spread_deg,
                    ray_count,
                    length,
                    color,
                    intensity,
                    shimmer_hz,
                    dust_strength,
                    seed,
                } => {
                    prepare_scratch_buf(&mut scratch_buf, &mut scratch_dirty, *canvas_w, *canvas_h);
                    rasterize_volumetric_rays(
                        &mut scratch_buf,
                        *canvas_w,
                        *canvas_h,
                        &VolumetricRaysParams {
                            origin_x: *origin_x,
                            origin_y: *origin_y,
                            angle_deg: *angle_deg,
                            spread_deg: *spread_deg,
                            ray_count: *ray_count,
                            length: *length,
                            color: *color,
                            intensity: *intensity,
                            shimmer_hz: *shimmer_hz,
                            dust_strength: *dust_strength,
                            seed: *seed,
                        },
                        q_frame_f,
                        self.project.fps,
                    );
                    scratch_dirty = None;
                    (*canvas_w, *canvas_h, Cow::Borrowed(scratch_buf.as_slice()), (0.0, 0.0), None)
                }
                TrackKind::RainGlass {
                    canvas_w,
                    canvas_h,
                    drop_count,
                    speed,
                    streak_length,
                    refraction_tint,
                    bokeh_tint,
                    intensity,
                    seed,
                } => {
                    prepare_scratch_buf(&mut scratch_buf, &mut scratch_dirty, *canvas_w, *canvas_h);
                    rasterize_rain_glass(
                        &mut scratch_buf,
                        *canvas_w,
                        *canvas_h,
                        &RainGlassParams {
                            drop_count: *drop_count,
                            speed: *speed,
                            streak_length: *streak_length,
                            refraction_tint: *refraction_tint,
                            bokeh_tint: *bokeh_tint,
                            intensity: *intensity,
                            seed: *seed,
                        },
                        q_frame_f,
                        self.project.fps,
                    );
                    scratch_dirty = None;
                    (*canvas_w, *canvas_h, Cow::Borrowed(scratch_buf.as_slice()), (0.0, 0.0), None)
                }
                TrackKind::WaterReflection {
                    canvas_w,
                    canvas_h,
                    horizon_y,
                    ripple_amp,
                    ripple_freq,
                    ripple_speed,
                    tint,
                    reflection_strength,
                    sheen_strength,
                } => {
                    prepare_scratch_buf(&mut scratch_buf, &mut scratch_dirty, *canvas_w, *canvas_h);
                    rasterize_water_reflection(
                        &mut scratch_buf,
                        &out,
                        *canvas_w,
                        *canvas_h,
                        &WaterReflectionParams {
                            horizon_y: *horizon_y,
                            ripple_amp: *ripple_amp,
                            ripple_freq: *ripple_freq,
                            ripple_speed: *ripple_speed,
                            tint: *tint,
                            reflection_strength: *reflection_strength,
                            sheen_strength: *sheen_strength,
                        },
                        q_frame_f,
                        self.project.fps,
                    );
                    scratch_dirty = None;
                    (*canvas_w, *canvas_h, Cow::Borrowed(scratch_buf.as_slice()), (0.0, 0.0), None)
                }
                TrackKind::Subtitle {
                    canvas_w,
                    canvas_h,
                    font_size,
                    secondary_font_size,
                    font_family,
                    font_path,
                    color,
                    secondary_color,
                    stroke_color,
                    stroke_width,
                    bg_box_color,
                    bottom_margin_px,
                    line_spacing,
                    ..
                } => {
                    let t_sec = q_frame_f / self.project.fps.max(1) as f32;
                    let Some(cues) = self.subtitle_cues.get(&track.id) else {
                        continue;
                    };
                    if !cues.iter().any(|c| t_sec >= c.start_sec && t_sec <= c.end_sec) {
                        continue;
                    }
                    prepare_scratch_buf(&mut scratch_buf, &mut scratch_dirty, *canvas_w, *canvas_h);
                    rasterize_subtitle_rgba(
                        &mut scratch_buf,
                        *canvas_w,
                        *canvas_h,
                        cues,
                        t_sec,
                        *font_size,
                        *secondary_font_size,
                        font_family.as_deref(),
                        font_path.as_deref(),
                        *color,
                        *secondary_color,
                        *stroke_color,
                        *stroke_width,
                        *bg_box_color,
                        *bottom_margin_px,
                        *line_spacing,
                    );
                    scratch_dirty = None;
                    (*canvas_w, *canvas_h, Cow::Borrowed(scratch_buf.as_slice()), (0.0, 0.0), None)
                }
            };

            // 图层视觉特效（静态投影/发光仅对未预烘焙的动态轨道逐帧计算；自动为 cast_shadow/reflection 扩展安全区防止脚底阴影被裁切！）
            let mut active_bbox = cached_bbox;
            let mut src_w = src_w;
            let mut src_h = src_h;
            let mut pad_left_px = 0u32;
            if track.effects.has_static_effects() && !self.prebaked_effects.contains(&track.id) {
                let mut pad_l = 0u32;
                let mut pad_r = 0u32;
                let mut pad_b = 0u32;
                if let Some(cs) = track.effects.cast_shadow {
                    let blur_pad = cs.blur_px.max(0.0) * 3.0 + 16.0;
                    let b_need = (src_h as f32 * cs.scale_y.clamp(0.06, 0.9) + cs.offset_y.max(0.0) + blur_pad).ceil() as u32;
                    pad_b = pad_b.max(b_need);
                    if cs.skew_x >= 0.0 {
                        let r_need = (src_h as f32 * cs.skew_x.clamp(0.0, 2.5) + blur_pad).ceil() as u32;
                        pad_r = pad_r.max(r_need);
                    } else {
                        let l_need = (src_h as f32 * (-cs.skew_x).clamp(0.0, 2.5) + blur_pad).ceil() as u32;
                        pad_l = pad_l.max(l_need);
                    }
                }
                if let Some(refl) = track.effects.reflection {
                    let b_need = (src_h as f32 * refl.height_ratio.clamp(0.05, 1.0) + refl.gap_px.max(0.0) + refl.blur_px.max(0.0) * 3.0 + 16.0).ceil() as u32;
                    pad_b = pad_b.max(b_need);
                }
                if pad_l > 0 || pad_r > 0 || pad_b > 0 {
                    let pl = pad_l.min(src_w.max(64));
                    let pr = pad_r.min(src_w.max(64) * 2);
                    let pb = pad_b.min(src_h.max(64) * 2);
                    let new_w = src_w.saturating_add(pl).saturating_add(pr);
                    let new_h = src_h.saturating_add(pb);
                    let mut padded = vec![0u8; (new_w as usize) * (new_h as usize) * 4];
                    let src_stride = (src_w as usize) * 4;
                    let dst_stride = (new_w as usize) * 4;
                    let x_off = (pl as usize) * 4;
                    let src_slice = layer_buf.as_ref();
                    for y in 0..(src_h as usize) {
                        padded[y * dst_stride + x_off..y * dst_stride + x_off + src_stride]
                            .copy_from_slice(&src_slice[y * src_stride..(y + 1) * src_stride]);
                    }
                    *layer_buf.to_mut() = padded;
                    src_w = new_w;
                    src_h = new_h;
                    pad_left_px = pl;
                }
                apply_layer_effects_in_place(layer_buf.to_mut(), src_w, src_h, &track.effects);
                active_bbox = None;
            }
            if let Some(rim) = track.effects.rim_light {
                if !rim.follow_point_light && self.sequence_prebaked.contains_key(&track.id) {
                    // Already prebaked once per unique cel in sequence_prebaked!
                } else {
                if rim.follow_point_light {
                    let angle_override = primary_light_world.map(|(lx, ly, _)| {
                        let (tx, ty) = world_affine.transform_point(src_w as f32 * 0.5, src_h as f32 * 0.5);
                        (ly - ty).atan2(lx - tx).to_degrees()
                    });
                    apply_rim_light_in_place(layer_buf.to_mut(), src_w, src_h, rim, angle_override);
                } else {
                    apply_rim_light_in_place(layer_buf.to_mut(), src_w, src_h, rim, None);
                }
                }
            }
            if let Some(sweep) = &track.effects.light_sweep {
                apply_light_sweep_in_place(layer_buf.to_mut(), src_w, src_h, sweep, q_frame_f);
            }
            if track.effects.boil_px >= 0.1 {
                apply_line_boil_in_place(
                    layer_buf.to_mut(),
                    src_w,
                    src_h,
                    track.effects.boil_px,
                    track.effects.boil_fps,
                    q_frame_f,
                    self.project.fps,
                );
                active_bbox = None;
            }

            // 2D 网格自由变形（Mesh Warp）
            if let Some(warp) = &track.effects.mesh_warp {
                let warped = apply_mesh_warp(&layer_buf, src_w, src_h, warp, q_frame_f);
                *layer_buf.to_mut() = warped;
                active_bbox = None;
            }
            // 有机湍流位移（幽灵晃动 / 烛火热浪 / 丝网印水波）
            if track.effects.turbulence_amp.abs() >= 0.05 {
                let disp = apply_turbulence_displace(
                    &layer_buf,
                    src_w,
                    src_h,
                    track.effects.turbulence_amp,
                    track.effects.turbulence_scale,
                    track.effects.turbulence_hz,
                    q_frame_f,
                    self.project.fps,
                );
                *layer_buf.to_mut() = disp;
                active_bbox = None;
            }
            // 2.5D 卡片透视投影（Perspective Quad）
            if let Some(persp) = &track.effects.perspective {
                let projected = apply_perspective_quad(&layer_buf, src_w, src_h, persp);
                *layer_buf.to_mut() = projected;
                active_bbox = None;
            }

            // 羽化揭示遮罩（擦除 / 虹膜 / 手卷展开）
            if let Some(mask) = &track.reveal_mask {
                apply_reveal_mask_in_place(layer_buf.to_mut(), src_w, src_h, mask, q_frame_f);
            }

            // 景深模糊（按摄影机焦点深度与后处理自动景深共同驱动；字幕轨自动豁免）
            let pp_dof = self.project.post_process.sample_at(&self.project.post_process_keyframes, frame_f);
            let blur_r = if matches!(track.content, TrackKind::Subtitle { .. }) {
                0.0
            } else {
                let cam_r = cam.dof_blur_radius(track.depth);
                let pp_r = if pp_dof.dof_strength > 0.01 {
                    ((track.depth - pp_dof.dof_focus_depth).abs() * pp_dof.dof_strength).min(24.0)
                } else {
                    0.0
                };
                cam_r.max(pp_r)
            };
            if blur_r >= 0.75 && !self.prebaked_dof.contains(&track.id) {
                box_blur_rgba_in_place(layer_buf.to_mut(), src_w, src_h, blur_r.round() as usize);
                active_bbox = None;
            }

            let local_pad_affine = if pad_left_px > 0 {
                world_affine.then_after(Affine2D::translation(-(pad_left_px as f32), 0.0))
            } else {
                world_affine
            };
            let final_affine = cam_affine
                .then_after(Affine2D::translation(extra_offset.0, extra_offset.1))
                .then_after(local_pad_affine);

            // 若配置了轨道 Alpha 蒙版（Track Matte），在屏幕空间按蒙版轨 Alpha 裁剪后再合成
            if let Some(matte_id) = track.matte_track_id.as_deref() {
                if let Some(mut matte_alpha) = self.eval_matte_screen_alpha(matte_id, track.matte_mode, frame_f, &cam, w, h) {
                    if track.matte_feather_px >= 0.5 {
                        let r = track.matte_feather_px.clamp(0.5, 48.0).round() as usize;
                        running_sum_blur_f32::<1>(&mut matte_alpha, w as usize, h as usize, r, 2);
                    }
                    let mut tmp_screen = vec![0u8; (w as usize) * (h as usize) * 4];
                    composite_affine_layer(
                        &mut tmp_screen,
                        w,
                        h,
                        &layer_buf,
                        src_w,
                        src_h,
                        active_bbox,
                        final_affine,
                        eff_opacity,
                        BlendMode::SrcOver,
                    );
                    let inv_matte = track.matte_inverted;
                    for (px, &ma) in tmp_screen.chunks_exact_mut(4).zip(matte_alpha.iter()) {
                        let keep = if inv_matte { 1.0 - ma } else { ma };
                        px[3] = (px[3] as f32 * keep).clamp(0.0, 255.0).round() as u8;
                    }
                    composite_affine_layer(
                        &mut out,
                        w,
                        h,
                        &tmp_screen,
                        w,
                        h,
                        None,
                        Affine2D::identity(),
                        1.0,
                        track.blend_mode,
                    );
                    continue;
                }
            }

            let shutter = track.effects.motion_blur_shutter.clamp(0.0, 1.0);
            if shutter >= 0.01 {
                let half = shutter * 0.5;
                let mut tmp_a = BTreeMap::new();
                let mut tmp_b = BTreeMap::new();
                let (af_a, _, _) = eval_track_hierarchy(
                    track.id.as_str(),
                    (frame_f - half).max(0.0),
                    fps,
                    &track_map,
                    &mut tmp_a,
                    0,
                );
                let (af_b, _, _) = eval_track_hierarchy(
                    track.id.as_str(),
                    frame_f + half,
                    fps,
                    &track_map,
                    &mut tmp_b,
                    0,
                );
                let delta_pos = (af_b.tx - af_a.tx).hypot(af_b.ty - af_a.ty);
                let delta_lin = (af_b.a - af_a.a).abs()
                    + (af_b.b - af_a.b).abs()
                    + (af_b.c - af_a.c).abs()
                    + (af_b.d - af_a.d).abs();
                if delta_pos > 1.0 || delta_lin > 0.008 {
                    const SAMPLES: usize = 5;
                    let mut accum = vec![0u32; (w as usize) * (h as usize) * 4];
                    let mut sub_buf = vec![0u8; (w as usize) * (h as usize) * 4];
                    for si in 0..SAMPLES {
                        let frac = si as f32 / (SAMPLES - 1) as f32 - 0.5;
                        let sf = (frame_f + frac * shutter).max(0.0);
                        let mut sub_eval = BTreeMap::new();
                        let (sub_world, sub_op, sub_vis) = eval_track_hierarchy(
                            track.id.as_str(),
                            sf,
                            fps,
                            &track_map,
                            &mut sub_eval,
                            0,
                        );
                        if !sub_vis || sub_op <= 0.002 {
                            continue;
                        }
                        let sub_affine = cam_affine
                            .then_after(Affine2D::translation(extra_offset.0, extra_offset.1))
                            .then_after(sub_world);
                        sub_buf.fill(0);
                        composite_affine_layer(
                            &mut sub_buf,
                            w,
                            h,
                            &layer_buf,
                            src_w,
                            src_h,
                            active_bbox,
                            sub_affine,
                            sub_op,
                            BlendMode::SrcOver,
                        );
                        for (acc, px) in accum.chunks_exact_mut(4).zip(sub_buf.chunks_exact(4)) {
                            let a = px[3] as u32;
                            if a > 0 {
                                acc[0] += px[0] as u32 * a;
                                acc[1] += px[1] as u32 * a;
                                acc[2] += px[2] as u32 * a;
                                acc[3] += a;
                            }
                        }
                    }
                    let mut avg_buf = vec![0u8; (w as usize) * (h as usize) * 4];
                    for (dst, acc) in avg_buf.chunks_exact_mut(4).zip(accum.chunks_exact(4)) {
                        let sum_a = acc[3];
                        if sum_a > 0 {
                            let avg_a = ((sum_a + (SAMPLES as u32 / 2)) / SAMPLES as u32).min(255);
                            dst[0] = ((acc[0] + sum_a / 2) / sum_a).min(255) as u8;
                            dst[1] = ((acc[1] + sum_a / 2) / sum_a).min(255) as u8;
                            dst[2] = ((acc[2] + sum_a / 2) / sum_a).min(255) as u8;
                            dst[3] = avg_a as u8;
                        }
                    }
                    composite_affine_layer(
                        &mut out,
                        w,
                        h,
                        &avg_buf,
                        w,
                        h,
                        None,
                        Affine2D::identity(),
                        1.0,
                        track.blend_mode,
                    );
                    continue;
                }
            }

            // Sakuga 速度驱动拉扯残影（SmearFrame）
            let (layer_buf, active_bbox) = if let Some(ref smear_cfg) = track.effects.smear {
                if frame_f >= 1.0 {
                    let mut p_cache = BTreeMap::new();
                    let (prev_world, _, _) = eval_track_hierarchy(
                        &track.id,
                        frame_f - 1.0,
                        fps,
                        &track_map,
                        &mut p_cache,
                        0,
                    );
                    let vx = world_affine.tx - prev_world.tx;
                    let vy = world_affine.ty - prev_world.ty;
                    if (vx * vx + vy * vy).sqrt() >= smear_cfg.velocity_threshold_px {
                        let smeared = crate::sakuga::apply_smear_frame(&layer_buf, src_w, src_h, vx, vy, smear_cfg);
                        let new_bbox = compute_alpha_bbox(&smeared, src_w, src_h);
                        (Cow::Owned(smeared), new_bbox)
                    } else {
                        (layer_buf, active_bbox)
                    }
                } else {
                    (layer_buf, active_bbox)
                }
            } else {
                (layer_buf, active_bbox)
            };

            // 日漫高速动作残影/拖尾（Afterimage Smear）
            if track.effects.afterimage_count > 0 {
                let count = track.effects.afterimage_count.min(8);
                let step = track.effects.afterimage_step_frames.max(0.15);
                let decay = track.effects.afterimage_decay.clamp(0.2, 0.88);
                let ghost_src: Cow<'_, [u8]> = if let Some(tint) = track.effects.afterimage_tint {
                    let mut tinted = layer_buf.to_vec();
                    let ta = f32::from(tint[3]) / 255.0;
                    for px in tinted.chunks_exact_mut(4) {
                        if px[3] > 0 {
                            px[0] = (f32::from(px[0]) * (1.0 - ta) + f32::from(tint[0]) * ta) as u8;
                            px[1] = (f32::from(px[1]) * (1.0 - ta) + f32::from(tint[1]) * ta) as u8;
                            px[2] = (f32::from(px[2]) * (1.0 - ta) + f32::from(tint[2]) * ta) as u8;
                        }
                    }
                    Cow::Owned(tinted)
                } else {
                    Cow::Borrowed(&layer_buf)
                };
                for k in (1..=count).rev() {
                    let gf = (frame_f - k as f32 * step).max(0.0);
                    let mut g_cache = BTreeMap::new();
                    let (g_world, g_op, _) = eval_track_hierarchy(
                        &track.id,
                        gf,
                        fps,
                        &track_map,
                        &mut g_cache,
                        0,
                    );
                    let g_cam = self.project.camera.sample(gf);
                    let g_affine = g_cam
                        .world_to_screen(w, h, track.parallax_factor)
                        .then_after(Affine2D::translation(extra_offset.0, extra_offset.1))
                        .then_after(g_world);
                    let g_alpha = (g_op * decay.powi(k as i32)).clamp(0.0, 1.0);
                    if g_alpha > 0.01 {
                        composite_affine_layer(
                            &mut out,
                            w,
                            h,
                            &ghost_src,
                            src_w,
                            src_h,
                            active_bbox,
                            g_affine,
                            g_alpha,
                            track.blend_mode,
                        );
                    }
                }
            }

            if matches!(track.content, TrackKind::Subtitle { .. }) {
                deferred_subtitles.push((
                    layer_buf.into_owned(),
                    src_w,
                    src_h,
                    active_bbox,
                    final_affine,
                    eff_opacity,
                    track.blend_mode,
                ));
            } else if track.effects.light_wrap >= 0.01 {
                let mut fg_screen = vec![0u8; (w as usize) * (h as usize) * 4];
                composite_affine_layer(
                    &mut fg_screen,
                    w,
                    h,
                    &layer_buf,
                    src_w,
                    src_h,
                    active_bbox,
                    final_affine,
                    eff_opacity,
                    BlendMode::SrcOver,
                );
                apply_scene_light_wrap_in_place(
                    &mut fg_screen,
                    &out,
                    w,
                    h,
                    track.effects.light_wrap,
                    track.effects.light_wrap_radius_px,
                );
                composite_affine_layer(
                    &mut out,
                    w,
                    h,
                    &fg_screen,
                    w,
                    h,
                    None,
                    Affine2D::identity(),
                    1.0,
                    track.blend_mode,
                );
            } else {
                composite_affine_layer(
                    &mut out,
                    w,
                    h,
                    &layer_buf,
                    src_w,
                    src_h,
                    active_bbox,
                    final_affine,
                    eff_opacity,
                    track.blend_mode,
                );
            }
        }

        if !self.project.transitions.is_empty() {
            apply_transitions_in_place(&mut out, w, h, &self.project.transitions, frame_f);
        }

        if active_pp.has_color_or_vignette() {
            apply_post_process_in_place(&mut out, w, h, &active_pp, frame_f.floor().max(0.0) as u32);
        }

        // 字幕轨始终在镜头后处理（径向模糊、选择性留色、暗角、色散）之后叠回，保证文字锐利可读
        for (sub_buf, sub_w, sub_h, sub_bbox, sub_affine, sub_alpha, sub_blend) in deferred_subtitles {
            composite_affine_layer(
                &mut out,
                w,
                h,
                &sub_buf,
                sub_w,
                sub_h,
                sub_bbox,
                sub_affine,
                sub_alpha,
                sub_blend,
            );
        }

     }
    /// 计算指定蒙版轨道在屏幕空间的 Alpha 遮罩（0..1），支持隐藏蒙版轨（`visible: false`）。
    fn eval_matte_screen_alpha(
        &self,
        matte_id: &str,
        matte_mode: crate::timeline::MatteMode,
        frame_f: f32,
        cam: &crate::camera::CameraSample,
        w: u32,
        h: u32,
    ) -> Option<Vec<f32>> {
        let track = self.project.tracks.iter().find(|t| t.id == matte_id)?;
        let q_frame_f = track.effective_frame(frame_f);
        let track_map: BTreeMap<&str, &Track> = self
            .project
            .tracks
            .iter()
            .map(|t| (t.id.as_str(), t))
            .collect();
        let mut hcache = BTreeMap::new();
        let (world_affine, eff_opacity, _) = eval_track_hierarchy(
            matte_id,
            q_frame_f,
            self.project.fps.max(1) as f32,
            &track_map,
            &mut hcache,
            0,
        );
        let (src_w, src_h, layer_buf, cached_bbox) =
            if let Some((cw, ch, buf)) = self.static_cache.get(&track.id) {
                (*cw, *ch, Cow::Borrowed(buf.as_slice()), self.static_bboxes.get(&track.id).copied())
            } else if let TrackKind::Text {
                canvas_w,
                canvas_h,
                text,
                x,
                y,
                font_size,
                font_family,
                font_path,
                color,
                stroke_color,
                stroke_width,
                align,
                vertical,
                letter_spacing,
                line_height,
                typewriter,
                typewriter_start_frame,
                typewriter_chars_per_sec,
                max_width,
                stagger_mode,
                stagger_start_frame,
                stagger_delay_frames,
                path_points,
                fill_gradient,
                gradient_angle_deg,
                outer_stroke_color,
                outer_stroke_width,
                skew_x_deg,
            } = &track.content
            {
                let mut buf = vec![0u8; (*canvas_w as usize) * (*canvas_h as usize) * 4];
                rasterize_text_rgba(
                    &mut buf,
                    *canvas_w,
                    *canvas_h,
                    &TextRenderParams {
                        text,
                        x: *x,
                        y: *y,
                        font_size: *font_size,
                        font_family: font_family.as_deref(),
                        font_path: font_path.as_deref(),
                        color: *color,
                        stroke_color: *stroke_color,
                        stroke_width: *stroke_width,
                        fill_gradient: fill_gradient.as_deref(),
                        gradient_angle_deg: *gradient_angle_deg,
                        outer_stroke_color: *outer_stroke_color,
                        outer_stroke_width: *outer_stroke_width,
                        skew_x_deg: *skew_x_deg,
                        align: *align,
                        vertical: *vertical,
                        letter_spacing: *letter_spacing,
                        line_height: *line_height,
                        typewriter: *typewriter,
                        typewriter_start_frame: *typewriter_start_frame,
                        typewriter_chars_per_sec: *typewriter_chars_per_sec,
                        max_width: *max_width,
                        stagger_mode: *stagger_mode,
                        stagger_start_frame: *stagger_start_frame,
                        stagger_delay_frames: *stagger_delay_frames,
                        path_points: path_points.as_deref(),
                        frame: q_frame_f,
                        fps: self.project.fps,
                    },
                );
                (*canvas_w, *canvas_h, Cow::Owned(buf), None)
            } else {
                return None;
            };

        let cam_affine = if track.screen_space { Affine2D::identity() } else { cam.world_to_screen(w, h, track.parallax_factor) };
        let final_affine = cam_affine.then_after(world_affine);
        let mut screen = vec![0u8; (w as usize) * (h as usize) * 4];
        composite_affine_layer(
            &mut screen,
            w,
            h,
            &layer_buf,
            src_w,
            src_h,
            cached_bbox,
            final_affine,
            eff_opacity.max(1e-4),
            BlendMode::SrcOver,
        );
        match matte_mode {
            crate::timeline::MatteMode::Alpha => {
                Some(screen.chunks_exact(4).map(|p| p[3] as f32 / 255.0).collect())
            }
            crate::timeline::MatteMode::Luma => Some(
                screen
                    .chunks_exact(4)
                    .map(|p| {
                        let luma = (0.2126 * p[0] as f32
                            + 0.7152 * p[1] as f32
                            + 0.0722 * p[2] as f32)
                            / 255.0;
                        (luma * (p[3] as f32 / 255.0)).clamp(0.0, 1.0)
                    })
                    .collect(),
            ),
        }
    }

    /// 带洋葱皮叠加渲染（前帧偏青蓝、后帧偏暖红，便于逐帧原画校对）。
    pub fn render_frame_with_onion_skin(&mut self, frame: u32, onion: OnionSkinConfig) -> Vec<u8> {
        let mut base = self.render_frame(frame);
        if !onion.enabled {
            return base;
        }
        let total = self.project.total_frames;

        for d in 1..=onion.prev_frames {
            if frame < d {
                break;
            }
            let alpha = onion.max_opacity
                * (1.0 - (d as f32 - 1.0) / onion.prev_frames.max(1) as f32)
                * 0.85;
            let ghost = self.render_frame(frame - d);
            blend_tinted_diff(&mut base, &ghost, onion.prev_tint, alpha);
        }
        for d in 1..=onion.next_frames {
            if frame + d >= total {
                break;
            }
            let alpha = onion.max_opacity
                * (1.0 - (d as f32 - 1.0) / onion.next_frames.max(1) as f32)
                * 0.85;
            let ghost = self.render_frame(frame + d);
            blend_tinted_diff(&mut base, &ghost, onion.next_tint, alpha);
        }
        base
    }

    /// 按指定帧序列并行（无水墨物理轨道时）或顺序渲染并拼接多宫格联系表。
    fn render_contact_sheet_frames(
        &mut self,
        chosen: &[u32],
        cols: u32,
        thumb_max_w: u32,
    ) -> (u32, u32, Vec<u8>) {
        let count = chosen.len().max(1) as u32;
        let cols = cols.clamp(1, count.min(8));
        let rows = count.div_ceil(cols);
        let src_w = self.project.width.max(1);
        let src_h = self.project.height.max(1);
        let tw = thumb_max_w.clamp(48, src_w);
        let th = ((src_h as f32 * (tw as f32 / src_w as f32)).round() as u32).max(24);
        let pad: u32 = 4;

        let out_w = cols * tw + (cols + 1) * pad;
        let out_h = rows * th + (rows + 1) * pad;
        let mut sheet = fill_solid_rgba(out_w, out_h, [28, 30, 34, 255]);

        let has_ink = self
            .project
            .tracks
            .iter()
            .any(|t| matches!(t.content, TrackKind::InkPhysics { .. }));

        let thumbs: Vec<(u32, Vec<u8>)> = if !has_ink && chosen.len() >= 2 {
            let engine_ref: &AnimationEngine = &*self;
            let threads = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(2)
                .min(chosen.len())
                .min(8);
            let next_idx = std::sync::atomic::AtomicUsize::new(0);
            let slots: Vec<std::sync::Mutex<Option<Vec<u8>>>> =
                (0..chosen.len()).map(|_| std::sync::Mutex::new(None)).collect();
            std::thread::scope(|s| {
                for _ in 0..threads {
                    let next_ref = &next_idx;
                    let slots_ref = &slots;
                    s.spawn(move || loop {
                        let idx = next_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if idx >= chosen.len() {
                            break;
                        }
                        let f_idx = chosen[idx];
                        let full = engine_ref.render_frame_at_readonly(f_idx as f32);
                        let thumb = downsample_bilinear_rgba(&full, src_w, src_h, tw, th);
                        if let Ok(mut g) = slots_ref[idx].lock() {
                            *g = Some(thumb);
                        }
                    });
                }
            });
            chosen
                .iter()
                .enumerate()
                .map(|(i, &f_idx)| {
                    let t = slots[i]
                        .lock()
                        .ok()
                        .and_then(|mut g| g.take())
                        .unwrap_or_else(|| vec![0u8; (tw * th * 4) as usize]);
                    (f_idx, t)
                })
                .collect()
        } else {
            chosen
                .iter()
                .map(|&f_idx| {
                    let full = self.render_frame(f_idx);
                    let thumb = downsample_bilinear_rgba(&full, src_w, src_h, tw, th);
                    (f_idx, thumb)
                })
                .collect()
        };

        for (i, (f_idx, thumb)) in thumbs.into_iter().enumerate() {
            let i = i as u32;
            let col = i % cols;
            let row = i / cols;
            let ox = pad + col * (tw + pad);
            let oy = pad + row * (th + pad);
            for y in 0..th {
                let dst_start = (((oy + y) * out_w + ox) as usize) * 4;
                let src_start = ((y * tw) as usize) * 4;
                let row_bytes = (tw as usize) * 4;
                sheet[dst_start..dst_start + row_bytes]
                    .copy_from_slice(&thumb[src_start..src_start + row_bytes]);
            }
            stamp_frame_badge(&mut sheet, out_w, out_h, ox + 4, oy + 4, f_idx);
        }
        (out_w, out_h, sheet)
    }

    /// 将整段动画均匀采样拼接为多宫格联系表（Contact Sheet），便于 AI / 人工一眼审视全片运动轨迹与节奏。
    pub fn render_contact_sheet(
        &mut self,
        samples: u32,
        cols: u32,
        thumb_max_w: u32,
    ) -> (u32, u32, Vec<u8>) {
        let total = self.project.total_frames.max(1);
        let count = samples.clamp(1, total.min(24));
        let chosen: Vec<u32> = (0..count)
            .map(|i| {
                if count == 1 {
                    0
                } else {
                    ((i as f32 / (count - 1) as f32) * (total - 1) as f32).round() as u32
                }
            })
            .collect();
        self.render_contact_sheet_frames(&chosen, cols, thumb_max_w)
    }

    /// 事件驱动智能联系表（优先采样 `markers`、转场中点 `transitions` 与调色关键帧 `post_process_keyframes`，剩余槽位按最大时间空隙补齐）。
    pub fn render_smart_contact_sheet(
        &mut self,
        max_samples: u32,
        cols: u32,
        thumb_max_w: u32,
    ) -> (u32, u32, Vec<u8>) {
        let total = self.project.total_frames.max(1);
        let limit = max_samples.clamp(1, total.min(24)) as usize;
        let mut chosen: Vec<u32> = Vec::with_capacity(limit);
        let push_unique = |vec: &mut Vec<u32>, f: u32| {
            let clamped = f.min(total - 1);
            if !vec.contains(&clamped) {
                vec.push(clamped);
            }
        };

        push_unique(&mut chosen, 0);
        if total > 1 {
            push_unique(&mut chosen, total - 1);
        }
        for m in &self.project.markers {
            push_unique(&mut chosen, m.frame);
        }
        for tr in &self.project.transitions {
            push_unique(&mut chosen, ((tr.start_frame + tr.end_frame) * 0.5).max(0.0).round() as u32);
        }
        for ppk in &self.project.post_process_keyframes {
            push_unique(&mut chosen, ppk.frame.max(0.0).round() as u32);
        }

        chosen.sort_unstable();
        if chosen.len() > limit {
            // 优先保留首尾与均匀抽取事件点
            let mut trimmed = Vec::with_capacity(limit);
            for i in 0..limit {
                let idx = if limit == 1 {
                    0
                } else {
                    (i * (chosen.len() - 1)) / (limit - 1)
                };
                trimmed.push(chosen[idx]);
            }
            chosen = trimmed;
        }
        while chosen.len() < limit {
            chosen.sort_unstable();
            let mut best_gap = 0u32;
            let mut best_mid = None;
            for pair in chosen.windows(2) {
                let gap = pair[1].saturating_sub(pair[0]);
                if gap > best_gap && gap >= 2 {
                    best_gap = gap;
                    best_mid = Some(pair[0] + gap / 2);
                }
            }
            if let Some(mid) = best_mid {
                chosen.push(mid);
            } else {
                break;
            }
        }
        chosen.sort_unstable();
        self.render_contact_sheet_frames(&chosen, cols, thumb_max_w)
    }
}

fn eval_track_hierarchy(
    id: &str,
    frame_f: f32,
    fps: f32,
    track_map: &BTreeMap<&str, &Track>,
    cache: &mut BTreeMap<String, (Affine2D, f32, bool)>,
    depth: usize,
) -> (Affine2D, f32, bool) {
    if let Some(&cached) = cache.get(id) {
        return cached;
    }
    if depth > 32 {
        return (Affine2D::identity(), 1.0, false);
    }
    let Some(track) = track_map.get(id).copied() else {
        return (Affine2D::identity(), 1.0, false);
    };
    let frame_u = frame_f.max(0.0).round() as u32;
    let in_range = track.in_frame.is_none_or(|start| frame_u >= start)
        && track.out_frame.is_none_or(|end| frame_u <= end);
    let q_f = track.effective_frame(frame_f);
    let mut tf = if track.effects.perceptual_scale {
        track.transform.eval_perceptual_scale(q_f)
    } else {
        track.transform.sample(q_f)
    };
    if let Some(mp) = &track.motion_path {
        if let Some((mx, my, opt_deg)) = mp.sample(q_f) {
            tf.tx += mx;
            tf.ty += my;
            if let Some(deg) = opt_deg {
                tf.rot_deg += deg;
            }
        }
    }
    if let Some(osc) = &track.oscillate {
        let t_sec = q_f / fps.max(1.0);
        let phase = osc.phase_deg.to_radians();
        let tau = std::f32::consts::TAU;
        if osc.tx_amp.abs() > 1e-4 {
            tf.tx += osc.tx_amp * (tau * osc.tx_hz * t_sec + phase).sin();
        }
        if osc.ty_amp.abs() > 1e-4 {
            tf.ty += osc.ty_amp * (tau * osc.ty_hz * t_sec + phase).sin();
        }
        if osc.rot_amp_deg.abs() > 1e-4 {
            tf.rot_deg += osc.rot_amp_deg * (tau * osc.rot_hz * t_sec + phase).sin();
        }
        if osc.spin_deg_per_sec.abs() > 1e-4 {
            tf.rot_deg += osc.spin_deg_per_sec * t_sec;
        }
        let w_hz = if osc.wiggle_hz > 1e-4 { osc.wiggle_hz } else { 1.2 };
        let w_oct = if osc.wiggle_octaves == 0 { 2 } else { osc.wiggle_octaves };
        let w_seed = if osc.wiggle_seed == 0 { 2026 } else { osc.wiggle_seed };
        if osc.wiggle_amp_px.abs() > 1e-4 {
            tf.tx += crate::timeline::Oscillate2D::fbm_wiggle_1d(t_sec, w_hz, w_oct, w_seed) * osc.wiggle_amp_px;
            tf.ty += crate::timeline::Oscillate2D::fbm_wiggle_1d(t_sec + 11.7, w_hz * 1.07, w_oct, w_seed.wrapping_add(1)) * osc.wiggle_amp_px;
        }
        if osc.wiggle_rot_deg.abs() > 1e-4 {
            tf.rot_deg += crate::timeline::Oscillate2D::fbm_wiggle_1d(t_sec + 23.4, w_hz * 0.91, w_oct, w_seed.wrapping_add(2)) * osc.wiggle_rot_deg;
        }
        if osc.wiggle_scale_amp.abs() > 1e-4 {
            let ds = crate::timeline::Oscillate2D::fbm_wiggle_1d(t_sec + 37.9, w_hz * 0.78, w_oct, w_seed.wrapping_add(3)) * osc.wiggle_scale_amp;
            tf.sx = (tf.sx + ds).max(0.05);
            tf.sy = (tf.sy + ds).max(0.05);
        }
        if osc.scale_amp.abs() > 1e-4 {
            let ds = 1.0 + osc.scale_amp * (tau * osc.scale_hz * t_sec + phase).sin();
            tf.sx *= ds.max(0.05);
            tf.sy *= ds.max(0.05);
        }
        if osc.opacity_amp.abs() > 1e-4 {
            tf.opacity = (tf.opacity + osc.opacity_amp * (tau * osc.opacity_hz * t_sec + phase).sin())
                .clamp(0.0, 1.0);
        }
    }
    let local_affine = tf.to_affine();
    let local_opacity = tf.opacity.clamp(0.0, 1.0);

    let (parent_affine, parent_opacity, parent_visible) = match &track.parent_id {
        Some(pid) => {
            let (base_pid, opt_bone) = match pid.split_once("::") {
                Some((r, b)) => (r, Some(b)),
                None => (pid.as_str(), None),
            };
            let (mut pa, po, pv) = eval_track_hierarchy(base_pid, frame_f, fps, track_map, cache, depth + 1);
            if let Some(bone_id) = opt_bone {
                if let Some(parent_track) = track_map.get(base_pid) {
                    if let TrackKind::Rigged { rig, .. } = &parent_track.content {
                        let solved = rig.evaluate_at_fps(frame_f, fps.max(1.0).round() as u32);
                        if let Some(bone) = solved.get(bone_id) {
                            pa = pa.then_after(bone.world_affine);
                        }
                    }
                }
            }
            (pa, po, pv)
        }
        None => (Affine2D::identity(), 1.0, true),
    };

    let result = (
        parent_affine.then_after(local_affine),
        parent_opacity * local_opacity,
        parent_visible && track.visible && in_range,
    );
    cache.insert(id.to_owned(), result);
    result
}

fn fill_solid_rgba(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
    for px in out.chunks_exact_mut(4) {
        px.copy_from_slice(&rgba);
    }
    out
}

/// 程序化生宣纸纹理生成（确定性哈希 + 纤维方向调制，保证零闪烁且支持锁屏/锁世界）。
fn generate_xuan_paper_rgba(
    w: u32,
    h: u32,
    base: [u8; 4],
    strength: f32,
    offset_x: f32,
    offset_y: f32,
) -> Vec<u8> {
    let wi = w as usize;
    let hi = h as usize;
    let mut out = vec![0u8; wi * hi * 4];
    if wi == 0 || hi == 0 {
        return out;
    }
    let s = strength.clamp(0.0, 1.0);
    let row_bytes = wi * 4;
    let render_band = |start_y: usize, band: &mut [u8]| {
        for (local_y, row_slice) in band.chunks_exact_mut(row_bytes).enumerate() {
            let wy = (start_y + local_y) as f32 + offset_y;
            for x in 0..wi {
                let wx = x as f32 + offset_x;
                // 多频柔和宣纸纤维 + 微妙帘纹
                let n1 = value_noise_2d(wx * 0.045, wy * 0.045);
                let n2 = value_noise_2d(wx * 0.18, wy * 0.06);
                let n3 = value_noise_2d(wx * 0.55, wy * 0.55);
                let fiber = (n1 * 0.50 + n2 * 0.30 + n3 * 0.20) - 0.5;
                let delta = fiber * 28.0 * s;
                let off = x * 4;
                row_slice[off] = (base[0] as f32 + delta).clamp(0.0, 255.0) as u8;
                row_slice[off + 1] = (base[1] as f32 + delta * 0.96).clamp(0.0, 255.0) as u8;
                row_slice[off + 2] = (base[2] as f32 + delta * 0.88).clamp(0.0, 255.0) as u8;
                row_slice[off + 3] = base[3];
            }
        }
    };
    if hi >= 256 {
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(2, 8);
        let band_rows = hi.div_ceil(workers);
        let band_bytes = band_rows * row_bytes;
        std::thread::scope(|scope| {
            for (idx, band) in out.chunks_mut(band_bytes).enumerate() {
                let start_y = idx * band_rows;
                scope.spawn(move || render_band(start_y, band));
            }
        });
    } else {
        render_band(0, &mut out);
    }
    out
}

#[inline]
fn hash_2d(ix: i32, iy: i32) -> f32 {
    let mut n = (ix as u32)
        .wrapping_mul(374_761_393)
        .wrapping_add((iy as u32).wrapping_mul(668_265_263));
    n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
    n ^= n >> 16;
    (n & 0x00FF_FFFF) as f32 / 16_777_215.0
}

fn value_noise_2d(x: f32, y: f32) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let a = hash_2d(ix, iy);
    let b = hash_2d(ix + 1, iy);
    let c = hash_2d(ix, iy + 1);
    let d = hash_2d(ix + 1, iy + 1);
    (a + (b - a) * ux) * (1.0 - uy) + (c + (d - c) * ux) * uy
}

fn select_cel(cels: &[CelFrame], frame: u32, loop_mode: LoopMode) -> Option<&CelFrame> {
    if cels.is_empty() {
        return None;
    }
    let total_hold: u32 = cels.iter().map(|c| c.hold.max(1)).sum();
    if total_hold == 0 {
        return cels.first();
    }
    let local_f = match loop_mode {
        LoopMode::HoldLast => frame.min(total_hold - 1),
        LoopMode::Loop => frame % total_hold,
        LoopMode::PingPong => {
            if total_hold <= 1 {
                0
            } else {
                let period = (total_hold - 1) * 2;
                let m = frame % period;
                if m < total_hold {
                    m
                } else {
                    period - m
                }
            }
        }
    };
    let mut acc = 0u32;
    for cel in cels {
        acc += cel.hold.max(1);
        if local_f < acc {
            return Some(cel);
        }
    }
    cels.last()
}

type MorphSample = (Vec<[f32; 2]>, [u8; 4], Option<[u8; 4]>, f32);

fn sample_morph(keyframes: &[MorphKeyframe], frame: f32, closed: bool) -> Option<MorphSample> {
    if keyframes.is_empty() {
        return None;
    }
    if frame <= keyframes[0].frame || keyframes.len() == 1 {
        let k = &keyframes[0];
        return Some((k.points.clone(), k.fill, k.stroke, k.stroke_width));
    }
    let last = &keyframes[keyframes.len() - 1];
    if frame >= last.frame {
        return Some((
            last.points.clone(),
            last.fill,
            last.stroke,
            last.stroke_width,
        ));
    }
    for pair in keyframes.windows(2) {
        let a = &pair[0];
        let b = &pair[1];
        if frame >= a.frame && frame <= b.frame {
            let u = ((frame - a.frame) / (b.frame - a.frame).max(1e-6)).clamp(0.0, 1.0);
            let t = a.easing.eval(u);
            let (pa, pb) = if closed && a.points.len() >= 3 && b.points.len() >= 3 {
                let target_n = a.points.len().max(b.points.len()).max(32);
                let ra = resample_closed_polyline(&a.points, target_n);
                let rb = resample_closed_polyline(&b.points, target_n);
                let aligned_b = align_closed_polyline(&ra, &rb);
                (ra, aligned_b)
            } else {
                let target_n = a.points.len().max(b.points.len()).max(2);
                (
                    resample_points(&a.points, target_n),
                    resample_points(&b.points, target_n),
                )
            };
            let pts: Vec<[f32; 2]> = pa
                .iter()
                .zip(pb.iter())
                .map(|(p0, p1)| p0.lerp(p1, t))
                .collect();
            let fill = lerp_rgba(a.fill, b.fill, t);
            let stroke = match (a.stroke, b.stroke) {
                (Some(s0), Some(s1)) => Some(lerp_rgba(s0, s1, t)),
                (Some(s0), None) => Some(s0),
                (None, Some(s1)) => Some(s1),
                (None, None) => None,
            };
            let sw = a.stroke_width.lerp(&b.stroke_width, t);
            return Some((pts, fill, stroke, sw));
        }
    }
    None
}

fn resample_points(pts: &[[f32; 2]], count: usize) -> Vec<[f32; 2]> {
    if pts.is_empty() || count == 0 {
        return Vec::new();
    }
    if pts.len() == 1 || count == 1 {
        return vec![pts[0]; count];
    }
    let mut cum = Vec::with_capacity(pts.len());
    cum.push(0.0f32);
    for w in pts.windows(2) {
        let dx = w[1][0] - w[0][0];
        let dy = w[1][1] - w[0][1];
        cum.push(cum[cum.len() - 1] + (dx * dx + dy * dy).sqrt());
    }
    let total = *cum.last().unwrap_or(&0.0);
    if total < 1e-6 {
        return vec![pts[0]; count];
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let target = total * (i as f32 / (count - 1) as f32);
        let mut seg = 0usize;
        while seg + 1 < cum.len() && cum[seg + 1] < target {
            seg += 1;
        }
        if seg + 1 >= pts.len() {
            out.push(pts[pts.len() - 1]);
        } else {
            let span = (cum[seg + 1] - cum[seg]).max(1e-6);
            let u = ((target - cum[seg]) / span).clamp(0.0, 1.0);
            out.push(pts[seg].lerp(&pts[seg + 1], u));
        }
    }
    out
}

/// 闭合轮廓等弧长重采样（包含末点回到起点的闭合边，避免 Match Cut 轮廓缺口）。
fn resample_closed_polyline(pts: &[[f32; 2]], count: usize) -> Vec<[f32; 2]> {
    if pts.len() < 2 || count == 0 {
        return pts.to_vec();
    }
    let n = pts.len();
    let mut cum = Vec::with_capacity(n + 1);
    cum.push(0.0f32);
    for i in 0..n {
        let p0 = pts[i];
        let p1 = pts[(i + 1) % n];
        cum.push(cum[i] + (p1[0] - p0[0]).hypot(p1[1] - p0[1]));
    }
    let total = *cum.last().unwrap_or(&0.0);
    if total < 1e-6 {
        return vec![pts[0]; count];
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let target = total * (i as f32 / count as f32);
        let mut seg = 0usize;
        while seg + 1 < cum.len() && cum[seg + 1] < target {
            seg += 1;
        }
        let seg = seg.min(n - 1);
        let span = (cum[seg + 1] - cum[seg]).max(1e-6);
        let u = ((target - cum[seg]) / span).clamp(0.0, 1.0);
        out.push(pts[seg].lerp(&pts[(seg + 1) % n], u));
    }
    out
}

/// 闭合轮廓最优相位与绕向对齐（枚举循环移位与正反绕向，最小化顶点总移动距离平方，杜绝变形扭结）。
fn align_closed_polyline(a: &[[f32; 2]], b: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let n = a.len();
    if n == 0 || b.len() != n {
        return b.to_vec();
    }
    let mut best_cost = f32::INFINITY;
    let mut best_shift = 0usize;
    let mut best_rev = false;
    for rev in [false, true] {
        for shift in 0..n {
            let mut cost = 0.0f32;
            for i in 0..n {
                let bi = if rev {
                    (n + shift - i) % n
                } else {
                    (i + shift) % n
                };
                let dx = a[i][0] - b[bi][0];
                let dy = a[i][1] - b[bi][1];
                cost += dx * dx + dy * dy;
                if cost >= best_cost {
                    break;
                }
            }
            if cost < best_cost {
                best_cost = cost;
                best_shift = shift;
                best_rev = rev;
            }
        }
    }
    (0..n)
        .map(|i| {
            let bi = if best_rev {
                (n + best_shift - i) % n
            } else {
                (i + best_shift) % n
            };
            b[bi]
        })
        .collect()
}

fn lerp_rgba(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t).clamp(0.0, 255.0) as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t).clamp(0.0, 255.0) as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t).clamp(0.0, 255.0) as u8,
        (a[3] as f32 + (b[3] as f32 - a[3] as f32) * t).clamp(0.0, 255.0) as u8,
    ]
}

fn rasterize_rig(buf: &mut [u8], w: u32, h: u32, rig: &Rig2D, frame: f32, fps: f32) {
    let pose = rig.evaluate_at_fps(frame, fps.round().max(1.0) as u32);
    let needs_bind_pose = rig.attachments.iter().any(|a| {
        matches!(
            a.visual,
            BoneAttachmentShape::TexturedMesh { .. } | BoneAttachmentShape::SkinnedVector { .. }
        )
    });
    let bind_pose = if needs_bind_pose {
        Some(rig.evaluate_bind_pose())
    } else {
        None
    };
    let mut order: Vec<usize> = (0..rig.attachments.len()).collect();
    order.sort_by_key(|&i| (rig.attachments[i].z_order_at(frame), i));

    for idx in order {
        let att = &rig.attachments[idx];
        if let BoneAttachmentShape::TexturedMesh {
            file_path,
            rgba_b64,
            width,
            height,
            bone_ids,
            x,
            y,
            scale_x,
            scale_y,
            grid_cols,
            grid_rows,
            weight_falloff,
            max_influences,
            custom_mesh,
            preserve_volume,
            frame_texture_paths,
        } = &att.visual
        {
            let active_path = if !frame_texture_paths.is_empty() {
                let fidx = (frame.max(0.0).round() as usize).min(frame_texture_paths.len() - 1);
                Some(frame_texture_paths[fidx].as_str())
            } else {
                file_path.as_deref()
            };
            if let (Some(bp), Some(img)) = (
                bind_pose.as_ref(),
                load_bitmap_source(active_path, rgba_b64.as_deref(), *width, *height),
            ) {
                let mesh = match custom_mesh {
                    Some(cm) => cm.clone(),
                    None => crate::mesh_skinning::build_auto_grid_mesh(
                        img.width,
                        img.height,
                        &img.pixels,
                        *x,
                        *y,
                        *scale_x,
                        *scale_y,
                        *grid_cols,
                        *grid_rows,
                    ),
                };
                let weights = if mesh.weights.len() == mesh.vertices.len()
                    && mesh.weights.iter().any(|w| !w.is_empty())
                {
                    mesh.weights
                } else {
                    crate::mesh_skinning::compute_auto_bone_weights(
                        &mesh.vertices,
                        bp,
                        bone_ids,
                        *weight_falloff,
                        *max_influences,
                    )
                };
                let deformed = if *preserve_volume {
                    crate::mesh_skinning::deform_vertices_dqs(&mesh.vertices, &weights, bp, &pose)
                } else {
                    crate::mesh_skinning::deform_vertices_lbs(&mesh.vertices, &weights, bp, &pose)
                };
                crate::mesh_skinning::rasterize_textured_mesh(
                    buf,
                    w,
                    h,
                    &deformed,
                    &mesh.uvs,
                    &mesh.indices,
                    &img.pixels,
                    img.width,
                    img.height,
                    1.0,
                );
            }
            continue;
        }
        if let BoneAttachmentShape::SkinnedVector {
            points,
            closed,
            bone_ids,
            weight_falloff,
            max_influences,
            subdivisions,
            preserve_volume,
            fill,
            stroke,
            stroke_width,
        } = &att.visual
        {
            if let Some(bp) = bind_pose.as_ref() {
                if points.len() >= 2 {
                    let weights = crate::mesh_skinning::compute_auto_bone_weights(
                        points,
                        bp,
                        bone_ids,
                        *weight_falloff,
                        *max_influences,
                    );
                    let deformed = if *preserve_volume {
                        crate::mesh_skinning::deform_vertices_dqs(points, &weights, bp, &pose)
                    } else {
                        crate::mesh_skinning::deform_vertices_lbs(points, &weights, bp, &pose)
                    };
                    let curve = crate::mesh_skinning::subdivide_catmull_rom(
                        &deformed,
                        *closed,
                        *subdivisions,
                    );
                    if *closed {
                        let fill_rgba = fill.unwrap_or([0, 0, 0, 0]);
                        rasterize_polygon(buf, w, h, &curve, fill_rgba, *stroke, *stroke_width);
                    } else if let Some(sc) = stroke {
                        if *stroke_width > 0.0 && sc[3] > 0 && curve.len() >= 2 {
                            let r = *stroke_width * 0.5;
                            for seg in curve.windows(2) {
                                rasterize_capsule(
                                    buf, w, h, seg[0][0], seg[0][1], seg[1][0], seg[1][1], r, r,
                                    *sc,
                                );
                            }
                        }
                    }
                }
            }
            continue;
        }
        if let BoneAttachmentShape::SkinnedRibbon {
            bone_ids,
            width_start,
            width_end,
            color,
            stroke,
            stroke_width,
        } = &att.visual
        {
            rasterize_skinned_ribbon(
                buf,
                w,
                h,
                &pose,
                bone_ids,
                *width_start,
                *width_end,
                *color,
                *stroke,
                *stroke_width,
            );
            continue;
        }
        let Some(bone) = pose.get(&att.bone_id) else {
            continue;
        };
        match &att.visual {
            BoneAttachmentShape::SkinnedRibbon { .. }
            | BoneAttachmentShape::TexturedMesh { .. }
            | BoneAttachmentShape::SkinnedVector { .. } => {}
            BoneAttachmentShape::JointPatch {
                offset_x,
                offset_y,
                radius,
                color,
                feather,
            } => {
                let (cx, cy) = bone.world_affine.transform_point(*offset_x, *offset_y);
                let r = radius.max(0.5);
                let f = feather.clamp(0.0, r);
                let x0 = ((cx - r - 1.5).floor() as i32).clamp(0, w as i32) as u32;
                let x1 = ((cx + r + 1.5).ceil() as i32).clamp(0, w as i32) as u32;
                let y0 = ((cy - r - 1.5).floor() as i32).clamp(0, h as i32) as u32;
                let y1 = ((cy + r + 1.5).ceil() as i32).clamp(0, h as i32) as u32;
                let inner_r = (r - f).max(0.0);
                for py in y0..y1 {
                    let dy = py as f32 + 0.5 - cy;
                    for px in x0..x1 {
                        let dx = px as f32 + 0.5 - cx;
                        let dist = (dx * dx + dy * dy).sqrt();
                        if dist <= r {
                            let cov = if f > 1e-3 && dist > inner_r {
                                ((r - dist) / f).clamp(0.0, 1.0)
                            } else {
                                1.0
                            };
                            blend_pixel_src_over(buf, w, px, py, *color, cov);
                        }
                    }
                }
            }
            BoneAttachmentShape::SmearArc {
                trail_frames,
                min_speed_px,
                bone_t,
                width,
                color,
            } => {
                if frame >= 0.5 && *trail_frames > 0.25 && color[3] > 0 {
                    let fps_u = fps.round().max(1.0) as u32;
                    let t_bone = bone_t.clamp(0.0, 1.0);
                    let cur_x = bone.start_x + (bone.end_x - bone.start_x) * t_bone;
                    let cur_y = bone.start_y + (bone.end_y - bone.start_y) * t_bone;
                    let prev_pose = rig.evaluate_at_fps((frame - 1.0).max(0.0), fps_u);
                    if let Some(pb) = prev_pose.get(&att.bone_id) {
                        let px = pb.start_x + (pb.end_x - pb.start_x) * t_bone;
                        let py = pb.start_y + (pb.end_y - pb.start_y) * t_bone;
                        let speed = ((cur_x - px).powi(2) + (cur_y - py).powi(2)).sqrt();
                        if speed >= *min_speed_px {
                            let steps = 5usize;
                            let mut pts = Vec::with_capacity(steps + 1);
                            for s in 0..=steps {
                                let back = *trail_frames * (s as f32 / steps as f32);
                                let sf = (frame - back).max(0.0);
                                let sp = if s == 0 {
                                    [cur_x, cur_y]
                                } else {
                                    let p_map = rig.evaluate_at_fps(sf, fps_u);
                                    if let Some(sb) = p_map.get(&att.bone_id) {
                                        [
                                            sb.start_x + (sb.end_x - sb.start_x) * t_bone,
                                            sb.start_y + (sb.end_y - sb.start_y) * t_bone,
                                        ]
                                    } else {
                                        [cur_x, cur_y]
                                    }
                                };
                                pts.push(sp);
                            }
                            let speed_boost = ((speed - *min_speed_px) / (*min_speed_px + 12.0))
                                .clamp(0.25, 1.0);
                            for s in 0..steps {
                                let fade = 1.0 - (s as f32 / steps as f32);
                                let r0 = (*width * 0.5 * fade).max(1.5);
                                let r1 = (*width * 0.5 * (1.0 - ((s + 1) as f32 / steps as f32)))
                                    .max(0.8);
                                let mut c = *color;
                                c[3] = ((color[3] as f32) * fade * speed_boost)
                                    .clamp(0.0, 255.0) as u8;
                                if c[3] > 2 {
                                    rasterize_capsule(
                                        buf,
                                        w,
                                        h,
                                        pts[s][0],
                                        pts[s][1],
                                        pts[s + 1][0],
                                        pts[s + 1][1],
                                        r0,
                                        r1,
                                        c,
                                    );
                                }
                            }
                        }
                    }
                }
            }
            BoneAttachmentShape::Capsule {
                radius_start,
                radius_end,
                color,
            } => {
                rasterize_capsule(
                    buf,
                    w,
                    h,
                    bone.start_x,
                    bone.start_y,
                    bone.end_x,
                    bone.end_y,
                    *radius_start,
                    *radius_end,
                    *color,
                );
            }
            BoneAttachmentShape::Circle {
                offset_x,
                offset_y,
                radius,
                color,
            } => {
                let (cx, cy) = bone.world_affine.transform_point(*offset_x, *offset_y);
                rasterize_circle(buf, w, h, cx, cy, *radius, *color, None, 0.0);
            }
            BoneAttachmentShape::Polygon {
                points,
                fill,
                stroke,
                stroke_width,
            } => {
                let world_pts: Vec<[f32; 2]> = points
                    .iter()
                    .map(|p| {
                        let (wx, wy) = bone.world_affine.transform_point(p[0], p[1]);
                        [wx, wy]
                    })
                    .collect();
                rasterize_polygon(buf, w, h, &world_pts, *fill, *stroke, *stroke_width);
            }
            BoneAttachmentShape::Sprite {
                file_path,
                rgba_b64,
                width,
                height,
                offset_x,
                offset_y,
                scale_x,
                scale_y,
                anchor_x,
                anchor_y,
                rot_offset_deg,
            } => {
                if let Some(img) = load_bitmap_source(
                    file_path.as_deref(),
                    rgba_b64.as_deref(),
                    *width,
                    *height,
                ) {
                    let ax = img.width as f32 * anchor_x.clamp(0.0, 1.0);
                    let ay = img.height as f32 * anchor_y.clamp(0.0, 1.0);
                    let local_tf = Affine2D::translation(*offset_x, *offset_y)
                        .then_after(Affine2D::rotation_deg(*rot_offset_deg))
                        .then_after(Affine2D::scale(*scale_x, *scale_y))
                        .then_after(Affine2D::translation(-ax, -ay));
                    let sprite_world = bone.world_affine.then_after(local_tf);
                    composite_affine_layer(
                        buf,
                        w,
                        h,
                        &img.pixels,
                        img.width,
                        img.height,
                        None,
                        sprite_world,
                        1.0,
                        BlendMode::SrcOver,
                    );
                }
            }
            BoneAttachmentShape::SlotSprite {
                slots,
                cues,
                default_slot,
                offset_x,
                offset_y,
                scale_x,
                scale_y,
                anchor_x,
                anchor_y,
                rot_offset_deg,
            } => {
                let active_key = rig
                    .active_pose_slot(&att.bone_id, frame)
                    .or_else(|| {
                        cues.iter()
                            .filter(|(cf, _)| *cf <= frame + 1e-4)
                            .max_by(|a, b| a.0.total_cmp(&b.0))
                            .map(|(_, k)| k.as_str())
                    })
                    .or(default_slot.as_deref());
                if let Some(path) = active_key.and_then(|k| slots.get(k)) {
                    if let Some(img) = load_bitmap_source(Some(path.as_str()), None, 0, 0) {
                        let ax = img.width as f32 * anchor_x.clamp(0.0, 1.0);
                        let ay = img.height as f32 * anchor_y.clamp(0.0, 1.0);
                        let local_tf = Affine2D::translation(*offset_x, *offset_y)
                            .then_after(Affine2D::rotation_deg(*rot_offset_deg))
                            .then_after(Affine2D::scale(*scale_x, *scale_y))
                            .then_after(Affine2D::translation(-ax, -ay));
                        let sprite_world = bone.world_affine.then_after(local_tf);
                        composite_affine_layer(
                            buf,
                            w,
                            h,
                            &img.pixels,
                            img.width,
                            img.height,
                            None,
                            sprite_world,
                            1.0,
                            BlendMode::SrcOver,
                        );
                    }
                }
            }
        }
    }
}

/// 2D 多骨骼柔体丝带蒙皮（沿骨骼链提取脊柱并做 Catmull-Rom 平滑细分，消除关节断折）。
#[allow(clippy::too_many_arguments)]
fn rasterize_skinned_ribbon(
    buf: &mut [u8],
    w: u32,
    h: u32,
    pose: &BTreeMap<String, crate::rig::SolvedBone>,
    bone_ids: &[String],
    width_start: f32,
    width_end: f32,
    color: [u8; 4],
    stroke: Option<[u8; 4]>,
    stroke_width: f32,
) {
    let mut spine: Vec<[f32; 2]> = Vec::new();
    let mut last_end: Option<[f32; 2]> = None;
    for bid in bone_ids {
        if let Some(b) = pose.get(bid) {
            let s = [b.start_x, b.start_y];
            if spine.last().map_or(true, |p| (p[0] - s[0]).hypot(p[1] - s[1]) > 0.5) {
                spine.push(s);
            }
            last_end = Some([b.end_x, b.end_y]);
        }
    }
    if let Some(e) = last_end {
        spine.push(e);
    }
    if spine.len() < 2 {
        return;
    }

    // Catmull-Rom 平滑细分（每段 6 个采样点）
    let mut smooth: Vec<[f32; 2]> = Vec::new();
    let segs = spine.len() - 1;
    let sub = 6usize;
    for i in 0..segs {
        let p0 = spine[i.saturating_sub(1)];
        let p1 = spine[i];
        let p2 = spine[i + 1];
        let p3 = spine[(i + 2).min(spine.len() - 1)];
        for s in 0..sub {
            let t = s as f32 / sub as f32;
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
            smooth.push([x, y]);
        }
    }
    smooth.push(*spine.last().unwrap());

    let n = smooth.len();
    let mut left_edge = Vec::with_capacity(n);
    let mut right_edge = Vec::with_capacity(n);
    for i in 0..n {
        let prev = smooth[i.saturating_sub(1)];
        let next = smooth[(i + 1).min(n - 1)];
        let tx = next[0] - prev[0];
        let ty = next[1] - prev[1];
        let len = tx.hypot(ty).max(1e-5);
        let nx = -ty / len;
        let ny = tx / len;
        let u = i as f32 / (n - 1).max(1) as f32;
        let half_w = ((width_start + (width_end - width_start) * u) * 0.5).max(0.5);
        left_edge.push([smooth[i][0] + nx * half_w, smooth[i][1] + ny * half_w]);
        right_edge.push([smooth[i][0] - nx * half_w, smooth[i][1] - ny * half_w]);
    }

    let mut poly = left_edge;
    poly.extend(right_edge.into_iter().rev());
    rasterize_polygon(buf, w, h, &poly, color, stroke, stroke_width);
}

/// 将源图像按画布尺寸自适应绘制到目标缓冲（尺寸一致时零缩放直接拷贝）。
fn blit_fit_rgba(dst: &mut [u8], dw: u32, dh: u32, src: &[u8], sw: u32, sh: u32) {
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return;
    }
    if sw == dw && sh == dh && src.len() == dst.len() {
        dst.copy_from_slice(src);
        return;
    }
    let sx = dw as f32 / sw as f32;
    let sy = dh as f32 / sh as f32;
    let scale = sx.min(sy);
    let ox = (dw as f32 - sw as f32 * scale) * 0.5;
    let oy = (dh as f32 - sh as f32 * scale) * 0.5;
    let affine = Affine2D::translation(ox, oy).then_after(Affine2D::scale(scale, scale));
    composite_affine_layer(dst, dw, dh, src, sw, sh, None, affine, 1.0, BlendMode::SrcOver);
}

fn rasterize_shape(buf: &mut [u8], w: u32, h: u32, shape: &VectorShape) {
    match shape {
        VectorShape::Circle {
            cx,
            cy,
            radius,
            fill,
            stroke,
            stroke_width,
        } => rasterize_circle(buf, w, h, *cx, *cy, *radius, *fill, *stroke, *stroke_width),
        VectorShape::Ellipse {
            cx,
            cy,
            rx,
            ry,
            rot_deg,
            fill,
            stroke,
            stroke_width,
        } => rasterize_ellipse(
            buf,
            w,
            h,
            *cx,
            *cy,
            *rx,
            *ry,
            *rot_deg,
            *fill,
            *stroke,
            *stroke_width,
        ),
        VectorShape::Capsule {
            x0,
            y0,
            x1,
            y1,
            r0,
            r1,
            color,
        } => rasterize_capsule(buf, w, h, *x0, *y0, *x1, *y1, *r0, *r1, *color),
        VectorShape::Polygon {
            points,
            fill,
            stroke,
            stroke_width,
        } => rasterize_polygon(buf, w, h, points, *fill, *stroke, *stroke_width),
        VectorShape::Polyline {
            points,
            width_start,
            width_end,
            color,
        } => rasterize_polyline(buf, w, h, points, *width_start, *width_end, *color),
        VectorShape::DashedPolyline {
            points,
            width_start,
            width_end,
            color,
            dash_length,
            dash_gap,
            dash_offset,
        } => rasterize_dashed_polyline(
            buf,
            w,
            h,
            points,
            *width_start,
            *width_end,
            *color,
            *dash_length,
            *dash_gap,
            *dash_offset,
        ),
        VectorShape::RoundedRect {
            x,
            y,
            w: rw,
            h: rh,
            rx,
            fill,
            stroke,
            stroke_width,
        } => rasterize_rounded_rect(
            buf,
            w,
            h,
            *x,
            *y,
            *rw,
            *rh,
            *rx,
            *fill,
            *stroke,
            *stroke_width,
        ),
        VectorShape::Ring {
            cx,
            cy,
            radius,
            thickness,
            start_deg,
            end_deg,
            fill,
        } => rasterize_ring(
            buf,
            w,
            h,
            *cx,
            *cy,
            *radius,
            *thickness,
            *start_deg,
            *end_deg,
            *fill,
        ),
        VectorShape::BrushStroke {
            points,
            width,
            color,
            medium,
            seed,
        } => rasterize_brush_stroke(buf, w, h, points, *width, *color, *medium, *seed),
        VectorShape::TaperedStroke {
            points,
            widths,
            color,
            closed,
            taper_start,
            taper_end,
            roughness,
            seed,
        } => rasterize_tapered_stroke(
            buf,
            w,
            h,
            points,
            widths,
            *color,
            *closed,
            *taper_start,
            *taper_end,
            *roughness,
            *seed,
        ),
        VectorShape::GradientPolygon {
            points,
            p0,
            p1,
            radial,
            stops,
            stroke,
            stroke_width,
        } => rasterize_gradient_polygon(
            buf,
            w,
            h,
            points,
            *p0,
            *p1,
            *radial,
            stops,
            *stroke,
            *stroke_width,
        ),
    }
}

/// 抗锯齿线性/径向多色标渐变多边形光栅化器（2×2 超采样边缘抗锯齿 + 可选描边）。
#[allow(clippy::too_many_arguments)]
fn rasterize_gradient_polygon(
    buf: &mut [u8],
    w: u32,
    h: u32,
    points: &[[f32; 2]],
    p0: [f32; 2],
    p1: [f32; 2],
    radial: bool,
    stops: &[(f32, [u8; 4])],
    stroke: Option<[u8; 4]>,
    stroke_width: f32,
) {
    if points.len() < 3 || stops.is_empty() {
        return;
    }
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for p in points {
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    let ix1_i = (max_x.ceil() as i32 + 1).min(w as i32 - 1);
    let iy1_i = (max_y.ceil() as i32 + 1).min(h as i32 - 1);
    if ix1_i < 0 || iy1_i < 0 {
        return;
    }
    let ix0 = (min_x.floor() as i32 - 1).max(0) as u32;
    let iy0 = (min_y.floor() as i32 - 1).max(0) as u32;
    let ix1 = ix1_i as u32;
    let iy1 = iy1_i as u32;
    if ix0 > ix1 || iy0 > iy1 {
        return;
    }

    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let len_sq = (dx * dx + dy * dy).max(1e-4);
    let rad = len_sq.sqrt();

    // 保证色标按位置升序，并预计算 256 槽 1D 渐变查找表
    let mut sorted_stops: Vec<(f32, [u8; 4])> = stops.to_vec();
    sorted_stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    const RAMP_N: usize = 256;
    let mut ramp = [[0u8; 4]; RAMP_N];
    let last_stop = sorted_stops[sorted_stops.len() - 1];
    for (i, slot) in ramp.iter_mut().enumerate() {
        let tc = (i as f32) / ((RAMP_N - 1) as f32);
        *slot = if sorted_stops.len() == 1 || tc <= sorted_stops[0].0 {
            sorted_stops[0].1
        } else if tc >= last_stop.0 {
            last_stop.1
        } else {
            let mut out_c = last_stop.1;
            for pair in sorted_stops.windows(2) {
                let (t0, c0) = pair[0];
                let (t1, c1) = pair[1];
                if tc <= t1 {
                    let f = ((tc - t0) / (t1 - t0).max(1e-5)).clamp(0.0, 1.0);
                    out_c = [
                        (c0[0] as f32 + (c1[0] as f32 - c0[0] as f32) * f).round() as u8,
                        (c0[1] as f32 + (c1[1] as f32 - c0[1] as f32) * f).round() as u8,
                        (c0[2] as f32 + (c1[2] as f32 - c0[2] as f32) * f).round() as u8,
                        (c0[3] as f32 + (c1[3] as f32 - c0[3] as f32) * f).round() as u8,
                    ];
                    break;
                }
            }
            out_c
        };
    }

    // 2×2 超采样扫描线求交填充：O(H * 2N + filled_pixels)
    let span_w = (ix1 - ix0 + 1) as usize;
    let mut cov_row = vec![0u8; span_w];
    let mut xs: Vec<f32> = Vec::with_capacity(points.len());
    let n = points.len();
    let ix0_f = ix0 as f32;
    let inv_rad = 1.0 / rad.max(1e-4);
    let inv_len_sq = 1.0 / len_sq;
    let ramp_max = (RAMP_N - 1) as f32;

    for y in iy0..=iy1 {
        cov_row.fill(0);
        for &oy in &[0.25f32, 0.75f32] {
            let py = y as f32 + oy;
            xs.clear();
            let mut j = n - 1;
            for i in 0..n {
                let yi = points[i][1];
                let yj = points[j][1];
                if (yi > py) != (yj > py) {
                    let xi = points[i][0];
                    let xj = points[j][0];
                    xs.push((xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi);
                }
                j = i;
            }
            if xs.len() < 2 {
                continue;
            }
            xs.sort_unstable_by(|a, b| a.total_cmp(b));
            let mut k = 0;
            while k + 1 < xs.len() {
                let xl = xs[k];
                let xr = xs[k + 1];
                let s0 = (xl - 0.25 - ix0_f).ceil().max(0.0) as usize;
                let e0 = (xr - 0.25 - ix0_f).ceil().clamp(0.0, span_w as f32) as usize;
                for c in &mut cov_row[s0.min(span_w)..e0] {
                    *c += 1;
                }
                let s1 = (xl - 0.75 - ix0_f).ceil().max(0.0) as usize;
                let e1 = (xr - 0.75 - ix0_f).ceil().clamp(0.0, span_w as f32) as usize;
                for c in &mut cov_row[s1.min(span_w)..e1] {
                    *c += 1;
                }
                k += 2;
            }
        }

        let py = y as f32 + 0.5;
        let py_dy = (py - p0[1]) * dy;
        let py_off = py - p0[1];
        let py_off2 = py_off * py_off;
        for (ox_i, &hits) in cov_row.iter().enumerate() {
            if hits == 0 {
                continue;
            }
            let x = ix0 + ox_i as u32;
            let px = x as f32 + 0.5;
            let t = if radial {
                let px_off = px - p0[0];
                ((px_off * px_off + py_off2).sqrt() * inv_rad).clamp(0.0, 1.0)
            } else {
                (((px - p0[0]) * dx + py_dy) * inv_len_sq).clamp(0.0, 1.0)
            };
            let c = ramp[(t * ramp_max).round() as usize];
            if c[3] > 0 {
                blend_pixel_src_over(buf, w, x, y, c, hits as f32 * 0.25);
            }
        }
    }

    if let Some(sc) = stroke {
        if sc[3] > 0 && stroke_width > 0.0 {
            let mut closed_pts = points.to_vec();
            closed_pts.push(points[0]);
            rasterize_polyline(buf, w, h, &closed_pts, stroke_width, stroke_width, sc);
        }
    }
}

/// 可变笔压手绘描边（逐点宽度 + 起收笔顺滑收尖 + 确定性边缘粗糙扰动）。
#[allow(clippy::too_many_arguments)]
fn rasterize_tapered_stroke(
    buf: &mut [u8],
    w: u32,
    h: u32,
    points: &[[f32; 2]],
    widths: &[f32],
    color: [u8; 4],
    closed: bool,
    taper_start: f32,
    taper_end: f32,
    roughness: f32,
    seed: u64,
) {
    if points.len() < 2 || color[3] == 0 {
        return;
    }
    let mut pts: Vec<[f32; 2]> = points.to_vec();
    let default_w = widths.last().copied().unwrap_or(6.0).max(0.5);
    let mut ws: Vec<f32> = (0..points.len())
        .map(|i| widths.get(i).copied().unwrap_or(default_w).max(0.4))
        .collect();
    if closed && pts.len() >= 3 {
        pts.push(pts[0]);
        ws.push(ws[0]);
    }

    let mut cum = Vec::with_capacity(pts.len());
    cum.push(0.0f32);
    let mut total_len = 0.0f32;
    for seg in pts.windows(2) {
        total_len += (seg[1][0] - seg[0][0]).hypot(seg[1][1] - seg[0][1]);
        cum.push(total_len);
    }
    if total_len < 1e-4 {
        let r = ws[0] * 0.5;
        rasterize_circle(buf, w, h, pts[0][0], pts[0][1], r, color, None, 0.0);
        return;
    }

    let steps = ((total_len / 2.5).ceil() as usize).clamp(2, 1024);
    let ts = taper_start.clamp(0.0, 0.45);
    let te = taper_end.clamp(0.0, 0.45);
    let rough = roughness.clamp(0.0, 1.0);

    let sample_at = |u: f32, idx: usize| -> ([f32; 2], f32) {
        let target = total_len * u;
        let mut seg = 0usize;
        while seg + 1 < cum.len() && cum[seg + 1] < target {
            seg += 1;
        }
        let seg = seg.min(pts.len() - 2);
        let span = (cum[seg + 1] - cum[seg]).max(1e-5);
        let f = ((target - cum[seg]) / span).clamp(0.0, 1.0);
        let mut px = pts[seg][0] + (pts[seg + 1][0] - pts[seg][0]) * f;
        let mut py = pts[seg][1] + (pts[seg + 1][1] - pts[seg][1]) * f;
        let mut base_w = ws[seg] + (ws[seg + 1] - ws[seg]) * f;

        if !closed {
            if ts > 1e-4 && u < ts {
                let s = (u / ts).clamp(0.0, 1.0);
                let smooth = s * s * (3.0 - 2.0 * s);
                base_w *= 0.12 + 0.88 * smooth;
            }
            if te > 1e-4 && u > 1.0 - te {
                let s = ((1.0 - u) / te).clamp(0.0, 1.0);
                let smooth = s * s * (3.0 - 2.0 * s);
                base_w *= 0.12 + 0.88 * smooth;
            }
        }
        if rough > 0.005 {
            let h1 = ((idx as u32).wrapping_mul(747796405) ^ (seed as u32).wrapping_mul(2891336453)).wrapping_mul(277803737);
            let h2 = h1.rotate_left(13).wrapping_mul(2246822519);
            let n1 = ((h1 & 0xFFFF) as f32 / 32768.0) - 1.0;
            let n2 = ((h2 & 0xFFFF) as f32 / 32768.0) - 1.0;
            base_w *= (1.0 + n1 * rough * 0.28).max(0.25);
            px += n1 * rough * base_w * 0.14;
            py += n2 * rough * base_w * 0.14;
        }
        ([px, py], (base_w * 0.5).max(0.35))
    };

    let (mut prev_p, mut prev_r) = sample_at(0.0, 0);
    for i in 1..=steps {
        let u = i as f32 / steps as f32;
        let (cur_p, cur_r) = sample_at(u, i);
        rasterize_capsule(buf, w, h, prev_p[0], prev_p[1], cur_p[0], cur_p[1], prev_r, cur_r, color);
        prev_p = cur_p;
        prev_r = cur_r;
    }
}

/// 程序化原生媒介手绘笔触光栅化（水墨/水彩/马克笔/油画/铅笔）。
#[allow(clippy::too_many_arguments)]
fn rasterize_brush_stroke(
    buf: &mut [u8],
    w: u32,
    h: u32,
    points: &[[f32; 2]],
    width: f32,
    color: [u8; 4],
    medium: BrushMedium,
    seed: u32,
) {
    if points.len() < 2 || width <= 0.2 || color[3] == 0 {
        return;
    }
    let mut cum = Vec::with_capacity(points.len());
    cum.push(0.0f32);
    let mut total_len = 0.0f32;
    for seg in points.windows(2) {
        total_len += (seg[1][0] - seg[0][0]).hypot(seg[1][1] - seg[0][1]);
        cum.push(total_len);
    }
    if total_len < 1e-3 {
        return;
    }
    let hash01 = |i: u32, j: u32| -> f32 {
        let mut x = i.wrapping_mul(374_761_393)
            ^ j.wrapping_mul(668_265_263)
            ^ seed.wrapping_mul(2_246_822_519);
        x = (x ^ (x >> 13)).wrapping_mul(1_274_126_177);
        ((x ^ (x >> 16)) & 0xFFFF) as f32 / 65535.0
    };

    let step = (width * 0.18).clamp(1.2, 4.5);
    let steps = (total_len / step).ceil().max(2.0) as usize;
    let base_r = (width * 0.5).max(0.8);

    for si in 0..=steps {
        let frac = si as f32 / steps as f32;
        let s = frac * total_len;
        let mut seg_i = cum.partition_point(|&d| d < s).saturating_sub(1);
        if seg_i >= points.len() - 1 {
            seg_i = points.len() - 2;
        }
        let seg_len = (cum[seg_i + 1] - cum[seg_i]).max(1e-5);
        let lf = ((s - cum[seg_i]) / seg_len).clamp(0.0, 1.0);
        let p0 = points[seg_i];
        let p1 = points[seg_i + 1];
        let cx = p0[0] + (p1[0] - p0[0]) * lf;
        let cy = p0[1] + (p1[1] - p0[1]) * lf;
        let ang = (p1[1] - p0[1]).atan2(p1[0] - p0[0]);
        let (sin_a, cos_a) = ang.sin_cos();
        let nx = -sin_a;
        let ny = cos_a;

        let taper = match medium {
            BrushMedium::Ink => {
                let head = (frac / 0.14).clamp(0.28, 1.0);
                let tail = ((1.0 - frac) / 0.22).clamp(0.16, 1.0);
                head.min(tail) * (0.9 + 0.14 * (frac * 14.0).sin())
            }
            BrushMedium::Watercolor => 0.85 + 0.22 * (frac * 9.0 + seed as f32).sin(),
            BrushMedium::Marker => 1.0,
            BrushMedium::Oil => 0.78 + 0.25 * (frac * 6.0).sin().abs(),
            BrushMedium::Pencil => 0.7 + 0.3 * hash01(si as u32, 3),
        };
        let r = (base_r * taper).max(0.7);
        let pad = r + 2.5;
        let x0 = ((cx - pad).floor() as i32).clamp(0, w as i32) as u32;
        let x1 = ((cx + pad).ceil() as i32).clamp(0, w as i32) as u32;
        let y0 = ((cy - pad).floor() as i32).clamp(0, h as i32) as u32;
        let y1 = ((cy + pad).ceil() as i32).clamp(0, h as i32) as u32;

        for py in y0..y1 {
            let dy = py as f32 + 0.5 - cy;
            for px in x0..x1 {
                let dx = px as f32 + 0.5 - cx;
                let along = dx * cos_a + dy * sin_a;
                let across = dx * nx + dy * ny;
                let dist = dx.hypot(dy);
                let mut col = color;
                let cov = match medium {
                    BrushMedium::Ink => {
                        let edge = (r + 0.6 - dist).clamp(0.0, 1.0);
                        if edge <= 0.0 {
                            0.0
                        } else {
                            let bristle_id = ((across / r.max(1.0) + 1.0) * 7.0) as u32;
                            let dry = if frac > 0.58 && hash01(bristle_id, seed) > (1.35 - frac * 0.75) {
                                0.22
                            } else {
                                1.0
                            };
                            edge * dry * 0.65
                        }
                    }
                    BrushMedium::Watercolor => {
                        let norm = dist / r.max(0.5);
                        if norm >= 1.15 {
                            0.0
                        } else {
                            let soft = (1.15 - norm).clamp(0.0, 1.0);
                            let rim = if norm > 0.68 { 1.32 } else { 0.85 };
                            if norm > 0.72 {
                                col[0] = (col[0] as f32 * 0.86) as u8;
                                col[1] = (col[1] as f32 * 0.86) as u8;
                                col[2] = (col[2] as f32 * 0.88) as u8;
                            }
                            (soft * 0.26 * rim).min(0.45)
                        }
                    }
                    BrushMedium::Marker => {
                        let ca = 0.819f32;
                        let sa = 0.573f32;
                        let u_nib = (dx * ca + dy * sa).abs();
                        let v_nib = (-dx * sa + dy * ca).abs();
                        let cu = (r * 0.36 + 0.5 - u_nib).clamp(0.0, 1.0);
                        let cv = (r * 1.05 + 0.5 - v_nib).clamp(0.0, 1.0);
                        cu * cv * 0.32
                    }
                    BrushMedium::Oil => {
                        let edge = (r + 0.5 - dist).clamp(0.0, 1.0);
                        if edge <= 0.0 {
                            0.0
                        } else {
                            let ridge = (across / r.max(1.0) * 6.0).sin() * 0.5 + 0.5;
                            let hi = (ridge * 22.0) as i32 - 8;
                            col[0] = (col[0] as i32 + hi).clamp(0, 255) as u8;
                            col[1] = (col[1] as i32 + hi).clamp(0, 255) as u8;
                            col[2] = (col[2] as i32 + hi).clamp(0, 255) as u8;
                            edge * (0.45 + 0.35 * ridge)
                        }
                    }
                    BrushMedium::Pencil => {
                        let edge = (r + 0.5 - dist).clamp(0.0, 1.0);
                        if edge <= 0.0 {
                            0.0
                        } else {
                            let grain = hash01(px, py);
                            let along_skip = (along.abs() < r * 0.85) as u8 as f32;
                            if grain > 0.38 {
                                edge * along_skip * (0.28 + 0.45 * grain)
                            } else {
                                0.0
                            }
                        }
                    }
                };
                if cov > 0.004 {
                    blend_pixel_src_over(buf, w, px, py, col, cov);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn rasterize_circle(
    buf: &mut [u8],
    w: u32,
    h: u32,
    cx: f32,
    cy: f32,
    radius: f32,
    fill: [u8; 4],
    stroke: Option<[u8; 4]>,
    stroke_width: f32,
) {
    let outer = radius + stroke_width * 0.5 + 1.5;
    let x0 = ((cx - outer).floor() as i32).clamp(0, w as i32) as u32;
    let x1 = ((cx + outer).ceil() as i32).clamp(0, w as i32) as u32;
    let y0 = ((cy - outer).floor() as i32).clamp(0, h as i32) as u32;
    let y1 = ((cy + outer).ceil() as i32).clamp(0, h as i32) as u32;

    let outer_sq = outer * outer;
    let half_sw_pad = stroke_width * 0.5 + 0.5;
    let do_fill = fill[3] > 0;
    let do_stroke = stroke.is_some_and(|sc| stroke_width > 0.0 && sc[3] > 0);
    for y in y0..y1 {
        let dy = y as f32 + 0.5 - cy;
        let dy2 = dy * dy;
        for x in x0..x1 {
            let dx = x as f32 + 0.5 - cx;
            let d2 = dx * dx + dy2;
            if d2 >= outer_sq {
                continue;
            }
            let dist = d2.sqrt();
            if do_fill {
                let cov = (radius + 0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    blend_pixel_src_over(buf, w, x, y, fill, cov);
                }
            }
            if do_stroke {
                if let Some(sc) = stroke {
                    let ring_dist = (dist - radius).abs();
                    let s_cov = (half_sw_pad - ring_dist).clamp(0.0, 1.0);
                    if s_cov > 0.0 {
                        blend_pixel_src_over(buf, w, x, y, sc, s_cov);
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn rasterize_ellipse(
    buf: &mut [u8],
    w: u32,
    h: u32,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    rot_deg: f32,
    fill: [u8; 4],
    stroke: Option<[u8; 4]>,
    stroke_width: f32,
) {
    let rx = rx.max(0.5);
    let ry = ry.max(0.5);
    let max_r = rx.max(ry) + stroke_width + 2.0;
    let x0 = ((cx - max_r).floor() as i32).clamp(0, w as i32) as u32;
    let x1 = ((cx + max_r).ceil() as i32).clamp(0, w as i32) as u32;
    let y0 = ((cy - max_r).floor() as i32).clamp(0, h as i32) as u32;
    let y1 = ((cy + max_r).ceil() as i32).clamp(0, h as i32) as u32;
    let rad = (-rot_deg).to_radians();
    let cos = libm::cosf(rad);
    let sin = libm::sinf(rad);
    let avg_r = (rx + ry) * 0.5;

    let inv_rx = 1.0 / rx;
    let inv_ry = 1.0 / ry;
    let half_sw_pad = stroke_width * 0.5 + 0.5;
    let do_fill = fill[3] > 0;
    let do_stroke = stroke.is_some_and(|sc| stroke_width > 0.0 && sc[3] > 0);
    for y in y0..y1 {
        let dy = y as f32 + 0.5 - cy;
        let dy_sin = -dy * sin;
        let dy_cos = dy * cos;
        for x in x0..x1 {
            let dx = x as f32 + 0.5 - cx;
            let lx = (dx * cos + dy_sin) * inv_rx;
            let ly = (dx * sin + dy_cos) * inv_ry;
            let norm = (lx * lx + ly * ly).sqrt();
            let signed_px = (norm - 1.0) * avg_r;
            if do_fill {
                let cov = (0.5 - signed_px).clamp(0.0, 1.0);
                if cov > 0.0 {
                    blend_pixel_src_over(buf, w, x, y, fill, cov);
                }
            }
            if do_stroke {
                if let Some(sc) = stroke {
                    let s_cov = (half_sw_pad - signed_px.abs()).clamp(0.0, 1.0);
                    if s_cov > 0.0 {
                        blend_pixel_src_over(buf, w, x, y, sc, s_cov);
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn rasterize_capsule(
    buf: &mut [u8],
    w: u32,
    h: u32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    r0: f32,
    r1: f32,
    color: [u8; 4],
) {
    if color[3] == 0 {
        return;
    }
    let pad = r0.max(r1) + 1.5;
    let min_x = ((x0.min(x1) - pad).floor() as i32).clamp(0, w as i32) as u32;
    let max_x = ((x0.max(x1) + pad).ceil() as i32).clamp(0, w as i32) as u32;
    let min_y = ((y0.min(y1) - pad).floor() as i32).clamp(0, h as i32) as u32;
    let max_y = ((y0.max(y1) + pad).ceil() as i32).clamp(0, h as i32) as u32;

    let vx = x1 - x0;
    let vy = y1 - y0;
    let len2 = (vx * vx + vy * vy).max(1e-6);

    for y in min_y..max_y {
        let py = y as f32 + 0.5;
        for x in min_x..max_x {
            let px = x as f32 + 0.5;
            let t = (((px - x0) * vx + (py - y0) * vy) / len2).clamp(0.0, 1.0);
            let cx = x0 + vx * t;
            let cy = y0 + vy * t;
            let r = r0 + (r1 - r0) * t;
            let dist = ((px - cx) * (px - cx) + (py - cy) * (py - cy)).sqrt();
            let cov = (r + 0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_pixel_src_over(buf, w, x, y, color, cov);
            }
        }
    }
}

fn rasterize_dashed_polyline(
    buf: &mut [u8],
    w: u32,
    h: u32,
    points: &[[f32; 2]],
    width_start: f32,
    width_end: f32,
    color: [u8; 4],
    dash_length: f32,
    dash_gap: f32,
    dash_offset: f32,
) {
    if points.len() < 2 || color[3] == 0 {
        return;
    }
    let dash = dash_length.max(1.0);
    let gap = dash_gap.max(0.0);
    if gap <= 1e-3 {
        rasterize_polyline(buf, w, h, points, width_start, width_end, color);
        return;
    }
    let cycle = dash + gap;
    let mut cum = Vec::with_capacity(points.len());
    cum.push(0.0f32);
    let mut total = 0.0f32;
    for i in 1..points.len() {
        total += (points[i][0] - points[i - 1][0]).hypot(points[i][1] - points[i - 1][1]);
        cum.push(total);
    }
    if total <= 1e-4 {
        return;
    }
    let sample_at_s = |s: f32| -> [f32; 2] {
        let s = s.clamp(0.0, total);
        let idx = cum.partition_point(|&c| c < s);
        if idx == 0 {
            return points[0];
        }
        if idx >= points.len() {
            return *points.last().unwrap();
        }
        let seg_len = (cum[idx] - cum[idx - 1]).max(1e-5);
        let f = ((s - cum[idx - 1]) / seg_len).clamp(0.0, 1.0);
        [
            points[idx - 1][0] + (points[idx][0] - points[idx - 1][0]) * f,
            points[idx - 1][1] + (points[idx][1] - points[idx - 1][1]) * f,
        ]
    };

    let phase = dash_offset.rem_euclid(cycle);
    let mut start_s = -phase;
    while start_s < total {
        let d0 = start_s.max(0.0);
        let d1 = (start_s + dash).min(total);
        if d1 - d0 > 0.25 {
            let mut seg_pts = Vec::with_capacity(4);
            seg_pts.push(sample_at_s(d0));
            for i in 1..points.len() {
                if cum[i] > d0 + 1e-3 && cum[i] < d1 - 1e-3 {
                    seg_pts.push(points[i]);
                }
            }
            seg_pts.push(sample_at_s(d1));
            let w0 = width_start + (width_end - width_start) * (d0 / total);
            let w1 = width_start + (width_end - width_start) * (d1 / total);
            rasterize_polyline(buf, w, h, &seg_pts, w0, w1, color);
        }
        start_s += cycle;
    }
}

fn rasterize_polyline(
    buf: &mut [u8],
    w: u32,
    h: u32,
    points: &[[f32; 2]],
    width_start: f32,
    width_end: f32,
    color: [u8; 4],
) {
    if points.len() < 2 || color[3] == 0 {
        return;
    }
    let segs = (points.len() - 1) as f32;
    for (i, pair) in points.windows(2).enumerate() {
        let t0 = i as f32 / segs;
        let t1 = (i + 1) as f32 / segs;
        let r0 = (width_start + (width_end - width_start) * t0) * 0.5;
        let r1 = (width_start + (width_end - width_start) * t1) * 0.5;
        rasterize_capsule(
            buf, w, h, pair[0][0], pair[0][1], pair[1][0], pair[1][1], r0, r1, color,
        );
    }
}

fn rasterize_polygon(
    buf: &mut [u8],
    w: u32,
    h: u32,
    points: &[[f32; 2]],
    fill: [u8; 4],
    stroke: Option<[u8; 4]>,
    stroke_width: f32,
) {
    if points.len() < 3 {
        return;
    }
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for p in points {
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    let x0 = ((min_x - 1.5).floor() as i32).clamp(0, w as i32) as u32;
    let x1 = ((max_x + 1.5).ceil() as i32).clamp(0, w as i32) as u32;
    let y0 = ((min_y - 1.5).floor() as i32).clamp(0, h as i32) as u32;
    let y1 = ((max_y + 1.5).ceil() as i32).clamp(0, h as i32) as u32;

    if fill[3] > 0 && x0 < x1 && y0 < y1 {
        // 2x2 超采样扫描线求交填充：O(H * 2N + filled_pixels)，比逐像素 point_in_polygon 快 10x–40x
        let span_w = (x1 - x0) as usize;
        let mut cov_row = vec![0u8; span_w];
        let mut xs: Vec<f32> = Vec::with_capacity(points.len());
        let n = points.len();
        let x0_f = x0 as f32;

        for y in y0..y1 {
            cov_row.fill(0);
            for &oy in &[0.25f32, 0.75f32] {
                let py = y as f32 + oy;
                xs.clear();
                let mut j = n - 1;
                for i in 0..n {
                    let yi = points[i][1];
                    let yj = points[j][1];
                    if (yi > py) != (yj > py) {
                        let xi = points[i][0];
                        let xj = points[j][0];
                        let x_int = (xj - xi) * (py - yi) / ((yj - yi) + 1e-12) + xi;
                        xs.push(x_int);
                    }
                    j = i;
                }
                if xs.len() < 2 {
                    continue;
                }
                xs.sort_unstable_by(|a, b| a.total_cmp(b));
                let mut k = 0;
                while k + 1 < xs.len() {
                    let xl = xs[k];
                    let xr = xs[k + 1];
                    // 子采样点 x + 0.25 落在 [xl, xr)
                    let s0 = (xl - 0.25 - x0_f).ceil().max(0.0) as usize;
                    let e0 = (xr - 0.25 - x0_f).ceil().clamp(0.0, span_w as f32) as usize;
                    for c in &mut cov_row[s0.min(span_w)..e0] {
                        *c += 1;
                    }
                    // 子采样点 x + 0.75 落在 [xl, xr)
                    let s1 = (xl - 0.75 - x0_f).ceil().max(0.0) as usize;
                    let e1 = (xr - 0.75 - x0_f).ceil().clamp(0.0, span_w as f32) as usize;
                    for c in &mut cov_row[s1.min(span_w)..e1] {
                        *c += 1;
                    }
                    k += 2;
                }
            }
            for (dx, &hits) in cov_row.iter().enumerate() {
                if hits > 0 {
                    blend_pixel_src_over(buf, w, x0 + dx as u32, y, fill, hits as f32 * 0.25);
                }
            }
        }
    }

    if let Some(sc) = stroke {
        if stroke_width > 0.0 && sc[3] > 0 {
            let r = stroke_width * 0.5;
            for i in 0..points.len() {
                let a = points[i];
                let b = points[(i + 1) % points.len()];
                rasterize_capsule(buf, w, h, a[0], a[1], b[0], b[1], r, r, sc);
            }
        }
    }
}

#[inline]
fn blend_pixel_src_over(buf: &mut [u8], w: u32, x: u32, y: u32, src: [u8; 4], cov: f32) {
    const INV_255: f32 = 1.0 / 255.0;
    let sa = (src[3] as f32 * INV_255) * cov;
    if sa <= 0.001 {
        return;
    }
    let off = ((y as usize) * (w as usize) + (x as usize)) * 4;
    if sa >= 0.998 {
        buf[off] = src[0];
        buf[off + 1] = src[1];
        buf[off + 2] = src[2];
        buf[off + 3] = 255;
        return;
    }
    let da_u8 = buf[off + 3];
    if da_u8 == 255 {
        let inv_sa = 1.0 - sa;
        buf[off] = (src[0] as f32 * sa + buf[off] as f32 * inv_sa).round().clamp(0.0, 255.0) as u8;
        buf[off + 1] = (src[1] as f32 * sa + buf[off + 1] as f32 * inv_sa).round().clamp(0.0, 255.0) as u8;
        buf[off + 2] = (src[2] as f32 * sa + buf[off + 2] as f32 * inv_sa).round().clamp(0.0, 255.0) as u8;
        return;
    }
    if da_u8 == 0 {
        buf[off] = src[0];
        buf[off + 1] = src[1];
        buf[off + 2] = src[2];
        buf[off + 3] = (sa * 255.0).round().clamp(0.0, 255.0) as u8;
        return;
    }
    let da = da_u8 as f32 * INV_255;
    let da_rem = da * (1.0 - sa);
    let out_a = sa + da_rem;
    if out_a <= 1e-5 {
        return;
    }
    let inv_out = 1.0 / out_a;
    for c in 0..3 {
        let sc = src[c] as f32;
        let dc = buf[off + c] as f32;
        let oc = (sc * sa + dc * da_rem) * inv_out;
        buf[off + c] = oc.clamp(0.0, 255.0).round() as u8;
    }
    buf[off + 3] = (out_a * 255.0).clamp(0.0, 255.0).round() as u8;
}

/// 将源图层通过 2D 仿射变换（双线性采样）合成到目标画布。
#[allow(clippy::too_many_arguments)]
#[inline]
fn prepare_scratch_buf(
    scratch: &mut Vec<u8>,
    dirty: &mut Option<(u32, u32, u32, u32)>,
    w: u32,
    h: u32,
) {
    let needed = (w as usize) * (h as usize) * 4;
    if scratch.len() != needed {
        scratch.resize(needed, 0);
        scratch.fill(0);
        *dirty = None;
    } else if let Some((x0, y0, x1, y1)) = dirty.take() {
        let wu = w as usize;
        let x0u = (x0 as usize).min(wu);
        let x1u = (x1 as usize).min(wu);
        if x0u < x1u {
            for y in (y0 as usize)..(y1 as usize).min(h as usize) {
                let row = y * wu * 4;
                scratch[row + x0u * 4..row + x1u * 4].fill(0);
            }
        }
    } else {
        scratch.fill(0);
    }
}

fn compute_alpha_bbox(buf: &[u8], w: u32, h: u32) -> Option<(u32, u32, u32, u32)> {
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;
    for y in 0..h {
        let row = (y * w) as usize * 4;
        for x in 0..w {
            if buf[row + (x as usize) * 4 + 3] > 0 {
                found = true;
                if x < min_x {
                    min_x = x;
                }
                if x >= max_x {
                    max_x = x + 1;
                }
                if y < min_y {
                    min_y = y;
                }
                if y >= max_y {
                    max_y = y + 1;
                }
            }
        }
    }
    if found {
        Some((min_x, min_y, max_x, max_y))
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn composite_affine_layer(
    dst: &mut [u8],
    dw: u32,
    dh: u32,
    src: &[u8],
    sw: u32,
    sh: u32,
    src_bbox: Option<(u32, u32, u32, u32)>,
    affine: Affine2D,
    opacity: f32,
    blend_mode: BlendMode,
) {
    if dw == 0
        || dh == 0
        || sw == 0
        || sh == 0
        || opacity <= 0.002
        || dst.len() < (dw as usize) * (dh as usize) * 4
        || src.len() < (sw as usize) * (sh as usize) * 4
    {
        return;
    }
    let (raw_bx0, raw_by0, raw_bx1, raw_by1) = src_bbox.unwrap_or((0, 0, sw, sh));
    let bx0 = raw_bx0.min(sw);
    let by0 = raw_by0.min(sh);
    let bx1 = raw_bx1.min(sw);
    let by1 = raw_by1.min(sh);
    if bx0 >= bx1 || by0 >= by1 {
        return;
    }

    // 快路径：无旋转/缩放/错切且为整数平移时，直接像素对齐混合，跳过双线性采样与矩阵求逆
    let is_pure_int_translate = (affine.a - 1.0).abs() < 1e-4
        && affine.b.abs() < 1e-4
        && affine.c.abs() < 1e-4
        && (affine.d - 1.0).abs() < 1e-4
        && (affine.tx - affine.tx.round()).abs() < 1e-3
        && (affine.ty - affine.ty.round()).abs() < 1e-3;
    if is_pure_int_translate {
        let ox = affine.tx.round() as i32;
        let oy = affine.ty.round() as i32;
        let dx0 = (bx0 as i32 + ox).max(0).min(dw as i32) as u32;
        let dx1 = (bx1 as i32 + ox).max(0).min(dw as i32) as u32;
        let dy0 = (by0 as i32 + oy).max(0).min(dh as i32) as u32;
        let dy1 = (by1 as i32 + oy).max(0).min(dh as i32) as u32;
        if blend_mode == BlendMode::SrcOver && opacity >= 0.998 {
            if crate::simd_kernels::composite_int_translate_src_over_simd(
                dst,
                dw as usize,
                src,
                sw as usize,
                dx0 as usize,
                dx1 as usize,
                dy0 as usize,
                dy1 as usize,
                ox,
                oy,
            ) {
                return;
            }
            for y in dy0..dy1 {
                let sy = (y as i32 - oy) as u32;
                let src_row = (sy * sw) as usize * 4;
                let dst_row = (y * dw) as usize * 4;
                for x in dx0..dx1 {
                    let sx = (x as i32 - ox) as u32;
                    let soff = src_row + (sx as usize) * 4;
                    let sa = src[soff + 3] as u32;
                    if sa == 0 { continue; }
                    let doff = dst_row + (x as usize) * 4;
                    if sa == 255 {
                        dst[doff..doff + 4].copy_from_slice(&src[soff..soff + 4]);
                    } else {
                        let inv_sa = 255 - sa;
                        dst[doff] = (((src[soff] as u32 * sa + dst[doff] as u32 * inv_sa + 128) * 257) >> 16) as u8;
                        dst[doff + 1] = (((src[soff + 1] as u32 * sa + dst[doff + 1] as u32 * inv_sa + 128) * 257) >> 16) as u8;
                        dst[doff + 2] = (((src[soff + 2] as u32 * sa + dst[doff + 2] as u32 * inv_sa + 128) * 257) >> 16) as u8;
                        dst[doff + 3] = 255;
                    }
                }
            }
            return;
        }
        for y in dy0..dy1 {
            let sy = (y as i32 - oy) as u32;
            let src_row = (sy * sw) as usize * 4;
            let dst_row = (y * dw) as usize * 4;
            for x in dx0..dx1 {
                let sx = (x as i32 - ox) as u32;
                let soff = src_row + (sx as usize) * 4;
                let sa_u8 = src[soff + 3];
                if sa_u8 == 0 {
                    continue;
                }
                let sa = (sa_u8 as f32 / 255.0) * opacity;
                if sa <= 0.002 {
                    continue;
                }
                let doff = dst_row + (x as usize) * 4;
                let da = dst[doff + 3] as f32 / 255.0;
                if blend_mode == BlendMode::SrcOver {
                    if sa >= 0.998 {
                        dst[doff] = src[soff];
                        dst[doff + 1] = src[soff + 1];
                        dst[doff + 2] = src[soff + 2];
                        dst[doff + 3] = 255;
                        continue;
                    }
                    if dst[doff + 3] == 255 {
                        let sa_u = ((sa * 255.0 + 0.5) as u32).min(255);
                        let inv_a = 255 - sa_u;
                        dst[doff] = ((u32::from(src[soff]) * sa_u + u32::from(dst[doff]) * inv_a + 127) / 255) as u8;
                        dst[doff + 1] = ((u32::from(src[soff + 1]) * sa_u + u32::from(dst[doff + 1]) * inv_a + 127) / 255) as u8;
                        dst[doff + 2] = ((u32::from(src[soff + 2]) * sa_u + u32::from(dst[doff + 2]) * inv_a + 127) / 255) as u8;
                        continue;
                    }
                }
                let out_a = sa + da * (1.0 - sa);
                if out_a <= 1e-5 {
                    continue;
                }
                let inv_out = 1.0 / out_a;
                for c in 0..3 {
                    let sc = src[soff + c] as f32;
                    let dc = dst[doff + c] as f32;
                    let blended = blend_channel_mode(blend_mode, sc, dc);
                    let mix_c = if da > 0.001 {
                        blended * da + sc * (1.0 - da)
                    } else {
                        sc
                    };
                    let oc = (mix_c * sa + dc * da * (1.0 - sa)) * inv_out;
                    dst[doff + c] = oc.clamp(0.0, 255.0).round() as u8;
                }
                dst[doff + 3] = (out_a * 255.0).clamp(0.0, 255.0).round() as u8;
            }
        }
        return;
    }

    let Some(inv) = affine.invert() else {
        return;
    };
    // 投影源图层非透明紧致包围盒四个角，跳过大面积空白像素
    let corners = [
        affine.transform_point(bx0 as f32, by0 as f32),
        affine.transform_point(bx1 as f32, by0 as f32),
        affine.transform_point(bx0 as f32, by1 as f32),
        affine.transform_point(bx1 as f32, by1 as f32),
    ];
    let min_x = corners
        .iter()
        .map(|p| p.0)
        .fold(f32::INFINITY, f32::min)
        .floor() as i32;
    let max_x = corners
        .iter()
        .map(|p| p.0)
        .fold(f32::NEG_INFINITY, f32::max)
        .ceil() as i32;
    let min_y = corners
        .iter()
        .map(|p| p.1)
        .fold(f32::INFINITY, f32::min)
        .floor() as i32;
    let max_y = corners
        .iter()
        .map(|p| p.1)
        .fold(f32::NEG_INFINITY, f32::max)
        .ceil() as i32;

    let x0 = min_x.max(0).min(dw as i32) as u32;
    let x1 = max_x.max(0).min(dw as i32) as u32;
    let y0 = min_y.max(0).min(dh as i32) as u32;
    let y1 = max_y.max(0).min(dh as i32) as u32;
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    const INV_255: f32 = 1.0 / 255.0;
    let sw_f = sw as f32;
    let sh_f = sh as f32;
    let dx_start = x0 as f32 + 0.5;
    let is_src_over = blend_mode == BlendMode::SrcOver;
    let dwi = dw as usize;

    // Hardware-physics fast-path: axis-aligned scale+translate SrcOver (b==0 && c==0, 99% of 2D layers!)
    // Uses 16.16 fixed-point integer coordinates, 2-cycle zero-alpha early-out, and division-free u32 blending!
    if is_src_over && inv.b.abs() < 1e-5 && inv.c.abs() < 1e-5 {
        if crate::simd_kernels::composite_axis_aligned_bilinear_src_over_simd(
            dst,
            dwi,
            src,
            sw as usize,
            sh as usize,
            x0 as usize,
            x1 as usize,
            y0 as usize,
            y1 as usize,
            inv.a,
            inv.d,
            inv.tx,
            inv.ty,
            opacity,
        ) {
            return;
        }
        let swi = sw as usize;
        let shi = sh as usize;
        let sw_max = (swi - 1) as i32;
        let sh_max = (shi - 1) as i32;
        let op_u32 = (opacity.clamp(0.0, 1.0) * 256.0 + 0.5) as u32;
        let step_x_fp = (inv.a * 65536.0) as i64;
        let sx_start_f = inv.a * dx_start + inv.tx - 0.5;
        let sx_start_fp = (sx_start_f * 65536.0) as i64;
        let max_sx_fp = ((sw_f - 0.5) * 65536.0) as i64;
        let min_sx_fp = (-0.5 * 65536.0) as i64;
        for y in y0..y1 {
            let sy_f = inv.d * (y as f32 + 0.5) + inv.ty - 0.5;
            if sy_f < -0.5 || sy_f >= sh_f - 0.5 {
                continue;
            }
            let sy_fp = (sy_f * 65536.0) as i64;
            let iy0 = (sy_fp >> 16) as i32;
            let fy = ((sy_fp & 0xFFFF) >> 8) as u32; // 0..255
            let inv_fy = 256 - fy;
            let y0c = iy0.clamp(0, sh_max) as usize;
            let y1c = (iy0 + 1).clamp(0, sh_max) as usize;
            let row0 = y0c * swi * 4;
            let row1 = y1c * swi * 4;
            let dst_row = (y as usize) * dwi * 4;
            let mut sx_fp = sx_start_fp;
            for x in x0..x1 {
                if sx_fp >= min_sx_fp && sx_fp < max_sx_fp {
                    let ix0 = (sx_fp >> 16) as i32;
                    let x0c = ix0.clamp(0, sw_max) as usize;
                    let x1c = (ix0 + 1).clamp(0, sw_max) as usize;
                    let i00 = row0 + x0c * 4;
                    let i10 = row0 + x1c * 4;
                    let i01 = row1 + x0c * 4;
                    let i11 = row1 + x1c * 4;
                    let a00 = src[i00 + 3] as u32;
                    let a10 = src[i10 + 3] as u32;
                    let a01 = src[i01 + 3] as u32;
                    let a11 = src[i11 + 3] as u32;
                    if (a00 | a10 | a01 | a11) != 0 {
                        let fx = ((sx_fp & 0xFFFF) >> 8) as u32;
                        let inv_fx = 256 - fx;
                        let w00 = inv_fx * inv_fy;
                        let w10 = fx * inv_fy;
                        let w01 = inv_fx * fy;
                        let w11 = fx * fy;
                        let sa_raw = (a00 * w00 + a10 * w10 + a01 * w01 + a11 * w11 + 32768) >> 16;
                        let sa = (sa_raw * op_u32 + 128) >> 8;
                        if sa > 0 {
                            let sr = (src[i00] as u32 * w00 + src[i10] as u32 * w10 + src[i01] as u32 * w01 + src[i11] as u32 * w11 + 32768) >> 16;
                            let sg = (src[i00 + 1] as u32 * w00 + src[i10 + 1] as u32 * w10 + src[i01 + 1] as u32 * w01 + src[i11 + 1] as u32 * w11 + 32768) >> 16;
                            let sb = (src[i00 + 2] as u32 * w00 + src[i10 + 2] as u32 * w10 + src[i01 + 2] as u32 * w01 + src[i11 + 2] as u32 * w11 + 32768) >> 16;
                            let off = dst_row + (x as usize) * 4;
                            if sa >= 255 {
                                dst[off] = sr as u8;
                                dst[off + 1] = sg as u8;
                                dst[off + 2] = sb as u8;
                                dst[off + 3] = 255;
                            } else {
                                let da = dst[off + 3] as u32;
                                if da == 255 {
                                    let inv_sa = 255 - sa;
                                    dst[off] = (((sr * sa + dst[off] as u32 * inv_sa + 128) * 257) >> 16) as u8;
                                    dst[off + 1] = (((sg * sa + dst[off + 1] as u32 * inv_sa + 128) * 257) >> 16) as u8;
                                    dst[off + 2] = (((sb * sa + dst[off + 2] as u32 * inv_sa + 128) * 257) >> 16) as u8;
                                } else if da == 0 {
                                    dst[off] = sr as u8;
                                    dst[off + 1] = sg as u8;
                                    dst[off + 2] = sb as u8;
                                    dst[off + 3] = sa as u8;
                                } else {
                                    let inv_sa = 255 - sa;
                                    let da_t = (da * inv_sa + 127) / 255;
                                    let out_a = (sa + da_t).min(255);
                                    if out_a > 0 {
                                        dst[off] = ((sr * sa + dst[off] as u32 * da_t + out_a / 2) / out_a).min(255) as u8;
                                        dst[off + 1] = ((sg * sa + dst[off + 1] as u32 * da_t + out_a / 2) / out_a).min(255) as u8;
                                        dst[off + 2] = ((sb * sa + dst[off + 2] as u32 * da_t + out_a / 2) / out_a).min(255) as u8;
                                        dst[off + 3] = out_a as u8;
                                    }
                                }
                            }
                        }
                    }
                }
                sx_fp += step_x_fp;
            }
        }
        return;
    }

    for y in y0..y1 {
        let dy = y as f32 + 0.5;
        let (mut sx, mut sy) = inv.transform_point(dx_start, dy);
        let dst_row = (y as usize) * dwi * 4;
        for x in x0..x1 {
            if sx >= 0.0 && sy >= 0.0 && sx < sw_f && sy < sh_f {
                let sample = sample_bilinear_rgba(src, sw, sh, sx - 0.5, sy - 0.5);
                let sa = (sample[3] * INV_255) * opacity;
                if sa > 0.002 {
                    let off = dst_row + (x as usize) * 4;
                    if is_src_over {
                        if sa >= 0.998 {
                            dst[off] = sample[0].round().clamp(0.0, 255.0) as u8;
                            dst[off + 1] = sample[1].round().clamp(0.0, 255.0) as u8;
                            dst[off + 2] = sample[2].round().clamp(0.0, 255.0) as u8;
                            dst[off + 3] = 255;
                            sx += inv.a;
                            sy += inv.c;
                            continue;
                        }
                        if dst[off + 3] == 255 {
                            let inv_sa = 1.0 - sa;
                            dst[off] = (sample[0] * sa + dst[off] as f32 * inv_sa)
                                .round()
                                .clamp(0.0, 255.0) as u8;
                            dst[off + 1] = (sample[1] * sa + dst[off + 1] as f32 * inv_sa)
                                .round()
                                .clamp(0.0, 255.0) as u8;
                            dst[off + 2] = (sample[2] * sa + dst[off + 2] as f32 * inv_sa)
                                .round()
                                .clamp(0.0, 255.0) as u8;
                            sx += inv.a;
                            sy += inv.c;
                            continue;
                        }
                    }
                    let da = dst[off + 3] as f32 * INV_255;
                    let out_a = sa + da * (1.0 - sa);
                    if out_a > 1e-5 {
                        let inv_out = 1.0 / out_a;
                        let da_rem = da * (1.0 - sa);
                        for c in 0..3 {
                            let sc = sample[c];
                            let dc = dst[off + c] as f32;
                            let mix_c = if is_src_over || da <= 0.001 {
                                sc
                            } else {
                                let blended = blend_channel_mode(blend_mode, sc, dc);
                                blended * da + sc * (1.0 - da)
                            };
                            let oc = (mix_c * sa + dc * da_rem) * inv_out;
                            dst[off + c] = oc.clamp(0.0, 255.0).round() as u8;
                        }
                        dst[off + 3] = (out_a * 255.0).clamp(0.0, 255.0).round() as u8;
                    }
                }
            }
            sx += inv.a;
            sy += inv.c;
        }
    }
}

#[inline]
fn blend_channel_mode(mode: BlendMode, sc: f32, dc: f32) -> f32 {
    match mode {
        BlendMode::SrcOver => sc,
        BlendMode::Multiply => (sc * dc) / 255.0,
        BlendMode::Screen => 255.0 - ((255.0 - sc) * (255.0 - dc)) / 255.0,
        BlendMode::Add => (sc + dc).min(255.0),
        BlendMode::Overlay => {
            if dc < 127.5 {
                (2.0 * sc * dc / 255.0).min(255.0)
            } else {
                255.0 - (2.0 * (255.0 - sc) * (255.0 - dc) / 255.0)
            }
        }
        BlendMode::SoftLight => {
            let s = sc / 255.0;
            let d = dc / 255.0;
            let res = (1.0 - 2.0 * s) * d * d + 2.0 * s * d;
            (res * 255.0).clamp(0.0, 255.0)
        }
        BlendMode::Darken => sc.min(dc),
        BlendMode::Lighten => sc.max(dc),
        BlendMode::ColorDodge => {
            if sc >= 254.5 {
                255.0
            } else {
                ((dc * 255.0) / (255.0 - sc).max(1.0)).min(255.0)
            }
        }
        BlendMode::ColorBurn => {
            if sc <= 0.5 {
                0.0
            } else {
                (255.0 - ((255.0 - dc) * 255.0) / sc.max(1.0)).max(0.0)
            }
        }
        BlendMode::HardLight => {
            if sc < 127.5 {
                (2.0 * sc * dc / 255.0).min(255.0)
            } else {
                255.0 - (2.0 * (255.0 - sc) * (255.0 - dc) / 255.0)
            }
        }
        BlendMode::Difference => (dc - sc).abs(),
    }
}

/// 预乘 Alpha 双线性采样：消除亮色边缘/抠图在旋转缩放时与透明黑像素混合产生的暗边杂色。
#[inline]
fn sample_bilinear_rgba(src: &[u8], w: u32, h: u32, fx: f32, fy: f32) -> [f32; 4] {
    let x0 = (fx.floor() as i32).clamp(0, w as i32 - 1) as usize;
    let y0 = (fy.floor() as i32).clamp(0, h as i32 - 1) as usize;
    let x1 = (x0 + 1).min(w as usize - 1);
    let y1 = (y0 + 1).min(h as usize - 1);
    let wx = (fx - fx.floor()).clamp(0.0, 1.0);
    let wy = (fy - fy.floor()).clamp(0.0, 1.0);

    let i00 = (y0 * w as usize + x0) * 4;
    let i10 = (y0 * w as usize + x1) * 4;
    let i01 = (y1 * w as usize + x0) * 4;
    let i11 = (y1 * w as usize + x1) * 4;

    let a00 = src[i00 + 3] as f32;
    let a10 = src[i10 + 3] as f32;
    let a01 = src[i01 + 3] as f32;
    let a11 = src[i11 + 3] as f32;

    let w00 = (1.0 - wx) * (1.0 - wy);
    let w10 = wx * (1.0 - wy);
    let w01 = (1.0 - wx) * wy;
    let w11 = wx * wy;

    let a = a00 * w00 + a10 * w10 + a01 * w01 + a11 * w11;
    if a <= 0.25 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    let inv_a = 1.0 / a;
    let mut out = [0.0f32; 4];
    for c in 0..3 {
        let pm = src[i00 + c] as f32 * a00 * w00
            + src[i10 + c] as f32 * a10 * w10
            + src[i01 + c] as f32 * a01 * w01
            + src[i11 + c] as f32 * a11 * w11;
        out[c] = (pm * inv_a).clamp(0.0, 255.0);
    }
    out[3] = a.clamp(0.0, 255.0);
    out
}

/// 预乘 Alpha O(W*H) 滑动窗口可分离景深模糊（2-pass 逼近高斯，消除透明边缘黑边）。
fn box_blur_rgba_in_place(buf: &mut [u8], w: u32, h: u32, radius: usize) {
    if radius == 0 || w == 0 || h == 0 {
        return;
    }
    let r = radius.min(32);
    let wi = w as usize;
    let hi = h as usize;
    let n = wi * hi;
    // Zero-float u32 fixed-point premultiplied separable sliding-window box blur (2 passes -> Gaussian approx)
    let mut cur = vec![0u32; n * 4];
    let mut tmp = vec![0u32; n * 4];
    for (dst, src) in cur.chunks_exact_mut(4).zip(buf.chunks_exact(4)) {
        let a = src[3] as u32;
        dst[0] = (src[0] as u32 * a + 127) / 255;
        dst[1] = (src[1] as u32 * a + 127) / 255;
        dst[2] = (src[2] as u32 * a + 127) / 255;
        dst[3] = a;
    }
    let k = (2 * r + 1) as u32;
    let mul = ((1u64 << 24) / k as u64) as u64;
    for _ in 0..2 {
        // Horizontal pass
        for y in 0..hi {
            let row = y * wi;
            let mut s0 = cur[row * 4] * (r as u32 + 1);
            let mut s1 = cur[row * 4 + 1] * (r as u32 + 1);
            let mut s2 = cur[row * 4 + 2] * (r as u32 + 1);
            let mut s3 = cur[row * 4 + 3] * (r as u32 + 1);
            for dx in 1..=r {
                let p = (row + dx.min(wi - 1)) * 4;
                s0 += cur[p]; s1 += cur[p + 1]; s2 += cur[p + 2]; s3 += cur[p + 3];
            }
            for x in 0..wi {
                let o = (row + x) * 4;
                tmp[o] = ((s0 as u64 * mul) >> 24) as u32;
                tmp[o + 1] = ((s1 as u64 * mul) >> 24) as u32;
                tmp[o + 2] = ((s2 as u64 * mul) >> 24) as u32;
                tmp[o + 3] = ((s3 as u64 * mul) >> 24) as u32;
                let rem = (row + x.saturating_sub(r)) * 4;
                let add = (row + (x + r + 1).min(wi - 1)) * 4;
                s0 = s0 + cur[add] - cur[rem];
                s1 = s1 + cur[add + 1] - cur[rem + 1];
                s2 = s2 + cur[add + 2] - cur[rem + 2];
                s3 = s3 + cur[add + 3] - cur[rem + 3];
            }
        }
        // Vertical pass
        for x in 0..wi {
            let mut s0 = tmp[x * 4] * (r as u32 + 1);
            let mut s1 = tmp[x * 4 + 1] * (r as u32 + 1);
            let mut s2 = tmp[x * 4 + 2] * (r as u32 + 1);
            let mut s3 = tmp[x * 4 + 3] * (r as u32 + 1);
            for dy in 1..=r {
                let p = (dy.min(hi - 1) * wi + x) * 4;
                s0 += tmp[p]; s1 += tmp[p + 1]; s2 += tmp[p + 2]; s3 += tmp[p + 3];
            }
            for y in 0..hi {
                let o = (y * wi + x) * 4;
                cur[o] = ((s0 as u64 * mul) >> 24) as u32;
                cur[o + 1] = ((s1 as u64 * mul) >> 24) as u32;
                cur[o + 2] = ((s2 as u64 * mul) >> 24) as u32;
                cur[o + 3] = ((s3 as u64 * mul) >> 24) as u32;
                let rem = (y.saturating_sub(r) * wi + x) * 4;
                let add = ((y + r + 1).min(hi - 1) * wi + x) * 4;
                s0 = s0 + tmp[add] - tmp[rem];
                s1 = s1 + tmp[add + 1] - tmp[rem + 1];
                s2 = s2 + tmp[add + 2] - tmp[rem + 2];
                s3 = s3 + tmp[add + 3] - tmp[rem + 3];
            }
        }
    }
    for (dst, src) in buf.chunks_exact_mut(4).zip(cur.chunks_exact(4)) {
        let a = src[3].min(255);
        if a == 0 {
            dst.copy_from_slice(&[0, 0, 0, 0]);
        } else {
            dst[0] = ((src[0] * 255 + a / 2) / a).min(255) as u8;
            dst[1] = ((src[1] * 255 + a / 2) / a).min(255) as u8;
            dst[2] = ((src[2] * 255 + a / 2) / a).min(255) as u8;
            dst[3] = a as u8;
        }
    }
}

fn blend_tinted_diff(base: &mut [u8], ghost: &[u8], tint: [u8; 3], alpha: f32) {
    for (b, g) in base.chunks_exact_mut(4).zip(ghost.chunks_exact(4)) {
        let diff = ((b[0] as i32 - g[0] as i32).abs()
            + (b[1] as i32 - g[1] as i32).abs()
            + (b[2] as i32 - g[2] as i32).abs()) as f32
            / 765.0;
        if diff > 0.04 {
            let a = (alpha * (diff * 2.5).min(1.0)).clamp(0.0, 0.65);
            for c in 0..3 {
                b[c] = (b[c] as f32 * (1.0 - a) + tint[c] as f32 * a)
                    .clamp(0.0, 255.0)
                    .round() as u8;
            }
        }
    }
}

/// 按轨道 `RevealMask` 配置原地调制图层 Alpha（支持羽化平滑过渡）。
fn apply_reveal_mask_in_place(buf: &mut [u8], w: u32, h: u32, mask: &RevealMask, frame: f32) {
    let p = mask.progress.sample(frame).clamp(0.0, 1.0);
    let feather = mask.feather_px.max(1.0);
    let wf = w.max(1) as f32;
    let hf = h.max(1) as f32;
    let cx = wf * 0.5;
    let cy = hf * 0.5;
    let max_r = (cx * cx + cy * cy).sqrt();

    for y in 0..h {
        let yf = y as f32 + 0.5;
        let row = (y as usize) * (w as usize) * 4;
        for x in 0..w {
            let off = row + (x as usize) * 4;
            if buf[off + 3] == 0 {
                continue;
            }
            let xf = x as f32 + 0.5;
            let raw_cov = match mask.kind {
                RevealKind::WipeRight => {
                    let edge = p * (wf + feather) - feather * 0.5;
                    smoothstep(edge + feather * 0.5, edge - feather * 0.5, xf)
                }
                RevealKind::WipeLeft => {
                    let edge = (1.0 - p) * (wf + feather) - feather * 0.5;
                    smoothstep(edge - feather * 0.5, edge + feather * 0.5, xf)
                }
                RevealKind::WipeDown => {
                    let edge = p * (hf + feather) - feather * 0.5;
                    smoothstep(edge + feather * 0.5, edge - feather * 0.5, yf)
                }
                RevealKind::WipeUp => {
                    let edge = (1.0 - p) * (hf + feather) - feather * 0.5;
                    smoothstep(edge - feather * 0.5, edge + feather * 0.5, yf)
                }
                RevealKind::IrisCircle => {
                    let dist = ((xf - cx) * (xf - cx) + (yf - cy) * (yf - cy)).sqrt();
                    let r = p * (max_r + feather) - feather * 0.5;
                    smoothstep(r + feather * 0.5, r - feather * 0.5, dist)
                }
                RevealKind::ScrollUnroll => {
                    let dist = (xf - cx).abs();
                    let half = p * (cx + feather) - feather * 0.5;
                    smoothstep(half + feather * 0.5, half - feather * 0.5, dist)
                }
                RevealKind::ClockWipe => {
                    let ang = (xf - cx).atan2(-(yf - cy)).rem_euclid(std::f32::consts::TAU)
                        / std::f32::consts::TAU;
                    let f_ang = (feather / (max_r.max(1.0) * std::f32::consts::TAU)).clamp(0.002, 0.2);
                    let edge = p * (1.0 + f_ang) - f_ang * 0.5;
                    smoothstep(edge + f_ang * 0.5, edge - f_ang * 0.5, ang)
                }
                RevealKind::DiagonalWipe => {
                    let diag = (xf + yf) * 0.70710677;
                    let max_d = (wf + hf) * 0.70710677;
                    let edge = p * (max_d + feather) - feather * 0.5;
                    smoothstep(edge + feather * 0.5, edge - feather * 0.5, diag)
                }
                RevealKind::BlindsHorizontal => {
                    let slats = 8.0f32;
                    let slat_h = (hf / slats).max(1.0);
                    let local_y = yf.rem_euclid(slat_h);
                    let f_local = feather.min(slat_h * 0.45);
                    let edge = p * (slat_h + f_local) - f_local * 0.5;
                    smoothstep(edge + f_local * 0.5, edge - f_local * 0.5, local_y)
                }
            };
            let cov = if mask.invert { 1.0 - raw_cov } else { raw_cov };
            if cov < 0.999 {
                buf[off + 3] = ((buf[off + 3] as f32) * cov).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1e-5 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn downsample_bilinear_rgba(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let mut dst = vec![0u8; (dw as usize) * (dh as usize) * 4];
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 || src.len() < (sw as usize) * (sh as usize) * 4 {
        return dst;
    }
    let sx_scale = sw as f32 / dw as f32;
    let sy_scale = sh as f32 / dh as f32;
    let max_sx = (sw - 1) as f32;
    let max_sy = (sh - 1) as f32;
    let swi = sw as usize;
    let dwi = dw as usize;
    for y in 0..dh {
        let sy = ((y as f32 + 0.5) * sy_scale - 0.5).clamp(0.0, max_sy);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = sy - y0 as f32;
        let inv_fy = 1.0 - fy;
        let row0 = (y0 as usize) * swi * 4;
        let row1 = (y1 as usize) * swi * 4;
        let dst_row = (y as usize) * dwi * 4;
        for x in 0..dw {
            let sx = ((x as f32 + 0.5) * sx_scale - 0.5).clamp(0.0, max_sx);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = sx - x0 as f32;
            let inv_fx = 1.0 - fx;

            let i00 = row0 + (x0 as usize) * 4;
            let i10 = row0 + (x1 as usize) * 4;
            let i01 = row1 + (x0 as usize) * 4;
            let i11 = row1 + (x1 as usize) * 4;
            let o = dst_row + (x as usize) * 4;
            for c in 0..4 {
                let top = src[i00 + c] as f32 * inv_fx + src[i10 + c] as f32 * fx;
                let bot = src[i01 + c] as f32 * inv_fx + src[i11 + c] as f32 * fx;
                dst[o + c] = (top * inv_fy + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    dst
}

#[allow(clippy::too_many_arguments)]
fn rasterize_rounded_rect(
    buf: &mut [u8],
    w: u32,
    h: u32,
    x: f32,
    y: f32,
    rw: f32,
    rh: f32,
    rx: f32,
    fill: [u8; 4],
    stroke: Option<[u8; 4]>,
    stroke_width: f32,
) {
    let half_w = (rw * 0.5).max(0.5);
    let half_h = (rh * 0.5).max(0.5);
    let cx = x + half_w;
    let cy = y + half_h;
    let r = rx.clamp(0.0, half_w.min(half_h));
    let pad = stroke_width.max(0.0) + 2.0;
    let x0 = (x - pad).floor().max(0.0) as u32;
    let x1 = (x + rw + pad).ceil().min(w as f32) as u32;
    let y0 = (y - pad).floor().max(0.0) as u32;
    let y1 = (y + rh + pad).ceil().min(h as f32) as u32;
    for py in y0..y1 {
        let dy = (py as f32 + 0.5 - cy).abs() - (half_h - r);
        for px in x0..x1 {
            let dx = (px as f32 + 0.5 - cx).abs() - (half_w - r);
            let ox = dx.max(0.0);
            let oy = dy.max(0.0);
            let sdf = (ox * ox + oy * oy).sqrt() + dx.max(dy).min(0.0) - r;
            if fill[3] > 0 {
                let cov = (0.6 - sdf).clamp(0.0, 1.0);
                if cov > 0.002 {
                    blend_pixel_src_over(buf, w, px, py, fill, cov);
                }
            }
            if let Some(sc) = stroke {
                if sc[3] > 0 && stroke_width > 0.25 {
                    let dist = sdf.abs();
                    let cov = (stroke_width * 0.5 + 0.6 - dist).clamp(0.0, 1.0);
                    if cov > 0.002 {
                        blend_pixel_src_over(buf, w, px, py, sc, cov);
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn rasterize_ring(
    buf: &mut [u8],
    w: u32,
    h: u32,
    cx: f32,
    cy: f32,
    radius: f32,
    thickness: f32,
    start_deg: f32,
    end_deg: f32,
    fill: [u8; 4],
) {
    if radius <= 0.5 || thickness <= 0.2 || fill[3] == 0 {
        return;
    }
    let half_t = (thickness * 0.5).max(0.5);
    let outer = radius + half_t + 1.5;
    let x0 = ((cx - outer).floor() as i32).clamp(0, w as i32) as u32;
    let x1 = ((cx + outer).ceil() as i32).clamp(0, w as i32) as u32;
    let y0 = ((cy - outer).floor() as i32).clamp(0, h as i32) as u32;
    let y1 = ((cy + outer).ceil() as i32).clamp(0, h as i32) as u32;
    let span = (end_deg - start_deg).abs();
    let full_circle = span >= 359.5;
    let s_norm = start_deg.rem_euclid(360.0);

    for y in y0..y1 {
        let dy = y as f32 + 0.5 - cy;
        for x in x0..x1 {
            let dx = x as f32 + 0.5 - cx;
            let dist = (dx * dx + dy * dy).sqrt();
            let ring_d = (dist - radius).abs() - half_t;
            if ring_d >= 1.2 {
                continue;
            }
            let mut cov = (0.5 - ring_d).clamp(0.0, 1.0);
            if !full_circle {
                let ang = dy.atan2(dx).to_degrees().rem_euclid(360.0);
                let rel = (ang - s_norm).rem_euclid(360.0);
                if rel > span {
                    continue;
                }
                let edge_dist = rel.min(span - rel);
                let deg_px = (1.5 / radius.max(1.0)).to_degrees().max(0.5);
                if edge_dist < deg_px {
                    cov *= (edge_dist / deg_px).clamp(0.0, 1.0);
                }
            }
            if cov > 0.002 {
                blend_pixel_src_over(buf, w, x, y, fill, cov);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn rasterize_gradient_rgba(
    buf: &mut [u8],
    w: u32,
    h: u32,
    kind: GradientKind,
    angle_deg: f32,
    center_x: f32,
    center_y: f32,
    radius: f32,
    stops: &[GradientStop],
) {
    if stops.is_empty() || w == 0 || h == 0 || buf.len() < (w as usize) * (h as usize) * 4 {
        return;
    }
    let mut sorted: Vec<GradientStop> = stops.to_vec();
    sorted.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    let use_oklch = matches!(kind, GradientKind::LinearOklch | GradientKind::RadialOklch);

    // 预计算 512 槽 1D 浮点色带查找表，避免全画布 200 万像素重复执行 OKLCH/多段色标搜索
    const RAMP_N: usize = 512;
    let mut ramp = [[0.0f32; 4]; RAMP_N];
    let last = sorted[sorted.len() - 1];
    for (i, slot) in ramp.iter_mut().enumerate() {
        let tc = (i as f32) / ((RAMP_N - 1) as f32);
        let c = if tc <= sorted[0].pos {
            [
                sorted[0].color[0] as f32,
                sorted[0].color[1] as f32,
                sorted[0].color[2] as f32,
                sorted[0].color[3] as f32,
            ]
        } else if tc >= last.pos {
            [last.color[0] as f32, last.color[1] as f32, last.color[2] as f32, last.color[3] as f32]
        } else {
            let mut res = [last.color[0] as f32, last.color[1] as f32, last.color[2] as f32, last.color[3] as f32];
            for pair in sorted.windows(2) {
                let a = pair[0];
                let b = pair[1];
                if tc >= a.pos && tc <= b.pos {
                    let f = ((tc - a.pos) / (b.pos - a.pos).max(1e-5)).clamp(0.0, 1.0);
                    if use_oklch {
                        let oc = oklch_lerp_rgba(a.color, b.color, f);
                        res = [oc[0] as f32, oc[1] as f32, oc[2] as f32, oc[3] as f32];
                    } else {
                        let inv_f = 1.0 - f;
                        res = [
                            a.color[0] as f32 * inv_f + b.color[0] as f32 * f,
                            a.color[1] as f32 * inv_f + b.color[1] as f32 * f,
                            a.color[2] as f32 * inv_f + b.color[2] as f32 * f,
                            a.color[3] as f32 * inv_f + b.color[3] as f32 * f,
                        ];
                    }
                    break;
                }
            }
            res
        };
        *slot = c;
    }

    let ramp_scale = (RAMP_N - 1) as f32;
    let sample_ramp = |t: f32, x: u32, y_term: f32| -> [u8; 4] {
        let ign = (52.982_918 * ((x as f32 * 0.067_110_56 + y_term).fract())).fract();
        let dither = ign - 0.5;
        let idx_f = t.clamp(0.0, 1.0) * ramp_scale;
        let i0 = idx_f as usize;
        let i1 = (i0 + 1).min(RAMP_N - 1);
        let frac = idx_f - i0 as f32;
        let c0 = ramp[i0];
        let c1 = ramp[i1];
        [
            (c0[0] + (c1[0] - c0[0]) * frac + dither).clamp(0.0, 255.0).round() as u8,
            (c0[1] + (c1[1] - c0[1]) * frac + dither).clamp(0.0, 255.0).round() as u8,
            (c0[2] + (c1[2] - c0[2]) * frac + dither).clamp(0.0, 255.0).round() as u8,
            (c0[3] + (c1[3] - c0[3]) * frac).clamp(0.0, 255.0).round() as u8,
        ]
    };

    let wf = w as f32;
    let hf = h as f32;
    match kind {
        GradientKind::Linear | GradientKind::LinearOklch => {
            let rad = angle_deg.to_radians();
            let dir_x = rad.cos();
            let dir_y = rad.sin();
            let cx = wf * 0.5;
            let cy = hf * 0.5;
            let inv_span = 1.0 / (2.0 * (cx * dir_x.abs() + cy * dir_y.abs()).max(1.0));
            let dt_dx = dir_x * inv_span;
            let dx0 = 0.5 - cx;
            for y in 0..h {
                let dy = y as f32 + 0.5 - cy;
                let y_term = y as f32 * 0.005_837_15;
                let mut t = (dx0 * dir_x + dy * dir_y) * inv_span + 0.5;
                let row = (y as usize) * (w as usize) * 4;
                for x in 0..w {
                    let col = sample_ramp(t, x, y_term);
                    let off = row + (x as usize) * 4;
                    buf[off..off + 4].copy_from_slice(&col);
                    t += dt_dx;
                }
            }
        }
        GradientKind::Radial | GradientKind::RadialOklch => {
            let cx = if center_x.abs() > 1e-3 || center_y.abs() > 1e-3 {
                center_x
            } else {
                wf * 0.5
            };
            let cy = if center_x.abs() > 1e-3 || center_y.abs() > 1e-3 {
                center_y
            } else {
                hf * 0.5
            };
            let rad = if radius > 1.0 {
                radius
            } else {
                (wf * wf + hf * hf).sqrt() * 0.5
            };
            let inv_rad = 1.0 / rad.max(1.0);
            for y in 0..h {
                let dy = y as f32 + 0.5 - cy;
                let dy2 = dy * dy;
                let y_term = y as f32 * 0.005_837_15;
                let row = (y as usize) * (w as usize) * 4;
                for x in 0..w {
                    let dx = x as f32 + 0.5 - cx;
                    let t = (dx * dx + dy2).sqrt() * inv_rad;
                    let col = sample_ramp(t, x, y_term);
                    let off = row + (x as usize) * 4;
                    buf[off..off + 4].copy_from_slice(&col);
                }
            }
        }
    }
}

fn sample_camera_shake(t_sec: f32, pp: &PostProcess) -> (f32, f32) {
    let amp = pp.shake_amplitude;
    let f = pp.shake_frequency.max(0.5);
    let s1 = (pp.shake_seed % 997) as f32 * 0.13;
    let s2 = ((pp.shake_seed / 7) % 991) as f32 * 0.17;
    let tau = std::f32::consts::TAU;
    let sx = amp
        * (0.62 * (tau * f * t_sec + s1).sin() + 0.38 * (tau * f * 1.73 * t_sec + s2).cos());
    let sy = amp
        * (0.58 * (tau * f * 1.29 * t_sec + s2).sin() + 0.42 * (tau * f * 2.11 * t_sec + s1).cos());
    (sx, sy)
}

#[inline]
fn aces_filmic(x: f32) -> f32 {
    let v = x.max(0.0);
    ((v * (2.51 * v + 0.03)) / (v * (2.43 * v + 0.59) + 0.14)).clamp(0.0, 1.0)
}

fn apply_post_process_in_place(
    buf: &mut [u8],
    w: u32,
    h: u32,
    pp: &PostProcess,
    frame_seed: u32,
) {
    if w == 0 || h == 0 {
        return;
    }
    let wi = w as usize;
    let hi = h as usize;
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let inv_cx = 1.0 / cx.max(1.0);
    let inv_cy = 1.0 / cy.max(1.0);

    // 提前计算宽银幕黑边高度，所有后处理遍历均跳过上下将被抹黑的 letterbox 行
    let bar_h: u32 = if pp.letterbox_ratio > 0.01 && h > 0 {
        let cur_ratio = w as f32 / h as f32;
        if pp.letterbox_ratio > cur_ratio + 0.01 {
            let target_h = (w as f32 / pp.letterbox_ratio).round().max(1.0) as u32;
            ((h.saturating_sub(target_h)) / 2).min(h / 2)
        } else {
            0
        }
    } else {
        0
    };
    let active_y0 = bar_h;
    let active_y1 = h.saturating_sub(bar_h);

    // 1. 可选径向镜头色散（Chromatic Aberration）
    let ca = pp.chromatic_aberration.clamp(0.0, 4.0);
    if ca > 0.05 && active_y0 < active_y1 {
        let src = buf.to_vec();
        let src_ref = &src;
        let row_bytes = wi * 4;
        let active_rows = (active_y1 - active_y0) as usize;
        let active_slice = &mut buf[(active_y0 as usize) * row_bytes..(active_y1 as usize) * row_bytes];
        let process_ca_band = |start_y: u32, band: &mut [u8]| {
            for (local_y, row_slice) in band.chunks_exact_mut(row_bytes).enumerate() {
                let y = start_y + local_y as u32;
                let ny = (y as f32 + 0.5 - cy) * inv_cy;
                for x in 0..w {
                    let nx = (x as f32 + 0.5 - cx) * inv_cx;
                    let r2 = (nx * nx + ny * ny).min(2.0);
                    let shift_x = nx * r2 * ca;
                    let shift_y = ny * r2 * ca;
                    let rx = ((x as f32 + shift_x).round() as i32).clamp(0, w as i32 - 1) as usize;
                    let ry = ((y as f32 + shift_y).round() as i32).clamp(0, h as i32 - 1) as usize;
                    let bx = ((x as f32 - shift_x).round() as i32).clamp(0, w as i32 - 1) as usize;
                    let by = ((y as f32 - shift_y).round() as i32).clamp(0, h as i32 - 1) as usize;
                    let off = (x as usize) * 4;
                    row_slice[off] = src_ref[(ry * wi + rx) * 4];
                    row_slice[off + 2] = src_ref[(by * wi + bx) * 4 + 2];
                }
            }
        };
        if active_rows >= 256 {
            let workers = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .clamp(2, 8);
            let band_rows = active_rows.div_ceil(workers);
            let band_bytes = band_rows * row_bytes;
            std::thread::scope(|scope| {
                for (idx, band) in active_slice.chunks_mut(band_bytes).enumerate() {
                    let start_y = active_y0 + (idx * band_rows) as u32;
                    scope.spawn(move || process_ca_band(start_y, band));
                }
            });
        } else {
            process_ca_band(active_y0, active_slice);
        }
    }

    // 2. 可选半分辨率光学泛光（Optical Bloom / Halation）
    let bloom_str = pp.bloom_strength.clamp(0.0, 1.5);
    let bloom_buf: Option<(usize, usize, Vec<f32>)> = if bloom_str > 0.002 && w >= 4 && h >= 4 {
        let bw = (wi / 2).max(2);
        let bh = (hi / 2).max(2);
        let thresh = pp.bloom_threshold.clamp(0.25, 0.99);
        let knee = (1.0 - thresh).max(0.05);
        let mut cur = vec![0.0f32; bw * bh * 3];
        let by0 = (active_y0 as usize / 2).min(bh);
        let by1 = ((active_y1 as usize + 1) / 2).min(bh);
        for by in by0..by1 {
            let sy = (by * 2).min(hi - 1);
            let sy1 = (sy + 1).min(hi - 1);
            for bx in 0..bw {
                let sx = (bx * 2).min(wi - 1);
                let sx1 = (sx + 1).min(wi - 1);
                let mut acc = [0.0f32; 3];
                for &(px, py) in &[(sx, sy), (sx1, sy), (sx, sy1), (sx1, sy1)] {
                    let o = (py * wi + px) * 4;
                    acc[0] += buf[o] as f32;
                    acc[1] += buf[o + 1] as f32;
                    acc[2] += buf[o + 2] as f32;
                }
                let r = acc[0] / (4.0 * 255.0);
                let g = acc[1] / (4.0 * 255.0);
                let b = acc[2] / (4.0 * 255.0);
                let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                if luma > thresh {
                    let w_hi = ((luma - thresh) / knee).clamp(0.0, 1.5);
                    let bo = (by * bw + bx) * 3;
                    cur[bo] = r * w_hi;
                    cur[bo + 1] = g * w_hi;
                    cur[bo + 2] = b * w_hi;
                }
            }
        }
        let rad = (pp.bloom_radius as usize / 2).clamp(1, 24);
        running_sum_blur_f32::<3>(&mut cur, bw, bh, rad, 2);
        Some((bw, bh, cur))
    } else {
        None
    };

    // 3. 单遍调色 + Bloom 叠加 + Filmic 色调映射 + 暗角 + 胶片微颗粒
    const INV_255: f32 = 1.0 / 255.0;
    let contrast = pp.contrast.clamp(0.2, 2.5);
    let do_contrast = (contrast - 1.0).abs() > 0.002;
    let sat = pp.saturation.clamp(0.0, 2.5);
    let do_sat = (sat - 1.0).abs() > 0.002;
    let warmth = pp.warmth.clamp(-1.0, 1.0);
    let do_warmth = warmth.abs() > 0.002;
    let vig = pp.vignette_strength.clamp(0.0, 1.0);
    let do_vig = vig > 0.002;
    let soft = pp.vignette_softness.clamp(0.1, 1.0);
    let vig_start = (1.0 - soft).clamp(0.0, 0.95);
    let inv_vig_span = 1.0 / (1.42 - vig_start).max(0.05);
    let grain = pp.grain_strength.clamp(0.0, 0.25);
    let do_grain = grain > 0.001;
    let filmic = pp.filmic_tone_map;
    let lut_str = pp.lut_strength.clamp(0.0, 1.0);
    let active_lut = if lut_str > 0.002 {
        pp.lut_preset.build_lut()
    } else {
        None
    };
    let active_lut_ref = active_lut.as_ref();
    let st_str = pp.split_tone_strength.clamp(0.0, 1.0);
    let do_split_tone = st_str > 0.002 && (pp.shadows_tint.is_some() || pp.highlights_tint.is_some());
    let shadows_rgb = pp.shadows_tint.map(|c| [f32::from(c[0]) * INV_255, f32::from(c[1]) * INV_255, f32::from(c[2]) * INV_255]);
    let highlights_rgb = pp.highlights_tint.map(|c| [f32::from(c[0]) * INV_255, f32::from(c[1]) * INV_255, f32::from(c[2]) * INV_255]);
    let do_posterize = pp.posterize_levels >= 2;
    let posterize_lv = (pp.posterize_levels.clamp(2, 16) - 1) as f32;
    let inv_posterize_lv = 1.0 / posterize_lv;
    let hs = pp.halftone_strength.clamp(0.0, 1.0);
    let do_halftone = hs > 0.001;
    let halftone_inv_p = std::f32::consts::FRAC_1_SQRT_2 / pp.halftone_scale.clamp(3.0, 24.0);
    let do_tint = pp.tint_rgba[3] > 0;
    let tint_a = (f32::from(pp.tint_rgba[3]) * INV_255).clamp(0.0, 1.0);
    let tint_r = f32::from(pp.tint_rgba[0]) * INV_255;
    let tint_g = f32::from(pp.tint_rgba[1]) * INV_255;
    let tint_b = f32::from(pp.tint_rgba[2]) * INV_255;
    let target_hue_norm = pp.selective_hue_deg.map(|h_deg| h_deg.rem_euclid(360.0));
    let sel_hue_tol = pp.selective_hue_tolerance.max(5.0);
    let sel_bg_sat = pp.selective_bg_saturation.clamp(0.0, 1.0);
    let ds = pp.dust_specks_strength.clamp(0.0, 1.0);
    let do_dust = ds > 0.002;
    let dust_step_mix = (((frame_seed / 2) as u64).wrapping_mul(1_442_695_040_888_963_407)) ^ pp.shake_seed;
    let do_scanline = pp.scanline_strength > 0.002;
    let scanline_dark = 1.0 - pp.scanline_strength.clamp(0.0, 1.0) * 0.34;
    let fl = pp.exposure_flash.clamp(0.0, 1.0);
    let do_flash = fl > 0.002;
    let seed_mix = (frame_seed.wrapping_mul(747_796_405)).wrapping_add(2_891_336_453);

    let has_pixel_grade = bloom_buf.is_some()
        || do_contrast
        || do_sat
        || do_warmth
        || do_split_tone
        || active_lut_ref.is_some()
        || filmic
        || do_vig
        || do_grain
        || do_posterize
        || do_halftone
        || do_tint
        || target_hue_norm.is_some()
        || do_dust
        || do_scanline
        || do_flash;

    let is_simple_film_grade = has_pixel_grade
        && bloom_buf.is_none()
        && !do_split_tone
        && active_lut_ref.is_none()
        && !do_posterize
        && !do_halftone
        && !do_tint
        && target_hue_norm.is_none()
        && !do_dust
        && !do_scanline;

    if is_simple_film_grade && active_y0 < active_y1 {
        // Branchless specialized FMA fast-path for FilmFinishPreset (zero nested thread thrashing, LLVM AVX2/AVX-512 friendly!)
        let row_bytes = wi * 4;
        let active_slice = &mut buf[(active_y0 as usize) * row_bytes..(active_y1 as usize) * row_bytes];
        let mut nx2_lut = vec![0.0f32; wi];
        for x in 0..wi {
            let nx = (x as f32 + 0.5 - cx) * inv_cx;
            nx2_lut[x] = nx * nx;
        }
        let vig_r0 = 0.35f32;
        let vig_r0_sq = vig_r0 * vig_r0;
        let vig_s = pp.vignette_strength.clamp(0.0, 1.0);
        let vig_inv_span = 1.0 / (pp.vignette_softness.clamp(0.1, 1.0) * 1.15).max(0.05);
        let simd_params = crate::simd_kernels::SimpleFilmGradeParams::new(
            do_contrast,
            contrast,
            do_sat,
            sat,
            do_warmth,
            warmth,
            filmic,
            do_flash,
            fl,
            do_vig,
            vig_r0,
            vig_s,
            vig_inv_span,
            do_grain,
            grain,
            seed_mix,
        );
        if crate::simd_kernels::post_process_simple_film_grade_simd(
            active_slice,
            wi,
            active_y0,
            cy,
            inv_cy,
            &nx2_lut,
            &simd_params,
        ) {
            // 已由 AVX2+FMA 8 像素并行路径完成
        } else {
        for (local_y, row_slice) in active_slice.chunks_exact_mut(row_bytes).enumerate() {
            let y = active_y0 + local_y as u32;
            let ny = (y as f32 + 0.5 - cy) * inv_cy;
            let ny2 = ny * ny;
            let row_grain_mix = y.wrapping_mul(668_265_263) ^ seed_mix;
            for x in 0..wi {
                let off = x * 4;
                let mut r = row_slice[off] as f32 * INV_255;
                let mut g = row_slice[off + 1] as f32 * INV_255;
                let mut b = row_slice[off + 2] as f32 * INV_255;
                if do_contrast {
                    r = (r - 0.5) * contrast + 0.5;
                    g = (g - 0.5) * contrast + 0.5;
                    b = (b - 0.5) * contrast + 0.5;
                }
                if do_sat {
                    let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    r = luma + (r - luma) * sat;
                    g = luma + (g - luma) * sat;
                    b = luma + (b - luma) * sat;
                }
                if do_warmth {
                    r += warmth * 0.10;
                    g += warmth * 0.02;
                    b -= warmth * 0.10;
                }
                if filmic {
                    r = aces_filmic(r);
                    g = aces_filmic(g);
                    b = aces_filmic(b);
                }
                if do_flash {
                    r += fl * (1.0 - r);
                    g += fl * (1.0 - g);
                    b += fl * (1.0 - b);
                }
                if do_vig {
                    let r2 = nx2_lut[x] + ny2;
                    if r2 > vig_r0_sq {
                        let dist = r2.sqrt();
                        let t = ((dist - vig_r0) * vig_inv_span).clamp(0.0, 1.0);
                        let fall = 1.0 - vig_s * (t * t * (3.0 - 2.0 * t));
                        r *= fall;
                        g *= fall;
                        b *= fall;
                    }
                }
                if do_grain {
                    let mut h = (x as u32).wrapping_mul(374_761_393) ^ row_grain_mix;
                    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
                    let n = (((h ^ (h >> 16)) & 0xFFFF) as f32 * (2.0 / 65535.0) - 1.0) * grain;
                    r += n;
                    g += n;
                    b += n;
                }
                row_slice[off] = (r.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                row_slice[off + 1] = (g.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                row_slice[off + 2] = (b.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        }
        }
    } else if has_pixel_grade && active_y0 < active_y1 {
        let row_bytes = wi * 4;
        let active_rows = (active_y1 - active_y0) as usize;
        let active_slice = &mut buf[(active_y0 as usize) * row_bytes..(active_y1 as usize) * row_bytes];
        let bloom_ref = bloom_buf.as_ref();
        let process_pp_band = |start_y: u32, band: &mut [u8]| {
            for (local_y, row_slice) in band.chunks_exact_mut(row_bytes).enumerate() {
                let y = start_y + local_y as u32;
                let ny = (y as f32 + 0.5 - cy) * inv_cy;
                let ny2 = ny * ny;
                let row_grain_mix = y.wrapping_mul(668_265_263) ^ seed_mix;
                let row_dust_mix = ((y as u64).wrapping_mul(668_265_263)) ^ dust_step_mix;
                let scanline_row = do_scanline && (y & 1) == 1;
                let bloom_y = bloom_ref.map(|&(bw, bh, _)| {
                    let fy = ((y as f32 + 0.5) * 0.5 - 0.5).clamp(0.0, (bh - 1) as f32);
                    let y0 = fy.floor() as usize;
                    let y1 = (y0 + 1).min(bh - 1);
                    let wy = fy - y0 as f32;
                    (y0 * bw, y1 * bw, wy, 1.0 - wy)
                });
                for x in 0..w {
                    let off = (x as usize) * 4;
                    let mut r = row_slice[off] as f32 * INV_255;
                    let mut g = row_slice[off + 1] as f32 * INV_255;
                    let mut b = row_slice[off + 2] as f32 * INV_255;

                    if let (Some(&(bw, _, ref bdata)), Some((y0_row, y1_row, wy, inv_wy))) = (bloom_ref, bloom_y) {
                        let fx = ((x as f32 + 0.5) * 0.5 - 0.5).clamp(0.0, (bw - 1) as f32);
                        let x0 = fx.floor() as usize;
                        let x1 = (x0 + 1).min(bw - 1);
                        let wx = fx - x0 as f32;
                        let inv_wx = 1.0 - wx;
                        let i00 = (y0_row + x0) * 3;
                        let i10 = (y0_row + x1) * 3;
                        let i01 = (y1_row + x0) * 3;
                        let i11 = (y1_row + x1) * 3;
                        let w00 = inv_wx * inv_wy;
                        let w10 = wx * inv_wy;
                        let w01 = inv_wx * wy;
                        let w11 = wx * wy;
                        let br = bdata[i00] * w00 + bdata[i10] * w10 + bdata[i01] * w01 + bdata[i11] * w11;
                        let bg = bdata[i00 + 1] * w00
                            + bdata[i10 + 1] * w10
                            + bdata[i01 + 1] * w01
                            + bdata[i11 + 1] * w11;
                        let bb = bdata[i00 + 2] * w00
                            + bdata[i10 + 2] * w10
                            + bdata[i01 + 2] * w01
                            + bdata[i11 + 2] * w11;
                        r += br * bloom_str;
                        g += bg * bloom_str;
                        b += bb * bloom_str;
                    }

                    if do_contrast {
                        r = (r - 0.5) * contrast + 0.5;
                        g = (g - 0.5) * contrast + 0.5;
                        b = (b - 0.5) * contrast + 0.5;
                    }
                    if do_sat {
                        let luma = 0.299 * r + 0.587 * g + 0.114 * b;
                        r = luma + (r - luma) * sat;
                        g = luma + (g - luma) * sat;
                        b = luma + (b - luma) * sat;
                    }
                    if do_warmth {
                        r += warmth * 0.08;
                        g += warmth * 0.02;
                        b -= warmth * 0.08;
                    }
                    if do_split_tone {
                        let luma = (0.299 * r + 0.587 * g + 0.114 * b).clamp(0.0, 1.0);
                        if let Some(sh) = shadows_rgb {
                            let w_sh = (1.0 - luma) * (1.0 - luma) * st_str;
                            r = r * (1.0 - w_sh) + sh[0] * w_sh;
                            g = g * (1.0 - w_sh) + sh[1] * w_sh;
                            b = b * (1.0 - w_sh) + sh[2] * w_sh;
                        }
                        if let Some(hi_c) = highlights_rgb {
                            let w_hi = luma * luma * st_str;
                            r = r * (1.0 - w_hi) + hi_c[0] * w_hi;
                            g = g * (1.0 - w_hi) + hi_c[1] * w_hi;
                            b = b * (1.0 - w_hi) + hi_c[2] * w_hi;
                        }
                    }
                    if let Some(lut) = active_lut_ref {
                        let [lr, lg, lb] = lut.sample_trilinear(r, g, b);
                        r = r * (1.0 - lut_str) + lr * lut_str;
                        g = g * (1.0 - lut_str) + lg * lut_str;
                        b = b * (1.0 - lut_str) + lb * lut_str;
                    }
                    if filmic {
                        // 适度保留原色明度，仅柔和滚降高光区，避免过暗
                        r = r * 0.35 + aces_filmic(r * 1.15) * 0.65;
                        g = g * 0.35 + aces_filmic(g * 1.15) * 0.65;
                        b = b * 0.35 + aces_filmic(b * 1.15) * 0.65;
                    }
                    if do_vig {
                        let nx = (x as f32 + 0.5 - cx) * inv_cx;
                        let dist = (nx * nx + ny2).sqrt();
                        let edge = ((dist - vig_start) * inv_vig_span).clamp(0.0, 1.0);
                        let factor = 1.0 - vig * edge * edge;
                        r *= factor;
                        g *= factor;
                        b *= factor;
                    }
                    if do_grain {
                        let mut hval = (x.wrapping_mul(374_761_393)).wrapping_add(row_grain_mix);
                        hval = (hval ^ (hval >> 13)).wrapping_mul(1_274_126_177);
                        hval ^= hval >> 16;
                        let n = (hval as f32 / u32::MAX as f32) * 2.0 - 1.0;
                        // 中间调颗粒感最强，纯黑/纯白自动衰减
                        let luma = (0.299 * r + 0.587 * g + 0.114 * b).clamp(0.0, 1.0);
                        let mid_w = 0.35 + 0.65 * (1.0 - (2.0 * luma - 1.0).abs());
                        let delta = n * grain * mid_w;
                        r += delta;
                        g += delta;
                        b += delta;
                    }
                    if do_posterize {
                        let qr = (r.clamp(0.0, 1.0) * posterize_lv).round() * inv_posterize_lv;
                        let qg = (g.clamp(0.0, 1.0) * posterize_lv).round() * inv_posterize_lv;
                        let qb = (b.clamp(0.0, 1.0) * posterize_lv).round() * inv_posterize_lv;
                        r = r * 0.18 + qr * 0.82;
                        g = g * 0.18 + qg * 0.82;
                        b = b * 0.18 + qb * 0.82;
                    }
                    if do_halftone {
                        let u = (x as f32 + y as f32) * halftone_inv_p;
                        let v = (y as f32 - x as f32) * halftone_inv_p;
                        let du = u - u.round();
                        let dv = v - v.round();
                        let dist = (du * du + dv * dv).sqrt();
                        let luma = (0.299 * r + 0.587 * g + 0.114 * b).clamp(0.0, 1.0);
                        if luma > 0.52 {
                            let dot_r = ((luma - 0.44) * 0.62).clamp(0.0, 0.46);
                            let dot = ((dot_r - dist) / 0.08 + 0.5).clamp(0.0, 1.0);
                            let boost = dot * hs * 0.28;
                            r += boost;
                            g += boost;
                            b += boost;
                        } else if luma < 0.46 {
                            let dot_r = ((0.50 - luma) * 0.58).clamp(0.0, 0.45);
                            let dot = ((dot_r - dist) / 0.08 + 0.5).clamp(0.0, 1.0);
                            let dark = 1.0 - dot * hs * 0.42;
                            r *= dark;
                            g *= dark;
                            b *= dark;
                        }
                    }
                    if do_tint {
                        r = r * (1.0 - tint_a) + tint_r * tint_a;
                        g = g * (1.0 - tint_a) + tint_g * tint_a;
                        b = b * (1.0 - tint_a) + tint_b * tint_a;
                    }
                    if let Some(target_hue) = target_hue_norm {
                        let cmax = r.max(g).max(b);
                        let cmin = r.min(g).min(b);
                        let delta = cmax - cmin;
                        // 快路径：中性灰像素直接跳过色相除法与取模
                        if delta > 0.008 {
                            let sat_v = delta / cmax.max(1e-4);
                            let keep = if sat_v < 0.16 {
                                0.0
                            } else {
                                let hue = if (cmax - r).abs() < 1e-5 {
                                    60.0 * (((g - b) / delta).rem_euclid(6.0))
                                } else if (cmax - g).abs() < 1e-5 {
                                    60.0 * (((b - r) / delta) + 2.0)
                                } else {
                                    60.0 * (((r - g) / delta) + 4.0)
                                };
                                let mut diff = (hue - target_hue).abs();
                                if diff > 180.0 {
                                    diff = 360.0 - diff;
                                }
                                ((sel_hue_tol * 1.4 - diff) / (sel_hue_tol * 0.65)).clamp(0.0, 1.0)
                            };
                            let eff_sat = sel_bg_sat * (1.0 - keep) + keep;
                            let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                            r = luma + (r - luma) * eff_sat;
                            g = luma + (g - luma) * eff_sat;
                            b = luma + (b - luma) * eff_sat;
                        }
                    }
                    if do_dust {
                        let h = ((x as u64).wrapping_mul(374_761_393)) ^ row_dust_mix;
                        let h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
                        let u = ((h >> 8) & 0xffff) as f32 / 65535.0;
                        if u > 1.0 - ds * 0.0045 {
                            let speck = 0.55 + 0.45 * ds;
                            r = r + (0.95 - r) * speck;
                            g = g + (0.91 - g) * speck;
                            b = b + (0.82 - b) * speck;
                        } else if u < ds * 0.0018 {
                            r *= 0.25;
                            g *= 0.25;
                            b *= 0.25;
                        }
                    }
                    if scanline_row {
                        r *= scanline_dark;
                        g *= scanline_dark;
                        b *= scanline_dark;
                    }
                    if do_flash {
                        r = r + (1.0 - r) * fl;
                        g = g + (1.0 - g) * fl;
                        b = b + (1.0 - b) * fl;
                    }
                    row_slice[off] = (r.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    row_slice[off + 1] = (g.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    row_slice[off + 2] = (b.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                }
            }
        };
        if active_rows >= 256 {
            let workers = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .clamp(2, 8);
            let band_rows = active_rows.div_ceil(workers);
            let band_bytes = band_rows * row_bytes;
            std::thread::scope(|scope| {
                for (idx, band) in active_slice.chunks_mut(band_bytes).enumerate() {
                    let start_y = active_y0 + (idx * band_rows) as u32;
                    scope.spawn(move || process_pp_band(start_y, band));
                }
            });
        } else {
            process_pp_band(active_y0, active_slice);
        }
    }
    // 复古丝网印/孔版印刷红青套色错位（均匀方向位移，区别于径向镜头色散）
    if pp.riso_misalign_px > 0.1 {
        let shift = pp.riso_misalign_px.clamp(0.1, 8.0).round() as i32;
        if shift > 0 {
            let snap = buf.to_vec();
            let wi = w as i32;
            let hi = h as i32;
            let wu = w as usize;
            for y in (active_y0 as i32)..(active_y1 as i32) {
                let ry = (y - (shift / 2)).clamp(0, hi - 1) as usize;
                let by = (y + (shift / 2)).clamp(0, hi - 1) as usize;
                let dst_row = (y as usize) * wu * 4;
                let r_row = ry * wu * 4;
                let b_row = by * wu * 4;
                for x in 0..wi {
                    let rx = (x + shift).clamp(0, wi - 1) as usize;
                    let bx = (x - shift).clamp(0, wi - 1) as usize;
                    let di = dst_row + (x as usize) * 4;
                    buf[di] = ((u32::from(snap[di]) * 3 + u32::from(snap[r_row + rx * 4]) * 5) >> 3) as u8;
                    buf[di + 2] = ((u32::from(snap[di + 2]) * 3 + u32::from(snap[b_row + bx * 4 + 2]) * 5) >> 3) as u8;
                }
            }
        }
    }
    // 王家卫式抽帧高光定向拖影（仅提取亮部做 Screen 叠加，无 RGB 彩虹色边）
    if pp.step_print_smear > 0.005 {
        let strength = pp.step_print_smear.clamp(0.0, 1.2);
        let rad = pp.step_print_angle_deg.to_radians();
        let dx_dir = rad.cos();
        let dy_dir = rad.sin();
        let snap = buf.to_vec();
        let wi = w as i32;
        let hi = h as i32;
        let wu = w as usize;
        let max_dist = 14.0 + strength * 26.0;
        const TAPS: usize = 6;
        let mut tap_table = [(0i32, 0i32, 0.0f32); TAPS];
        let mut w_sum = 0.0f32;
        for s in 1..=TAPS {
            let frac = s as f32 / TAPS as f32;
            let dist = frac * max_dist;
            let ox = (dx_dir * dist).round() as i32;
            let oy = (dy_dir * dist).round() as i32;
            let wt_base = 1.0 - frac * 0.72;
            tap_table[s - 1] = (ox, oy, wt_base);
            w_sum += wt_base;
        }
        let k = (strength * 0.68) / w_sum.max(1e-4);
        const INV_HL_SPAN: f32 = 1.0 / 0.44;
        for y in active_y0..active_y1 {
            let yi = y as i32;
            let dst_row = (y as usize) * wu * 4;
            for x in 0..w {
                let xi = x as i32;
                let mut acc_r = 0.0f32;
                let mut acc_g = 0.0f32;
                let mut acc_b = 0.0f32;
                for &(ox, oy, wt_base) in &tap_table {
                    let sx = (xi - ox).clamp(0, wi - 1) as usize;
                    let sy = (yi - oy).clamp(0, hi - 1) as usize;
                    let si = (sy * wu + sx) * 4;
                    let sr = snap[si] as f32 * INV_255;
                    let sg = snap[si + 1] as f32 * INV_255;
                    let sb = snap[si + 2] as f32 * INV_255;
                    let luma = 0.2126 * sr + 0.7152 * sg + 0.0722 * sb;
                    if luma > 0.56 {
                        let hl = ((luma - 0.56) * INV_HL_SPAN).min(1.0);
                        let wt = wt_base * hl;
                        acc_r += sr * wt;
                        acc_g += sg * wt;
                        acc_b += sb * wt;
                    }
                }
                if acc_r > 1e-4 || acc_g > 1e-4 || acc_b > 1e-4 {
                    let mr = (acc_r * k).clamp(0.0, 0.85);
                    let mg = (acc_g * k).clamp(0.0, 0.85);
                    let mb = (acc_b * k).clamp(0.0, 0.85);
                    let di = dst_row + (x as usize) * 4;
                    let dr = buf[di] as f32 * INV_255;
                    let dg = buf[di + 1] as f32 * INV_255;
                    let db = buf[di + 2] as f32 * INV_255;
                    // Screen 混合避免高光过曝死白
                    let nr = 1.0 - (1.0 - dr) * (1.0 - mr);
                    let ng = 1.0 - (1.0 - dg) * (1.0 - mg);
                    let nb = 1.0 - (1.0 - db) * (1.0 - mb);
                    buf[di] = (nr.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    buf[di + 1] = (ng.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    buf[di + 2] = (nb.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                }
            }
        }
    }
    if pp.radial_blur_strength > 0.002 {
        let strength = pp.radial_blur_strength.clamp(0.0, 1.0) * 0.14;
        let cx = pp.radial_blur_center[0].clamp(0.0, 1.0) * w as f32;
        let cy = pp.radial_blur_center[1].clamp(0.0, 1.0) * h as f32;
        let snap = buf.to_vec();
        let max_x = (w - 1) as f32;
        let max_y = (h - 1) as f32;
        let wu = w as usize;
        let r_mid_sq = ((w.min(h) as f32) * 0.24).powi(2);
        for y in active_y0..active_y1 {
            let dy = y as f32 - cy;
            let dy2 = dy * dy;
            let dst_row = (y as usize) * wu * 4;
            for x in 0..w {
                let dx = x as f32 - cx;
                let d2 = dx * dx + dy2;
                if d2 < 9.0 {
                    continue;
                }
                let samples: u32 = if d2 < r_mid_sq { 5 } else { 7 };
                let step = strength / (samples - 1) as f32;
                let mut r_acc = 0u32;
                let mut g_acc = 0u32;
                let mut b_acc = 0u32;
                let xf = x as f32;
                let yf = y as f32;
                for s in 0..samples {
                    let frac = s as f32 * step;
                    let sx = (xf - dx * frac).clamp(0.0, max_x) as usize;
                    let sy = (yf - dy * frac).clamp(0.0, max_y) as usize;
                    let si = (sy * wu + sx) * 4;
                    r_acc += u32::from(snap[si]);
                    g_acc += u32::from(snap[si + 1]);
                    b_acc += u32::from(snap[si + 2]);
                }
                let di = dst_row + (x as usize) * 4;
                buf[di] = (r_acc / samples) as u8;
                buf[di + 1] = (g_acc / samples) as u8;
                buf[di + 2] = (b_acc / samples) as u8;
            }
        }
    }
    // 电影宽银幕黑边（置于后处理末尾，字幕轨在其后叠回）
    if bar_h > 0 {
        let row_bytes = (w as usize) * 4;
        for y in 0..bar_h {
            let start = (y as usize) * row_bytes;
            for px in buf[start..start + row_bytes].chunks_exact_mut(4) {
                px[0] = 0; px[1] = 0; px[2] = 0; px[3] = 255;
            }
        }
        for y in (h - bar_h)..h {
            let start = (y as usize) * row_bytes;
            for px in buf[start..start + row_bytes].chunks_exact_mut(4) {
                px[0] = 0; px[1] = 0; px[2] = 0; px[3] = 255;
            }
        }
    }
}

/// 在联系表每格左上角压印紧凑的 5×7 帧号徽标（如 `F0`、`F48`），便于 AI/人工快速定位帧号。
fn stamp_frame_badge(buf: &mut [u8], w: u32, h: u32, ox: u32, oy: u32, frame_idx: u32) {
    let label = format!("F{frame_idx}");
    let char_w = 6u32;
    let badge_w = label.len() as u32 * char_w + 6;
    let badge_h = 11u32;
    let x1 = (ox + badge_w).min(w);
    let y1 = (oy + badge_h).min(h);
    for y in oy..y1 {
        for x in ox..x1 {
            blend_pixel_src_over(buf, w, x, y, [14, 16, 20, 195], 1.0);
        }
    }
    let mut cursor_x = ox + 3;
    let cursor_y = oy + 2;
    for ch in label.bytes() {
        let glyph = bitmap_5x7(ch);
        for (ry, &bits) in glyph.iter().enumerate() {
            let py = cursor_y + ry as u32;
            if py >= h {
                continue;
            }
            for rx in 0..5u32 {
                if (bits >> (4 - rx)) & 1 != 0 {
                    let px = cursor_x + rx;
                    if px < w {
                        blend_pixel_src_over(buf, w, px, py, [242, 245, 248, 255], 1.0);
                    }
                }
            }
        }
        cursor_x += char_w;
    }
}

fn bitmap_5x7(ch: u8) -> [u8; 7] {
    match ch {
        b'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        b'0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        b'1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        b'2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        b'3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        b'4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        b'5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        b'6' => [0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110],
        b'7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        b'8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        b'9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110],
        _ => [0; 7],
    }
}


/// 渲染多镜头转场（FadeColor / InkWashWipe / IrisCircle / WipeLeft / WipeRight）。
pub(crate) fn apply_transitions_slice_in_place(
    buf: &mut [u8],
    w: u32,
    h: u32,
    transitions: &[TransitionClip],
    frame_f: f32,
) {
    apply_transitions_in_place(buf, w, h, transitions, frame_f);
}

fn apply_transitions_in_place(
    buf: &mut [u8],
    w: u32,
    h: u32,
    transitions: &[TransitionClip],
    frame_f: f32,
) {
    let wf = w as f32;
    let hf = h as f32;
    let cx = wf * 0.5;
    let cy = hf * 0.5;
    let max_rad = (cx * cx + cy * cy).sqrt().max(1.0);

    for tr in transitions {
        if frame_f < tr.start_frame || frame_f > tr.end_frame {
            continue;
        }
        let dur = (tr.end_frame - tr.start_frame).max(1.0);
        let u = ((frame_f - tr.start_frame) / dur).clamp(0.0, 1.0);
        // 钟形包络：在镜头切点 (u=0.5) 处达到 1.0 完全覆盖，两端平滑退散为 0
        let bell = (std::f32::consts::PI * u).sin().clamp(0.0, 1.0);
        let col = tr.color;
        let base_a = col[3] as f32 / 255.0;
        if base_a <= 0.002 {
            continue;
        }

        match tr.kind {
            TransitionKind::FadeColor => {
                let a = (bell * bell * (3.0 - 2.0 * bell)) * base_a;
                if a <= 0.002 {
                    continue;
                }
                for px in buf.chunks_exact_mut(4) {
                    for c in 0..3 {
                        px[c] = (px[c] as f32 * (1.0 - a) + col[c] as f32 * a)
                            .clamp(0.0, 255.0)
                            .round() as u8;
                    }
                }
            }
            TransitionKind::InkWashWipe => {
                // 有机多频水墨晕染遮罩：墨云从四周与中心起伏漫过再退散
                let thresh = 1.0 - bell * 1.18;
                let feather = 0.24f32;
                for y in 0..h {
                    let ny = y as f32 / hf.max(1.0);
                    let row = (y * w) as usize * 4;
                    for x in 0..w {
                        let nx = x as f32 / wf.max(1.0);
                        // 3 阶无周期三角波近似有机墨晕场（无需额外噪声表，零分配极速）
                        let n1 = ((nx * 4.3 + ny * 2.1).sin() * (ny * 3.7 - nx * 1.9).cos()) * 0.5 + 0.5;
                        let n2 = ((nx * 9.7 - ny * 6.3 + 1.4).sin() * (ny * 8.9 + nx * 5.1).cos()) * 0.5 + 0.5;
                        let n3 = (nx * 19.1 + ny * 15.7).sin() * 0.5 + 0.5;
                        let field = n1 * 0.55 + n2 * 0.30 + n3 * 0.15;
                        let cov = ((field - thresh) / feather).clamp(0.0, 1.0);
                        let a = cov * cov * (3.0 - 2.0 * cov) * base_a;
                        if a <= 0.002 {
                            continue;
                        }
                        let off = row + (x as usize) * 4;
                        for c in 0..3 {
                            buf[off + c] = (buf[off + c] as f32 * (1.0 - a) + col[c] as f32 * a)
                                .clamp(0.0, 255.0)
                                .round() as u8;
                        }
                    }
                }
            }
            TransitionKind::IrisCircle => {
                let open_r = (1.0 - bell) * max_rad * 1.08;
                let feather = (max_rad * 0.08).max(8.0);
                for y in 0..h {
                    let dy = y as f32 + 0.5 - cy;
                    let row = (y * w) as usize * 4;
                    for x in 0..w {
                        let dx = x as f32 + 0.5 - cx;
                        let d = (dx * dx + dy * dy).sqrt();
                        let cov = ((d - open_r) / feather).clamp(0.0, 1.0);
                        let a = cov * base_a;
                        if a <= 0.002 {
                            continue;
                        }
                        let off = row + (x as usize) * 4;
                        for c in 0..3 {
                            buf[off + c] = (buf[off + c] as f32 * (1.0 - a) + col[c] as f32 * a)
                                .clamp(0.0, 255.0)
                                .round() as u8;
                        }
                    }
                }
            }
            TransitionKind::WipeLeft | TransitionKind::WipeRight => {
                let is_right = tr.kind == TransitionKind::WipeRight;
                // 前半段遮罩扫入覆盖，后半段继续同向扫出揭示新镜头
                let feather = (wf * 0.08).max(12.0);
                for y in 0..h {
                    let row = (y * w) as usize * 4;
                    for x in 0..w {
                        let px = if is_right { x as f32 } else { wf - x as f32 };
                        let cov = if u <= 0.5 {
                            let edge = (u * 2.0) * (wf + feather);
                            ((edge - px) / feather).clamp(0.0, 1.0)
                        } else {
                            let edge = ((u - 0.5) * 2.0) * (wf + feather);
                            ((px - (edge - feather)) / feather).clamp(0.0, 1.0)
                        };
                        let a = cov * base_a;
                        if a <= 0.002 {
                            continue;
                        }
                        let off = row + (x as usize) * 4;
                        for c in 0..3 {
                            buf[off + c] = (buf[off + c] as f32 * (1.0 - a) + col[c] as f32 * a)
                                .clamp(0.0, 255.0)
                                .round() as u8;
                        }
                    }
                }
            }
            TransitionKind::BlurSlide => {
                let peak = (std::f32::consts::PI * u).sin().clamp(0.0, 1.0);
                let radius = (peak * wf * 0.055).round() as i32;
                if radius >= 2 {
                    const TAPS: usize = 9;
                    const HALF: i32 = (TAPS as i32) / 2;
                    let mut offsets = [0i32; TAPS];
                    for (idx, k) in (-HALF..=HALF).enumerate() {
                        offsets[idx] = k * radius / HALF;
                    }
                    let row_bytes = (w as usize) * 4;
                    let max_x = w as i32 - 1;
                    // 仅分配单行暂存缓冲（L1 缓存常驻），避免整帧 8MB 克隆
                    let mut row_snap = vec![0u8; row_bytes];
                    for y in 0..h {
                        let row = (y as usize) * row_bytes;
                        row_snap.copy_from_slice(&buf[row..row + row_bytes]);
                        for x in 0..w {
                            let xi = x as i32;
                            let mut r = 0u32;
                            let mut g = 0u32;
                            let mut b = 0u32;
                            for &ox in &offsets {
                                let sx = (xi + ox).clamp(0, max_x) as usize;
                                let o = sx * 4;
                                r += u32::from(row_snap[o]);
                                g += u32::from(row_snap[o + 1]);
                                b += u32::from(row_snap[o + 2]);
                            }
                            let off = row + (x as usize) * 4;
                            buf[off] = (r / TAPS as u32) as u8;
                            buf[off + 1] = (g / TAPS as u32) as u8;
                            buf[off + 2] = (b / TAPS as u32) as u8;
                        }
                    }
                }
            }
            TransitionKind::ZoomBlur => {
                let peak = (std::f32::consts::PI * u).sin().clamp(0.0, 1.0);
                let strength = peak * 0.14;
                if strength > 0.005 {
                    let src = buf.to_vec();
                    let cx = wf * 0.5;
                    let cy = hf * 0.5;
                    let wi = w as usize;
                    let max_xf = wf - 1.0;
                    let max_yf = hf - 1.0;
                    const SAMPLES: usize = 7;
                    let mut factors = [0.0f32; SAMPLES];
                    for s in 0..SAMPLES {
                        factors[s] = 1.0 - strength * (s as f32 / (SAMPLES - 1) as f32);
                    }
                    for y in 0..h {
                        let dy = y as f32 - cy;
                        let mut sy_rows = [0usize; SAMPLES];
                        for s in 0..SAMPLES {
                            let sy = (cy + dy * factors[s]).round().clamp(0.0, max_yf) as usize;
                            sy_rows[s] = sy * wi * 4;
                        }
                        let row = (y as usize) * wi * 4;
                        for x in 0..w {
                            let dx = x as f32 - cx;
                            let mut r = 0u32;
                            let mut g = 0u32;
                            let mut b = 0u32;
                            for s in 0..SAMPLES {
                                let sx = (cx + dx * factors[s]).round().clamp(0.0, max_xf) as usize;
                                let o = sy_rows[s] + sx * 4;
                                r += u32::from(src[o]);
                                g += u32::from(src[o + 1]);
                                b += u32::from(src[o + 2]);
                            }
                            let off = row + (x as usize) * 4;
                            buf[off] = (r / SAMPLES as u32) as u8;
                            buf[off + 1] = (g / SAMPLES as u32) as u8;
                            buf[off + 2] = (b / SAMPLES as u32) as u8;
                        }
                    }
                }
            }
            TransitionKind::FilmBurn => {
                let peak = (std::f32::consts::PI * u).sin().clamp(0.0, 1.0);
                let cx = wf * (0.25 + 0.5 * u);
                let cy = hf * 0.48;
                let max_r = wf.hypot(hf) * 0.65;
                for y in 0..h {
                    let row = (y * w) as usize * 4;
                    let dy = y as f32 - cy;
                    for x in 0..w {
                        let dx = x as f32 - cx;
                        let n = ((x as f32 * 0.015).sin() * (y as f32 * 0.013).cos()) * 0.18;
                        let d = (dx.hypot(dy) / max_r + n).clamp(0.0, 1.2);
                        let glow = ((1.0 - d * 0.85).max(0.0) * peak * 1.35).clamp(0.0, 1.0);
                        if glow <= 0.005 {
                            continue;
                        }
                        let off = row + (x as usize) * 4;
                        let core = (glow * glow).min(1.0);
                        let add_r = (glow * 255.0 + core * 120.0) * base_a;
                        let add_g = (glow * 128.0 + core * 145.0) * base_a;
                        let add_b = (glow * 34.0 + core * 110.0) * base_a;
                        buf[off] = (buf[off] as f32 + add_r).min(255.0) as u8;
                        buf[off + 1] = (buf[off + 1] as f32 + add_g).min(255.0) as u8;
                        buf[off + 2] = (buf[off + 2] as f32 + add_b).min(255.0) as u8;
                    }
                }
            }
            TransitionKind::GlowDissolve => {
                let peak = (std::f32::consts::PI * u).sin().clamp(0.0, 1.0);
                for y in 0..h {
                    let row = (y * w) as usize * 4;
                    for x in 0..w {
                        let off = row + (x as usize) * 4;
                        let lum = (buf[off] as f32 * 0.299 + buf[off + 1] as f32 * 0.587 + buf[off + 2] as f32 * 0.114) / 255.0;
                        let edge_dist = (lum - peak).abs();
                        let rim = (1.0 - edge_dist / 0.16).clamp(0.0, 1.0) * peak;
                        let wash = (peak * 0.85 * base_a).clamp(0.0, 1.0);
                        for c in 0..3 {
                            let base_v = buf[off + c] as f32 * (1.0 - wash) + col[c] as f32 * wash;
                            buf[off + c] = (base_v + rim * 180.0).clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            }
            TransitionKind::FlashCut => {
                let peak = (std::f32::consts::PI * u).sin().clamp(0.0, 1.0);
                let flash = (peak * peak * base_a).clamp(0.0, 1.0);
                if flash > 0.004 {
                    for px in buf.chunks_exact_mut(4) {
                        px[0] = (px[0] as f32 + (col[0] as f32 - px[0] as f32) * flash).clamp(0.0, 255.0) as u8;
                        px[1] = (px[1] as f32 + (col[1] as f32 - px[1] as f32) * flash).clamp(0.0, 255.0) as u8;
                        px[2] = (px[2] as f32 + (col[2] as f32 - px[2] as f32) * flash).clamp(0.0, 255.0) as u8;
                    }
                }
            }
            TransitionKind::LightLeak => {
                // 黄昏逆光暖色镜头漏光扫过转场（Screen 滤色叠加，随 u 从右向左柔和漫开再消散）
                let peak = (std::f32::consts::PI * u).sin().clamp(0.0, 1.0);
                let sweep_cx = 1.15 - u * 1.30;
                let strength = peak * base_a;
                if strength > 0.004 {
                    let lr = f32::from(col[0]).max(220.0);
                    let lg = f32::from(col[1]).max(150.0);
                    let lb = f32::from(col[2]).max(85.0);
                    let wi = w as usize;
                    let hi = h as usize;
                    let wf = w.max(1) as f32;
                    let hf = h.max(1) as f32;
                    for y in 0..hi {
                        let yn = y as f32 / hf;
                        let row = y * wi * 4;
                        for x in 0..wi {
                            let xn = x as f32 / wf;
                            let dx = (xn - sweep_cx) * 1.35 + (yn - 0.35) * 0.45;
                            let glow = (1.0 - (dx * dx * 2.4)).clamp(0.0, 1.0);
                            let w_leak = (glow * glow * strength * 0.92).clamp(0.0, 0.95);
                            if w_leak <= 0.004 {
                                continue;
                            }
                            let off = row + x * 4;
                            // Screen 滤色混合，保留暗部层次同时绽放暖橙漏光
                            let r0 = f32::from(buf[off]) / 255.0;
                            let g0 = f32::from(buf[off + 1]) / 255.0;
                            let b0 = f32::from(buf[off + 2]) / 255.0;
                            let r1 = (lr / 255.0) * w_leak;
                            let g1 = (lg / 255.0) * w_leak;
                            let b1 = (lb / 255.0) * w_leak;
                            buf[off] = ((1.0 - (1.0 - r0) * (1.0 - r1)) * 255.0).clamp(0.0, 255.0) as u8;
                            buf[off + 1] = ((1.0 - (1.0 - g0) * (1.0 - g1)) * 255.0).clamp(0.0, 255.0) as u8;
                            buf[off + 2] = ((1.0 - (1.0 - b0) * (1.0 - b1)) * 255.0).clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            }
        }
    }
}


/// 按进度 `progress ∈ [0, 1]` 对矢量图形执行几何路径修剪（Trim Paths）。
/// - `Polyline`：按真实累计弧长精确截断并线性插值末点与末宽；
/// - `Ring`：按起止角平滑扫过 `start_deg -> start_deg + (end_deg - start_deg) * progress`；
/// - `Capsule`：沿轴线从 `(x0, y0)` 向 `(x1, y1)` 渐进伸展；
/// - 其他图形：在 `progress > 0.001` 时保持原样。
fn trim_vector_shape(shape: &VectorShape, progress: f32) -> Option<VectorShape> {
    let t = progress.clamp(0.0, 1.0);
    if t <= 0.0005 {
        return None;
    }
    if t >= 0.9995 {
        return Some(shape.clone());
    }
    match shape {
        VectorShape::Polyline {
            points,
            width_start,
            width_end,
            color,
        } => {
            if points.len() < 2 {
                return None;
            }
            let mut cum = Vec::with_capacity(points.len());
            cum.push(0.0f32);
            let mut total = 0.0f32;
            for i in 1..points.len() {
                let seg = (points[i][0] - points[i - 1][0]).hypot(points[i][1] - points[i - 1][1]);
                total += seg;
                cum.push(total);
            }
            if total <= 1e-4 {
                return None;
            }
            let target = total * t;
            let mut out_pts = Vec::with_capacity(points.len());
            out_pts.push(points[0]);
            for i in 1..points.len() {
                if cum[i] <= target {
                    out_pts.push(points[i]);
                } else {
                    let prev = cum[i - 1];
                    let seg_len = (cum[i] - prev).max(1e-5);
                    let frac = ((target - prev) / seg_len).clamp(0.0, 1.0);
                    let x = points[i - 1][0] + (points[i][0] - points[i - 1][0]) * frac;
                    let y = points[i - 1][1] + (points[i][1] - points[i - 1][1]) * frac;
                    out_pts.push([x, y]);
                    break;
                }
            }
            if out_pts.len() < 2 {
                return None;
            }
            Some(VectorShape::Polyline {
                points: out_pts,
                width_start: *width_start,
                width_end: *width_start + (*width_end - *width_start) * t,
                color: *color,
            })
        }
        VectorShape::DashedPolyline {
            points,
            width_start,
            width_end,
            color,
            dash_length,
            dash_gap,
            dash_offset,
        } => {
            if points.len() < 2 {
                return None;
            }
            let mut cum = Vec::with_capacity(points.len());
            cum.push(0.0f32);
            let mut total = 0.0f32;
            for i in 1..points.len() {
                total += (points[i][0] - points[i - 1][0]).hypot(points[i][1] - points[i - 1][1]);
                cum.push(total);
            }
            if total <= 1e-4 {
                return None;
            }
            let target = total * t;
            let mut out_pts = Vec::with_capacity(points.len());
            out_pts.push(points[0]);
            for i in 1..points.len() {
                if cum[i] <= target {
                    out_pts.push(points[i]);
                } else {
                    let prev = cum[i - 1];
                    let seg_len = (cum[i] - prev).max(1e-5);
                    let frac = ((target - prev) / seg_len).clamp(0.0, 1.0);
                    out_pts.push([
                        points[i - 1][0] + (points[i][0] - points[i - 1][0]) * frac,
                        points[i - 1][1] + (points[i][1] - points[i - 1][1]) * frac,
                    ]);
                    break;
                }
            }
            if out_pts.len() < 2 {
                return None;
            }
            Some(VectorShape::DashedPolyline {
                points: out_pts,
                width_start: *width_start,
                width_end: *width_start + (*width_end - *width_start) * t,
                color: *color,
                dash_length: *dash_length,
                dash_gap: *dash_gap,
                dash_offset: *dash_offset,
            })
        }
        VectorShape::Ring {
            cx,
            cy,
            radius,
            thickness,
            start_deg,
            end_deg,
            fill,
        } => Some(VectorShape::Ring {
            cx: *cx,
            cy: *cy,
            radius: *radius,
            thickness: *thickness,
            start_deg: *start_deg,
            end_deg: *start_deg + (*end_deg - *start_deg) * t,
            fill: *fill,
        }),
        VectorShape::Capsule {
            x0,
            y0,
            x1,
            y1,
            r0,
            r1,
            color,
        } => Some(VectorShape::Capsule {
            x0: *x0,
            y0: *y0,
            x1: *x0 + (*x1 - *x0) * t,
            y1: *y0 + (*y1 - *y0) * t,
            r0: *r0,
            r1: *r0 + (*r1 - *r0) * t,
            color: *color,
        }),
        VectorShape::BrushStroke {
            points,
            width,
            color,
            medium,
            seed,
        } => {
            if points.len() < 2 {
                return Some(shape.clone());
            }
            let mut seg_lens = Vec::with_capacity(points.len() - 1);
            let mut total = 0.0f32;
            for seg in points.windows(2) {
                let d = (seg[1][0] - seg[0][0]).hypot(seg[1][1] - seg[0][1]);
                seg_lens.push(d);
                total += d;
            }
            if total <= 1e-4 {
                return Some(shape.clone());
            }
            let target = total * t;
            let mut out_pts = Vec::with_capacity(points.len());
            out_pts.push(points[0]);
            let mut acc = 0.0f32;
            for (idx, &d) in seg_lens.iter().enumerate() {
                if acc + d >= target {
                    let frac = ((target - acc) / d.max(1e-5)).clamp(0.0, 1.0);
                    let p0 = points[idx];
                    let p1 = points[idx + 1];
                    out_pts.push([p0[0] + (p1[0] - p0[0]) * frac, p0[1] + (p1[1] - p0[1]) * frac]);
                    break;
                }
                acc += d;
                out_pts.push(points[idx + 1]);
            }
            Some(VectorShape::BrushStroke {
                points: out_pts,
                width: *width,
                color: *color,
                medium: *medium,
                seed: *seed,
            })
        }
        VectorShape::TaperedStroke {
            points,
            widths,
            color,
            closed,
            taper_start,
            taper_end,
            roughness,
            seed,
        } => {
            if points.len() < 2 {
                return Some(shape.clone());
            }
            let mut seg_lens = Vec::with_capacity(points.len() - 1);
            let mut total = 0.0f32;
            for seg in points.windows(2) {
                let d = (seg[1][0] - seg[0][0]).hypot(seg[1][1] - seg[0][1]);
                seg_lens.push(d);
                total += d;
            }
            if total <= 1e-4 {
                return Some(shape.clone());
            }
            let target = total * t;
            let default_w = widths.last().copied().unwrap_or(6.0);
            let mut out_pts = Vec::with_capacity(points.len());
            let mut out_ws = Vec::with_capacity(points.len());
            out_pts.push(points[0]);
            out_ws.push(widths.first().copied().unwrap_or(default_w));
            let mut acc = 0.0f32;
            for (idx, &d) in seg_lens.iter().enumerate() {
                if acc + d >= target {
                    let frac = ((target - acc) / d.max(1e-5)).clamp(0.0, 1.0);
                    let p0 = points[idx];
                    let p1 = points[idx + 1];
                    let w0 = widths.get(idx).copied().unwrap_or(default_w);
                    let w1 = widths.get(idx + 1).copied().unwrap_or(default_w);
                    out_pts.push([p0[0] + (p1[0] - p0[0]) * frac, p0[1] + (p1[1] - p0[1]) * frac]);
                    out_ws.push(w0 + (w1 - w0) * frac);
                    break;
                }
                acc += d;
                out_pts.push(points[idx + 1]);
                out_ws.push(widths.get(idx + 1).copied().unwrap_or(default_w));
            }
            Some(VectorShape::TaperedStroke {
                points: out_pts,
                widths: out_ws,
                color: *color,
                closed: *closed && t >= 0.999,
                taper_start: *taper_start,
                taper_end: *taper_end,
                roughness: *roughness,
                seed: *seed,
            })
        }
        other => Some(other.clone()),
    }
}

/// 动画工程自动布局与性能预检报告（借鉴 motion-skills layout-check 与 MotionScore）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct ProjectDiagnostics {
    pub performance_grade: &'static str,
    pub cached_tracks: usize,
    pub dynamic_tracks: usize,
    pub flattened_base_candidates: usize,
    pub heavy_tracks: Vec<String>,
    pub layout_warnings: Vec<String>,
}

/// 轻量级预检（<5ms）：扫描文字重叠、越界裁切风险与逐帧重绘开销。
#[must_use]
pub fn audit_project_diagnostics(project: &AnimationProject) -> ProjectDiagnostics {
    let mut cached_tracks = 0usize;
    let mut dynamic_tracks = 0usize;
    let mut heavy_tracks = Vec::new();
    let mut layout_warnings = Vec::new();

    let w = project.width as f32;
    let h = project.height as f32;
    let total = project.total_frames.max(1);
    let mut text_boxes: Vec<(&str, f32, f32, f32, f32, u32, u32)> = Vec::new();
    let track_ids: BTreeSet<&str> = project.tracks.iter().map(|t| t.id.as_str()).collect();
    let parent_map: BTreeMap<&str, &str> = project
        .tracks
        .iter()
        .filter_map(|t| {
            t.parent_id
                .as_deref()
                .map(|p| (t.id.as_str(), p.split_once("::").map_or(p, |(r, _)| r)))
        })
        .collect();

    // 0. 引用完整性、时间窗合法性与父子环路检查
    for t in &project.tracks {
        if let Some(raw_pid) = t.parent_id.as_deref() {
            let (pid, opt_bone) = match raw_pid.split_once("::") {
                Some((r, b)) => (r, Some(b)),
                None => (raw_pid, None),
            };
            if !track_ids.contains(pid) {
                layout_warnings.push(format!("轨道 `{}` 引用了不存在的父级 parent_id `{pid}`", t.id));
            } else {
                if let Some(bone_id) = opt_bone {
                    if let Some(pt) = project.tracks.iter().find(|x| x.id == pid) {
                        match &pt.content {
                            TrackKind::Rigged { rig, .. } => {
                                if !rig.bones.iter().any(|b| b.id == bone_id) {
                                    layout_warnings.push(format!(
                                        "轨道 `{}` 绑定的骨骼 `{pid}::{bone_id}` 在父 Rig2D 中不存在",
                                        t.id
                                    ));
                                }
                            }
                            _ => {
                                layout_warnings.push(format!(
                                    "轨道 `{}` 指定了骨骼绑定 `{pid}::{bone_id}`，但父轨道 `{pid}` 不是 Rigged 类型",
                                    t.id
                                ));
                            }
                        }
                    }
                }
                let mut cur = Some(pid);
                let mut steps = 0usize;
                while let Some(node) = cur {
                    if node == t.id.as_str() {
                        layout_warnings.push(format!("轨道 `{}` 存在循环 parent_id 依赖链", t.id));
                        break;
                    }
                    steps += 1;
                    if steps > 32 {
                        break;
                    }
                    cur = parent_map.get(node).copied();
                }
            }
        }
        if let Some(mid) = t.matte_track_id.as_deref() {
            if !track_ids.contains(mid) {
                layout_warnings.push(format!("轨道 `{}` 引用了不存在的遮罩轨道 matte_track_id `{mid}`", t.id));
            }
        }
        if let (Some(inf), Some(outf)) = (t.in_frame, t.out_frame) {
            if inf > outf {
                layout_warnings.push(format!("轨道 `{}` 的 in_frame({inf}) 大于 out_frame({outf})，将永远不可见", t.id));
            }
        }
        if let Some(inf) = t.in_frame {
            if inf >= total {
                layout_warnings.push(format!("轨道 `{}` 的 in_frame({inf}) 超出工程总帧数({total})", t.id));
            }
        }
    }

    // 估算可命中静态底层预合并缓存的连续底层静态轨道数量
    let cam_static = project.paper_lock != PaperLockMode::WorldSpace
        && project.camera.x.keyframes.len() <= 1
        && project.camera.y.keyframes.len() <= 1
        && project.camera.zoom.keyframes.len() <= 1
        && project.camera.rotation_deg.keyframes.len() <= 1
        && project.camera.focus_depth.keyframes.len() <= 1
        && project.camera.dof_strength.keyframes.len() <= 1
        && project.post_process.shake_amplitude <= 0.01
        && project.post_process_keyframes.iter().all(|k| k.value.shake_amplitude <= 0.01);
    let mut flattened_base_candidates = 0usize;
    if cam_static {
        let mut order: Vec<usize> = (0..project.tracks.len()).collect();
        order.sort_by_key(|&i| (project.tracks[i].z_index, i));
        for idx in order {
            let t = &project.tracks[idx];
            if matches!(t.content, TrackKind::Group | TrackKind::SymbolDef { .. }) {
                continue;
            }
            let is_cached_kind = matches!(
                t.content,
                TrackKind::BitmapRgba { .. }
                    | TrackKind::Gradient { .. }
                    | TrackKind::StaticShapes { .. }
                    | TrackKind::Text { typewriter: false, stagger_mode: TextStaggerMode::None, .. }
            ) && !t.effects.has_trim_path();
            if is_cached_kind
                && t.visible
                && t.transform.keyframes.len() <= 1
                && t.in_frame.unwrap_or(0) == 0
                && t.out_frame.map_or(true, |o| o + 1 >= total)
                && t.reveal_mask.is_none()
                && t.matte_track_id.is_none()
                && t.motion_path.is_none()
                && t.oscillate.is_none()
                && t.effects.light_sweep.is_none()
                && t.effects.boil_px < 0.1
                && t.effects.mesh_warp.is_none()
                && t.effects.turbulence_amp.abs() < 0.05
                && t.effects.perspective.is_none()
                && t.effects.motion_blur_shutter < 0.01
                && t.effects.rim_light.map_or(true, |r| !r.follow_point_light)
            {
                flattened_base_candidates += 1;
            } else {
                break;
            }
        }
    }

    for t in &project.tracks {
        if !t.visible {
            continue;
        }
        if let Some(ref mp) = t.motion_path {
            if mp.points.len() < 2 {
                layout_warnings.push(format!("轨道 `{}` 的 MotionPath 控制点少于 2 个，路径无效", t.id));
            }
            if mp.end_frame <= mp.start_frame {
                layout_warnings.push(format!(
                    "轨道 `{}` 的 MotionPath end_frame({:.1}) <= start_frame({:.1})",
                    t.id, mp.end_frame, mp.start_frame
                ));
            }
        }
        let in_f = t.in_frame.unwrap_or(0);
        let out_f = t.out_frame.unwrap_or(project.total_frames.saturating_sub(1));
        match &t.content {
            TrackKind::Group | TrackKind::SymbolDef { .. } => {}
            TrackKind::StaticShapes { shapes, .. } => {
                if t.effects.has_trim_path() {
                    dynamic_tracks += 1;
                } else {
                    cached_tracks += 1;
                }
                // 检测负坐标局部矢量可能导致静默裁切
                let mut has_neg = false;
                for sh in shapes {
                    match sh {
                        VectorShape::Circle { cx, cy, radius, .. } if cx - radius < -2.0 || cy - radius < -2.0 => has_neg = true,
                        VectorShape::RoundedRect { x, y, .. } if *x < -2.0 || *y < -2.0 => has_neg = true,
                        _ => {}
                    }
                }
                if has_neg {
                    layout_warnings.push(format!(
                        "轨道 `{}` 包含负局部坐标图形，在应用 tx/ty 前会被局部画布裁切（建议用正坐标绘制并配合 pivot）",
                        t.id
                    ));
                }
            }
            TrackKind::BitmapRgba { .. } | TrackKind::Gradient { .. } => {
                cached_tracks += 1;
            }
            TrackKind::Text {
                text,
                x,
                y,
                font_size,
                vertical,
                align,
                typewriter,
                stagger_mode,
                ..
            } => {
                if *typewriter || *stagger_mode != TextStaggerMode::None {
                    dynamic_tracks += 1;
                } else {
                    cached_tracks += 1;
                }
                let char_count = text.chars().count().max(1) as f32;
                let (bw, bh) = if *vertical {
                    (*font_size * 1.15, char_count * (*font_size * 1.15))
                } else {
                    (char_count * (*font_size * 0.68), *font_size * 1.25)
                };
                let tf0 = t.transform.sample(in_f as f32);
                let left = match align {
                    TextAlign::Center => *x - bw * 0.5 + tf0.tx,
                    TextAlign::Right => *x - bw + tf0.tx,
                    TextAlign::Left => *x + tf0.tx,
                };
                let top = *y + tf0.ty;
                if left < -bw * 0.4 || top < -bh * 0.4 || left + bw > w + bw * 0.4 || top + bh > h + bh * 0.4 {
                    layout_warnings.push(format!("文字轨道 `{}` 初始位置可能超出画面边界", t.id));
                }
                text_boxes.push((t.id.as_str(), left, top, bw, bh, in_f, out_f));
            }
            TrackKind::InkPhysics { .. } => {
                dynamic_tracks += 1;
                heavy_tracks.push(format!("{}(ink_physics)", t.id));
            }
            TrackKind::Particles { count, .. } => {
                dynamic_tracks += 1;
                if *count > 80 {
                    heavy_tracks.push(format!("{}(particles={})", t.id, count));
                }
            }
            TrackKind::BitmapSequence { canvas_h, frames_dir, frame_paths, .. } => {
                dynamic_tracks += 1;
                if frames_dir.is_none() && frame_paths.is_empty() {
                    layout_warnings.push(format!("序列帧轨道 `{}` 未提供任何 frame_paths 或 frames_dir", t.id));
                }
                for fp in frame_paths.iter().take(4) {
                    if !std::path::Path::new(fp).exists() {
                        layout_warnings.push(format!("序列帧轨道 `{}` 帧文件不存在: {}", t.id, fp));
                        break;
                    }
                }
                for check_f in [in_f as f32, out_f as f32] {
                    let tf = t.transform.sample(check_f);
                    let bottom = tf.ty + (*canvas_h as f32) * tf.sy;
                    if bottom > h + 10.0 {
                        layout_warnings.push(format!(
                            "序列帧轨道 `{}` 在第 {:.0} 帧底边(y={:.1})超出画布高度({:.0})，可能裁切脚底",
                            t.id, check_f, bottom, h
                        ));
                        break;
                    }
                }
            }
            TrackKind::WaterReflection { canvas_h, horizon_y, .. } => {
                dynamic_tracks += 1;
                if *horizon_y <= 0.0 || *horizon_y >= *canvas_h as f32 {
                    layout_warnings.push(format!(
                        "水面倒影轨道 `{}` 的 horizon_y={:.1} 超出画布高度 0..{}，倒影将不可见",
                        t.id, horizon_y, canvas_h
                    ));
                }
            }
            TrackKind::ProceduralGauge { width, height, .. } => {
                dynamic_tracks += 1;
                if *width <= 0.0 || *height <= 0.0 {
                    layout_warnings.push(format!(
                        "程序化仪表轨道 `{}` 宽高非法 ({:.1}x{:.1})",
                        t.id, width, height
                    ));
                }
            }
            TrackKind::Rigged { rig, .. } => {
                dynamic_tracks += 1;
                let ids: std::collections::HashSet<&str> = rig.bones.iter().map(|b| b.id.as_str()).collect();
                for b in &rig.bones {
                    if let Some(ref p) = b.parent {
                        if !ids.contains(p.as_str()) {
                            layout_warnings.push(format!(
                                "骨骼轨道 `{}` 的骨骼 `{}` 引用了不存在的父骨骼 `{}`",
                                t.id, b.id, p
                            ));
                        }
                    }
                }
                for att in &rig.attachments {
                    if !ids.contains(att.bone_id.as_str()) {
                        layout_warnings.push(format!(
                            "骨骼轨道 `{}` 的挂件引用了不存在的骨骼 `{}`",
                            t.id, att.bone_id
                        ));
                    }
                }
            }
            TrackKind::SlotSwitch { slots, cues, .. } => {
                dynamic_tracks += 1;
                for c in cues {
                    if !slots.contains_key(&c.slot) {
                        layout_warnings.push(format!(
                            "口型/槽位切换轨道 `{}` 在第 {} 帧引用了未定义槽位 `{}`",
                            t.id, c.frame, c.slot
                        ));
                        break;
                    }
                }
            }
            TrackKind::VectorMorph { closed, keyframes, .. } => {
                dynamic_tracks += 1;
                if keyframes.len() < 2 {
                    layout_warnings.push(format!(
                        "矢量形变轨道 `{}` 关键帧少于 2 个（当前 {}），不会产生形变动画",
                        t.id, keyframes.len()
                    ));
                }
                if *closed && keyframes.iter().any(|k| k.points.len() < 3) {
                    layout_warnings.push(format!(
                        "闭合矢量形变轨道 `{}` 存在少于 3 个顶点的关键帧，无法构成封闭多边形",
                        t.id
                    ));
                }
            }
            TrackKind::CelSequence { .. }
            | TrackKind::SymbolInstance { .. }
            | TrackKind::VideoClip { .. }
            | TrackKind::Precomp { .. }
            | TrackKind::PointLight { .. }
            | TrackKind::Cable { .. }
            | TrackKind::RainGlass { .. }
            | TrackKind::Subtitle { .. } => {
                dynamic_tracks += 1;
            }
            TrackKind::SmokeFlow { region, .. } => {
                dynamic_tracks += 1;
                if region.is_none() {
                    heavy_tracks.push(format!("{}(smoke_flow_fullscreen)", t.id));
                }
            }
            TrackKind::GoboShadow { .. } => {
                dynamic_tracks += 1;
                heavy_tracks.push(format!("{}(gobo_shadow)", t.id));
            }
            TrackKind::ImpactFrame { .. } | TrackKind::CelFx { .. } => {
                dynamic_tracks += 1;
            }
            TrackKind::Puppet25D { puppet } => {
                dynamic_tracks += 1;
                let mut part_z: BTreeMap<&str, f32> = BTreeMap::new();
                let mut part_vcount: BTreeMap<&str, usize> = BTreeMap::new();
                for part in &puppet.parts {
                    part_z.insert(part.id.as_str(), part.z_sort);
                    part_vcount.insert(part.id.as_str(), part.mesh.vertices.len());
                    if let Some(ref fp) = part.texture.file_path {
                        if !fp.is_empty() {
                            let path = std::path::Path::new(fp);
                            if !path.exists() {
                                layout_warnings.push(format!(
                                    "Puppet25D `{}` 部件 `{}` 贴图文件不存在: {}",
                                    t.id, part.id, fp
                                ));
                            } else {
                                let low = part.id.to_lowercase();
                                let is_eye_mouth = low.contains("sclera")
                                    || low.contains("iris")
                                    || low.contains("eye")
                                    || low.contains("mouth")
                                    || low.contains("brow");
                                for wmsg in crate::asset_prep::audit_image_cutout_artifacts(path, is_eye_mouth) {
                                    layout_warnings.push(format!("Puppet25D `{}` {}", t.id, wmsg));
                                }
                            }
                        }
                    }
                }
                for part in &puppet.parts {
                    if let Some(cid) = part.clip_by_part_id.as_deref() {
                        match part_z.get(cid) {
                            None => layout_warnings.push(format!(
                                "Puppet25D `{}` 部件 `{}` 引用了不存在的裁切容器 clip_by_part_id `{cid}`",
                                t.id, part.id
                            )),
                            Some(&cz) if cz >= part.z_sort => layout_warnings.push(format!(
                                "Puppet25D `{}` 部件 `{}`(z={:.1}) 的裁切容器 `{cid}`(z={:.1}) 层级倒置，裁切将静默失效",
                                t.id, part.id, part.z_sort, cz
                            )),
                            _ => {}
                        }
                    }
                }
                for param in &puppet.parameters {
                    for b in &param.bindings {
                        match b.target {
                            crate::puppet25d::ParamTarget::ScaleX | crate::puppet25d::ParamTarget::ScaleY => {
                                if b.scalar_values.iter().any(|&v| v >= 0.8) {
                                    layout_warnings.push(format!(
                                        "Puppet25D `{}` 参数 `{}` 绑定 `{}` 使用了增量语义 {:?} 但传入了 >=0.8 的值（实际会乘以 1+v 导致翻倍拉伸），请改用 ScaleXMul/ScaleYMul 或传 0 附近增量",
                                        t.id, param.id, b.part_id, b.target
                                    ));
                                }
                            }
                            crate::puppet25d::ParamTarget::DeformMesh => {
                                if let Some(&vc) = part_vcount.get(b.part_id.as_str()) {
                                    for (gi, g) in b.deform_values.iter().enumerate() {
                                        if g.len() != vc {
                                            layout_warnings.push(format!(
                                                "Puppet25D `{}` 参数 `{}` 的 DeformMesh 绑定 `{}` 第 {} 组顶点数({})与网格顶点数({})不匹配",
                                                t.id, param.id, b.part_id, gi, g.len(), vc
                                            ));
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            TrackKind::Npr3DClip { spec } => {
                dynamic_tracks += 1;
                let has_bg_track = project.tracks.iter().any(|ot| {
                    ot.id != t.id && ot.z_index < t.z_index && matches!(ot.content, TrackKind::BitmapRgba { .. })
                });
                if let Some(ref fp) = spec.vrm_path {
                    if !fp.is_empty() && !std::path::Path::new(fp).exists() {
                        layout_warnings.push(format!(
                            "Npr3DClip `{}` 引用的 VRM/GLB 模型文件不存在: {}",
                            t.id, fp
                        ));
                    }
                }
                if has_bg_track && spec.action_preset == "turntable_360" {
                    layout_warnings.push(format!(
                        "Npr3DClip `{}` 在带实景背景的镜头中使用了 `turntable_360`（角色原地像手办自转易穿帮），建议改用 `relaxed_idle_lookback` 或 `walk_toward_camera`",
                        t.id
                    ));
                }
                if has_bg_track && spec.env_tint.is_none() {
                    layout_warnings.push(format!(
                        "Npr3DClip `{}` 未配置 `env_tint` 环境光融合，在夕阳/冷色背景中易出现白衣发冷出戏（建议用 `sample_bg_env_tint` 自动采样）",
                        t.id
                    ));
                }
            }
            TrackKind::VolumetricRays { ray_count, .. } => {
                dynamic_tracks += 1;
                if *ray_count > 10 {
                    heavy_tracks.push(format!("{}(volumetric_rays={})", t.id, ray_count));
                }
            }
        }
        if t.effects.blur_px > 12.0 {
            heavy_tracks.push(format!("{}(blur_px={:.0})", t.id, t.effects.blur_px));
        }
        if t.effects.motion_blur_shutter >= 0.01 {
            heavy_tracks.push(format!("{}(shutter={:.2})", t.id, t.effects.motion_blur_shutter));
        }
    }

    // 文字-文字重叠检测（仅在同一时间窗内）
    for i in 0..text_boxes.len() {
        for j in (i + 1)..text_boxes.len() {
            let (id_a, ax, ay, aw, ah, a_in, a_out) = text_boxes[i];
            let (id_b, bx, by, bw, bh, b_in, b_out) = text_boxes[j];
            if a_out < b_in || b_out < a_in {
                continue;
            }
            let ox = (ax + aw).min(bx + bw) - ax.max(bx);
            let oy = (ay + ah).min(by + bh) - ay.max(by);
            if ox > 8.0 && oy > 8.0 {
                layout_warnings.push(format!(
                    "文字轨道 `{id_a}` 与 `{id_b}` 在帧 [{}, {}] 存在重叠风险（约 {:.0}x{:.0}px）",
                    a_in.max(b_in),
                    a_out.min(b_out),
                    ox,
                    oy
                ));
            }
        }
    }

    let score_penalty = heavy_tracks.len() * 2 + dynamic_tracks;
    let performance_grade = if score_penalty <= 2 {
        "S"
    } else if score_penalty <= 5 {
        "A"
    } else if score_penalty <= 10 {
        "B"
    } else {
        "C"
    };

    // 4. 举一反三：推镜裁切风险检测（camera.zoom > 1.05 时，未锁屏的靠边文字极易被裁掉）
    let max_zoom = project
        .camera
        .zoom
        .keyframes
        .iter()
        .map(|k| k.value)
        .fold(project.camera.zoom.default_value, f32::max);
    if max_zoom > 1.05 {
        let margin_x = w * (1.0 - 1.0 / max_zoom) * 0.5;
        let margin_y = h * (1.0 - 1.0 / max_zoom) * 0.5;
        for &(tid, bx0, by0, bx1, by1, _, _) in &text_boxes {
            let is_screen_locked = project
                .tracks
                .iter()
                .find(|t| t.id == tid)
                .is_some_and(|t| t.screen_space || t.parallax_factor <= 0.01);
            if !is_screen_locked
                && (bx0 < margin_x || bx1 > w - margin_x || by0 < margin_y || by1 > h - margin_y)
            {
                layout_warnings.push(format!(
                    "文字轨道 `{tid}` 未开启 screen_space 且靠近画布边缘，camera.zoom={max_zoom:.2} 推镜时存在裁切风险"
                ));
            }
        }
    }

        ProjectDiagnostics {
        performance_grade,
        cached_tracks,
        dynamic_tracks,
        flattened_base_candidates,
        heavy_tracks,
        layout_warnings,
    }
}

fn smoothstep01(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 逐像素流体风场双线性形变（多谐波风场 + 空间羽化遮罩 + 锚定梯度）。
fn apply_wind_warp(
    src: &[u8],
    w: u32,
    h: u32,
    warp: &crate::timeline::WindWarp,
    time_sec: f32,
) -> Vec<u8> {
    let wi = w as usize;
    let hi = h as usize;
    if wi == 0 || hi == 0 || src.len() < wi * hi * 4 {
        return src.to_vec();
    }
    let mut out = src.to_vec();
    let wf = (wi - 1).max(1) as f32;
    let hf = (hi - 1).max(1) as f32;
    let feather = warp.feather.clamp(0.005, 0.5);
    let ang = warp.angle_deg.to_radians();
    let dir_x = ang.cos();
    let dir_y = ang.sin();
    let omega = std::f32::consts::TAU * warp.speed_hz;
    let k = warp.spatial_freq;

    let rx0 = warp.region_x_min.clamp(0.0, 1.0);
    let rx1 = warp.region_x_max.clamp(rx0 + 0.001, 1.0);
    let ry0 = warp.region_y_min.clamp(0.0, 1.0);
    let ry1 = warp.region_y_max.clamp(ry0 + 0.001, 1.0);

    // 仅遍历可能受风场影响的包围盒行，其余像素直接复用 memcpy 结果
    let y_start = ((ry0 - feather).clamp(0.0, 1.0) * hf).floor() as usize;
    let y_end = (((ry1 + feather).clamp(0.0, 1.0) * hf).ceil() as usize).min(hi - 1);
    let x_start = ((rx0 - feather).clamp(0.0, 1.0) * wf).floor() as usize;
    let x_end = (((rx1 + feather).clamp(0.0, 1.0) * wf).ceil() as usize).min(wi - 1);

    let inv_feather = 1.0 / feather;
    let inv_rx_span = 1.0 / (rx1 - rx0).max(0.001);
    let inv_ry_span = 1.0 / (ry1 - ry0).max(0.001);
    let phase1 = omega * time_sec;
    let phase2 = omega * 1.47 * time_sec - 1.3;
    let phase3 = omega * 1.13 * time_sec - 0.7;
    let k193 = k * 1.93;
    let k045 = k * 0.45;
    let k131 = k * 1.31;

    // 预计算水平权重（含水平锚点衰减），避免每行重复计算 smoothstep
    let mut x_weights = Vec::with_capacity(x_end - x_start + 1);
    for x in x_start..=x_end {
        let nx = x as f32 / wf;
        let mut wx = smoothstep01((nx - (rx0 - feather)) * inv_feather)
            * smoothstep01(((rx1 + feather) - nx) * inv_feather);
        if warp.anchor_mode == 1 {
            wx *= smoothstep01((rx1 - nx) * inv_rx_span);
        } else if warp.anchor_mode == 2 {
            wx *= smoothstep01((nx - rx0) * inv_rx_span);
        }
        x_weights.push(wx);
    }

    for y in y_start..=y_end {
        let ny = y as f32 / hf;
        let mut wy = smoothstep01((ny - (ry0 - feather)) * inv_feather)
            * smoothstep01(((ry1 + feather) - ny) * inv_feather);
        if warp.anchor_mode == 3 {
            wy *= smoothstep01((ry1 - ny) * inv_ry_span);
        }
        if wy <= 1e-4 {
            continue;
        }
        let yf = y as f32;
        let y_proj = yf * dir_y;
        let y_cross = yf * dir_x;
        let dst_row = y * wi * 4;
        for (xi, x) in (x_start..=x_end).enumerate() {
            let weight = x_weights[xi] * wy;
            if weight <= 1e-4 {
                continue;
            }
            let xf = x as f32;
            let proj = xf * dir_x + y_proj;
            let cross = -xf * dir_y + y_cross;
            let w1 = (proj * k - phase1).sin();
            let w2 = (proj * k193 + cross * k045 - phase2).sin();
            let wave = w1 * 0.68 + w2 * 0.32;
            let wave_x = (proj * k131 - phase3).cos() * 0.7 + w2 * 0.3;

            let sx = (xf - warp.amp_x * wave_x * weight).clamp(0.0, wf);
            let sy = (yf - warp.amp_y * wave * weight).clamp(0.0, hf);

            let x0 = sx.floor() as usize;
            let y0 = sy.floor() as usize;
            let x1 = (x0 + 1).min(wi - 1);
            let y1 = (y0 + 1).min(hi - 1);
            let i00 = (y0 * wi + x0) * 4;
            let i10 = (y0 * wi + x1) * 4;
            let i01 = (y1 * wi + x0) * 4;
            let i11 = (y1 * wi + x1) * 4;
            let dst = dst_row + x * 4;
            if (src[i00 + 3] | src[i10 + 3] | src[i01 + 3] | src[i11 + 3]) == 0 {
                out[dst..dst + 4].fill(0);
                continue;
            }
            let fx = sx - x0 as f32;
            let fy = sy - y0 as f32;
            let inv_fx = 1.0 - fx;
            let inv_fy = 1.0 - fy;
            // 预乘 Alpha 双线性插值，消除风吹发丝/衣摆透明边缘黑边
            let a00 = src[i00 + 3] as f32 * (inv_fx * inv_fy);
            let a10 = src[i10 + 3] as f32 * (fx * inv_fy);
            let a01 = src[i01 + 3] as f32 * (inv_fx * fy);
            let a11 = src[i11 + 3] as f32 * (fx * fy);
            let a_sum = a00 + a10 + a01 + a11;
            if a_sum <= 0.25 {
                out[dst..dst + 4].fill(0);
            } else {
                let inv_a = 1.0 / a_sum;
                for c in 0..3 {
                    let pm = src[i00 + c] as f32 * a00
                        + src[i10 + c] as f32 * a10
                        + src[i01 + c] as f32 * a01
                        + src[i11 + c] as f32 * a11;
                    out[dst + c] = (pm * inv_a).round().clamp(0.0, 255.0) as u8;
                }
                out[dst + 3] = a_sum.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// 像素级文字与主体碰撞审查（采样首/中/尾 3 帧，4× 步进）：
/// 将所有 `screen_space` 文字轨道与下方非文字动态主体分别光栅化，若文字有效像素与主体不透明区域重叠
/// 超过 12%，则输出精确帧号与重叠比例告警，解决静态 `audit_project_diagnostics` 漏报压边的问题。
#[must_use]
pub fn audit_project_visual_collisions(project: &AnimationProject) -> Vec<String> {
    let mut warnings = Vec::new();
    let text_indices: Vec<usize> = project
        .tracks
        .iter()
        .enumerate()
        .filter(|(_, t)| t.visible && t.screen_space && matches!(t.content, TrackKind::Text { .. }))
        .map(|(i, _)| i)
        .collect();
    if text_indices.is_empty() {
        return warnings;
    }

    // 仅保留非背景、非文字的前景/主体轨道（排除 z_index <= 0 的纯纸底/背景层）
    let mut subject_proj = project.clone();
    subject_proj.background_rgba = [0, 0, 0, 0];
    subject_proj.tracks.retain(|t| {
        t.visible
            && !t.screen_space
            && t.z_index > 0
            && !matches!(t.content, TrackKind::Text { .. } | TrackKind::Gradient { .. })
    });
    if subject_proj.tracks.is_empty() {
        return warnings;
    }

    let total = project.total_frames.max(1);
    let sample_frames = if total <= 2 {
        vec![0]
    } else {
        vec![0, total / 2, total - 1]
    };
    let mut subject_eng = AnimationEngine::new(subject_proj);
    let w = project.width as usize;
    let h = project.height as usize;

    for &ti in &text_indices {
        let mut text_proj = project.clone();
        text_proj.background_rgba = [0, 0, 0, 0];
        text_proj.tracks = vec![project.tracks[ti].clone()];
        let tid = project.tracks[ti].id.clone();
        let mut text_eng = AnimationEngine::new(text_proj);

        let mut worst_ratio = 0.0f32;
        let mut worst_frame = 0u32;
        for &f in &sample_frames {
            let t_buf = text_eng.render_frame(f);
            let s_buf = subject_eng.render_frame(f);
            if t_buf.len() != s_buf.len() || t_buf.len() < w * h * 4 {
                continue;
            }
            let mut text_px = 0u32;
            let mut hit_px = 0u32;
            for y in (0..h).step_by(4) {
                for x in (0..w).step_by(4) {
                    let idx = (y * w + x) * 4 + 3;
                    if t_buf[idx] > 48 {
                        text_px += 1;
                        if s_buf[idx] > 48 {
                            hit_px += 1;
                        }
                    }
                }
            }
            if text_px >= 8 {
                let ratio = hit_px as f32 / text_px as f32;
                if ratio > worst_ratio {
                    worst_ratio = ratio;
                    worst_frame = f;
                }
            }
        }
        if worst_ratio >= 0.12 {
            warnings.push(format!(
                "屏幕空间文字轨道 `{tid}` 在第 {worst_frame} 帧与前景主体不透明像素重叠约 {:.0}%（存在压边/遮挡风险）",
                worst_ratio * 100.0
            ));
        }
    }
    warnings
}

#[cfg(test)]
mod batch_feature_tests {
    use super::*;
    use crate::keyframe::{AnimTrack, Easing, Transform2D};
    use crate::timeline::{AnimationProject, ColorLutPreset, MatteMode, Track, TrackKind, VectorShape};

    fn make_vec_track(id: &str, z_index: i32, w: u32, h: u32, shapes: Vec<VectorShape>) -> Track {
        Track {
            id: id.to_owned(),
            name: id.to_owned(),
            parent_id: None,
            z_index,
            depth: 0.0,
            parallax_factor: 1.0,
            blend_mode: crate::timeline::BlendMode::SrcOver,
            exposure: crate::timeline::ExposureMode::OnOnes,
            transform: AnimTrack::constant(Transform2D::default()),
            visible: true,
            in_frame: None,
            out_frame: None,
            motion_path: None,
            reveal_mask: None,
            effects: crate::text_and_fx::LayerEffects::default(),
            oscillate: None,
            matte_track_id: None,
            matte_inverted: false,
            matte_feather_px: 0.0,
            matte_mode: MatteMode::Alpha,
            time_remap: None,
            screen_space: false,
            wind_warp: None,
            content: TrackKind::StaticShapes {
                canvas_w: w,
                canvas_h: h,
                shapes,
            },
        }
    }

    #[test]
    fn dashed_polyline_renders_distinct_dashes_and_gaps() {
        let mut buf = vec![0u8; 120 * 24 * 4];
        rasterize_dashed_polyline(
            &mut buf,
            120,
            24,
            &[[10.0, 12.0], [110.0, 12.0]],
            4.0,
            4.0,
            [255, 0, 0, 255],
            12.0,
            12.0,
            0.0,
        );
        let a_dash1 = buf[(12 * 120 + 16) * 4 + 3];
        let a_gap1 = buf[(12 * 120 + 28) * 4 + 3];
        let a_dash2 = buf[(12 * 120 + 40) * 4 + 3];
        assert!(a_dash1 > 200, "first dash should be opaque, got {a_dash1}");
        assert_eq!(a_gap1, 0, "gap should be transparent, got {a_gap1}");
        assert!(a_dash2 > 200, "second dash should be opaque, got {a_dash2}");
    }

    #[test]
    fn luma_matte_uses_luminance_instead_of_alpha_only() {
        let mut proj = AnimationProject::new("luma_test", 64, 64, 24, 4);
        proj.background_rgba = [0, 0, 0, 0];
        let mut matte_track = make_vec_track(
            "matte",
            0,
            64,
            64,
            vec![
                VectorShape::RoundedRect {
                    x: 0.0,
                    y: 0.0,
                    w: 32.0,
                    h: 64.0,
                    rx: 0.0,
                    fill: [0, 0, 0, 255],
                    stroke: None,
                    stroke_width: 0.0,
                },
                VectorShape::RoundedRect {
                    x: 32.0,
                    y: 0.0,
                    w: 32.0,
                    h: 64.0,
                    rx: 0.0,
                    fill: [255, 255, 255, 255],
                    stroke: None,
                    stroke_width: 0.0,
                },
            ],
        );
        matte_track.visible = false;
        let mut fg = make_vec_track(
            "fg",
            1,
            64,
            64,
            vec![VectorShape::RoundedRect {
                x: 0.0,
                y: 0.0,
                w: 64.0,
                h: 64.0,
                rx: 0.0,
                fill: [255, 80, 40, 255],
                stroke: None,
                stroke_width: 0.0,
            }],
        );
        fg.matte_track_id = Some("matte".to_owned());
        fg.matte_mode = MatteMode::Luma;
        proj.tracks.push(matte_track);
        proj.tracks.push(fg);

        let mut engine = AnimationEngine::new(proj);
        let rgba = engine.render_frame(0);
        let left_alpha = rgba[(32 * 64 + 16) * 4 + 3];
        let right_alpha = rgba[(32 * 64 + 48) * 4 + 3];
        assert!(left_alpha < 10, "dark luma matte side should clip alpha, got {left_alpha}");
        assert!(right_alpha > 240, "bright luma matte side should keep alpha, got {right_alpha}");
    }

    #[test]
    fn post_process_lut_preset_alters_rendered_colors() {
        let mut proj = AnimationProject::new("lut_test", 32, 32, 24, 2);
        proj.background_rgba = [140, 120, 100, 255];
        let mut eng_plain = AnimationEngine::new(proj.clone());
        let plain = eng_plain.render_frame(0);

        proj.post_process.lut_preset = ColorLutPreset::InkMonochrome;
        proj.post_process.lut_strength = 1.0;
        let mut eng_lut = AnimationEngine::new(proj);
        let graded = eng_lut.render_frame(0);
        assert_ne!(plain, graded, "3D LUT preset should grade rendered pixels");
    }

    #[test]
    fn track_time_remap_reverses_animation_in_compositor() {
        let mut proj = AnimationProject::new("remap_test", 64, 64, 24, 12);
        proj.background_rgba = [0, 0, 0, 255];
        let mut track = make_vec_track(
            "dot",
            1,
            64,
            64,
            vec![VectorShape::Circle {
                cx: 8.0,
                cy: 32.0,
                radius: 6.0,
                fill: [255, 255, 255, 255],
                stroke: None,
                stroke_width: 0.0,
            }],
        );
        let mut tf = AnimTrack::constant(Transform2D::default());
        tf.set_keyframe(0.0, Transform2D { tx: 0.0, ..Default::default() }, Easing::Linear);
        tf.set_keyframe(10.0, Transform2D { tx: 40.0, ..Default::default() }, Easing::Linear);
        track.transform = tf;

        let mut tr = AnimTrack::constant(10.0f32);
        tr.keyframes.clear();
        tr.set_keyframe(0.0, 10.0, Easing::Linear);
        tr.set_keyframe(10.0, 0.0, Easing::Linear);
        track.time_remap = Some(tr);
        proj.tracks.push(track);

        let mut engine = AnimationEngine::new(proj);
        let f0 = engine.render_frame(0);
        assert!(f0[(32 * 64 + 48) * 4] > 200, "dot should be at x=48 on reversed frame 0");
        assert!(f0[(32 * 64 + 8) * 4] < 20, "dot should not be at x=8 on reversed frame 0");
    }

    #[test]
    fn extended_blend_modes_and_new_reveal_masks_work() {
        assert!((blend_channel_mode(BlendMode::Darken, 80.0, 200.0) - 80.0).abs() < 1e-3);
        assert!((blend_channel_mode(BlendMode::Lighten, 80.0, 200.0) - 200.0).abs() < 1e-3);
        assert!((blend_channel_mode(BlendMode::Difference, 80.0, 200.0) - 120.0).abs() < 1e-3);
        assert!(blend_channel_mode(BlendMode::ColorDodge, 128.0, 128.0) > 250.0);
        assert!(blend_channel_mode(BlendMode::ColorBurn, 128.0, 100.0) < 10.0);
        assert!((blend_channel_mode(BlendMode::HardLight, 200.0, 100.0) - 187.84).abs() < 1.0);

        let mut buf = vec![255u8; 64 * 64 * 4];
        let mask = crate::timeline::RevealMask::new(
            crate::timeline::RevealKind::ClockWipe,
            AnimTrack::constant(0.5),
            2.0,
        );
        apply_reveal_mask_in_place(&mut buf, 64, 64, &mask, 0.0);
        assert!(buf[(32 * 64 + 56) * 4 + 3] > 200);
        assert!(buf[(32 * 64 + 8) * 4 + 3] < 20);
    }
}
