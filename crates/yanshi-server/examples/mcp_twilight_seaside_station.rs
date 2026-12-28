//! 商业级纯原生偃师 MCP 动画：《夕映えの海辺駅・暮色海滨站》 (1280×720, 24fps, 6.0s, 144 frames)
//!
//! 严格遵循纯原生规则（零外部/AI位图素材，100% 由 `yanshi-server` MCP 画布与动画工具绘制并驱动）：
//! - 背景天空：OKLCH 多段暮色晚霞渐变 + 柔和斜射暮光丁达尔光束 (`volumetric_rays`)
//! - 原生多层画布：`bg_clouds`（无描边多层次柔和透明叠色积雨云 + 高空卷云）、`bg_hills`（青黛海岸远山）、
//!   `mid_bridge`（海面铁路高架桥与接触网）、`mid_train`（发光三节海滨通勤电车）、
//!   `fg_railing`（斜透视海风锈绿栏杆）、`girl_body` + `girl_head`（3/4背影水手服少女，右手自然扶在栏杆上）
//! - 动画系统：`water_reflection` 实时波纹倒影海面（自动倒映晚霞、积雨云、大桥与行驶中的发光电车！）
//!   + `Puppet25D` 呼吸与微侧头 + 同向海风轻拂 `Rig2D` 弹簧长发与双尾朱红围巾
//!   + 海面碎金闪烁粒子 + 暮色浮尘光斑 + `slow_push_in` 电影推镜 + 立体声程序化 Foley 音效 + 电影宽银幕黑边与辉光！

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

fn draw_ellipse_alpha(
    reg: &ToolRegistry,
    ctx: &mut ToolContext<'_>,
    layer_id: &str,
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    color: &str,
    opacity: f64,
    stroke: Option<(&str, f64)>,
) {
    let mut data = json!({
        "geometry": { "kind": "ellipse", "bbox": [cx - rx, cy - ry, rx * 2.0, ry * 2.0] },
        "color": color,
        "opacity": opacity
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
    draw_ellipse_alpha(reg, ctx, layer_id, cx, cy, rx, ry, color, 1.0, stroke);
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
    stroke: Option<(&str, f64)>,
) {
    let mut data = json!({
        "geometry": { "kind": "rect", "bbox": [x, y, w, h] },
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

fn draw_path_alpha(
    reg: &ToolRegistry,
    ctx: &mut ToolContext<'_>,
    layer_id: &str,
    d: &str,
    color: Option<&str>,
    opacity: f64,
    stroke: Option<(&str, f64)>,
) {
    let mut data = json!({
        "geometry": { "kind": "path", "d": d },
        "opacity": opacity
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

fn draw_path(
    reg: &ToolRegistry,
    ctx: &mut ToolContext<'_>,
    layer_id: &str,
    d: &str,
    color: Option<&str>,
    stroke: Option<(&str, f64)>,
) {
    draw_path_alpha(reg, ctx, layer_id, d, color, 1.0, stroke);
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

/// 绘师级新海诚风积雨云团：按整朵云统一分明暗体块（外缘金辉 → 暖粉主体 → 整体背光暗底 → 迎光顶缘高光），
/// 绝不在单个圆球内部画同心圆，避免“雪人/靶心”几何感！
fn draw_painterly_cumulonimbus(
    reg: &ToolRegistry,
    ctx: &mut ToolContext<'_>,
    layer_id: &str,
    puffs: &[(f64, f64, f64, f64)],
    sun_dx: f64,
    sun_dy: f64,
) {
    // Pass 1: 柔和的太阳逆光金辉外晕（半透明扩散）
    for &(cx, cy, rx, ry) in puffs {
        draw_ellipse_alpha(
            reg,
            ctx,
            layer_id,
            cx + sun_dx * 10.0,
            cy + sun_dy * 7.0,
            rx * 1.12,
            ry * 1.10,
            "#FFE7AC",
            0.28,
            None,
        );
    }
    // Pass 2: 迎光暖金杏桃亮轮廓（紧贴受光侧外缘）
    for &(cx, cy, rx, ry) in puffs {
        draw_ellipse_alpha(
            reg,
            ctx,
            layer_id,
            cx + sun_dx * 5.0,
            cy + sun_dy * 3.5,
            rx * 1.03,
            ry * 1.02,
            "#FCE3B4",
            0.88,
            None,
        );
    }
    // Pass 3: 统一暖桃玫瑰主体（全部 puff 合为一体云体，不留内圈！）
    for &(cx, cy, rx, ry) in puffs {
        draw_ellipse_alpha(reg, ctx, layer_id, cx, cy, rx, ry, "#E8AE9F", 0.96, None);
    }
    // Pass 4: 整体向背阳下侧偏移的柔和暮紫中间调（只在云团内部偏下形成自然体积）
    for &(cx, cy, rx, ry) in puffs {
        draw_ellipse_alpha(
            reg,
            ctx,
            layer_id,
            cx - sun_dx * 11.0,
            cy + 9.0,
            rx * 0.90,
            ry * 0.84,
            "#A8849F",
            0.52,
            None,
        );
    }
    // Pass 5: 云底厚重薰衣草暮影（只作用于较低云团，营造厚实立体感）
    let min_y = puffs
        .iter()
        .map(|p| p.1)
        .fold(f64::INFINITY, f64::min);
    let max_y = puffs
        .iter()
        .map(|p| p.1)
        .fold(f64::NEG_INFINITY, f64::max);
    let span_y = (max_y - min_y).max(1.0);
    for &(cx, cy, rx, ry) in puffs {
        let depth = ((cy - min_y) / span_y).clamp(0.0, 1.0);
        if depth > 0.25 {
            draw_ellipse_alpha(
                reg,
                ctx,
                layer_id,
                cx - sun_dx * 14.0,
                cy + ry * 0.24,
                rx * 0.88,
                ry * 0.66,
                "#6C6188",
                0.35 + depth * 0.42,
                None,
            );
        }
    }
    // Pass 6: 仅在云顶受光边缘点缀柔和奶油金高光
    for &(cx, cy, rx, ry) in puffs {
        let depth = ((cy - min_y) / span_y).clamp(0.0, 1.0);
        if depth < 0.72 {
            draw_ellipse_alpha(
                reg,
                ctx,
                layer_id,
                cx + sun_dx * rx * 0.24,
                cy - ry * 0.22,
                rx * 0.56,
                ry * 0.44,
                "#FFF5D6",
                0.55 * (1.0 - depth * 0.45),
                None,
            );
        }
    }
}

fn main() {
    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).ok();

    let mut ws = Workspace::in_memory(DocumentSettings::default());
    let doc_id = "twilight_seaside_station";
    ws.create_document(NewDocument::new(doc_id, 1280, 720), "agent:yanshi", "s_cinematic")
        .expect("create_document");

    let reg = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut ws, doc_id, "agent:yanshi", "s_cinematic");

    // ========================================================================
    // 1. 原生多层画布绘制（100% yanshi-server MCP 矢量/路径/笔触/滤镜工具）
    // ========================================================================

    // 1.1 暮色积雨云与晚霞卷云层（bg_clouds）
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "bg_clouds", "name": "暮色积雨云", "type": "raster", "z_index": -30 }),
    );
    // 高空轻盈斜飞晚霞卷云带
    draw_path_alpha(
        &reg,
        &mut ctx,
        "bg_clouds",
        "M -20 96 C 140 82 280 94 450 112 C 320 116 140 108 -20 112 Z",
        Some("#D99B9B"),
        0.34,
        None,
    );
    draw_path_alpha(
        &reg,
        &mut ctx,
        "bg_clouds",
        "M 420 64 C 610 48 800 56 980 74 C 810 78 620 74 420 76 Z",
        Some("#E8AE9E"),
        0.28,
        None,
    );
    draw_path_alpha(
        &reg,
        &mut ctx,
        "bg_clouds",
        "M 110 156 C 240 144 370 154 510 168 C 360 172 220 166 110 168 Z",
        Some("#F6CFA8"),
        0.30,
        None,
    );

    // 左侧远景柔云群（柔和层次，不抢少女剪影）
    draw_painterly_cumulonimbus(
        &reg,
        &mut ctx,
        "bg_clouds",
        &[
            (132.0, 252.0, 74.0, 38.0),
            (204.0, 214.0, 68.0, 52.0),
            (272.0, 178.0, 66.0, 56.0),
            (336.0, 216.0, 78.0, 48.0),
            (256.0, 254.0, 118.0, 40.0),
            (392.0, 260.0, 72.0, 30.0),
        ],
        0.85,
        -0.35,
    );

    // 右侧主巍峨暮色积雨云塔（层叠丰满、自然收底）
    draw_painterly_cumulonimbus(
        &reg,
        &mut ctx,
        "bg_clouds",
        &[
            (962.0, 108.0, 62.0, 54.0),
            (906.0, 154.0, 76.0, 60.0),
            (1018.0, 162.0, 82.0, 64.0),
            (958.0, 206.0, 96.0, 68.0),
            (856.0, 224.0, 84.0, 56.0),
            (1078.0, 228.0, 94.0, 58.0),
            (934.0, 272.0, 128.0, 62.0),
            (1062.0, 286.0, 118.0, 54.0),
            (814.0, 294.0, 96.0, 46.0),
            (1168.0, 308.0, 104.0, 44.0),
            (980.0, 326.0, 198.0, 48.0),
        ],
        0.55,
        -0.45,
    );

    // 地平线低空暖金夕阳辉光带（供下方 water_reflection 实时倒映出金色海面光路！）
    draw_ellipse_alpha(&reg, &mut ctx, "bg_clouds", 1075.0, 392.0, 290.0, 76.0, "#F9C58B", 0.42, None);
    draw_ellipse_alpha(&reg, &mut ctx, "bg_clouds", 1088.0, 396.0, 185.0, 52.0, "#FFEAB2", 0.62, None);
    draw_ellipse_alpha(&reg, &mut ctx, "bg_clouds", 1094.0, 398.0, 92.0, 34.0, "#FFF9DE", 0.85, None);
    draw_ellipse_alpha(&reg, &mut ctx, "bg_clouds", 1096.0, 398.0, 34.0, 24.0, "#FFFFFF", 0.96, None);

    // 对云层施加轻微高斯柔焦，让笔触和云缘呈现电影级绘本/赛璐璐空气透视感
    must_call(
        &reg,
        &mut ctx,
        "add_filter",
        json!({
            "layer_id": "bg_clouds",
            "filter_name": "gaussian_blur",
            "params": { "sigma": 2.2 }
        }),
    );

    // 1.2 远山海岸岬角层（bg_hills，位于水天线 y=416 上方，完美参与实时水面反射！）
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "bg_hills", "name": "青黛海岸远山", "type": "raster", "z_index": -20 }),
    );
    // 远层雾蓝山脊
    draw_path_alpha(
        &reg,
        &mut ctx,
        "bg_hills",
        "M -10 418 C 68 354 162 342 268 372 C 345 394 422 406 520 418 Z",
        Some("#4C5B76"),
        0.92,
        None,
    );
    // 近层青黛海岬与落日微光山脊线
    draw_path(
        &reg,
        &mut ctx,
        "bg_hills",
        "M -10 418 C 76 376 174 368 264 394 C 318 408 372 414 435 418 Z",
        Some("#3A4D61"),
        None,
    );
    // 右侧远方低平海岬剪影
    draw_path_alpha(
        &reg,
        &mut ctx,
        "bg_hills",
        "M 920 418 C 1035 402 1155 386 1290 378 L 1290 418 Z",
        Some("#6A5D7A"),
        0.78,
        None,
    );

    // 1.3 海面铁路高架桥与接触网电线杆层（mid_bridge，位于 y=336..418）
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "mid_bridge", "name": "海面铁路高架桥", "type": "raster", "z_index": -10 }),
    );
    // 桥墩（水天线 y=416 上方部分，下方水面倒影交给 water_reflection 自动实时波动！）
    for &px in &[88.0, 224.0, 360.0, 496.0, 632.0, 768.0, 904.0, 1040.0, 1176.0] {
        draw_rect(&reg, &mut ctx, "mid_bridge", px - 10.0, 405.0, 20.0, 13.0, "#413F58", None);
        draw_rect(&reg, &mut ctx, "mid_bridge", px + 2.0, 405.0, 8.0, 13.0, "#7D6878", None);
        draw_rect(&reg, &mut ctx, "mid_bridge", px - 14.0, 402.0, 28.0, 5.0, "#594A5A", None);
    }
    // 锈红钢梁主桥面 + 夕阳暖金顶缘
    draw_rect(&reg, &mut ctx, "mid_bridge", 0.0, 392.0, 1280.0, 13.0, "#63434B", None);
    draw_rect(&reg, &mut ctx, "mid_bridge", 0.0, 392.0, 1280.0, 3.0, "#D69E82", None);
    draw_rect(&reg, &mut ctx, "mid_bridge", 0.0, 403.0, 1280.0, 2.5, "#332836", None);
    // 铁路接触网立柱与轻盈悬链电线
    for &mx in &[110.0, 370.0, 630.0, 890.0, 1150.0] {
        draw_rect(&reg, &mut ctx, "mid_bridge", mx - 1.8, 326.0, 3.6, 67.0, "#4B4861", None);
        draw_stroke(&reg, &mut ctx, "mid_bridge", "#4B4861", 1.8, &[[mx - 12.0, 336.0], [mx + 12.0, 336.0]]);
    }
    draw_stroke(&reg, &mut ctx, "mid_bridge", "#5A5572", 1.3, &[[0.0, 338.0], [640.0, 343.0], [1280.0, 338.0]]);
    draw_stroke(&reg, &mut ctx, "mid_bridge", "#736B8A", 1.0, &[[0.0, 348.0], [640.0, 352.0], [1280.0, 348.0]]);

    // 1.4 独立动画道具层：发光三节海滨通勤电车（mid_train，精准贴合桥面 y=392，自动映在海面波光中！）
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "mid_train", "name": "海滨发光电车", "type": "raster", "z_index": -6 }),
    );
    for car in 0..3 {
        let cx = 60.0 + car as f64 * 168.0;
        let cy = 352.0;
        // 车顶弧顶与受电弓
        draw_rect(&reg, &mut ctx, "mid_train", cx + 3.0, cy - 3.0, 156.0, 5.0, "#4A5062", None);
        if car == 0 || car == 2 {
            draw_stroke(
                &reg,
                &mut ctx,
                "mid_train",
                "#464B5E",
                2.0,
                &[[cx + 34.0, cy - 3.0], [cx + 46.0, cy - 17.0], [cx + 58.0, cy - 3.0]],
            );
            draw_stroke(
                &reg,
                &mut ctx,
                "mid_train",
                "#75768C",
                2.0,
                &[[cx + 32.0, cy - 17.0], [cx + 60.0, cy - 17.0]],
            );
        }
        // 奶白上半车身 + 海风青绿下半腰线 + 车底转向架
        draw_rect(&reg, &mut ctx, "mid_train", cx, cy + 2.0, 162.0, 22.0, "#F3EEDB", Some(("#4A4F5D", 1.4)));
        draw_rect(&reg, &mut ctx, "mid_train", cx, cy + 24.0, 162.0, 13.0, "#506E67", Some(("#334742", 1.4)));
        draw_rect(&reg, &mut ctx, "mid_train", cx + 8.0, cy + 37.0, 146.0, 3.5, "#282D3B", None);
        // 暖黄发光车窗（配合 bloom 与 water_reflection，水面倒影极富氛围！）
        for w_idx in 0..6 {
            let wx = cx + 10.0 + w_idx as f64 * 24.5;
            draw_rect(&reg, &mut ctx, "mid_train", wx, cy + 6.0, 18.0, 13.5, "#FFE894", Some(("#8A6E4A", 1.0)));
            draw_rect(&reg, &mut ctx, "mid_train", wx + 2.5, cy + 8.5, 13.0, 7.5, "#FFFBE0", None);
        }
        if car < 2 {
            draw_rect(&reg, &mut ctx, "mid_train", cx + 162.0, cy + 5.0, 6.0, 30.0, "#383D4C", None);
        }
    }
    // 车头暖光前照灯与半透明柔和光锥
    draw_ellipse(&reg, &mut ctx, "mid_train", 560.0, 376.0, 6.0, 6.0, "#FFFFFF", None);
    draw_path_alpha(
        &reg,
        &mut ctx,
        "mid_train",
        "M 562 373 L 656 358 L 656 394 L 562 379 Z",
        Some("#FFF1B8"),
        0.38,
        None,
    );

    // 1.5 前景斜透视海风栏杆（fg_railing，左上 y=468 向右下 y=676 倾斜）
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "fg_railing", "name": "站台斜透视栏杆", "type": "raster", "z_index": 18 }),
    );
    // 左侧站台海风灌木剪影（柔软多层叶丛）
    draw_ellipse_alpha(&reg, &mut ctx, "fg_railing", 36.0, 474.0, 86.0, 62.0, "#2B3B42", 0.96, None);
    draw_ellipse_alpha(&reg, &mut ctx, "fg_railing", 104.0, 504.0, 68.0, 50.0, "#374C4E", 0.96, None);
    draw_ellipse_alpha(&reg, &mut ctx, "fg_railing", 136.0, 488.0, 34.0, 24.0, "#8B7D5B", 0.72, None);

    // 透视竖栏杆（从左向右变粗）
    for i in 0..22 {
        let t = i as f64 / 21.0;
        let x = 18.0 + t * 1245.0;
        let top_y = 478.0 + t * 208.0;
        let w = 6.0 + t * 9.0;
        draw_rect(&reg, &mut ctx, "fg_railing", x, top_y, w, 730.0 - top_y, "#304947", None);
        draw_rect(&reg, &mut ctx, "fg_railing", x + w * 0.56, top_y, w * 0.44, 730.0 - top_y, "#597A72", None);
    }
    // 斜透视扶手主梁（y_top(x) = 468 + x/1280 * 208）
    draw_path(
        &reg,
        &mut ctx,
        "fg_railing",
        "M -10 468 L 1290 676 L 1290 714 L -10 494 Z",
        Some("#3E5D58"),
        Some(("#213434", 2.2)),
    );
    // 扶手上表面暖金受光面
    draw_path(
        &reg,
        &mut ctx,
        "fg_railing",
        "M -10 466 L 1290 674 L 1290 688 L -10 476 Z",
        Some("#9AB096"),
        None,
    );
    draw_stroke(
        &reg,
        &mut ctx,
        "fg_railing",
        "#FCE2A4",
        3.2,
        &[[-10.0, 467.0], [1290.0, 675.0]],
    );
    // 轻度海风暖锈斑
    draw_ellipse_alpha(&reg, &mut ctx, "fg_railing", 905.0, 622.0, 26.0, 6.5, "#8E6548", 0.75, None);
    draw_ellipse_alpha(&reg, &mut ctx, "fg_railing", 1105.0, 654.0, 32.0, 7.5, "#855D42", 0.75, None);

    // ------------------------------------------------------------------------
    // 1.6 角色分层：优雅 3/4 背影水手服少女（girl_body -> girl_head）
    //     关键修正：
    //     - 栏杆顶面在 x=636 处高度为 y=571，少女右手自然扶在 (636, 568) 上，彻底告别浮空手！
    //     - 头部为温润干净的日系 3/4 侧颜剪影（细腻下颌线、纤细脖颈、柔顺发冠），零怪异折线！
    // ------------------------------------------------------------------------
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "girl_body", "name": "少女水手服身体", "type": "raster", "z_index": 25 }),
    );
    // 深蓝百褶裙（自然垂坠并随海风微向左摆）
    draw_path(
        &reg,
        &mut ctx,
        "girl_body",
        "M 468 544 C 446 608 420 670 398 726 L 614 726 C 608 662 598 600 584 544 Z",
        Some("#1C243B"),
        Some(("#111626", 2.6)),
    );
    for &(x_top, x_bot) in &[(490.0, 440.0), (518.0, 488.0), (546.0, 536.0), (570.0, 578.0)] {
        draw_stroke(&reg, &mut ctx, "girl_body", "#313F61", 3.0, &[[x_top, 550.0], [x_bot, 724.0]]);
    }
    draw_stroke(&reg, &mut ctx, "girl_body", "#F7D38E", 3.0, &[[584.0, 548.0], [600.0, 636.0], [611.0, 722.0]]);

    // 水手服上衣（纤细柔美的少女肩腰背影曲线）
    draw_path(
        &reg,
        &mut ctx,
        "girl_body",
        "M 494 378 C 474 434 468 492 468 552 L 590 554 C 600 496 604 438 594 382 Z",
        Some("#202A44"),
        Some(("#121728", 2.6)),
    );
    // 上衣右侧受光轮廓暖色微调
    draw_path_alpha(
        &reg,
        &mut ctx,
        "girl_body",
        "M 578 386 C 594 440 594 494 584 552 L 590 554 C 600 496 604 438 594 382 Z",
        Some("#435278"),
        0.65,
        None,
    );

    // 优雅前伸、右手自然扶在栏杆顶面 (636, 568) 的右臂与袖口
    draw_path(
        &reg,
        &mut ctx,
        "girl_body",
        "M 580 398 C 610 436 632 486 642 544 C 644 558 630 568 614 562 C 600 556 588 518 574 474 Z",
        Some("#222D49"),
        Some(("#121728", 2.6)),
    );
    // 白色袖口双杠
    draw_stroke(&reg, &mut ctx, "girl_body", "#E8ECF4", 2.8, &[[612.0, 542.0], [641.0, 536.0]]);
    // 右臂金色逆光边
    draw_stroke(
        &reg,
        &mut ctx,
        "girl_body",
        "#FFE6A3",
        3.4,
        &[[588.0, 400.0], [620.0, 452.0], [641.0, 536.0]],
    );
    // 轻扶在栏杆顶面的小手（精准贴合 y=568 栏杆！）
    draw_path(
        &reg,
        &mut ctx,
        "girl_body",
        "M 618 554 C 632 550 648 556 654 568 C 656 576 644 580 632 576 C 620 572 614 562 618 554 Z",
        Some("#F0CCB6"),
        Some(("#8F6454", 1.6)),
    );
    draw_ellipse_alpha(&reg, &mut ctx, "girl_body", 638.0, 562.0, 10.0, 4.0, "#FFF2DF", 0.78, None);

    // 经典日系方形水手领（深蓝底 + 干净亮白双杠边）
    draw_path(
        &reg,
        &mut ctx,
        "girl_body",
        "M 500 374 L 594 382 L 604 452 L 490 444 Z",
        Some("#25314F"),
        Some(("#131829", 2.4)),
    );
    draw_path(
        &reg,
        &mut ctx,
        "girl_body",
        "M 506 383 L 587 390 L 595 443 L 498 436 Z",
        None,
        Some(("#EFF2F8", 3.6)),
    );
    draw_path(
        &reg,
        &mut ctx,
        "girl_body",
        "M 513 390 L 580 396 L 587 435 L 506 429 Z",
        None,
        Some(("#CFD7E6", 2.0)),
    );

    // 颈间温润朱红围巾绕圈（衔接同向向左飘动的 Rig2D 双尾围巾！）
    draw_path(
        &reg,
        &mut ctx,
        "girl_body",
        "M 518 358 C 546 350 582 354 598 370 C 600 382 588 392 570 392 C 542 392 518 384 510 372 Z",
        Some("#C43D44"),
        Some(("#6B1E24", 2.2)),
    );
    draw_stroke(&reg, &mut ctx, "girl_body", "#FF9F80", 2.8, &[[548.0, 358.0], [592.0, 370.0]]);

    // 少女头部层（girl_head -> parent girl_body，干净柔美日系侧颜剪影 + 饱满顺滑发冠）
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({
            "layer_id": "girl_head",
            "name": "少女头部与背光发冠",
            "type": "raster",
            "parent_id": "girl_body",
            "z_index": 30
        }),
    );
    // 纤细侧颈
    draw_path(
        &reg,
        &mut ctx,
        "girl_head",
        "M 546 332 L 578 334 L 580 368 L 542 366 Z",
        Some("#E4BFA9"),
        None,
    );
    // 柔美日系 3/4 侧颊与精致微扬下颌（柔和线条，绝无生硬几何折线）
    draw_path(
        &reg,
        &mut ctx,
        "girl_head",
        "M 564 282 C 594 284 612 304 610 328 C 608 344 596 356 582 356 C 566 356 554 342 554 316 Z",
        Some("#F5D6C2"),
        Some(("#A37564", 1.5)),
    );
    // 侧颊落日暖金轮廓光
    draw_stroke(
        &reg,
        &mut ctx,
        "girl_head",
        "#FFF5DC",
        2.8,
        &[[607.0, 304.0], [610.0, 328.0], [598.0, 348.0]],
    );
    // 柔顺饱满的深暖褐发冠（与后方飘逸长发自然融合，无断层！）
    draw_path(
        &reg,
        &mut ctx,
        "girl_head",
        "M 504 314 C 502 258 538 230 578 236 C 608 240 622 268 616 300 C 604 288 590 290 582 306 C 578 330 572 354 548 368 C 520 374 504 348 504 314 Z",
        Some("#28212A"),
        Some(("#151118", 2.6)),
    );
    // 发冠丝绸光泽弧（夕阳暖茶红反光）
    draw_path_alpha(
        &reg,
        &mut ctx,
        "girl_head",
        "M 526 264 C 550 248 582 250 600 266 C 586 260 554 260 532 274 Z",
        Some("#6E504B"),
        0.78,
        None,
    );
    // 发顶与额前夕阳金色逆光 Rim Light
    draw_stroke(
        &reg,
        &mut ctx,
        "girl_head",
        "#FFE6A3",
        3.6,
        &[[546.0, 238.0], [582.0, 238.0], [608.0, 258.0], [616.0, 290.0]],
    );
    // 耳旁轻盈垂落的暖光碎发丝
    draw_stroke(
        &reg,
        &mut ctx,
        "girl_head",
        "#28212A",
        4.2,
        &[[594.0, 294.0], [596.0, 334.0], [586.0, 366.0]],
    );
    draw_stroke(
        &reg,
        &mut ctx,
        "girl_head",
        "#F5C982",
        1.8,
        &[[596.0, 298.0], [597.0, 332.0]],
    );

    // ========================================================================
    // 2. 通过 MCP 构建电影级 24fps 6秒动画工程（实时波纹倒影海面 + 推镜 + 辉光）
    // ========================================================================
    must_call(
        &reg,
        &mut ctx,
        "create_animation",
        json!({
            "title": "夕映えの海辺駅・暮色海滨站",
            "width": 1280,
            "height": 720,
            "fps": 24,
            "total_frames": 144,
            "background_rgba": [38, 56, 102, 255],
            "paper_grain_strength": 0.0,
            "import_doc_layers": true,
            "import_layer_ids": ["bg_clouds", "bg_hills", "mid_bridge", "fg_railing"],
            "auto_parallax": true,
            "auto_bleed_px": 2,
            "camera_preset": {
                "kind": "slow_push_in",
                "start_zoom": 1.0,
                "end_zoom": 1.09
            },
            "post_process": {
                "bloom_strength": 0.30,
                "bloom_threshold": 0.74,
                "bloom_radius": 9,
                "filmic_tone_map": true,
                "warmth": 0.11,
                "saturation": 1.07,
                "contrast": 1.04,
                "vignette_strength": 0.22,
                "grain_strength": 0.018,
                "letterbox_ratio": 2.15
            }
        }),
    );

    // 2.1 最底层丝滑 OKLCH 暮色晚霞渐变天空
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "sky_gradient",
            "name": "暮色晚霞天空",
            "kind": "gradient",
            "z_index": -50,
            "parallax_factor": 0.05,
            "gradient_kind": "linear_oklch",
            "angle_deg": 90.0,
            "stops": [
                { "pos": 0.00, "color": "#23376B" },
                { "pos": 0.24, "color": "#485C8E" },
                { "pos": 0.42, "color": "#8E7398" },
                { "pos": 0.53, "color": "#E6A285" },
                { "pos": 0.58, "color": "#FCE09E" },
                { "pos": 1.00, "color": "#344468" }
            ]
        }),
    );

    // 2.2 柔和暮色斜射丁达尔金光（顶层参数直传，真正从右上云隙斜洒向海面！）
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "sunset_rays",
            "name": "暮色斜射丁达尔光束",
            "kind": "volumetric_rays",
            "z_index": -24,
            "blend_mode": "screen",
            "origin_x": 1135.0,
            "origin_y": -30.0,
            "angle_deg": 124.0,
            "spread_deg": 48.0,
            "ray_count": 8,
            "length": 940.0,
            "color": [255, 226, 168, 128],
            "intensity": 0.34,
            "shimmer_hz": 0.35,
            "dust_strength": 0.35,
            "seed": 2026
        }),
    );

    // 2.3 海滨发光电车动画轨道（平稳驶过跨海高架桥，且实时倒映在下方海面波纹中！）
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "coastal_train",
            "name": "海滨发光电车",
            "kind": "bitmap",
            "z_index": -6,
            "parallax_factor": 0.62,
            "from_layer_id": "mid_train",
            "auto_bleed_px": 2,
            "keyframes": [
                { "frame": 0, "tx": -180.0, "ty": 0.0, "easing": "linear" },
                { "frame": 143, "tx": 660.0, "ty": 0.0, "easing": "linear" }
            ]
        }),
    );

    // 2.4 实时波纹倒影暮色海面（water_reflection：自动把晚霞、积雨云、大桥与行驶中的发光电车倒映成动态水波！）
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "twilight_ocean_reflection",
            "name": "暮色波光倒影海面",
            "kind": "water_reflection",
            "z_index": -2,
            "horizon_y": 416.0,
            "ripple_amp": 4.8,
            "ripple_freq": 0.44,
            "ripple_speed": 1.15,
            "tint": [36, 48, 82, 255],
            "reflection_strength": 0.84,
            "sheen_strength": 0.62
        }),
    );

    // 2.5 海面碎金星光闪烁粒子（在夕阳光路海面轻盈跃动）
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "ocean_glints",
            "name": "海面碎金闪烁",
            "kind": "particles",
            "z_index": 2,
            "blend_mode": "add",
            "particle_kind": "sparkle",
            "count": 48,
            "color": "#FFF5C8",
            "secondary_color": "#FFB870",
            "min_size": 2.0,
            "max_size": 6.0,
            "speed_px_per_sec": 10.0,
            "region": [760.0, 422.0, 500.0, 250.0]
        }),
    );

    // 2.6 少女身体 + 头部导入 Puppet25D（自动紧致裁切 + 柔和呼吸与轻微转头远眺）
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "hero_girl",
            "name": "海风少女",
            "kind": "puppet_25d",
            "z_index": 30,
            "parallax_factor": 1.0,
            "from_doc_layers": true,
            "layer_ids": ["girl_body", "girl_head"],
            "auto_bleed_px": 3,
            "breath_cycle_sec": 3.4
        }),
    );
    for &(f, yaw) in &[(0, -0.20), (54, 0.30), (108, 0.12), (143, -0.18)] {
        must_call(
            &reg,
            &mut ctx,
            "set_animation_keyframe",
            json!({
                "target": "hero_girl",
                "frame": f,
                "easing": "ease_in_out_cubic",
                "puppet_params": { "HeadYaw": yaw }
            }),
        );
    }

    // 2.7 Rig2D 柔顺海风长发（自然垂坠并随右侧海风向左下方柔和飘摆，告别僵硬尖刺！）
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "hero_hair_rig",
            "name": "海风柔顺长发",
            "kind": "rigged",
            "z_index": 33,
            "parallax_factor": 1.0,
            "rig": {
                "bones": [
                    // 主后发厚束（自然斜垂向左下方）
                    {
                        "id": "h1_a", "parent": null, "local_x": 524.0, "local_y": 322.0, "length": 78.0,
                        "angle_deg": {
                            "default_value": 124.0,
                            "keyframes": [
                                { "frame": 0.0, "value": 121.0, "easing": "ease_in_out_cubic" },
                                { "frame": 50.0, "value": 131.0, "easing": "ease_in_out_cubic" },
                                { "frame": 100.0, "value": 120.0, "easing": "ease_in_out_cubic" },
                                { "frame": 143.0, "value": 126.0, "easing": "ease_in_out_cubic" }
                            ]
                        }
                    },
                    {
                        "id": "h1_b", "parent": "h1_a", "local_x": 78.0, "local_y": 0.0, "length": 76.0,
                        "angle_deg": { "default_value": -8.0, "keyframes": [] },
                        "spring": { "stiffness": 42.0, "damping": 7.5, "gravity_y": 10.0, "wind_x": 10.0, "wind_hz": 1.15, "max_angle_deg": 18.0, "seed": 11 }
                    },
                    {
                        "id": "h1_c", "parent": "h1_b", "local_x": 76.0, "local_y": 0.0, "length": 64.0,
                        "angle_deg": { "default_value": 10.0, "keyframes": [] },
                        "spring": { "stiffness": 34.0, "damping": 6.8, "gravity_y": 8.0, "wind_x": 13.0, "wind_hz": 1.30, "max_angle_deg": 22.0, "seed": 17 }
                    },
                    // 中层丰盈发束
                    {
                        "id": "h2_a", "parent": null, "local_x": 516.0, "local_y": 310.0, "length": 82.0,
                        "angle_deg": {
                            "default_value": 136.0,
                            "keyframes": [
                                { "frame": 0.0, "value": 133.0, "easing": "ease_in_out_cubic" },
                                { "frame": 56.0, "value": 144.0, "easing": "ease_in_out_cubic" },
                                { "frame": 110.0, "value": 132.0, "easing": "ease_in_out_cubic" },
                                { "frame": 143.0, "value": 138.0, "easing": "ease_in_out_cubic" }
                            ]
                        }
                    },
                    {
                        "id": "h2_b", "parent": "h2_a", "local_x": 82.0, "local_y": 0.0, "length": 80.0,
                        "angle_deg": { "default_value": -10.0, "keyframes": [] },
                        "spring": { "stiffness": 38.0, "damping": 7.0, "gravity_y": 9.0, "wind_x": 12.0, "wind_hz": 1.22, "max_angle_deg": 20.0, "seed": 23 }
                    },
                    {
                        "id": "h2_c", "parent": "h2_b", "local_x": 80.0, "local_y": 0.0, "length": 64.0,
                        "angle_deg": { "default_value": 8.0, "keyframes": [] },
                        "spring": { "stiffness": 32.0, "damping": 6.5, "gravity_y": 7.0, "wind_x": 15.0, "wind_hz": 1.40, "max_angle_deg": 24.0, "seed": 29 }
                    },
                    // 表层轻盈迎风细发丝（带夕阳暖金发梢！）
                    {
                        "id": "h3_a", "parent": null, "local_x": 518.0, "local_y": 292.0, "length": 78.0,
                        "angle_deg": {
                            "default_value": 148.0,
                            "keyframes": [
                                { "frame": 0.0, "value": 145.0, "easing": "ease_in_out_cubic" },
                                { "frame": 48.0, "value": 156.0, "easing": "ease_in_out_cubic" },
                                { "frame": 98.0, "value": 144.0, "easing": "ease_in_out_cubic" },
                                { "frame": 143.0, "value": 151.0, "easing": "ease_in_out_cubic" }
                            ]
                        }
                    },
                    {
                        "id": "h3_b", "parent": "h3_a", "local_x": 78.0, "local_y": 0.0, "length": 74.0,
                        "angle_deg": { "default_value": -12.0, "keyframes": [] },
                        "spring": { "stiffness": 34.0, "damping": 6.4, "gravity_y": 7.0, "wind_x": 14.0, "wind_hz": 1.35, "max_angle_deg": 22.0, "seed": 37 }
                    }
                ],
                "attachments": [
                    { "bone_id": "h1_a", "z_order": 1, "visual": { "shape": "capsule", "radius_start": 28.0, "radius_end": 22.0, "color": "#211B24" } },
                    { "bone_id": "h1_b", "z_order": 2, "visual": { "shape": "capsule", "radius_start": 22.0, "radius_end": 13.0, "color": "#282029" } },
                    { "bone_id": "h1_c", "z_order": 3, "visual": { "shape": "capsule", "radius_start": 13.0, "radius_end": 3.5, "color": "#342830" } },
                    { "bone_id": "h2_a", "z_order": 4, "visual": { "shape": "capsule", "radius_start": 24.0, "radius_end": 18.0, "color": "#29212A" } },
                    { "bone_id": "h2_b", "z_order": 5, "visual": { "shape": "capsule", "radius_start": 18.0, "radius_end": 10.0, "color": "#352931" } },
                    { "bone_id": "h2_c", "z_order": 6, "visual": { "shape": "capsule", "radius_start": 10.0, "radius_end": 2.8, "color": "#4D393B" } },
                    { "bone_id": "h3_a", "z_order": 7, "visual": { "shape": "capsule", "radius_start": 13.0, "radius_end": 8.5, "color": "#362A32" } },
                    { "bone_id": "h3_b", "z_order": 8, "visual": { "shape": "capsule", "radius_start": 8.5, "radius_end": 2.2, "color": "#D49B63" } }
                ]
            }
        }),
    );

    // 2.8 Rig2D 同向随海风轻拂的双尾朱红围巾（双尾统一向左下方自然飞舞，风向完全一致！）
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "hero_scarf_rig",
            "name": "同向飞舞朱红围巾",
            "kind": "rigged",
            "z_index": 36,
            "parallax_factor": 1.0,
            "rig": {
                "bones": [
                    // 上层长围巾尾（向左后方轻扬飘舞）
                    {
                        "id": "sc_u1", "parent": null, "local_x": 518.0, "local_y": 374.0, "length": 66.0,
                        "angle_deg": {
                            "default_value": 156.0,
                            "keyframes": [
                                { "frame": 0.0, "value": 152.0, "easing": "ease_in_out_cubic" },
                                { "frame": 42.0, "value": 164.0, "easing": "ease_in_out_cubic" },
                                { "frame": 88.0, "value": 150.0, "easing": "ease_in_out_cubic" },
                                { "frame": 143.0, "value": 158.0, "easing": "ease_in_out_cubic" }
                            ]
                        }
                    },
                    {
                        "id": "sc_u2", "parent": "sc_u1", "local_x": 66.0, "local_y": 0.0, "length": 66.0,
                        "angle_deg": { "default_value": -10.0, "keyframes": [] },
                        "spring": { "stiffness": 38.0, "damping": 6.8, "gravity_y": 6.0, "wind_x": 14.0, "wind_hz": 1.45, "max_angle_deg": 22.0, "seed": 51 }
                    },
                    {
                        "id": "sc_u3", "parent": "sc_u2", "local_x": 66.0, "local_y": 0.0, "length": 58.0,
                        "angle_deg": { "default_value": 8.0, "keyframes": [] },
                        "spring": { "stiffness": 30.0, "damping": 6.2, "gravity_y": 5.0, "wind_x": 16.0, "wind_hz": 1.65, "max_angle_deg": 26.0, "seed": 67 }
                    },
                    // 下层短围巾尾（同一风向、略低垂叠层）
                    {
                        "id": "sc_l1", "parent": null, "local_x": 514.0, "local_y": 382.0, "length": 58.0,
                        "angle_deg": {
                            "default_value": 138.0,
                            "keyframes": [
                                { "frame": 0.0, "value": 135.0, "easing": "ease_in_out_cubic" },
                                { "frame": 50.0, "value": 146.0, "easing": "ease_in_out_cubic" },
                                { "frame": 100.0, "value": 134.0, "easing": "ease_in_out_cubic" },
                                { "frame": 143.0, "value": 140.0, "easing": "ease_in_out_cubic" }
                            ]
                        }
                    },
                    {
                        "id": "sc_l2", "parent": "sc_l1", "local_x": 58.0, "local_y": 0.0, "length": 54.0,
                        "angle_deg": { "default_value": -8.0, "keyframes": [] },
                        "spring": { "stiffness": 34.0, "damping": 6.6, "gravity_y": 8.0, "wind_x": 12.0, "wind_hz": 1.30, "max_angle_deg": 20.0, "seed": 73 }
                    }
                ],
                "attachments": [
                    { "bone_id": "sc_l1", "z_order": 1, "visual": { "shape": "capsule", "radius_start": 12.5, "radius_end": 11.0, "color": "#9E2E36" } },
                    { "bone_id": "sc_l2", "z_order": 2, "visual": { "shape": "capsule", "radius_start": 11.0, "radius_end": 8.0, "color": "#BA3A41" } },
                    { "bone_id": "sc_u1", "z_order": 3, "visual": { "shape": "capsule", "radius_start": 13.5, "radius_end": 12.0, "color": "#C93F46" } },
                    { "bone_id": "sc_u2", "z_order": 4, "visual": { "shape": "capsule", "radius_start": 12.0, "radius_end": 10.5, "color": "#DE504E" } },
                    { "bone_id": "sc_u3", "z_order": 5, "visual": { "shape": "capsule", "radius_start": 10.5, "radius_end": 7.5, "color": "#EC6E5A" } }
                ]
            }
        }),
    );

    // 2.9 暮色海风浮尘微粒（bokeh 柔和暖金光点）
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "twilight_dust",
            "name": "暮色浮尘光斑",
            "kind": "particles",
            "z_index": 45,
            "blend_mode": "add",
            "particle_kind": "bokeh",
            "count": 20,
            "color": "#FFE8A8",
            "secondary_color": "#FFB78A",
            "min_size": 3.0,
            "max_size": 9.5,
            "speed_px_per_sec": 22.0,
            "drift_x": -18.0,
            "drift_y": -5.0
        }),
    );

    // ========================================================================
    // 3. 校验工程诊断与视觉碰撞，一步导出 1280×720 H.264 + 立体声 Foley + QA 联系表
    // ========================================================================
    let st = must_call(
        &reg,
        &mut ctx,
        "get_animation_state",
        json!({ "sync_doc_layers": true, "audit_collisions": true }),
    );
    println!(
        "[STATE] tracks={} synced={} grade={} warnings={} collisions={}",
        st["tracks"].as_array().map(|a| a.len()).unwrap_or(0),
        st["synced_doc_layers"],
        st["diagnostics"]["performance_grade"],
        st["diagnostics"]["layout_warnings"],
        st["diagnostics"]["visual_collisions"]
    );

    let mp4_path = out_dir.join("mcp_twilight_seaside_station.mp4");
    let qa_path = out_dir.join("mcp_twilight_seaside_station_qa_sheet.png");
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
                { "kind": "harbor_bell", "time_sec": 0.35, "gain": 0.42, "pitch": 1.05, "pan": 0.25 },
                { "kind": "whoosh_transition", "time_sec": 2.20, "duration_sec": 1.1, "gain": 0.48, "pitch": 0.85, "pan": -0.15 },
                { "kind": "jade_chime", "time_sec": 3.85, "gain": 0.50, "pitch": 1.08, "pan": 0.15 },
                { "kind": "water_ripple", "time_sec": 4.90, "gain": 0.42, "pitch": 0.96, "pan": 0.30 }
            ]
        }),
    );
    println!(
        "[EXPORT] done in {:.2}s -> mp4={} qa_sheet={} foley={} audio_tracks={}",
        t0.elapsed().as_secs_f32(),
        exp["output_path"],
        exp["qa_sheet_path"],
        exp["foley_cues_count"],
        exp["audio_tracks_count"]
    );
}
