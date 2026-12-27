//! 《雨声太吵》极简宫崎骏水彩风 15 秒精华活画样片（100% 通过偃师 MCP 工具链驱动）
//!
//! 展示内容：
//! - 镜头一（0.0s–7.5s，180 帧）：极简水彩雨夜窗景（远景水彩城镇 + 玻璃雨滴折射 `rain_glass` +
//!   前景透明水彩青年与木窗台 2.5D 景深视差 + 烟头微光 `point_light` + 真实上升烟雾 `smoke_flow`）。
//! - 镜头二（7.5s–15.0s，180 帧）：极简水彩湖畔雨亭（水彩远山与木亭 + 实时湖面波纹倒影 `water_reflection` +
//!   透明水彩红围巾女子 + 偃师全新自研逐像素风场流体形变 `wind_warp` 驱动红围巾与发丝随风柔顺飘扬 +
//!   水滴涟漪与细雨粒子 + 2.5D 缓推镜头）。

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use yanshi_server::DocumentSettings;
use yanshi_server::{ToolContext, ToolRegistry, Workspace};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;

fn call_tool(reg: &ToolRegistry, ctx: &mut ToolContext, name: &str, args: Value) -> Value {
    let res = reg.call(ctx, name, &args);
    if !res.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        panic!("MCP tool `{name}` failed: {res}");
    }
    res
}

fn export_shot(
    reg: &ToolRegistry,
    ws: &mut Workspace,
    shot_id: &str,
    frames: usize,
    tracks: Vec<Value>,
    camera_kfs: Vec<Value>,
    out_mp4: &str,
) {
    let mut ctx = ToolContext::new(ws, "", "director", "mv-ghibli-preview");
    call_tool(
        reg,
        &mut ctx,
        "create_animation",
        json!({
            "doc_id": shot_id,
            "width": W,
            "height": H,
            "fps": FPS,
            "total_frames": frames,
            "background_rgba": [18, 24, 34, 255],
            "post_process": {
                "vignette": 0.24,
                "grain": 0.035,
                "bloom": 0.14,
                "letterbox_ratio": 2.35
            },
            "camera_keyframes": camera_kfs,
            "tracks": tracks
        }),
    );

    call_tool(
        reg,
        &mut ctx,
        "export_animation_video",
        json!({
            "doc_id": shot_id,
            "path": out_mp4,
            "format": "mp4"
        }),
    );
    println!("[Yanshi Ghibli Preview] Exported {shot_id} ({frames}f) -> {out_mp4}");
}

fn main() {
    let reg = ToolRegistry::full();
    let mut ws = Workspace::in_memory(DocumentSettings::default())
        .with_assets_dir(Some(PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets"
        ))));

    let out_dir = Path::new("/tmp/mv_ghibli");
    std::fs::create_dir_all(out_dir).expect("mkdir /tmp/mv_ghibli");

    // ─── Shot 1: 雨夜窗景（0.0s..7.5s, 180 frames）───
    let shot1_mp4 = "/tmp/mv_ghibli/shot1_window.mp4";
    let dur1 = 180usize;
    let tracks1 = vec![
        // 1. 远景极简宫崎骏水彩雨夜城镇（低视差 0.30 + 极轻柔云雾呼吸风场）
        json!({
            "track_id": "bg_town",
            "kind": "bitmap_rgba",
            "file_path": "/tmp/mv_ghibli/bg_window.png",
            "width": W,
            "height": H,
            "z_index": 2,
            "parallax_factor": 0.30,
            "in_frame": 0,
            "out_frame": dur1,
            "wind_warp": {
                "amp_x": 3.5,
                "amp_y": 2.0,
                "spatial_freq": 0.008,
                "speed_hz": 0.22,
                "angle_deg": 175.0,
                "region_x_min": 0.0,
                "region_x_max": 1.0,
                "region_y_min": 0.0,
                "region_y_max": 0.62,
                "feather": 0.16,
                "anchor_mode": 3
            },
            "keyframes": [
                { "frame": 0, "scale_x": 1.08, "scale_y": 1.08 },
                { "frame": dur1, "scale_x": 1.13, "scale_y": 1.13, "easing": "ease_in_out_quad" }
            ]
        }),
        // 2. 窗外细雨（远中景两层水彩雨丝）
        json!({
            "track_id": "rain_far",
            "kind": "particles",
            "particle_kind": "rain",
            "z_index": 8,
            "parallax_factor": 0.55,
            "in_frame": 0,
            "out_frame": dur1,
            "count": 110,
            "color": [210, 224, 238, 95],
            "speed": 460.0,
            "seed": 11
        }),
        // 3. 偃师原生：玻璃雨滴折射与垂流尾迹
        json!({
            "track_id": "win_rain_glass",
            "kind": "rain_glass",
            "z_index": 12,
            "parallax_factor": 0.92,
            "in_frame": 0,
            "out_frame": dur1,
            "drop_count": 42,
            "streak_count": 18,
            "slide_speed": 26.0,
            "refraction_px": 7.0,
            "highlight_strength": 0.85,
            "seed": 101
        }),
        // 4. 前景透明水彩青年与木窗台（高视差 1.22，产生真实 2.5D 立体景深错位 + 轻呼吸律动）
        json!({
            "track_id": "fg_boy",
            "kind": "bitmap_rgba",
            "file_path": "/tmp/mv_ghibli/fg_boy.png",
            "width": W,
            "height": H,
            "z_index": 20,
            "parallax_factor": 1.22,
            "in_frame": 0,
            "out_frame": dur1,
            "oscillate": { "ty_amp": 2.2, "ty_hz": 0.24 },
            "keyframes": [
                { "frame": 0, "tx": 0.0, "ty": 6.0, "scale_x": 1.04, "scale_y": 1.04 },
                { "frame": dur1, "tx": -8.0, "ty": 2.0, "scale_x": 1.06, "scale_y": 1.06, "easing": "ease_in_out_quad" }
            ]
        }),
        // 5. 指尖微光点光源（随呼吸明暗脉动）
        json!({
            "track_id": "ember_glow",
            "kind": "point_light",
            "z_index": 24,
            "blend_mode": "screen",
            "parallax_factor": 1.22,
            "in_frame": 0,
            "out_frame": dur1,
            "x": 584.0,
            "y": 506.0,
            "radius": 52.0,
            "color": [255, 168, 86, 210],
            "intensity": 1.05,
            "flicker_hz": 0.55,
            "flicker_amp": 0.28
        }),
        // 6. 细缕青烟缓慢上升
        json!({
            "track_id": "ember_smoke",
            "kind": "smoke_flow",
            "z_index": 25,
            "blend_mode": "screen",
            "parallax_factor": 1.22,
            "in_frame": 0,
            "out_frame": dur1,
            "origin_x": 582.0,
            "origin_y": 496.0,
            "rise_height": 290.0,
            "base_width": 10.0,
            "spread_width": 86.0,
            "rise_speed": 42.0,
            "curl_amp": 26.0,
            "color": [188, 206, 224, 105],
            "seed": 19
        }),
        // 7. 极简留白水彩片名（左上留白处淡入淡出）
        json!({
            "track_id": "title_cn",
            "kind": "text",
            "z_index": 30,
            "parallax_factor": 0.0,
            "in_frame": 16,
            "out_frame": 152,
            "text": "雨 声 太 吵",
            "font_path": "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc",
            "font_size": 44.0,
            "color": [46, 62, 82, 235],
            "align": "left",
            "keyframes": [
                { "frame": 16, "tx": 110.0, "ty": 195.0, "opacity": 0.0 },
                { "frame": 48, "tx": 110.0, "ty": 195.0, "opacity": 0.92, "easing": "ease_out_quad" },
                { "frame": 122, "tx": 110.0, "ty": 195.0, "opacity": 0.92 },
                { "frame": 152, "tx": 110.0, "ty": 195.0, "opacity": 0.0, "easing": "ease_in_quad" }
            ]
        }),
    ];
    let cam1 = vec![
        json!({ "frame": 0, "x": 620.0, "y": 356.0, "zoom": 1.02 }),
        json!({ "frame": dur1, "x": 668.0, "y": 366.0, "zoom": 1.10, "easing": "ease_in_out_quad" }),
    ];
    export_shot(&reg, &mut ws, "ghibli_shot1", dur1, tracks1, cam1, shot1_mp4);

    // ─── Shot 2: 湖畔雨亭与随风飘动红围巾（7.5s..15.0s, 180 frames）───
    let shot2_mp4 = "/tmp/mv_ghibli/shot2_pavilion.mp4";
    let dur2 = 180usize;
    let tracks2 = vec![
        // 1. 远景极简宫崎骏水彩湖畔雨亭（低视差 0.34 + 湖面微风轻漾）
        json!({
            "track_id": "bg_lake",
            "kind": "bitmap_rgba",
            "file_path": "/tmp/mv_ghibli/bg_pavilion.png",
            "width": W,
            "height": H,
            "z_index": 2,
            "parallax_factor": 0.34,
            "in_frame": 0,
            "out_frame": dur2,
            "wind_warp": {
                "amp_x": 4.0,
                "amp_y": 1.8,
                "spatial_freq": 0.022,
                "speed_hz": 0.55,
                "angle_deg": 0.0,
                "region_x_min": 0.08,
                "region_x_max": 1.0,
                "region_y_min": 0.48,
                "region_y_max": 1.0,
                "feather": 0.10,
                "anchor_mode": 0
            },
            "keyframes": [
                { "frame": 0, "scale_x": 1.06, "scale_y": 1.06 },
                { "frame": dur2, "scale_x": 1.11, "scale_y": 1.11, "easing": "ease_in_out_quad" }
            ]
        }),
        // 2. 湖面雨滴涟漪
        json!({
            "track_id": "lake_ripples",
            "kind": "particles",
            "particle_kind": "water_ripple",
            "z_index": 8,
            "parallax_factor": 0.65,
            "in_frame": 0,
            "out_frame": dur2,
            "count": 28,
            "color": [220, 236, 240, 125],
            "min_size": 10.0,
            "max_size": 44.0,
            "seed": 72
        }),
        // 3. 远景细雨
        json!({
            "track_id": "pav_rain_mid",
            "kind": "particles",
            "particle_kind": "rain",
            "z_index": 10,
            "parallax_factor": 0.72,
            "in_frame": 0,
            "out_frame": dur2,
            "count": 130,
            "color": [228, 238, 246, 110],
            "speed": 540.0,
            "seed": 73
        }),
        // 4. 透明水彩红围巾女子 + 偃师全新自研逐像素流体风场形变（仅围巾尾端与发丝随风柔顺飘扬，脸部与身躯稳固！）
        json!({
            "track_id": "fg_girl_scarf",
            "kind": "bitmap_rgba",
            "file_path": "/tmp/mv_ghibli/fg_girl.png",
            "width": W,
            "height": H,
            "z_index": 18,
            "parallax_factor": 1.12,
            "in_frame": 0,
            "out_frame": dur2,
            "oscillate": { "ty_amp": 2.0, "ty_hz": 0.28 },
            "wind_warp": {
                "amp_x": 5.5,
                "amp_y": 12.5,
                "spatial_freq": 0.024,
                "speed_hz": 1.25,
                "angle_deg": 180.0,
                "region_x_min": 0.36,
                "region_x_max": 0.68,
                "region_y_min": 0.16,
                "region_y_max": 0.68,
                "feather": 0.08,
                "anchor_mode": 1
            },
            "keyframes": [
                { "frame": 0, "tx": 20.0, "ty": 18.0, "scale_x": 0.94, "scale_y": 0.94 },
                { "frame": dur2, "tx": -6.0, "ty": 12.0, "scale_x": 0.98, "scale_y": 0.98, "easing": "ease_in_out_quad" }
            ]
        }),
        // 5. 前景近距斜雨丝（增强空间景深）
        json!({
            "track_id": "pav_rain_near",
            "kind": "particles",
            "particle_kind": "rain",
            "z_index": 26,
            "parallax_factor": 1.45,
            "in_frame": 0,
            "out_frame": dur2,
            "count": 85,
            "color": [240, 248, 255, 135],
            "speed": 760.0,
            "seed": 74
        }),
    ];
    let cam2 = vec![
        json!({ "frame": 0, "x": 612.0, "y": 356.0, "zoom": 1.03 }),
        json!({ "frame": dur2, "x": 672.0, "y": 362.0, "zoom": 1.11, "easing": "ease_in_out_quad" }),
    ];
    export_shot(&reg, &mut ws, "ghibli_shot2", dur2, tracks2, cam2, shot2_mp4);

    // ─── Crossfade & Mux with original audio (00:00..00:15 of 雨声太吵) ───
    let final_mp4 = "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output/yushengtaichao_ghibli_preview_15s.mp4";
    let status = Command::new("ffmpeg")
        .args([
            "-y", "-v", "error",
            "-i", shot1_mp4,
            "-i", shot2_mp4,
            "-ss", "0", "-t", "14.4", "-i", "/tmp/mv_v2/05-yushengtaichao.mp3",
            "-filter_complex", "[0:v][1:v]xfade=transition=fade:duration=0.6:offset=6.9,format=yuv420p[v]",
            "-map", "[v]",
            "-map", "2:a:0",
            "-c:v", "libx264", "-crf", "18", "-preset", "medium",
            "-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709",
            "-c:a", "aac", "-b:a", "256k",
            "-shortest", "-movflags", "+faststart",
            final_mp4,
        ])
        .status()
        .expect("spawn ffmpeg");
    assert!(status.success(), "ffmpeg mux failed");
    println!("=== GHIBLI MINIMALIST WATERCOLOR 15s PREVIEW COMPLETE: {final_mp4} ===");
}
