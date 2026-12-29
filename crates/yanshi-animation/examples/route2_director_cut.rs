//! 路线 2 实测：外部动态视频底片 + 偃师导演剪辑与电影感合成（ShotSequence + VideoClip + time_remap + ChromaKey）。
//!
//! 展示路线 2 的完整后期导演能力：
//! - 镜头 1：`VideoClip` + `time_remap` 非线性变速曲线（正常节奏 → 0.25x 慢动作微笑特写 → 节拍定格）+ 电影宽银幕黑边；
//! - 镜头衔接：`TransitionKind::InkWashWipe` 水墨转场；
//! - 镜头 2：原始白底 JPG 角色经 `LayerEffects::chroma_key`（`border_flood_only: true` 四边连通洪泛去背，完整保留眼白与高光）实时抠像叠加到新背景上，并自动附带 `CastShadow` 与 `RimLight`；
//! - 全局双语电影字幕串片导出。

use std::collections::HashMap;
use std::path::PathBuf;

use yanshi_animation::{
    export_shot_sequence, AnimTrack, AnimationProject, BlendMode, Camera2D, CastShadow, ChromaKey,
    Easing, ExportFormat, ExportOptions, ExposureMode, GlobalSubtitleConfig, Keyframe,
    LayerEffects, LoopMode, PaperLockMode, PostProcess, RimLight, ShotClip, ShotSequence, Track,
    TrackKind, Transform2D, TransitionClip, TransitionKind,
};

fn make_track(
    id: &str,
    name: &str,
    z_index: i32,
    transform: AnimTrack<Transform2D>,
    effects: LayerEffects,
    content: TrackKind,
) -> Track {
    Track {
        id: id.into(),
        name: name.into(),
        parent_id: None,
        z_index,
        depth: 0.0,
        parallax_factor: 1.0,
        blend_mode: BlendMode::SrcOver,
        exposure: ExposureMode::OnOnes,
        transform,
        visible: true,
        in_frame: None,
        out_frame: None,
        motion_path: None,
        reveal_mask: None,
        effects,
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

fn main() {
    let w = 960u32;
    let h = 540u32;
    let fps = 24u32;

    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    let src_video = out_dir.join("route1_layered_rig_6s.mp4");

    // 镜头 1（72帧 = 3.0s）：VideoClip + time_remap（正常行走 -> 微笑瞬间 0.25x 慢放 -> 定格）
    let time_remap = AnimTrack::from_keyframes(
        0.0,
        vec![
            Keyframe { frame: 0.0, value: 40.0, easing: Easing::Linear },
            Keyframe { frame: 32.0, value: 78.0, easing: Easing::EaseOutCubic },
            // 微笑瞬间慢放 + 轻微定格
            Keyframe { frame: 56.0, value: 86.0, easing: Easing::EaseInOutQuad },
            Keyframe { frame: 71.0, value: 88.0, easing: Easing::Linear },
        ],
    );

    let mut cam1 = Camera2D::centered(w, h);
    cam1.zoom = AnimTrack::from_keyframes(
        1.0,
        vec![
            Keyframe { frame: 0.0, value: 1.0, easing: Easing::EaseInOutQuad },
            Keyframe { frame: 56.0, value: 1.24, easing: Easing::EaseOutCubic },
            Keyframe { frame: 71.0, value: 1.28, easing: Easing::Linear },
        ],
    );

    let shot1 = AnimationProject {
        title: "shot1_video_remap".into(),
        width: w,
        height: h,
        fps,
        total_frames: 72,
        background_rgba: [20, 20, 24, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: cam1,
        tracks: vec![make_track(
            "clip1",
            "动态视频底片（变速重映射）",
            10,
            AnimTrack::constant(Transform2D::default()),
            LayerEffects::default(),
            TrackKind::VideoClip {
                canvas_w: w,
                canvas_h: h,
                path: src_video.to_string_lossy().into_owned(),
                trim_in_sec: 0.0,
                speed: 1.0,
                loop_mode: LoopMode::HoldLast,
                source_fps: Some(fps),
                time_remap: Some(time_remap),
            },
        )],
        markers: Vec::new(),
        post_process: PostProcess {
            vignette_strength: 0.22,
            warmth: 0.08,
            contrast: 1.06,
            letterbox_ratio: 2.35,
            ..Default::default()
        },
        post_process_keyframes: Vec::new(),
        transitions: Vec::new(),
        variables: HashMap::new(),
    };

    // 镜头 2（72帧 = 3.0s）：白纸原画 JPG 实时 ChromaKey(border_flood_only) 抠像 + 轮廓光 + 柔和推进
    let mut key_fx = LayerEffects::default();
    key_fx.chroma_key = Some(ChromaKey {
        key_color: [255, 255, 255],
        tolerance: 0.055,
        softness: 0.025,
        despill: 0.0,
        border_flood_only: true,
    });
    key_fx.rim_light = Some(RimLight {
        angle_deg: -35.0,
        follow_point_light: false,
        color: [255, 236, 188, 255],
        width_px: 2.5,
        intensity: 0.55,
    });
    key_fx.cast_shadow = Some(CastShadow {
        skew_x: -0.25,
        scale_y: 0.18,
        offset_y: 8.0,
        opacity: 0.22,
        blur_px: 6.0,
        color: [35, 30, 26, 255],
    });

    let portrait_tf = AnimTrack::from_keyframes(
        Transform2D { tx: 375.0, ty: 115.0, sx: 0.92, sy: 0.92, ..Default::default() },
        vec![
            Keyframe {
                frame: 0.0,
                value: Transform2D { tx: 365.0, ty: 118.0, sx: 0.92, sy: 0.92, ..Default::default() },
                easing: Easing::EaseOutCubic,
            },
            Keyframe {
                frame: 71.0,
                value: Transform2D { tx: 392.0, ty: 110.0, sx: 0.98, sy: 0.98, ..Default::default() },
                easing: Easing::Linear,
            },
        ],
    );

    let mut bg_blur_fx = LayerEffects::default();
    bg_blur_fx.blur_px = 4.0;

    let shot2 = AnimationProject {
        title: "shot2_chroma_key_closeup".into(),
        width: w,
        height: h,
        fps,
        total_frames: 72,
        background_rgba: [240, 232, 218, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: Camera2D::centered(w, h),
        tracks: vec![
            make_track(
                "bg_bokeh",
                "浅景深午后背景",
                0,
                AnimTrack::constant(Transform2D::default()),
                bg_blur_fx,
                TrackKind::BitmapRgba {
                    source_layer_id: None,
                    file_path: Some("/tmp/route1_parts/bg_lane.png".into()),
                    rgba_b64: String::new(),
                    width: w,
                    height: h,
                },
            ),
            make_track(
                "raw_jpg_keyed",
                "白底原画实时抠像特写",
                20,
                portrait_tf,
                key_fx,
                TrackKind::BitmapRgba {
                    source_layer_id: None,
                    file_path: Some("/tmp/route1_parts/raw_white_smile.jpg".into()),
                    rgba_b64: String::new(),
                    width: 225,
                    height: 410,
                },
            ),
        ],
        markers: Vec::new(),
        post_process: PostProcess {
            vignette_strength: 0.22,
            warmth: 0.10,
            contrast: 1.05,
            letterbox_ratio: 2.35,
            ..Default::default()
        },
        post_process_keyframes: Vec::new(),
        transitions: Vec::new(),
        variables: HashMap::new(),
    };

    let srt = "\
1
00:00:00,200 --> 00:00:02,800
午后的石墙小路，风刚好经过。
Afternoon light along the quiet stone lane.

2
00:00:03,200 --> 00:00:05,800
白纸原画实时抠像 + 暖光轮廓合成。
Live white-paper keying & warm cinema compositing.
";

    let seq = ShotSequence {
        title: "route2_director_cut".into(),
        width: w,
        height: h,
        fps,
        shots: vec![
            ShotClip {
                id: "shot1".into(),
                name: "变速慢放推进".into(),
                project: Some(shot1),
                project_path: None,
                transition_out: Some(TransitionClip {
                    kind: TransitionKind::InkWashWipe,
                    start_frame: 60.0,
                    end_frame: 72.0,
                    color: [242, 236, 224, 255],
                }),
            },
            ShotClip {
                id: "shot2".into(),
                name: "白底抠像特写".into(),
                project: Some(shot2),
                project_path: None,
                transition_out: None,
            },
        ],
        global_subtitle: Some(GlobalSubtitleConfig {
            srt_path: None,
            srt_content: Some(srt.into()),
            font_size: 24.0,
            secondary_font_size: 15.0,
            font_family: None,
            font_path: None,
            color: [255, 252, 244, 255],
            secondary_color: [226, 220, 206, 255],
            stroke_color: [16, 14, 12, 220],
            stroke_width: 2.5,
            bg_box_color: None,
            bottom_margin_px: 14.0,
        }),
    };

    let mp4_path = out_dir.join("route2_director_cut_6s.mp4");
    let report = export_shot_sequence(
        &seq,
        &mp4_path,
        ExportOptions {
            format: ExportFormat::Mp4H264,
            crf: 19,
            ..Default::default()
        },
        None,
    )
    .expect("export route2 shot sequence");
    println!(
        "Route 2 exported: {} ({} frames, {} shots, {} ms)",
        report.output_path, report.total_frames, report.total_shots, report.elapsed_ms
    );
}
