//! Phase 1 画质升级专项验收：
//! 1) 真实高精度 VRM 1.0 模型（UV 贴图 + 平滑顶点法线 MToon + 2×2 SSAA 抗锯齿）在真实夕阳天桥上的 360° 转身；
//! 2) 带透视近大远小与天空淡出的升级版 GoboShadow；
//! 3) Metaball 融合统一轮廓 CelSmoke + 渐细针状 CelSparks。

use std::path::PathBuf;

use yanshi_animation::{
    export_animation, AnimationEngine, AnimationProject, BlendMode, Camera2D, CastShadow,
    CelFxKind, CelFxParams, ExportFormat, ExportOptions, GoboPattern, LayerEffects, Npr3DClipSpec,
    PaperLockMode, PostProcess, Track, TrackKind,
};

fn new_proj(title: &str, w: u32, h: u32, fps: u32, total_frames: u32) -> AnimationProject {
    AnimationProject {
        title: title.into(),
        width: w,
        height: h,
        fps,
        total_frames,
        background_rgba: [22, 18, 34, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: Camera2D::centered(w, h),
        tracks: Vec::new(),
        markers: Vec::new(),
        transitions: Vec::new(),
        post_process: PostProcess::default(),
        post_process_keyframes: Vec::new(),
        variables: Default::default(),
    }
}

fn main() {
    let w = 640u32;
    let h = 360u32;
    let fps = 24u32;
    let vrm = "/tmp/vrm_samples/VRM1_Constraint_Twist_Sample.vrm";
    let assets = "/tmp/pv_v2_assets";
    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).expect("mkdir out_dir");

    // 1. 真实 VRM 1.0 高精度 360° MToon 渲染（3 秒 72 帧）
    let mut proj = new_proj("VRM 1.0 MToon Upgrade", w, h, fps, 72);
    proj.upsert_track(Track {
        id: "bg".into(),
        name: "Bridge".into(),
        z_index: 0,
        content: TrackKind::BitmapRgba {
            width: 960,
            height: 540,
            rgba_b64: String::new(),
            file_path: Some(format!("{assets}/bg_bridge_bokeh.png")),
            source_layer_id: None,
        },
        ..Track::default()
    });
    proj.upsert_track(Track {
        id: "vrm_char".into(),
        name: "Real VRM 1.0 Character".into(),
        z_index: 10,
        content: TrackKind::Npr3DClip {
            spec: Npr3DClipSpec {
                canvas_w: w,
                canvas_h: h,
                vrm_path: Some(vrm.into()),
                action_preset: "turntable_360".into(),
                light_dir: [-0.45, 0.42, 0.78],
                rim_color: [255, 204, 134],
                fov_deg: 30.0,
                duration_sec: 3.0,
            },
        },
        effects: LayerEffects {
            cast_shadow: Some(CastShadow {
                skew_x: 0.36,
                scale_y: 0.18,
                offset_y: -4.0,
                opacity: 0.42,
                blur_px: 5.0,
                color: [30, 20, 38, 255],
            }),
            ..LayerEffects::default()
        },
        ..Track::default()
    });

    let mp4_path = out_dir.join("vrm_mtoon_turntable_3s.mp4");
    let mut eng = AnimationEngine::new(proj);
    export_animation(
        &mut eng,
        &mp4_path,
        ExportOptions {
            format: ExportFormat::Mp4H264,
            crf: 18,
            ..ExportOptions::default()
        },
    )
    .expect("export vrm turntable");

    // 导出 4 宫格升级验收图：[0] VRM 正面特写 [1] VRM 侧身转身 [2] 透视Gobo [3] 有机CelSmoke+渐细CelSparks
    let mut p_portrait = new_proj("VRM Portrait", w, h, fps, 10);
    p_portrait.upsert_track(Track {
        id: "bg".into(),
        z_index: 0,
        content: TrackKind::BitmapRgba {
            width: 960,
            height: 540,
            rgba_b64: String::new(),
            file_path: Some(format!("{assets}/bg_bridge_bokeh.png")),
            source_layer_id: None,
        },
        ..Track::default()
    });
    p_portrait.upsert_track(Track {
        id: "vrm_p".into(),
        z_index: 10,
        content: TrackKind::Npr3DClip {
            spec: Npr3DClipSpec {
                canvas_w: w,
                canvas_h: h,
                vrm_path: Some(vrm.into()),
                action_preset: "portrait_turn".into(),
                light_dir: [-0.40, 0.35, 0.84],
                rim_color: [255, 206, 140],
                fov_deg: 28.0,
                duration_sec: 3.0,
            },
        },
        ..Track::default()
    });
    let f_p1 = AnimationEngine::new(p_portrait).render_frame(3);
    let f_p2 = eng.render_frame(14);

    let mut p_gobo = new_proj("Persp Gobo", w, h, fps, 10);
    p_gobo.upsert_track(Track {
        id: "bg".into(),
        z_index: 0,
        content: TrackKind::BitmapRgba {
            width: 960,
            height: 540,
            rgba_b64: String::new(),
            file_path: Some(format!("{assets}/bg_alley.png")),
            source_layer_id: None,
        },
        ..Track::default()
    });
    p_gobo.upsert_track(Track {
        id: "gobo".into(),
        z_index: 10,
        blend_mode: BlendMode::Multiply,
        content: TrackKind::GoboShadow {
            canvas_w: w,
            canvas_h: h,
            pattern: GoboPattern::ChainLinkFence,
            angle_deg: 26.0,
            spacing_px: 38.0,
            bar_width_px: 4.0,
            softness_px: 3.5,
            shadow_color: [42, 26, 52, 82],
            drift_speed: 6.0,
        },
        ..Track::default()
    });
    let f_p3 = AnimationEngine::new(p_gobo).render_frame(4);

    let mut p_fx = new_proj("Upgraded CelFx", w, h, fps, 24);
    p_fx.upsert_track(Track {
        id: "smoke".into(),
        z_index: 10,
        content: TrackKind::CelFx {
            params: CelFxParams {
                canvas_w: w,
                canvas_h: h,
                kind: CelFxKind::CelSmoke,
                start_frame: 0,
                duration_frames: 24,
                origin_uv: [0.38, 0.66],
                lit_color: [252, 242, 232, 255],
                shade_color: [168, 142, 174, 255],
                outline_color: [42, 28, 52, 255],
                count: 14,
                scale: 1.05,
                seed: 77,
            },
        },
        ..Track::default()
    });
    p_fx.upsert_track(Track {
        id: "sparks".into(),
        z_index: 15,
        blend_mode: BlendMode::Add,
        content: TrackKind::CelFx {
            params: CelFxParams {
                canvas_w: w,
                canvas_h: h,
                kind: CelFxKind::CelSparks,
                start_frame: 0,
                duration_frames: 24,
                origin_uv: [0.68, 0.50],
                lit_color: [255, 248, 210, 255],
                shade_color: [255, 168, 72, 220],
                outline_color: [120, 48, 20, 180],
                count: 28,
                scale: 0.85,
                seed: 88,
            },
        },
        ..Track::default()
    });
    let f_p4 = AnimationEngine::new(p_fx).render_frame(7);

    let gw = w * 2;
    let gh = h * 2;
    let mut grid = vec![0u8; (gw * gh * 4) as usize];
    let panels = [(&f_p1, 0u32, 0u32), (&f_p2, w, 0u32), (&f_p3, 0u32, h), (&f_p4, w, h)];
    for (src, ox, oy) in panels {
        for y in 0..h {
            let s_off = (y * w * 4) as usize;
            let d_off = (((oy + y) * gw + ox) * 4) as usize;
            grid[d_off..d_off + (w * 4) as usize].copy_from_slice(&src[s_off..s_off + (w * 4) as usize]);
        }
    }
    let png = yanshi_render::png::encode_png(gw, gh, &grid).expect("encode 4panels png");
    let png_path = out_dir.join("vrm_and_fx_upgrade_4panels.png");
    std::fs::write(&png_path, png).expect("write 4panels png");
    println!("Phase 1 验收完成: {} & {}", mp4_path.display(), png_path.display());
}
