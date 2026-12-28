//! 端到端 MCP 全链路实测：《晴窗暖猫戏彩蝶》 (1280×720, 24fps, 5.0s)
//!
//! 100% 通过 `yanshi-server` 的 `ToolRegistry::full().call(...)` MCP 工具链完成：
//! 1. 画布工具：`create_layer`（含宣纸肌理与父子图层层级）、`draw_shape`（平滑贝塞尔路径与椭圆）、`draw_stroke`、`stamp_seal`；
//! 2. 像素溯源：`inspect_pixel_ops` 校验画布任意坐标命中的顶层笔迹/形状；
//! 3. 动画桥接：`create_animation(import_doc_layers=true, import_layer_ids=[...])`；
//! 4. 2.5D 人偶：`add_animation_track(kind="puppet_25d", from_doc_layers=true, layer_ids=[...], breath_cycle_sec, blink_at_secs)`
//!    + `set_animation_keyframe(puppet_params={HeadYaw})`（自动紧致裁切 + 语义参数绑定）；
//! 5. 骨骼与 Seam-Lock：`add_animation_track(kind="rigged")`（摇摆猫尾 + 彩蝶飞行骨骼）
//!    + `add_animation_track(kind="bitmap", from_layer_id="prop_butterfly", parent_id="butterfly_rig", parent_bone_id="flight_tip")`；
//! 6. 实时回流同步：在文档层追加笔迹后调用 `get_animation_state(sync_doc_layers=true)` 校验实时同步与 `diagnostics`；
//! 7. 一步导出：`export_animation_video(output_path, qa_sheet_path)` 同时产出 MP4 与带 HUD 的 QA 联系表。

use serde_json::{json, Value};
use std::path::PathBuf;
use yanshi_server::document::{DocumentSettings, NewDocument};
use yanshi_server::service::Workspace;
use yanshi_server::tools::{ToolContext, ToolRegistry};

fn must_call(registry: &ToolRegistry, ctx: &mut ToolContext<'_>, tool: &str, args: Value) -> Value {
    let res = registry.call(ctx, tool, &args);
    assert_eq!(
        res["ok"],
        json!(true),
        "MCP tool `{tool}` failed:\nargs={args}\nresp={res}"
    );
    res
}

fn draw_ellipse(
    reg: &ToolRegistry,
    ctx: &mut ToolContext<'_>,
    layer_id: &str,
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    color: &str,
    stroke: Option<(&str, f64)>,
) {
    let mut data = json!({
        "geometry": { "kind": "ellipse", "bbox": [cx - rx, cy - ry, rx * 2.0, ry * 2.0] },
        "color": color
    });
    if let Some((sc, sw)) = stroke {
        data["stroke_color"] = json!(sc);
        data["stroke_width"] = json!(sw);
    }
    must_call(
        reg,
        ctx,
        "draw_shape",
        json!({ "layer_id": layer_id, "data": data }),
    );
}

fn draw_rect(
    reg: &ToolRegistry,
    ctx: &mut ToolContext<'_>,
    layer_id: &str,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    color: &str,
) {
    must_call(
        reg,
        ctx,
        "draw_shape",
        json!({
            "layer_id": layer_id,
            "data": {
                "geometry": { "kind": "rect", "bbox": [x, y, w, h] },
                "color": color
            }
        }),
    );
}

fn draw_path(
    reg: &ToolRegistry,
    ctx: &mut ToolContext<'_>,
    layer_id: &str,
    d: &str,
    color: Option<&str>,
    stroke: Option<(&str, f64)>,
) {
    let mut data = json!({
        "geometry": { "kind": "path", "d": d }
    });
    if let Some(c) = color {
        data["color"] = json!(c);
    }
    if let Some((sc, sw)) = stroke {
        data["stroke_color"] = json!(sc);
        data["stroke_width"] = json!(sw);
    }
    must_call(
        reg,
        ctx,
        "draw_shape",
        json!({ "layer_id": layer_id, "data": data }),
    );
}

fn draw_stroke(
    reg: &ToolRegistry,
    ctx: &mut ToolContext<'_>,
    layer_id: &str,
    color: &str,
    width: f64,
    pts: &[[f64; 2]],
) {
    must_call(
        reg,
        ctx,
        "draw_stroke",
        json!({
            "layer_id": layer_id,
            "data": {
                "color": color,
                "width": width,
                "points": pts
            }
        }),
    );
}

fn main() {
    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).ok();

    let mut ws = Workspace::in_memory(DocumentSettings::default());
    let doc_id = "spring_cat_butterfly_mcp";
    ws.create_document(NewDocument::new(doc_id, 1280, 720), "agent:yanshi", "s_e2e")
        .expect("create_document");

    let reg = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut ws, doc_id, "agent:yanshi", "s_e2e");

    // ========================================================================
    // 1. 创建明快治愈绘本水彩风格的多层文档
    // ========================================================================
    // 背景层（暖米白熟宣底色 + 春日晴空 + 柔和暖阳 + 远山 + 暖木窗台）
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({
            "layer_id": "bg_sky",
            "name": "晴窗暖阳背景",
            "type": "raster",
            "z_index": -20,
            "init_color": "#FBF4E4",
            "paper_substrate": "xuan_sized_silk",
            "seed": 2026
        }),
    );
    // 柔和天青水彩晴空
    draw_rect(&reg, &mut ctx, "bg_sky", 0.0, 0.0, 1280.0, 440.0, "#E3F1F6");
    draw_ellipse(&reg, &mut ctx, "bg_sky", 240.0, 130.0, 290.0, 165.0, "#FFF6D6", None);
    draw_ellipse(&reg, &mut ctx, "bg_sky", 240.0, 130.0, 120.0, 115.0, "#FFECAE", None);
    // 柔和春山远黛
    draw_path(
        &reg,
        &mut ctx,
        "bg_sky",
        "M 0 490 C 220 385 410 400 660 465 C 880 515 1080 390 1280 435 L 1280 600 L 0 600 Z",
        Some("#C6DEC0"),
        None,
    );
    draw_path(
        &reg,
        &mut ctx,
        "bg_sky",
        "M 0 535 C 280 455 560 475 840 520 C 1020 545 1160 485 1280 500 L 1280 620 L 0 620 Z",
        Some("#A7C9A0"),
        None,
    );
    // 温暖原木窗台与淡暖木纹
    draw_rect(&reg, &mut ctx, "bg_sky", 0.0, 565.0, 1280.0, 155.0, "#D8AE7E");
    draw_rect(&reg, &mut ctx, "bg_sky", 0.0, 565.0, 1280.0, 16.0, "#E7C59B");
    draw_stroke(&reg, &mut ctx, "bg_sky", "#B98A58", 3.0, &[[0.0, 581.0], [1280.0, 581.0]]);
    draw_stroke(&reg, &mut ctx, "bg_sky", "#C49767", 2.5, &[[40.0, 628.0], [1240.0, 632.0]]);
    draw_stroke(&reg, &mut ctx, "bg_sky", "#C49767", 2.5, &[[80.0, 678.0], [1200.0, 674.0]]);
    // 猫咪脚下柔和暖影
    draw_ellipse(&reg, &mut ctx, "bg_sky", 680.0, 616.0, 165.0, 26.0, "#BC9062", None);

    // 桃花枝前景层（左上斜伸入画的春日桃花与嫩叶）
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({
            "layer_id": "bg_branch",
            "name": "春日桃花枝",
            "type": "raster",
            "z_index": -10
        }),
    );
    draw_stroke(
        &reg,
        &mut ctx,
        "bg_branch",
        "#6D4E3D",
        16.0,
        &[[-10.0, 95.0], [140.0, 145.0], [290.0, 168.0], [435.0, 142.0]],
    );
    draw_stroke(
        &reg,
        &mut ctx,
        "bg_branch",
        "#7D5B47",
        9.0,
        &[[215.0, 158.0], [310.0, 222.0], [395.0, 250.0]],
    );
    // 嫩绿春叶
    for &(lx, ly, rx, ry) in &[
        (170.0, 118.0, 28.0, 12.0),
        (335.0, 134.0, 30.0, 12.0),
        (268.0, 212.0, 24.0, 11.0),
        (430.0, 126.0, 22.0, 10.0),
    ] {
        draw_ellipse(&reg, &mut ctx, "bg_branch", lx, ly, rx, ry, "#7FB069", Some(("#5A8548", 1.5)));
    }
    // 粉白五瓣桃花
    for &(bx, by, r) in &[
        (132.0, 146.0, 22.0),
        (248.0, 160.0, 26.0),
        (378.0, 154.0, 23.0),
        (315.0, 226.0, 20.0),
        (402.0, 246.0, 18.0),
    ] {
        for k in 0..5 {
            let ang = std::f64::consts::TAU * (k as f64) / 5.0 - 0.3;
            let px = bx + r * 0.62 * ang.cos();
            let py = by + r * 0.62 * ang.sin();
            draw_ellipse(&reg, &mut ctx, "bg_branch", px, py, r * 0.56, r * 0.48, "#F9C5CC", Some(("#E8949E", 1.2)));
        }
        draw_ellipse(&reg, &mut ctx, "bg_branch", bx, by, r * 0.28, r * 0.28, "#F6CC56", None);
    }

    // ------------------------------------------------------------------------
    // 人物/角色分层（暖阳胖橘猫：cat_body -> cat_head -> cat_eyes，全部原生绘制）
    // ------------------------------------------------------------------------
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({
            "layer_id": "cat_body",
            "name": "橘猫身体",
            "type": "raster",
            "z_index": 20
        }),
    );
    // 圆润坐姿身体 + 奶油白胸毛 + 温暖虎斑 + 折叠小爪 + 红项圈金铃铛
    draw_ellipse(&reg, &mut ctx, "cat_body", 680.0, 505.0, 118.0, 115.0, "#E99648", Some(("#7B4B27", 3.5)));
    draw_ellipse(&reg, &mut ctx, "cat_body", 666.0, 522.0, 68.0, 82.0, "#FFF6E5", None);
    // 背侧暖橘虎斑条纹
    draw_stroke(&reg, &mut ctx, "cat_body", "#C86F2B", 11.0, &[[742.0, 446.0], [776.0, 456.0]]);
    draw_stroke(&reg, &mut ctx, "cat_body", "#C86F2B", 11.0, &[[754.0, 488.0], [788.0, 496.0]]);
    draw_stroke(&reg, &mut ctx, "cat_body", "#C86F2B", 10.0, &[[748.0, 532.0], [782.0, 536.0]]);
    // 两只并拢的白手套小前爪
    draw_ellipse(&reg, &mut ctx, "cat_body", 626.0, 598.0, 34.0, 22.0, "#FFF6E5", Some(("#7B4B27", 3.0)));
    draw_ellipse(&reg, &mut ctx, "cat_body", 698.0, 598.0, 34.0, 22.0, "#FFF6E5", Some(("#7B4B27", 3.0)));
    // 朱红项圈与小金铃铛
    draw_path(
        &reg,
        &mut ctx,
        "cat_body",
        "M 594 402 C 635 426 715 426 756 402 C 760 416 756 426 746 430 C 708 450 642 450 604 430 C 594 424 590 414 594 402 Z",
        Some("#D94A3D"),
        Some(("#7B2A22", 2.5)),
    );
    draw_ellipse(&reg, &mut ctx, "cat_body", 668.0, 444.0, 15.0, 15.0, "#F8CD54", Some(("#8C621B", 2.5)));
    draw_ellipse(&reg, &mut ctx, "cat_body", 664.0, 439.0, 4.5, 4.5, "#FFF6D1", None);

    // 猫头层（设为 cat_body 子层，跟随呼吸起伏并独立执行 HeadYaw 转头）
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({
            "layer_id": "cat_head",
            "name": "橘猫头部",
            "type": "raster",
            "parent_id": "cat_body",
            "z_index": 30
        }),
    );
    // 左耳与右耳（圆润小三角 + 柔粉内耳）
    draw_path(
        &reg,
        &mut ctx,
        "cat_head",
        "M 588 292 C 578 232 592 204 618 214 C 642 224 656 254 662 276 Z",
        Some("#E99648"),
        Some(("#7B4B27", 3.5)),
    );
    draw_path(
        &reg,
        &mut ctx,
        "cat_head",
        "M 600 278 C 596 244 604 228 618 234 C 632 240 640 258 644 272 Z",
        Some("#F7B8BC"),
        None,
    );
    draw_path(
        &reg,
        &mut ctx,
        "cat_head",
        "M 762 292 C 772 232 758 204 732 214 C 708 224 694 254 688 276 Z",
        Some("#E99648"),
        Some(("#7B4B27", 3.5)),
    );
    draw_path(
        &reg,
        &mut ctx,
        "cat_head",
        "M 750 278 C 754 244 746 228 732 234 C 718 240 710 258 706 272 Z",
        Some("#F7B8BC"),
        None,
    );
    // 圆滚滚胖橘猫头 + 奶油白下半脸
    draw_ellipse(&reg, &mut ctx, "cat_head", 674.0, 336.0, 108.0, 92.0, "#EE9F52", Some(("#7B4B27", 3.5)));
    draw_ellipse(&reg, &mut ctx, "cat_head", 666.0, 368.0, 74.0, 48.0, "#FFF6E5", None);
    // 额头三道可爱虎斑纹
    draw_stroke(&reg, &mut ctx, "cat_head", "#C86F2B", 7.5, &[[674.0, 250.0], [674.0, 286.0]]);
    draw_stroke(&reg, &mut ctx, "cat_head", "#C86F2B", 6.5, &[[648.0, 256.0], [656.0, 284.0]]);
    draw_stroke(&reg, &mut ctx, "cat_head", "#C86F2B", 6.5, &[[700.0, 256.0], [692.0, 284.0]]);
    // 暖粉腮红、小粉鼻、治愈微笑嘴与胡须
    draw_ellipse(&reg, &mut ctx, "cat_head", 602.0, 362.0, 18.0, 11.0, "#F6ABA6", None);
    draw_ellipse(&reg, &mut ctx, "cat_head", 734.0, 362.0, 18.0, 11.0, "#F6ABA6", None);
    draw_path(
        &reg,
        &mut ctx,
        "cat_head",
        "M 656 352 C 662 348 672 348 678 352 C 674 360 669 364 667 364 C 665 364 660 360 656 352 Z",
        Some("#E88088"),
        None,
    );
    draw_path(
        &reg,
        &mut ctx,
        "cat_head",
        "M 644 374 C 652 384 662 382 667 372 C 672 382 682 384 690 374",
        None,
        Some(("#6A3F24", 3.2)),
    );
    // 左右胡须
    draw_stroke(&reg, &mut ctx, "cat_head", "#7B4B27", 2.4, &[[594.0, 356.0], [548.0, 350.0]]);
    draw_stroke(&reg, &mut ctx, "cat_head", "#7B4B27", 2.4, &[[594.0, 368.0], [546.0, 372.0]]);
    draw_stroke(&reg, &mut ctx, "cat_head", "#7B4B27", 2.4, &[[742.0, 356.0], [788.0, 350.0]]);
    draw_stroke(&reg, &mut ctx, "cat_head", "#7B4B27", 2.4, &[[742.0, 368.0], [790.0, 372.0]]);

    // 猫眼层（设为 cat_head 子层，名称含 eye，Puppet25D 导入后自动裁切并绑定 EyeOpen 原地眨眼！）
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({
            "layer_id": "cat_eyes",
            "name": "橘猫眼睛",
            "type": "raster",
            "parent_id": "cat_head",
            "z_index": 35
        }),
    );
    for &ex in &[626.0, 708.0] {
        let ey = 328.0;
        draw_ellipse(&reg, &mut ctx, "cat_eyes", ex, ey, 18.0, 20.0, "#4B2E1E", None);
        draw_ellipse(&reg, &mut ctx, "cat_eyes", ex - 1.5, ey + 3.0, 12.5, 13.0, "#C98532", None);
        draw_ellipse(&reg, &mut ctx, "cat_eyes", ex - 1.5, ey + 1.0, 7.5, 9.5, "#26160E", None);
        // 灵动亮眼高光
        draw_ellipse(&reg, &mut ctx, "cat_eyes", ex - 6.0, ey - 6.5, 5.5, 5.5, "#FFFFFF", None);
        draw_ellipse(&reg, &mut ctx, "cat_eyes", ex + 5.0, ey + 6.5, 2.8, 2.8, "#FFF2C8", None);
    }

    // ------------------------------------------------------------------------
    // 独立道具层：春日彩蝶（绘制在 (100, 100) 附近，后续通过 parent_bone_id 锁定到飞行骨骼！）
    // ------------------------------------------------------------------------
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({
            "layer_id": "prop_butterfly",
            "name": "春日彩蝶",
            "type": "raster",
            "z_index": 45
        }),
    );
    // 左上/左下/右上/右下四片天蓝金边蝶翼
    draw_ellipse(&reg, &mut ctx, "prop_butterfly", 74.0, 82.0, 32.0, 22.0, "#68B5E8", Some(("#2E5E82", 2.5)));
    draw_ellipse(&reg, &mut ctx, "prop_butterfly", 126.0, 82.0, 32.0, 22.0, "#68B5E8", Some(("#2E5E82", 2.5)));
    draw_ellipse(&reg, &mut ctx, "prop_butterfly", 80.0, 114.0, 22.0, 16.0, "#F6B96E", Some(("#9E5E24", 2.0)));
    draw_ellipse(&reg, &mut ctx, "prop_butterfly", 120.0, 114.0, 22.0, 16.0, "#F6B96E", Some(("#9E5E24", 2.0)));
    draw_ellipse(&reg, &mut ctx, "prop_butterfly", 100.0, 98.0, 6.0, 22.0, "#3D2B24", None);
    draw_stroke(&reg, &mut ctx, "prop_butterfly", "#3D2B24", 2.0, &[[98.0, 78.0], [88.0, 60.0]]);
    draw_stroke(&reg, &mut ctx, "prop_butterfly", "#3D2B24", 2.0, &[[102.0, 78.0], [112.0, 60.0]]);

    // 右上留白处落一枚真实朱文印章（调用 yanshi-server 原生 stamp_seal 工具）
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({
            "layer_id": "prop_seal",
            "name": "晴暖闲章",
            "type": "raster",
            "z_index": 50
        }),
    );
    must_call(
        &reg,
        &mut ctx,
        "stamp_seal",
        json!({
            "layer_id": "prop_seal",
            "text": "晴暖",
            "x": 1165.0,
            "y": 95.0,
            "size": 58.0,
            "style": "zhuwen"
        }),
    );

    // ========================================================================
    // 2. 校验像素级笔迹溯源工具 inspect_pixel_ops
    // ========================================================================
    let ops = must_call(
        &reg,
        &mut ctx,
        "inspect_pixel_ops",
        json!({ "x": 626.0, "y": 328.0, "radius": 10.0, "limit": 5 }),
    );
    println!(
        "[INSPECT_PIXEL_OPS] hits at (626,328) = {}, top_layer = {:?}",
        ops["total_hits"], ops["matches"][0]["layer_id"]
    );

    // ========================================================================
    // 3. 端到端 MCP 动画管线：import_doc_layers + puppet_25d + rigged + parent_bone_id
    // ========================================================================
    // 3.1 导入背景、桃花枝与印章层作为背景轨道（排除人物和彩蝶避免重复）
    must_call(
        &reg,
        &mut ctx,
        "create_animation",
        json!({
            "title": "晴窗暖猫戏彩蝶",
            "width": 1280,
            "height": 720,
            "fps": 24,
            "total_frames": 120,
            "background_rgba": [251, 244, 228, 255],
            "import_doc_layers": true,
            "import_layer_ids": ["bg_sky", "bg_branch", "prop_seal"],
            "auto_parallax": false,
            "auto_bleed_px": 2
        }),
    );

    // 3.2 把橘猫三层（身体→头→眼）导入为 Puppet25D 轨道（自动紧致裁切 + Breath/EyeOpen/HeadYaw 绑定）
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "cat_puppet",
            "name": "暖阳橘猫人偶",
            "kind": "puppet_25d",
            "z_index": 30,
            "from_doc_layers": true,
            "layer_ids": ["cat_body", "cat_head", "cat_eyes"],
            "auto_bleed_px": 3,
            "breath_cycle_sec": 2.6,
            "blink_at_secs": [1.1, 3.4]
        }),
    );
    // 编排猫咪跟着彩蝶左右转头的 HeadYaw 表演关键帧
    for &(f, yaw) in &[(0, -0.75), (38, -0.20), (76, 0.72), (119, -0.55)] {
        must_call(
            &reg,
            &mut ctx,
            "set_animation_keyframe",
            json!({
                "target": "cat_puppet",
                "frame": f,
                "easing": "ease_in_out_cubic",
                "puppet_params": { "HeadYaw": yaw }
            }),
        );
    }

    // 3.3 添加 Rig2D 摇摆橘猫尾巴（位于身体后方 z_index=15）
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "cat_tail_rig",
            "name": "摇摆猫尾骨架",
            "kind": "rigged",
            "z_index": 15,
            "rig": {
                "bones": [
                    {
                        "id": "tail_base",
                        "parent": null,
                        "local_x": 772.0,
                        "local_y": 565.0,
                        "length": 78.0,
                        "angle_deg": {
                            "default_value": -28.0,
                            "keyframes": [
                                { "frame": 0.0, "value": -34.0, "easing": "ease_in_out_cubic" },
                                { "frame": 30.0, "value": -12.0, "easing": "ease_in_out_cubic" },
                                { "frame": 60.0, "value": -36.0, "easing": "ease_in_out_cubic" },
                                { "frame": 90.0, "value": -10.0, "easing": "ease_in_out_cubic" },
                                { "frame": 119.0, "value": -34.0, "easing": "ease_in_out_cubic" }
                            ]
                        }
                    },
                    {
                        "id": "tail_mid",
                        "parent": "tail_base",
                        "local_x": 78.0,
                        "local_y": 0.0,
                        "length": 68.0,
                        "angle_deg": {
                            "default_value": -24.0,
                            "keyframes": [
                                { "frame": 0.0, "value": -14.0, "easing": "ease_in_out_cubic" },
                                { "frame": 36.0, "value": -38.0, "easing": "ease_in_out_cubic" },
                                { "frame": 72.0, "value": -12.0, "easing": "ease_in_out_cubic" },
                                { "frame": 119.0, "value": -22.0, "easing": "ease_in_out_cubic" }
                            ]
                        }
                    },
                    {
                        "id": "tail_tip",
                        "parent": "tail_mid",
                        "local_x": 68.0,
                        "local_y": 0.0,
                        "length": 44.0,
                        "angle_deg": {
                            "default_value": -18.0,
                            "keyframes": [
                                { "frame": 0.0, "value": -8.0, "easing": "ease_in_out_cubic" },
                                { "frame": 42.0, "value": -32.0, "easing": "ease_in_out_cubic" },
                                { "frame": 84.0, "value": -6.0, "easing": "ease_in_out_cubic" },
                                { "frame": 119.0, "value": -16.0, "easing": "ease_in_out_cubic" }
                            ]
                        }
                    }
                ],
                "attachments": [
                    {
                        "bone_id": "tail_base",
                        "z_order": 5,
                        "visual": { "shape": "capsule", "radius_start": 18.0, "radius_end": 16.0, "color": "#E99648" }
                    },
                    {
                        "bone_id": "tail_mid",
                        "z_order": 6,
                        "visual": { "shape": "capsule", "radius_start": 16.0, "radius_end": 13.0, "color": "#DC8438" }
                    },
                    {
                        "bone_id": "tail_tip",
                        "z_order": 7,
                        "visual": { "shape": "capsule", "radius_start": 13.0, "radius_end": 10.0, "color": "#FFF6E5" }
                    }
                ]
            }
        }),
    );

    // 3.4 添加彩蝶飞行路径 Rig2D 骨骼（flight_root -> flight_tip）
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "butterfly_rig",
            "name": "彩蝶飞行骨骼",
            "kind": "rigged",
            "z_index": 40,
            "rig": {
                "bones": [
                    {
                        "id": "flight_root",
                        "parent": null,
                        "local_x": 650.0,
                        "local_y": 395.0,
                        "length": 245.0,
                        "angle_deg": {
                            "default_value": -162.0,
                            "keyframes": [
                                { "frame": 0.0, "value": -162.0, "easing": "ease_in_out_cubic" },
                                { "frame": 40.0, "value": -118.0, "easing": "ease_in_out_cubic" },
                                { "frame": 78.0, "value": -34.0, "easing": "ease_in_out_cubic" },
                                { "frame": 119.0, "value": -142.0, "easing": "ease_in_out_cubic" }
                            ]
                        }
                    },
                    {
                        "id": "flight_tip",
                        "parent": "flight_root",
                        "local_x": 245.0,
                        "local_y": 0.0,
                        "length": 18.0,
                        "angle_deg": {
                            "default_value": 162.0,
                            "keyframes": [
                                { "frame": 0.0, "value": 162.0, "easing": "ease_in_out_cubic" },
                                { "frame": 40.0, "value": 118.0, "easing": "ease_in_out_cubic" },
                                { "frame": 78.0, "value": 34.0, "easing": "ease_in_out_cubic" },
                                { "frame": 119.0, "value": 142.0, "easing": "ease_in_out_cubic" }
                            ]
                        }
                    }
                ],
                "attachments": []
            }
        }),
    );

    // 3.5 使用 MCP 跨层骨骼 Seam-Lock 语法糖（from_layer_id + parent_id + parent_bone_id）锁定文档彩蝶层！
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "butterfly_seam_locked",
            "name": "骨骼锁定彩蝶",
            "kind": "bitmap",
            "z_index": 55,
            "from_layer_id": "prop_butterfly",
            "auto_bleed_px": 3,
            "parent_id": "butterfly_rig",
            "parent_bone_id": "flight_tip",
            "transform": {
                "tx": -100.0,
                "ty": -98.0,
                "pivot_x": 100.0,
                "pivot_y": 98.0
            }
        }),
    );
    // 让彩蝶在跟随骨骼飞行时自身轻微振翅缩放（sx 呼吸振翅）
    for f in (0..120).step_by(6) {
        let flap = if (f / 6) % 2 == 0 { 1.0 } else { 0.68 };
        must_call(
            &reg,
            &mut ctx,
            "set_animation_keyframe",
            json!({
                "target": "butterfly_seam_locked",
                "frame": f,
                "easing": "ease_in_out_quad",
                "transform": {
                    "tx": -100.0,
                    "ty": -98.0,
                    "sx": flap,
                    "sy": 1.0,
                    "pivot_x": 100.0,
                    "pivot_y": 98.0
                }
            }),
        );
    }

    // 3.6 添加温暖春日飘落桃花瓣粒子
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "spring_petals",
            "name": "春日花瓣",
            "kind": "particles",
            "z_index": 60,
            "particle_kind": "petal",
            "count": 24,
            "color": "#F9BDC5",
            "speed_px_per_sec": 26.0
        }),
    );

    // 3.7 在左下暖木留白处加柔和中文题字
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "title_text",
            "name": "题字",
            "kind": "text",
            "z_index": 70,
                        "text": "晴窗暖猫戏彩蝶",
            "x": 225.0,
            "y": 655.0,
            "font_size": 34.0,
            "color": "#5C3D28"
        }),
    );

    // 3.8 验证通过 set_animation_keyframe 直接微调 Rig2D 猫尾骨骼关键帧
    must_call(
        &reg,
        &mut ctx,
        "set_animation_keyframe",
        json!({
            "target": "cat_tail_rig",
            "frame": 48,
            "easing": "ease_in_out_cubic",
            "bone_angles": { "tail_mid": -40.0, "tail_tip": -30.0 }
        }),
    );

    // ========================================================================
    // 4. 实时文档图层回流同步验证：建完轨道后再给彩蝶翅膀点暖金斑纹 + 给橘猫头加暖阳高光！
    // ========================================================================
    draw_ellipse(&reg, &mut ctx, "prop_butterfly", 68.0, 80.0, 8.0, 6.0, "#FFF2B2", None);
    draw_ellipse(&reg, &mut ctx, "prop_butterfly", 132.0, 80.0, 8.0, 6.0, "#FFF2B2", None);
    draw_ellipse(&reg, &mut ctx, "cat_head", 638.0, 290.0, 14.0, 7.0, "#F9C47E", None);

    let state = must_call(
        &reg,
        &mut ctx,
        "get_animation_state",
        json!({ "sync_doc_layers": true }),
    );
    println!(
        "[MCP STATE] tracks={} synced_layers={} layout_warnings={}",
        state["tracks"].as_array().map(|a| a.len()).unwrap_or(0),
        state["synced_doc_layers"],
        state["diagnostics"]["layout_warnings"]
    );

    // ========================================================================
    // 5. 一步通过 MCP export_animation_video 导出 MP4 + QA 联系表
    // ========================================================================
    let mp4_path = out_dir.join("mcp_spring_cat_butterfly_e2e.mp4");
    let qa_path = out_dir.join("mcp_spring_cat_butterfly_e2e_qa_sheet.png");
    let t0 = std::time::Instant::now();
    let exp = must_call(
        &reg,
        &mut ctx,
        "export_animation_video",
        json!({
            "output_path": mp4_path.to_string_lossy(),
            "qa_sheet_path": qa_path.to_string_lossy(),
            "sync_doc_layers": true,
            "auto_foley": true,
            "foley_ambience": "bamboo_wind",
            "foley_cues": [
                { "kind": "guqin_pluck", "time_sec": 0.25, "gain": 0.72, "pitch": 1.05, "pan": -0.25 },
                { "kind": "jade_chime", "time_sec": 1.65, "gain": 0.55, "pitch": 1.12, "pan": 0.20 },
                { "kind": "guqin_pluck", "time_sec": 3.10, "gain": 0.68, "pitch": 0.94, "pan": 0.15 },
                { "kind": "water_ripple", "time_sec": 4.20, "gain": 0.48, "pitch": 1.0, "pan": -0.10 }
            ]
        }),
    );
    println!(
        "[MCP EXPORT] done in {:.2}s -> mp4={} qa_sheet={} foley_cues={} synced_layers={}",
        t0.elapsed().as_secs_f32(),
        exp["output_path"],
        exp["qa_sheet_path"],
        exp["foley_cues_count"],
        exp["synced_doc_layers"]
    );
}
