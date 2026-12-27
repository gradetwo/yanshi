//! 真实开源 Spine 4.2 官方角色（Esoteric Software `spineboy-pro`）直接导入与渲染验证实验
//!
//! 零手写骨骼、零自画散件、零视频模型：
//! 直接读取官方 `spineboy-pro.json`（67 骨骼 / 52 插槽 / 7 IK / 加权网格 / 40 张官方切图），
//! 通过 `yanshi_animation::import_spine_json` 一键转换为原生 `Rig2D` 并渲染输出。

use std::path::PathBuf;

use yanshi_animation::{
    export_animation, import_spine_json_scaled, list_spine_animations, AnimationEngine,
    AnimationProject, Camera2D, ExportFormat, ExportOptions, ExposureMode, PaperLockMode, PostProcess, Rig2D, Track,
    TrackKind, VectorShape,
};

fn loop_rig_to_frames(rig: &mut Rig2D, total_frames: f32) {
    let mut max_f = 0.0f32;
    for b in &rig.bones {
        for kf in &b.angle_deg.keyframes {
            max_f = max_f.max(kf.frame);
        }
        for opt in [&b.offset_x, &b.offset_y, &b.scale_x, &b.scale_y] {
            if let Some(t) = opt {
                for kf in &t.keyframes {
                    max_f = max_f.max(kf.frame);
                }
            }
        }
    }
    if max_f < 1.0 {
        return;
    }
    let repeats = (total_frames / max_f).ceil() as usize;
    if repeats <= 1 {
        return;
    }
    for b in &mut rig.bones {
        if b.angle_deg.keyframes.len() >= 2 {
            b.angle_deg.repeat_cycle(0.0, max_f, repeats, false);
        }
        for opt in [&mut b.offset_x, &mut b.offset_y, &mut b.scale_x, &mut b.scale_y] {
            if let Some(t) = opt {
                if t.keyframes.len() >= 2 {
                    t.repeat_cycle(0.0, max_f, repeats, false);
                }
            }
        }
    }
    for ik in &mut rig.ik_constraints {
        if ik.target_x.keyframes.len() >= 2 {
            ik.target_x.repeat_cycle(0.0, max_f, repeats, false);
        }
        if ik.target_y.keyframes.len() >= 2 {
            ik.target_y.repeat_cycle(0.0, max_f, repeats, false);
        }
    }
}

fn main() {
    let w = 960u32;
    let h = 540u32;
    let fps = 24u32;
    let total_frames = 96u32; // 4 seconds

    let spine_json_path = "/tmp/spineboy/spineboy-pro.json";
    let images_dir = "/tmp/spineboy/images";
    let json_str = std::fs::read_to_string(spine_json_path)
        .expect("read /tmp/spineboy/spineboy-pro.json");

    let anims = list_spine_animations(&json_str).expect("list spine animations");
    println!("Spineboy animations ({}): {:?}", anims.len(), anims);

    // 直接导入官方 "walk" 动画（67 根骨骼、加权网格、IK 与表情切槽）
    let mut walk_rig = import_spine_json_scaled(
        &json_str,
        images_dir,
        Some("walk"),
        fps as f32,
        w as f32 * 0.30,
        h as f32 * 0.878,
        0.58,
    )
    .expect("import spineboy walk");
    loop_rig_to_frames(&mut walk_rig, total_frames as f32);

    // 同时导入官方 "run" 动画放在右侧对照展示（一镜双动作对比）
    let mut run_rig = import_spine_json_scaled(
        &json_str,
        images_dir,
        Some("run"),
        fps as f32,
        w as f32 * 0.70,
        h as f32 * 0.878,
        0.58,
    )
    .expect("import spineboy run");
    loop_rig_to_frames(&mut run_rig, total_frames as f32);

    println!(
        "Imported walk_rig: {} bones, {} attachments, {} IKs",
        walk_rig.bones.len(),
        walk_rig.attachments.len(),
        walk_rig.ik_constraints.len()
    );

    let floor_y = h as f32 * 0.86;
    let stage_track = Track {
        id: "studio_stage".into(),
        name: "棚拍地面与阴影".into(),
        z_index: 1,
        content: TrackKind::StaticShapes {
            canvas_w: w,
            canvas_h: h,
            shapes: vec![
                // 深色棚拍地板区
                VectorShape::Polygon {
                    points: vec![
                        [0.0, floor_y],
                        [w as f32, floor_y],
                        [w as f32, h as f32],
                        [0.0, h as f32],
                    ],
                    fill: [22, 27, 38, 255],
                    stroke: None,
                    stroke_width: 0.0,
                },
                // 地面水平基准线
                VectorShape::Polygon {
                    points: vec![
                        [0.0, floor_y - 1.0],
                        [w as f32, floor_y - 1.0],
                        [w as f32, floor_y + 1.5],
                        [0.0, floor_y + 1.5],
                    ],
                    fill: [110, 178, 250, 180],
                    stroke: None,
                    stroke_width: 0.0,
                },
                // 两个角色的脚底接触投影
                VectorShape::Ellipse {
                    cx: w as f32 * 0.30,
                    cy: floor_y + 4.0,
                    rx: 78.0,
                    ry: 11.0,
                    rot_deg: 0.0,
                    fill: [8, 12, 20, 155],
                    stroke: None,
                    stroke_width: 0.0,
                },
                VectorShape::Ellipse {
                    cx: w as f32 * 0.70,
                    cy: floor_y + 4.0,
                    rx: 86.0,
                    ry: 11.0,
                    rot_deg: 0.0,
                    fill: [8, 12, 20, 155],
                    stroke: None,
                    stroke_width: 0.0,
                },
            ],
        },
        ..Default::default()
    };

    let walk_track = Track {
        id: "spineboy_walk".into(),
        name: "Spineboy Walk (Official Spine 4.2)".into(),
        z_index: 10,
        exposure: ExposureMode::OnOnes,
        content: TrackKind::Rigged {
            canvas_w: w,
            canvas_h: h,
            rig: walk_rig,
        },
        ..Default::default()
    };

    let run_track = Track {
        id: "spineboy_run".into(),
        name: "Spineboy Run (Official Spine 4.2)".into(),
        z_index: 11,
        exposure: ExposureMode::OnOnes,
        content: TrackKind::Rigged {
            canvas_w: w,
            canvas_h: h,
            rig: run_rig,
        },
        ..Default::default()
    };

    let project = AnimationProject {
        title: "Spine 4.2 官方 Spineboy (walk + run) 原生导入渲染验证".into(),
        width: w,
        height: h,
        fps,
        total_frames,
        background_rgba: [34, 42, 58, 255],
        tracks: vec![stage_track, walk_track, run_track],
        paper_lock: PaperLockMode::default(),
        paper_grain_strength: 0.0,
        camera: Camera2D::centered(w, h),
        markers: vec![],
        transitions: vec![],
        post_process: PostProcess::default(),
        post_process_keyframes: vec![],
        variables: Default::default(),
    };

    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).expect("create output dir");
    let mp4_path = out_dir.join("pure2d_spineboy_official_4s.mp4");

    let mut engine = AnimationEngine::new(project);
    let report = export_animation(
        &mut engine,
        &mp4_path,
        ExportOptions {
            format: ExportFormat::Mp4H264,
            crf: 18,
            ..Default::default()
        },
    )
    .expect("export mp4");

    println!(
        "Exported Spineboy official showcase: {} ({} frames, {}x{})",
        mp4_path.display(),
        report.frames_rendered,
        report.output_width,
        report.output_height
    );
}
