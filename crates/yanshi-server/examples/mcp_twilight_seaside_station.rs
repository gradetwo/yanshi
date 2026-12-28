//! 绘师级纯原生偃师 MCP 动画：《夕映えの海辺駅・暮色海滨站》 (1280×720, 24fps, 6.0s, 144 frames)
//!
//! 严格遵循纯原生规则（零外部/AI 位图导入，100% 由 `yanshi-server` 原生画布、选区锁定柔边喷枪体积光影、
//! 高斯大气散射滤镜、雕塑级新海诚积雨云与 `yanshi-animation` 合成引擎驱动）：
//! - 新海诚风雕塑感积雨云（`bg_clouds`）：锐利连续菜花廓线 + 选区锁定内部多层台阶状体积明暗与柔和大气过渡
//! - 暮色海面（`bg_ocean`）：透视远近衰减碎金光路、夕阳倒影漏斗、桥墩/电车暖光倒影与柔美海岸浪花
//! - 层叠远山、锈红跨海高架桥与两节暖光海岸电车（`bg_hills` + `mid_bridge` + `mid_train`）
//! - 前景四阶受光密实灌木与斑驳锈蚀青绿栏杆（`fg_railing` + `fg_rail_metal`）
//! - 京阿尼风 3/4 背影水手服少女（`girl_body` + `girl_head` + `girl_hair_back` + `girl_scarf_*` + `girl_hand_front`）：
//!   柔顺 S 形垂坠波浪栗棕长发 + 实体搭扶栏杆右手 + 流苏朱红围巾 + `wind_warp` 锚定风动！

use serde_json::{json, Value};
use std::path::PathBuf;
use yanshi_server::document::{DocumentSettings, NewDocument};
use yanshi_server::service::Workspace;
use yanshi_server::tools::{ToolContext, ToolRegistry};

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }
    fn f(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) / ((1u64 << 53) as f64)
    }
    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + self.f() * (hi - lo)
    }
}

fn must_call(registry: &ToolRegistry, ctx: &mut ToolContext<'_>, tool: &str, args: Value) -> Value {
    let res = registry.call(ctx, tool, &args);
    assert_eq!(
        res["ok"],
        json!(true),
        "MCP tool `{tool}` failed:\nargs={args}\nresp={res}"
    );
    res
}

fn flush_batch(reg: &ToolRegistry, ctx: &mut ToolContext<'_>, calls: &mut Vec<Value>) {
    if calls.is_empty() {
        return;
    }
    for chunk in calls.chunks(48) {
        must_call(reg, ctx, "batch", json!({ "calls": chunk }));
    }
    calls.clear();
}

fn set_alpha_lock(reg: &ToolRegistry, ctx: &mut ToolContext<'_>, layer_id: &str, locked: bool) {
    must_call(
        reg,
        ctx,
        "set_property",
        json!({ "layer_id": layer_id, "key": "alpha_lock", "value": locked }),
    );
}

fn locked_dab(
    layer_id: &str,
    x: f64,
    y: f64,
    dx: f64,
    dy: f64,
    size: f64,
    rgba: [u8; 4],
    hardness: f64,
    opacity: f64,
) -> Value {
    let pts = vec![
        [(x - dx).clamp(1.0, 1279.0), (y - dy).clamp(1.0, 719.0), 0.78],
        [x.clamp(1.0, 1279.0), y.clamp(1.0, 719.0), 1.0],
        [(x + dx).clamp(1.0, 1279.0), (y + dy).clamp(1.0, 719.0), 0.78],
    ];
    json!({
        "tool": "brush_stroke",
        "arguments": {
            "layer_id": layer_id,
            "brush": "basic_digital_brush",
            "points": pts,
            "color": { "r": rgba[0], "g": rgba[1], "b": rgba[2], "a": rgba[3] },
            "size": size,
            "brush_params": { "opaque": opacity, "hardness": hardness },
            "min_dab_guarantee": true,
            "preview": false
        }
    })
}

fn locked_bezier(
    layer_id: &str,
    p0: [f64; 2],
    p1: [f64; 2],
    p2: [f64; 2],
    p3: [f64; 2],
    steps: usize,
    p_start: f64,
    p_mid: f64,
    p_end: f64,
    rgba: [u8; 4],
    size: f64,
    hardness: f64,
    opacity: f64,
) -> Value {
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let u = 1.0 - t;
        let x = u * u * u * p0[0]
            + 3.0 * u * u * t * p1[0]
            + 3.0 * u * t * t * p2[0]
            + t * t * t * p3[0];
        let y = u * u * u * p0[1]
            + 3.0 * u * u * t * p1[1]
            + 3.0 * u * t * t * p2[1]
            + t * t * t * p3[1];
        let pr = if t < 0.5 {
            p_start + (p_mid - p_start) * (t * 2.0)
        } else {
            p_mid + (p_end - p_mid) * ((t - 0.5) * 2.0)
        };
        pts.push([x.clamp(1.0, 1279.0), y.clamp(1.0, 719.0), pr.clamp(0.08, 1.0)]);
    }
    json!({
        "tool": "brush_stroke",
        "arguments": {
            "layer_id": layer_id,
            "brush": "basic_digital_brush",
            "points": pts,
            "color": { "r": rgba[0], "g": rgba[1], "b": rgba[2], "a": rgba[3] },
            "size": size,
            "brush_params": { "opaque": opacity, "hardness": hardness },
            "min_dab_guarantee": true,
            "preview": false
        }
    })
}

fn soft_stroke(
    layer_id: &str,
    pts: Vec<[f64; 3]>,
    rgba: [u8; 4],
    size: f64,
    hardness: f64,
    opacity: f64,
    smooth: bool,
) -> Value {
    json!({
        "tool": "draw_stroke",
        "arguments": {
            "layer_id": layer_id,
            "data": {
                "points": pts,
                "size": size,
                "color": [rgba[0], rgba[1], rgba[2], rgba[3]],
                "hardness": hardness,
                "opacity": opacity,
                "smooth": smooth
            }
        }
    })
}

fn soft_dab(
    layer_id: &str,
    x: f64,
    y: f64,
    dx: f64,
    dy: f64,
    size: f64,
    rgba: [u8; 4],
    hardness: f64,
    opacity: f64,
) -> Value {
    let pts = vec![
        [(x - dx).clamp(1.0, 1279.0), (y - dy).clamp(1.0, 719.0), 0.72],
        [x.clamp(1.0, 1279.0), y.clamp(1.0, 719.0), 1.0],
        [(x + dx).clamp(1.0, 1279.0), (y + dy).clamp(1.0, 719.0), 0.72],
    ];
    soft_stroke(layer_id, pts, rgba, size, hardness, opacity, true)
}

fn bezier_stroke(
    layer_id: &str,
    p0: [f64; 2],
    p1: [f64; 2],
    p2: [f64; 2],
    p3: [f64; 2],
    steps: usize,
    p_start: f64,
    p_mid: f64,
    p_end: f64,
    rgba: [u8; 4],
    size: f64,
    hardness: f64,
    opacity: f64,
) -> Value {
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let u = 1.0 - t;
        let x = u * u * u * p0[0]
            + 3.0 * u * u * t * p1[0]
            + 3.0 * u * t * t * p2[0]
            + t * t * t * p3[0];
        let y = u * u * u * p0[1]
            + 3.0 * u * u * t * p1[1]
            + 3.0 * u * t * t * p2[1]
            + t * t * t * p3[1];
        let pr = if t < 0.5 {
            p_start + (p_mid - p_start) * (t * 2.0)
        } else {
            p_mid + (p_end - p_mid) * ((t - 0.5) * 2.0)
        };
        pts.push([x.clamp(1.0, 1279.0), y.clamp(1.0, 719.0), pr.clamp(0.05, 1.0)]);
    }
    soft_stroke(layer_id, pts, rgba, size, hardness, opacity, true)
}

fn path_call(
    layer_id: &str,
    d: &str,
    color: Option<&str>,
    opacity: f64,
    stroke: Option<(&str, f64)>,
) -> Value {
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
    json!({
        "tool": "draw_shape",
        "arguments": { "layer_id": layer_id, "data": data }
    })
}

fn ellipse_call(
    layer_id: &str,
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    color: &str,
    opacity: f64,
) -> Value {
    json!({
        "tool": "draw_shape",
        "arguments": {
            "layer_id": layer_id,
            "data": {
                "geometry": { "kind": "ellipse", "bbox": [cx - rx, cy - ry, rx * 2.0, ry * 2.0] },
                "color": color,
                "opacity": opacity
            }
        }
    })
}

fn rect_call(
    layer_id: &str,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    color: &str,
    opacity: f64,
    stroke: Option<(&str, f64)>,
) -> Value {
    let mut data = json!({
        "geometry": { "kind": "rect", "bbox": [x, y, w, h] },
        "color": color,
        "opacity": opacity
    });
    if let Some((sc, sw)) = stroke {
        data["stroke_color"] = json!(sc);
        data["stroke_width"] = json!(sw);
    }
    json!({
        "tool": "draw_shape",
        "arguments": { "layer_id": layer_id, "data": data }
    })
}

#[inline]
fn rail_top_y(x: f64) -> f64 {
    488.0 + (x / 1280.0) * 194.0
}

fn main() {
    let preview_only = std::env::var("YANSHI_PREVIEW_ONLY").ok().as_deref() == Some("1");
    let out_dir = PathBuf::from(
        "/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output",
    );
    std::fs::create_dir_all(&out_dir).ok();

    let mut ws = Workspace::in_memory(DocumentSettings::default())
        .with_assets_dir(Some(PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets"
        ))));
    let doc_id = "twilight_seaside_station";
    ws.create_document(NewDocument::new(doc_id, 1280, 720), "agent:yanshi", "s_cinematic")
        .expect("create_document");

    let reg = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut ws, doc_id, "agent:yanshi", "s_cinematic");
    let mut rng = Rng::new(20261228);
    let mut calls: Vec<Value> = Vec::new();

    // ========================================================================
    // 1. 暮色晚霞天空与低空夕阳大光晕（bg_sky，零接缝整幅渲染）
    // ========================================================================
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "bg_sky", "name": "暮色天空" }),
    );
    let sky_bands: &[([u8; 4], [u8; 4], f64, f64)] = &[
        ([22, 37, 80, 255], [50, 72, 122, 255], 0.0, 148.0),
        ([50, 72, 122, 255], [116, 102, 142, 255], 142.0, 125.0),
        ([116, 102, 142, 255], [216, 138, 118, 255], 262.0, 92.0),
        ([216, 138, 118, 255], [255, 224, 152, 255], 348.0, 62.0),
    ];
    for &(from, to, y, h) in sky_bands {
        must_call(
            &reg,
            &mut ctx,
            "gradient_fill",
            json!({
                "layer_id": "bg_sky",
                "kind": "linear",
                "angle": 90.0,
                "from": { "r": from[0], "g": from[1], "b": from[2], "a": from[3] },
                "to": { "r": to[0], "g": to[1], "b": to[2], "a": to[3] },
                "region": { "x": 0.0, "y": y, "w": 1280.0, "h": h }
            }),
        );
    }
    // 整幅夕阳暖金径向光晕（覆盖 y=0..405，绝无顶部硬接缝！）
    must_call(
        &reg,
        &mut ctx,
        "gradient_fill",
        json!({
            "layer_id": "bg_sky",
            "kind": "radial",
            "center": { "x": 1135.0, "y": 374.0 },
            "radius": 440.0,
            "from": { "r": 255, "g": 244, "b": 198, "a": 225 },
            "to": { "r": 255, "g": 166, "b": 108, "a": 0 },
            "region": { "x": 0.0, "y": 0.0, "w": 1280.0, "h": 405.0 }
        }),
    );

    // 独立柔和高空卷云层（bg_cirrus）：有机纺锤云带 + 高斯模糊，彻底告别串珠感！
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "bg_cirrus", "name": "高空柔云" }),
    );
    calls.push(path_call(
        "bg_cirrus",
        "M 18 76 C 110 62 240 58 370 72 C 420 77 458 74 492 78 C 430 88 310 88 188 86 C 110 85 52 82 18 76 Z",
        Some("#7F6E90"),
        0.44,
        None,
    ));
    calls.push(path_call(
        "bg_cirrus",
        "M 46 80 C 145 72 268 72 396 78 C 430 80 462 78 480 80 C 425 86 300 88 176 86 Z",
        Some("#E49F86"),
        0.38,
        None,
    ));
    calls.push(path_call(
        "bg_cirrus",
        "M 340 42 C 460 28 620 28 768 44 C 818 50 852 46 882 52 C 790 60 620 58 470 54 C 405 52 365 48 340 42 Z",
        Some("#76688C"),
        0.38,
        None,
    ));
    calls.push(path_call(
        "bg_cirrus",
        "M 390 47 C 510 40 650 42 790 50 C 720 56 580 56 450 52 Z",
        Some("#E6A68C"),
        0.32,
        None,
    ));
    calls.push(path_call(
        "bg_cirrus",
        "M 620 104 C 700 94 790 92 880 106 C 830 116 740 116 660 112 Z",
        Some("#9A7A90"),
        0.36,
        None,
    ));
    flush_batch(&reg, &mut ctx, &mut calls);
    must_call(
        &reg,
        &mut ctx,
        "add_filter",
        json!({ "layer_id": "bg_cirrus", "filter_name": "gaussian_blur", "params": { "sigma": 4.2 } }),
    );

    // ========================================================================
    // 2. 新海诚雕塑感积雨云（bg_clouds）— 锐利有机菜花外廓 + 内部多层体积台阶明暗 + 柔和喷枪融合
    //    （彻底告别球形泡泡团！）
    // ========================================================================
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "bg_clouds", "name": "暮色雕塑积雨云" }),
    );
    // (2a) 右侧雄伟积雨云塔外廓（实心暮紫底影，紧贴天际线）
    calls.push(path_call(
        "bg_clouds",
        "M 716 398 \
         C 724 366 748 344 778 338 \
         C 776 312 798 292 826 290 \
         C 824 256 850 232 884 232 \
         C 886 196 912 172 946 172 \
         C 944 134 968 106 1002 104 \
         C 1012 74 1042 58 1072 68 \
         C 1102 62 1134 80 1142 110 \
         C 1174 114 1196 142 1192 174 \
         C 1222 184 1242 214 1236 248 \
         C 1262 260 1278 290 1272 324 \
         C 1280 348 1280 374 1280 398 Z",
        Some("#625478"),
        0.99,
        None,
    ));
    // 右侧云塔：暖藕粉中调翻涌体积层（覆盖中右 75%）
    calls.push(path_call(
        "bg_clouds",
        "M 786 398 \
         C 796 368 820 350 848 346 \
         C 852 316 878 296 908 298 \
         C 908 264 934 242 966 244 \
         C 964 206 988 180 1020 180 \
         C 1018 142 1042 116 1074 116 \
         C 1086 84 1116 74 1140 94 \
         C 1170 102 1194 134 1190 172 \
         C 1222 184 1242 214 1236 248 \
         C 1264 262 1278 292 1272 326 \
         C 1280 352 1280 376 1280 398 Z",
        Some("#B97E7E"),
        0.95,
        None,
    ));
    // 右侧云塔：夕阳鲑鱼杏橘受光面（台阶状隆起）
    calls.push(path_call(
        "bg_clouds",
        "M 886 398 \
         C 896 366 922 346 954 344 \
         C 960 310 988 288 1020 292 \
         C 1018 256 1044 232 1076 234 \
         C 1070 194 1094 166 1126 168 \
         C 1118 130 1134 102 1152 108 \
         C 1178 120 1196 148 1190 174 \
         C 1222 186 1242 216 1236 250 \
         C 1264 264 1278 294 1272 328 \
         C 1280 352 1280 376 1280 398 Z",
        Some("#E6A484"),
        0.95,
        None,
    ));
    // 右侧云塔：内部二次受光云脊（制造复杂菜花立体纵深！）
    calls.push(path_call(
        "bg_clouds",
        "M 956 266 C 958 238 982 220 1010 226 C 1018 198 1046 186 1072 200 C 1096 208 1106 234 1092 258 C 1114 274 1112 304 1088 318 C 1054 328 1004 316 978 294 C 962 284 956 276 956 266 Z",
        Some("#F5C392"),
        0.88,
        None,
    ));
    calls.push(path_call(
        "bg_clouds",
        "M 998 158 C 1004 126 1030 106 1060 112 C 1076 86 1112 78 1136 100 C 1158 114 1164 146 1146 168 C 1120 184 1076 182 1046 174 C 1020 170 1004 166 998 158 Z",
        Some("#F8CE9A"),
        0.90,
        None,
    ));
    // 右侧云塔：炽热奶白金受光沸腾亮脊（向阳最外缘 + 顶部卷边）
    calls.push(path_call(
        "bg_clouds",
        "M 1038 72 C 1068 62 1108 70 1130 96 C 1164 104 1188 134 1188 172 C 1220 184 1240 214 1234 248 C 1262 262 1276 292 1270 326 L 1248 332 C 1248 298 1234 270 1208 258 C 1212 226 1196 198 1166 186 C 1168 154 1148 128 1118 118 C 1096 94 1066 86 1038 92 Z",
        Some("#FFE9B8"),
        0.96,
        None,
    ));
    calls.push(path_call(
        "bg_clouds",
        "M 1066 70 C 1094 68 1122 82 1136 106 C 1166 116 1188 142 1188 174 C 1218 186 1236 214 1232 246 L 1220 248 C 1220 220 1204 196 1178 184 C 1178 154 1158 130 1130 118 C 1114 94 1092 80 1066 78 Z",
        Some("#FFF8DC"),
        0.95,
        None,
    ));

    // (2b) 左侧次峰积雨云（同样采用雕塑廓线 + 多层台阶受光）
    calls.push(path_call(
        "bg_clouds",
        "M 18 334 \
         C 22 298 48 274 82 272 \
         C 84 242 108 220 138 220 \
         C 146 184 176 160 212 162 \
         C 238 144 274 152 292 178 \
         C 322 184 344 210 342 242 \
         C 368 252 384 278 378 308 \
         C 366 326 328 334 276 336 \
         C 188 340 94 340 18 334 Z",
        Some("#67597E"),
        0.96,
        None,
    ));
    calls.push(path_call(
        "bg_clouds",
        "M 96 334 \
         C 108 302 132 280 162 278 \
         C 168 244 194 222 224 224 \
         C 232 188 260 168 290 178 \
         C 320 186 342 212 340 242 \
         C 366 252 382 278 376 308 \
         C 362 326 322 334 268 336 Z",
        Some("#C68982"),
        0.94,
        None,
    ));
    calls.push(path_call(
        "bg_clouds",
        "M 206 164 C 236 150 272 158 290 182 C 320 188 342 214 340 244 C 366 254 380 280 374 308 L 348 312 C 350 286 338 264 314 254 C 316 226 298 202 270 194 C 254 174 230 168 206 174 Z",
        Some("#F7CA96"),
        0.95,
        None,
    ));
    calls.push(path_call(
        "bg_clouds",
        "M 234 160 C 258 156 280 168 292 188 C 318 196 338 218 338 244 C 362 254 374 278 370 304 L 358 306 C 360 282 348 262 326 252 C 326 226 308 204 282 194 C 270 176 252 166 234 166 Z",
        Some("#FFF4D2"),
        0.95,
        None,
    ));

    // (2c) 中上空浮云团
    calls.push(path_call(
        "bg_clouds",
        "M 416 144 C 418 124 436 112 456 114 C 464 94 490 86 512 96 C 534 94 554 110 554 132 C 570 138 574 154 562 162 C 520 168 456 166 420 156 Z",
        Some("#866B86"),
        0.92,
        None,
    ));
    calls.push(path_call(
        "bg_clouds",
        "M 476 96 C 498 88 524 96 538 112 C 556 116 568 134 562 154 C 540 162 504 162 478 154 C 492 138 490 114 476 96 Z",
        Some("#F4C494"),
        0.92,
        None,
    ));
    calls.push(path_call(
        "bg_clouds",
        "M 498 92 C 518 92 536 104 544 120 C 560 124 568 140 562 154 L 552 154 C 554 140 546 128 532 122 C 524 108 512 100 498 98 Z",
        Some("#FFF3CE"),
        0.92,
        None,
    ));
    flush_batch(&reg, &mut ctx, &mut calls);

    // 选区锁定云体，用超大柔边喷枪做无缝体积融色，彻底消除平面剪纸边！
    set_alpha_lock(&reg, &mut ctx, "bg_clouds", true);
    calls.push(locked_dab("bg_clouds", 845.0, 325.0, 80.0, 28.0, 240.0, [78, 66, 108, 255], 0.02, 0.22));
    calls.push(locked_dab("bg_clouds", 955.0, 235.0, 60.0, 42.0, 200.0, [132, 92, 114, 255], 0.02, 0.16));
    calls.push(locked_dab("bg_clouds", 1045.0, 345.0, 110.0, 22.0, 230.0, [252, 194, 134, 255], 0.02, 0.20));
    calls.push(locked_dab("bg_clouds", 1125.0, 200.0, 50.0, 68.0, 195.0, [255, 228, 166, 255], 0.02, 0.18));
    calls.push(locked_dab("bg_clouds", 1165.0, 368.0, 105.0, 16.0, 185.0, [255, 238, 186, 255], 0.02, 0.22));
    // 左侧云柔色融合
    calls.push(locked_dab("bg_clouds", 118.0, 294.0, 65.0, 24.0, 175.0, [86, 72, 112, 255], 0.02, 0.20));
    calls.push(locked_dab("bg_clouds", 252.0, 260.0, 58.0, 32.0, 165.0, [238, 174, 132, 255], 0.02, 0.18));
    calls.push(locked_dab("bg_clouds", 316.0, 248.0, 34.0, 42.0, 125.0, [255, 232, 176, 255], 0.02, 0.18));
    // 云底融进天际暖雾
    calls.push(locked_dab("bg_clouds", 980.0, 396.0, 240.0, 6.0, 120.0, [242, 184, 138, 255], 0.02, 0.20));
    flush_batch(&reg, &mut ctx, &mut calls);
    set_alpha_lock(&reg, &mut ctx, "bg_clouds", false);
    must_call(
        &reg,
        &mut ctx,
        "add_filter",
        json!({ "layer_id": "bg_clouds", "filter_name": "gaussian_blur", "params": { "sigma": 0.9 } }),
    );

    // ========================================================================
    // 3. 层叠海滨远山与密实林冠剪影（bg_hills）
    // ========================================================================
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "bg_hills", "name": "层叠海滨远山" }),
    );
    calls.push(path_call(
        "bg_hills",
        "M 1015 398 C 1075 384 1140 374 1210 372 C 1245 370 1268 368 1280 366 L 1280 400 L 1015 400 Z",
        Some("#746885"),
        0.86,
        None,
    ));
    calls.push(path_call(
        "bg_hills",
        "M 0 398 L 0 286 C 58 272 118 264 184 282 C 248 298 308 326 376 352 C 425 370 468 386 508 398 Z",
        Some("#434E6D"),
        0.96,
        None,
    ));
    calls.push(path_call(
        "bg_hills",
        "M 0 398 L 0 314 C 44 306 96 312 152 326 C 206 340 264 358 326 378 C 362 388 394 394 422 398 Z",
        Some("#283C46"),
        1.0,
        None,
    ));
    for i in 0..42 {
        let t = i as f64 / 41.0;
        let x = t * 405.0;
        let ridge_y = 312.0 + t * t * 84.0 + (t * 9.0).sin() * 5.0;
        let r = rng.range(7.0, 15.0);
        calls.push(soft_dab(
            "bg_hills", x, ridge_y, 3.0, 1.5, r, [34, 54, 62, 255], 0.52, 0.90,
        ));
    }
    flush_batch(&reg, &mut ctx, &mut calls);
    set_alpha_lock(&reg, &mut ctx, "bg_hills", true);
    calls.push(locked_dab("bg_hills", 310.0, 368.0, 90.0, 14.0, 150.0, [218, 166, 128, 255], 0.02, 0.13));
    calls.push(locked_dab("bg_hills", 1160.0, 384.0, 80.0, 8.0, 110.0, [238, 186, 142, 255], 0.02, 0.16));
    flush_batch(&reg, &mut ctx, &mut calls);
    set_alpha_lock(&reg, &mut ctx, "bg_hills", false);

    // ========================================================================
    // 4. 暮色大海、夕阳碎金光路与柔美海岸浪花（bg_ocean）
    // ========================================================================
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "bg_ocean", "name": "暮色波光海面" }),
    );
    must_call(
        &reg,
        &mut ctx,
        "gradient_fill",
        json!({
            "layer_id": "bg_ocean",
            "kind": "linear",
            "angle": 90.0,
            "from": { "r": 146, "g": 122, "b": 146, "a": 255 },
            "to": { "r": 64, "g": 74, "b": 110, "a": 255 },
            "region": { "x": 0.0, "y": 396.0, "w": 1280.0, "h": 130.0 }
        }),
    );
    must_call(
        &reg,
        &mut ctx,
        "gradient_fill",
        json!({
            "layer_id": "bg_ocean",
            "kind": "linear",
            "angle": 90.0,
            "from": { "r": 64, "g": 74, "b": 110, "a": 255 },
            "to": { "r": 28, "g": 41, "b": 72, "a": 255 },
            "region": { "x": 0.0, "y": 524.0, "w": 1280.0, "h": 196.0 }
        }),
    );
    calls.push(soft_dab("bg_ocean", 1120.0, 412.0, 140.0, 12.0, 175.0, [255, 206, 138, 255], 0.03, 0.64));
    calls.push(soft_dab("bg_ocean", 1075.0, 488.0, 150.0, 26.0, 230.0, [238, 162, 118, 255], 0.03, 0.44));
    calls.push(soft_dab("bg_ocean", 1020.0, 595.0, 175.0, 32.0, 260.0, [212, 142, 116, 255], 0.03, 0.28));
    calls.push(soft_dab("bg_ocean", 240.0, 610.0, 180.0, 40.0, 260.0, [20, 32, 62, 255], 0.04, 0.40));

    // 全海面透视波纹
    for i in 0..175 {
        let t = (i as f64 / 174.0).powf(1.38);
        let y = 402.0 + t * 310.0;
        let x = rng.range(10.0, 1270.0);
        let half_w = rng.range(10.0, 46.0) * (0.28 + t * 1.15);
        let h = (1.1 + t * 3.0).min(4.2);
        let is_dark = i % 2 == 0;
        let rgba = if is_dark {
            [32, 43, 74, 255]
        } else {
            [132, 132, 164, 255]
        };
        calls.push(soft_stroke(
            "bg_ocean",
            vec![
                [(x - half_w).clamp(2.0, 1278.0), y, 0.30],
                [x.clamp(2.0, 1278.0), y + rng.range(-0.6, 0.6), 1.0],
                [(x + half_w).clamp(2.0, 1278.0), y, 0.30],
            ],
            rgba,
            h,
            0.22,
            if is_dark { 0.34 } else { 0.26 },
            true,
        ));
    }

    // 夕阳碎金光路（真实透视漏斗）
    for i in 0..205 {
        let t = (i as f64 / 204.0).powf(1.42);
        let y = 401.0 + t * 308.0;
        let center_x = 1128.0 - t * 120.0;
        let spread = 24.0 + t * 230.0;
        let g = (rng.f() + rng.f() + rng.f()) / 3.0 - 0.5;
        let x = center_x + g * 2.0 * spread;
        let dist_norm = ((x - center_x).abs() / spread).min(1.0);
        let half_w = rng.range(5.0, 26.0) * (0.35 + t * 1.15) * (1.15 - dist_norm * 0.55);
        let thickness = (1.3 + t * 3.2) * (1.0 - dist_norm * 0.35);
        let rgba = if dist_norm < 0.28 {
            [255, 250, 218, 255]
        } else if dist_norm < 0.62 {
            [255, 212, 134, 255]
        } else {
            [236, 158, 108, 255]
        };
        calls.push(soft_stroke(
            "bg_ocean",
            vec![
                [(x - half_w).clamp(2.0, 1278.0), y, 0.25],
                [x.clamp(2.0, 1278.0), y, 1.0],
                [(x + half_w).clamp(2.0, 1278.0), y, 0.25],
            ],
            rgba,
            thickness,
            0.35,
            (0.92 - dist_norm * 0.42).clamp(0.28, 0.92),
            true,
        ));
    }

    // 柔和丝滑的斜向海岸浪花带（使用闭合有机路径，绝无串珠点！）
    calls.push(path_call(
        "bg_ocean",
        "M 790 572 C 920 584 1070 608 1275 648 L 1275 656 C 1070 616 920 590 790 576 Z",
        Some("#D6DFEE"),
        0.34,
        None,
    ));
    calls.push(path_call(
        "bg_ocean",
        "M 710 622 C 875 640 1035 674 1230 718 L 1185 718 C 1015 680 865 646 710 628 Z",
        Some("#E0E6F2"),
        0.40,
        None,
    ));
    flush_batch(&reg, &mut ctx, &mut calls);

    // ========================================================================
    // 5. 跨海锈红铁路高架桥、桥墩倒影与精致接触网（mid_bridge）
    // ========================================================================
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "mid_bridge", "name": "跨海高架桥与接触网" }),
    );
    let piers = [92.0, 232.0, 372.0, 512.0, 652.0, 792.0, 932.0, 1072.0, 1212.0];
    for &px in &piers {
        for r in 0..8 {
            let ry = 406.0 + r as f64 * 9.5;
            let wobble = ((px * 0.13 + r as f64 * 1.9).sin()) * 3.5;
            calls.push(soft_stroke(
                "mid_bridge",
                vec![
                    [px - 15.0 + wobble, ry, 0.5],
                    [px + wobble, ry, 1.0],
                    [px + 15.0 + wobble, ry, 0.5],
                ],
                [30, 35, 58, 255],
                6.5,
                0.15,
                0.42 - r as f64 * 0.04,
                true,
            ));
        }
    }
    for &px in &piers {
        calls.push(rect_call("mid_bridge", px - 18.0, 396.0, 36.0, 8.0, "#3A3B50", 1.0, None));
        calls.push(rect_call("mid_bridge", px - 12.0, 404.0, 24.0, 56.0, "#494B62", 1.0, None));
        calls.push(rect_call("mid_bridge", px - 12.0, 404.0, 10.0, 56.0, "#2D3145", 0.92, None));
        calls.push(rect_call("mid_bridge", px + 8.5, 404.0, 3.5, 56.0, "#D49E7A", 0.82, None));
        calls.push(rect_call("mid_bridge", px - 13.0, 454.0, 26.0, 7.0, "#232A40", 0.90, None));
    }
    calls.push(rect_call("mid_bridge", 0.0, 381.0, 1280.0, 3.5, "#D9A07C", 0.94, None));
    calls.push(rect_call("mid_bridge", 0.0, 384.0, 1280.0, 11.0, "#6E403C", 1.0, None));
    calls.push(rect_call("mid_bridge", 0.0, 394.5, 1280.0, 5.5, "#282334", 0.96, None));
    calls.push(rect_call("mid_bridge", 0.0, 374.5, 1280.0, 1.5, "#5A4448", 0.85, None));
    for x in (8..1280).step_by(22) {
        calls.push(rect_call("mid_bridge", x as f64, 375.0, 1.4, 7.0, "#463944", 0.82, None));
    }
    let poles = [140.0, 388.0, 636.0, 884.0, 1132.0];
    for &px in &poles {
        calls.push(rect_call("mid_bridge", px - 2.0, 314.0, 4.0, 68.0, "#36384B", 0.96, None));
        calls.push(rect_call("mid_bridge", px + 1.0, 314.0, 1.2, 68.0, "#C99678", 0.65, None));
        calls.push(rect_call("mid_bridge", px - 15.0, 326.0, 30.0, 2.2, "#3A3C50", 0.94, None));
        calls.push(rect_call("mid_bridge", px - 10.0, 336.0, 20.0, 1.6, "#3A3C50", 0.88, None));
    }
    for w in 0..(poles.len() + 1) {
        let x0 = if w == 0 { 0.0 } else { poles[w - 1] };
        let x1 = if w == poles.len() { 1280.0 } else { poles[w] };
        let xm = (x0 + x1) * 0.5;
        calls.push(bezier_stroke(
            "mid_bridge",
            [x0, 326.0],
            [x0 + (xm - x0) * 0.5, 333.0],
            [x1 - (x1 - xm) * 0.5, 333.0],
            [x1, 326.0],
            12, 0.8, 0.8, 0.8, [54, 52, 70, 220], 1.2, 0.80, 0.78,
        ));
        calls.push(soft_stroke(
            "mid_bridge",
            vec![[x0, 336.5, 0.8], [x1, 336.5, 0.8]],
            [62, 58, 76, 210], 1.0, 0.80, 0.72, false,
        ));
    }
    flush_batch(&reg, &mut ctx, &mut calls);

    // ========================================================================
    // 6. 两节日式复古海岸发光电车与海面暖光倒影（mid_train）
    // ========================================================================
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "mid_train", "name": "海岸发光电车" }),
    );
    let train_x = 688.0;
    let train_y = 344.0;
    let car_w = 148.0;

    for car in 0..2 {
        let cx = train_x + car as f64 * (car_w + 6.0);
        for w in 0..6 {
            let wx = cx + 14.0 + w as f64 * 22.0;
            for r in 0..5 {
                let ry = 414.0 + r as f64 * 11.5;
                let wob = ((wx * 0.1 + r as f64 * 2.1).sin()) * 4.5;
                calls.push(soft_stroke(
                    "mid_train",
                    vec![
                        [wx - 8.0 + wob, ry, 0.3],
                        [wx + wob, ry, 1.0],
                        [wx + 8.0 + wob, ry, 0.3],
                    ],
                    [255, 214, 134, 255],
                    3.2 + r as f64 * 0.5,
                    0.18,
                    0.46 - r as f64 * 0.075,
                    true,
                ));
            }
        }
    }

    calls.push(rect_call("mid_train", train_x + car_w - 1.0, train_y + 5.0, 8.0, 29.0, "#1E222E", 1.0, None));
    for car in 0..2 {
        let cx = train_x + car as f64 * (car_w + 6.0);
        calls.push(rect_call("mid_train", cx + 3.0, train_y - 2.5, car_w - 6.0, 4.5, "#606474", 1.0, None));
        calls.push(rect_call("mid_train", cx + 5.0, train_y - 3.0, car_w - 10.0, 1.5, "#F2C692", 0.85, None));
        calls.push(rect_call("mid_train", cx + 34.0, train_y - 6.5, 26.0, 4.5, "#4E5262", 1.0, None));
        calls.push(rect_call("mid_train", cx + 88.0, train_y - 6.5, 26.0, 4.5, "#4E5262", 1.0, None));
        if car == 0 {
            calls.push(path_call(
                "mid_train",
                &format!(
                    "M {} {} L {} {} L {} {} L {} {}",
                    cx + 20.0, train_y - 3.0,
                    cx + 12.0, train_y - 10.0,
                    cx + 22.0, train_y - 16.0,
                    cx + 32.0, train_y - 10.0
                ),
                None, 0.95, Some(("#383B4C", 1.6)),
            ));
            calls.push(rect_call("mid_train", cx + 10.0, train_y - 17.0, 24.0, 1.8, "#383B4C", 0.95, None));
        }
        calls.push(rect_call("mid_train", cx, train_y + 1.0, car_w, 21.0, "#E4DBC4", 1.0, Some(("#3A3B48", 1.0))));
        calls.push(rect_call("mid_train", cx, train_y + 21.0, car_w, 13.0, "#2C4B42", 1.0, Some(("#223430", 1.0))));
        calls.push(rect_call("mid_train", cx + 1.0, train_y + 20.0, car_w - 2.0, 2.0, "#D6A868", 0.95, None));
        calls.push(rect_call("mid_train", cx + 8.0, train_y + 34.0, car_w - 16.0, 4.5, "#1E202C", 1.0, None));

        for w in 0..6 {
            let wx = cx + 8.0 + w as f64 * 22.4;
            calls.push(soft_dab("mid_train", wx + 8.0, train_y + 11.5, 4.0, 1.5, 24.0, [255, 210, 128, 255], 0.08, 0.36));
            calls.push(rect_call("mid_train", wx, train_y + 5.5, 16.5, 12.0, "#46424A", 1.0, None));
            calls.push(rect_call("mid_train", wx + 1.2, train_y + 6.7, 14.1, 9.6, "#FFF2BE", 0.98, None));
            calls.push(rect_call("mid_train", wx + 1.2, train_y + 11.8, 14.1, 4.5, "#FFD280", 0.55, None));
        }
    }
    let head_x = train_x + car_w * 2.0 + 6.0;
    calls.push(soft_dab("mid_train", head_x + 4.0, train_y + 24.0, 2.0, 1.0, 16.0, [255, 248, 206, 255], 0.12, 0.82));
    calls.push(path_call(
        "mid_train",
        &format!(
            "M {} {} L {} {} L {} {} Z",
            head_x, train_y + 22.0,
            head_x + 92.0, train_y + 8.0,
            head_x + 92.0, train_y + 40.0
        ),
        Some("#FFE8A6"), 0.18, None,
    ));
    flush_batch(&reg, &mut ctx, &mut calls);

    // ========================================================================
    // 7. 3/4 背影水手服少女 — 柔顺 S 形垂坠波浪长发 + 精准扶栏杆姿态
    // ========================================================================
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "girl_body", "name": "水手服少女身体" }),
    );
    // 百褶水手裙
    calls.push(path_call(
        "girl_body",
        "M 442 528 C 408 584 366 656 322 720 L 586 720 C 578 654 564 584 548 532 Z",
        Some("#1D253A"), 1.0, Some(("#101524", 1.6)),
    ));
    let pleat_lines: &[([f64; 2], [f64; 2], [f64; 2], [f64; 2], [u8; 4], f64)] = &[
        ([454.0, 536.0], [428.0, 594.0], [396.0, 662.0], [364.0, 720.0], [14, 19, 34, 240], 9.0),
        ([476.0, 536.0], [456.0, 596.0], [434.0, 662.0], [412.0, 720.0], [46, 56, 86, 210], 7.0),
        ([494.0, 536.0], [482.0, 598.0], [468.0, 664.0], [454.0, 720.0], [14, 19, 34, 240], 10.0),
        ([516.0, 538.0], [512.0, 600.0], [508.0, 666.0], [502.0, 720.0], [50, 60, 92, 200], 8.0),
        ([534.0, 538.0], [538.0, 600.0], [544.0, 664.0], [548.0, 720.0], [14, 19, 34, 240], 9.0),
    ];
    for &(p0, p1, p2, p3, col, sz) in pleat_lines {
        calls.push(bezier_stroke("girl_body", p0, p1, p2, p3, 12, 0.55, 0.90, 1.0, col, sz, 0.25, 0.72));
    }

    // 上身水手服（自然微倾，右肘准确伸向 rail_top_y(635) ≈ 584！）
    calls.push(path_call(
        "girl_body",
        "M 474 352 C 454 388 438 456 436 534 C 474 544 516 544 552 536 C 562 478 574 422 574 366 C 556 346 508 338 474 352 Z",
        Some("#202940"), 1.0, Some(("#121828", 1.8)),
    ));
    // 右臂自然屈肘前伸搭上栏杆顶面（y=568..590 精准吻合栏杆！）
    calls.push(path_call(
        "girl_body",
        "M 556 368 C 590 398 618 458 638 522 C 646 552 646 574 624 584 C 600 592 568 572 548 538 C 554 488 560 436 546 392 Z",
        Some("#222C46"), 1.0, Some(("#121828", 1.8)),
    ));
    calls.push(bezier_stroke(
        "girl_body",
        [588.0, 566.0], [608.0, 564.0], [624.0, 556.0], [636.0, 542.0],
        8, 0.85, 0.95, 0.85, [238, 240, 248, 255], 2.4, 0.78, 0.96,
    ));
    calls.push(bezier_stroke(
        "girl_body",
        [584.0, 558.0], [604.0, 556.0], [620.0, 548.0], [632.0, 534.0],
        8, 0.85, 0.95, 0.85, [238, 240, 248, 255], 1.8, 0.78, 0.92,
    ));

    // 水手领
    calls.push(path_call(
        "girl_body",
        "M 468 354 C 498 340 546 344 574 366 C 584 398 584 426 574 446 C 534 452 486 446 446 436 C 450 404 456 376 468 354 Z",
        Some("#222C46"), 1.0, Some(("#121828", 1.6)),
    ));
    calls.push(path_call(
        "girl_body",
        "M 454 428 C 492 438 536 442 568 437 C 576 418 576 394 568 370",
        None, 0.96, Some(("#EEF2FA", 3.0)),
    ));
    calls.push(path_call(
        "girl_body",
        "M 460 420 C 494 429 534 433 561 428 C 568 412 568 392 561 373",
        None, 0.92, Some(("#E4EAF6", 1.7)),
    ));
    flush_batch(&reg, &mut ctx, &mut calls);

    set_alpha_lock(&reg, &mut ctx, "girl_body", true);
    calls.push(locked_dab("girl_body", 464.0, 480.0, 14.0, 42.0, 88.0, [14, 19, 36, 255], 0.02, 0.22));
    calls.push(locked_dab("girl_body", 502.0, 430.0, 20.0, 26.0, 76.0, [56, 68, 102, 255], 0.02, 0.18));
    calls.push(locked_dab("girl_body", 582.0, 476.0, 24.0, 52.0, 74.0, [118, 84, 86, 255], 0.02, 0.12));
    calls.push(locked_dab("girl_body", 552.0, 628.0, 12.0, 65.0, 64.0, [112, 82, 84, 255], 0.02, 0.10));
    calls.push(locked_bezier(
        "girl_body",
        [566.0, 366.0], [596.0, 404.0], [622.0, 464.0], [640.0, 534.0],
        16, 0.35, 0.95, 0.45, [255, 212, 142, 255], 4.6, 0.25, 0.88,
    ));
    calls.push(locked_bezier(
        "girl_body",
        [548.0, 540.0], [562.0, 594.0], [574.0, 656.0], [584.0, 718.0],
        14, 0.30, 0.85, 0.40, [255, 208, 138, 255], 4.0, 0.25, 0.78,
    ));
    flush_batch(&reg, &mut ctx, &mut calls);
    set_alpha_lock(&reg, &mut ctx, "girl_body", false);

    // (b) 少女 3/4 侧面头颈（girl_head）
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "girl_head", "name": "少女侧颜头颈" }),
    );
    calls.push(path_call(
        "girl_head",
        "M 526 302 L 564 306 L 558 356 L 518 352 Z",
        Some("#E8B9A4"), 1.0, Some(("#7A4E48", 1.2)),
    ));
    calls.push(path_call(
        "girl_head",
        "M 522 206 C 558 200 588 222 592 256 C 594 276 588 294 578 308 C 568 318 552 320 534 312 C 516 302 506 274 508 244 C 510 222 514 210 522 206 Z",
        Some("#F7D4C0"), 1.0, Some(("#7C5048", 1.2)),
    ));
    set_alpha_lock(&reg, &mut ctx, "girl_head", true);
    calls.push(locked_dab("girl_head", 580.0, 272.0, 6.0, 12.0, 32.0, [255, 214, 168, 255], 0.03, 0.22));
    calls.push(locked_dab("girl_head", 538.0, 326.0, 14.0, 8.0, 34.0, [168, 114, 108, 255], 0.03, 0.24));
    flush_batch(&reg, &mut ctx, &mut calls);
    set_alpha_lock(&reg, &mut ctx, "girl_head", false);
    calls.push(ellipse_call("girl_head", 550.0, 266.0, 6.2, 10.5, "#F0C4AE", 1.0));
    calls.push(soft_stroke("girl_head", vec![[549.0, 260.0, 0.7], [551.0, 270.0, 0.5]], [176, 118, 104, 215], 1.3, 0.65, 0.72, true));
    // 颅顶与后脑勺暖栗棕发冠
    calls.push(path_call(
        "girl_head",
        "M 584 224 C 574 190 544 176 510 184 C 482 192 468 220 468 258 C 468 292 482 324 510 342 C 530 332 542 306 544 274 C 546 254 552 242 564 238 C 574 234 582 242 586 258 C 590 244 590 234 584 224 Z",
        Some("#2C2126"), 1.0, Some(("#1A1318", 1.3)),
    ));
    calls.push(path_call(
        "girl_head",
        "M 574 232 C 580 254 580 280 572 308 C 582 288 590 262 586 236 Z",
        Some("#30242A"), 0.96, None,
    ));
    calls.push(bezier_stroke(
        "girl_head",
        [518.0, 184.0], [552.0, 182.0], [578.0, 202.0], [590.0, 238.0],
        14, 0.25, 0.95, 0.30, [255, 214, 148, 255], 3.2, 0.30, 0.88,
    ));
    calls.push(bezier_stroke(
        "girl_head",
        [490.0, 224.0], [514.0, 208.0], [540.0, 208.0], [562.0, 224.0],
        12, 0.20, 0.85, 0.20, [138, 96, 86, 255], 7.5, 0.14, 0.52,
    ));
    flush_batch(&reg, &mut ctx, &mut calls);

    // (c) 柔顺 S 形垂坠海风长发（girl_hair_back）— 彻底告别向左直指尖刺，复刻参考图柔和垂坠大波浪！
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "girl_hair_back", "name": "海风柔顺长发" }),
    );
    // 主体丰盈波浪发幕：从颅顶顺着后背自然垂落，在肩背处受海风吹拂划出优雅柔和的 S 形弧线！
    calls.push(path_call(
        "girl_hair_back",
        "M 532 204 \
         C 482 222 442 260 392 292 \
         C 350 318 308 326 276 320 \
         C 298 342 332 348 368 342 \
         C 332 368 294 386 254 396 \
         C 292 410 338 404 378 386 \
         C 350 422 322 456 298 486 \
         C 344 472 392 442 434 402 \
         C 424 446 416 486 414 522 \
         C 452 486 484 438 508 386 \
         C 526 346 538 282 540 224 Z",
        Some("#2A1F24"), 1.0, Some(("#191217", 1.4)),
    ));
    // 上层随风微扬的柔美 S 弧发浪（圆润过渡，绝非尖刺三角）
    calls.push(path_call(
        "girl_hair_back",
        "M 518 216 C 468 238 422 272 364 282 C 328 288 298 280 272 272 C 296 298 334 308 378 302 C 430 294 476 272 518 244 Z",
        Some("#34262B"), 0.96, None,
    ));
    calls.push(path_call(
        "girl_hair_back",
        "M 522 264 C 474 304 422 342 362 358 C 324 368 290 364 264 358 C 302 382 350 382 398 364 C 448 346 492 316 526 282 Z",
        Some("#37282D"), 0.94, None,
    ));
    flush_batch(&reg, &mut ctx, &mut calls);

    set_alpha_lock(&reg, &mut ctx, "girl_hair_back", true);
    calls.push(locked_dab("girl_hair_back", 492.0, 318.0, 26.0, 38.0, 98.0, [20, 14, 20, 255], 0.02, 0.26));
    calls.push(locked_dab("girl_hair_back", 422.0, 304.0, 62.0, 28.0, 118.0, [94, 62, 58, 255], 0.02, 0.24));
    calls.push(locked_dab("girl_hair_back", 384.0, 374.0, 58.0, 28.0, 112.0, [106, 68, 60, 255], 0.02, 0.22));
    // 柔美夕阳逆光发梢暖橘透光
    calls.push(locked_dab("girl_hair_back", 304.0, 294.0, 42.0, 18.0, 86.0, [198, 124, 82, 255], 0.02, 0.24));
    calls.push(locked_dab("girl_hair_back", 292.0, 376.0, 42.0, 20.0, 88.0, [208, 130, 84, 255], 0.02, 0.22));
    calls.push(locked_dab("girl_hair_back", 322.0, 448.0, 38.0, 20.0, 82.0, [184, 114, 78, 255], 0.02, 0.18));
    // 顺应 S 形垂坠波浪的细腻发丝流线（绝无横冲直撞的直线）
    let hair_strands: &[([f64; 2], [f64; 2], [f64; 2], [f64; 2], [u8; 4], f64)] = &[
        ([516.0, 220.0], [456.0, 254.0], [390.0, 286.0], [302.0, 286.0], [234, 164, 110, 235], 2.0),
        ([518.0, 242.0], [458.0, 286.0], [392.0, 326.0], [292.0, 336.0], [174, 112, 86, 225], 1.9),
        ([518.0, 268.0], [460.0, 322.0], [392.0, 366.0], [288.0, 388.0], [218, 146, 98, 230], 1.9),
        ([512.0, 300.0], [456.0, 362.0], [396.0, 416.0], [326.0, 456.0], [156, 102, 82, 215], 1.8),
        ([500.0, 342.0], [462.0, 404.0], [434.0, 456.0], [416.0, 502.0], [132, 86, 76, 205], 1.6),
    ];
    for &(p0, p1, p2, p3, col, sz) in hair_strands {
        calls.push(locked_bezier("girl_hair_back", p0, p1, p2, p3, 18, 0.22, 0.82, 0.14, col, sz, 0.35, 0.72));
    }
    flush_batch(&reg, &mut ctx, &mut calls);
    set_alpha_lock(&reg, &mut ctx, "girl_hair_back", false);

    // (d) 朱红流苏围巾右飘尾（girl_scarf_right）
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "girl_scarf_right", "name": "朱红围巾右飘尾" }),
    );
    calls.push(path_call(
        "girl_scarf_right",
        "M 498 338 C 522 326 562 328 584 342 C 588 358 576 376 552 380 C 522 384 494 370 492 352 Z",
        Some("#AE2B35"), 1.0, Some(("#62141E", 1.4)),
    ));
    calls.push(path_call(
        "girl_scarf_right",
        "M 564 352 C 614 374 662 396 712 374 C 736 364 756 354 776 362 C 760 384 734 402 696 410 C 646 420 598 398 552 374 Z",
        Some("#BD313A"), 1.0, Some(("#6A1622", 1.3)),
    ));
    flush_batch(&reg, &mut ctx, &mut calls);
    set_alpha_lock(&reg, &mut ctx, "girl_scarf_right", true);
    calls.push(locked_dab("girl_scarf_right", 528.0, 364.0, 24.0, 8.0, 42.0, [104, 20, 32, 255], 0.08, 0.65));
    calls.push(locked_bezier("girl_scarf_right", [568.0, 372.0], [620.0, 404.0], [678.0, 412.0], [748.0, 386.0], 12, 0.45, 0.90, 0.35, [108, 22, 34, 255], 12.0, 0.12, 0.62));
    calls.push(locked_bezier("girl_scarf_right", [566.0, 353.0], [616.0, 374.0], [668.0, 392.0], [768.0, 361.0], 14, 0.35, 0.95, 0.40, [255, 178, 122, 255], 4.2, 0.28, 0.85));
    flush_batch(&reg, &mut ctx, &mut calls);
    set_alpha_lock(&reg, &mut ctx, "girl_scarf_right", false);
    for i in 0..8 {
        let dy = i as f64 * 2.5;
        calls.push(bezier_stroke(
            "girl_scarf_right",
            [770.0 - dy * 0.45, 361.0 + dy], [784.0, 362.0 + dy + 1.5],
            [798.0, 366.0 + dy + 3.0], [812.0, 372.0 + dy + 4.5],
            6, 0.78, 0.55, 0.12, [196, 54, 58, 240], 1.6, 0.65, 0.88,
        ));
    }
    flush_batch(&reg, &mut ctx, &mut calls);

    // (e) 朱红流苏围巾左飘尾（girl_scarf_left）
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "girl_scarf_left", "name": "朱红围巾左飘尾" }),
    );
    calls.push(path_call(
        "girl_scarf_left",
        "M 508 360 C 464 388 418 424 362 440 C 334 448 310 448 288 462 C 308 476 342 476 382 466 C 436 452 480 416 518 384 Z",
        Some("#AD2C36"), 1.0, Some(("#641520", 1.3)),
    ));
    flush_batch(&reg, &mut ctx, &mut calls);
    set_alpha_lock(&reg, &mut ctx, "girl_scarf_left", true);
    calls.push(locked_bezier("girl_scarf_left", [508.0, 382.0], [456.0, 422.0], [402.0, 456.0], [322.0, 470.0], 12, 0.50, 0.90, 0.40, [98, 18, 30, 255], 13.0, 0.12, 0.65));
    calls.push(locked_bezier("girl_scarf_left", [506.0, 362.0], [458.0, 396.0], [404.0, 434.0], [298.0, 460.0], 14, 0.35, 0.90, 0.30, [246, 134, 102, 255], 3.8, 0.28, 0.80));
    flush_batch(&reg, &mut ctx, &mut calls);
    set_alpha_lock(&reg, &mut ctx, "girl_scarf_left", false);
    for i in 0..7 {
        let dy = i as f64 * 2.4;
        calls.push(bezier_stroke(
            "girl_scarf_left",
            [294.0 + dy * 0.4, 460.0 + dy], [280.0, 464.0 + dy + 1.2],
            [268.0, 470.0 + dy + 2.4], [256.0, 476.0 + dy + 3.6],
            6, 0.78, 0.55, 0.12, [182, 46, 56, 240], 1.6, 0.65, 0.88,
        ));
    }
    flush_batch(&reg, &mut ctx, &mut calls);

    // ========================================================================
    // 8. 前景密实四阶海风灌木（fg_railing）与斑驳锈蚀青绿栏杆（fg_rail_metal）
    // ========================================================================
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "fg_railing", "name": "前景海风灌木" }),
    );
    // 密实深影基底（彻底消除缝隙空洞）
    calls.push(path_call(
        "fg_railing",
        "M 0 468 C 36 456 76 474 102 504 C 138 502 174 528 192 564 C 228 574 260 606 272 648 C 294 668 306 694 312 720 L 0 720 Z",
        Some("#152420"), 1.0, None,
    ));
    let bush_centers: &[(f64, f64, f64, f64)] = &[
        (36.0, 520.0, 72.0, 96.0),
        (108.0, 560.0, 82.0, 100.0),
        (188.0, 614.0, 86.0, 92.0),
        (64.0, 660.0, 94.0, 74.0),
        (254.0, 672.0, 70.0, 56.0),
    ];
    for &(cx, cy, rx, ry) in bush_centers {
        for _ in 0..24 {
            let ang = rng.range(0.0, std::f64::consts::TAU);
            let dist = rng.f().sqrt();
            let px = cx + ang.cos() * rx * dist;
            let py = cy + ang.sin() * ry * dist;
            calls.push(soft_dab(
                "fg_railing", px, py, rng.range(3.0, 8.0), rng.range(-3.0, 3.0),
                rng.range(18.0, 34.0), [22, 38, 34, 255], 0.58, 0.94,
            ));
        }
    }
    for &(cx, cy, rx, ry) in bush_centers {
        for _ in 0..24 {
            let ang = rng.range(0.0, std::f64::consts::TAU);
            let dist = rng.f().sqrt() * 0.92;
            let px = cx + ang.cos() * rx * dist + 4.0;
            let py = cy + ang.sin() * ry * dist - 6.0;
            calls.push(soft_dab(
                "fg_railing", px, py, rng.range(2.5, 6.5), rng.range(-2.5, 2.5),
                rng.range(12.0, 22.0), [38, 62, 46, 255], 0.62, 0.90,
            ));
        }
    }
    for &(cx, cy, rx, ry) in bush_centers {
        for _ in 0..16 {
            let ang = rng.range(-1.9, 0.6);
            let dist = rng.range(0.35, 0.95);
            let px = cx + ang.cos() * rx * dist + 6.0;
            let py = cy + ang.sin() * ry * dist - 10.0;
            calls.push(soft_dab(
                "fg_railing", px, py, rng.range(2.0, 5.0), rng.range(-2.0, 2.0),
                rng.range(9.0, 16.0), [78, 102, 56, 255], 0.65, 0.88,
            ));
        }
    }
    for &(cx, cy, rx, ry) in bush_centers {
        for _ in 0..10 {
            let ang = rng.range(-1.7, 0.3);
            let dist = rng.range(0.68, 1.04);
            let px = cx + ang.cos() * rx * dist + 8.0;
            let py = cy + ang.sin() * ry * dist - 12.0;
            calls.push(soft_dab(
                "fg_railing", px, py, rng.range(1.5, 3.5), rng.range(-1.5, 1.5),
                rng.range(5.5, 10.5), [228, 198, 106, 255], 0.68, 0.88,
            ));
        }
    }
    flush_batch(&reg, &mut ctx, &mut calls);

    // 斑驳锈蚀青绿栏杆（fg_rail_metal）
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "fg_rail_metal", "name": "斑驳锈绿铁栏杆" }),
    );
    for i in 0..24 {
        let x = 20.0 + i as f64 * 54.0;
        let ty = rail_top_y(x) + 14.0;
        let w = if i % 6 == 0 { 16.0 } else { 8.5 };
        calls.push(rect_call("fg_rail_metal", x, ty, w, 720.0 - ty, "#2B4845", 1.0, Some(("#152424", 1.1))));
        calls.push(rect_call("fg_rail_metal", x + w - 2.6, ty, 2.6, 720.0 - ty, "#567E72", 0.90, None));
        calls.push(rect_call("fg_rail_metal", x, ty, w, 14.0, "#142424", 0.72, None));
    }
    calls.push(path_call(
        "fg_rail_metal",
        &format!(
            "M 0 {} L 1280 {} L 1280 {} L 0 {} Z",
            rail_top_y(0.0), rail_top_y(1280.0),
            rail_top_y(1280.0) + 12.0, rail_top_y(0.0) + 12.0
        ),
        Some("#5E867B"), 1.0, Some(("#243A38", 1.2)),
    ));
    calls.push(path_call(
        "fg_rail_metal",
        &format!(
            "M 0 {} L 1280 {} L 1280 {} L 0 {} Z",
            rail_top_y(0.0) + 12.0, rail_top_y(1280.0) + 12.0,
            rail_top_y(1280.0) + 27.0, rail_top_y(0.0) + 27.0
        ),
        Some("#2B4946"), 1.0, Some(("#162726", 1.4)),
    ));
    calls.push(path_call(
        "fg_rail_metal",
        &format!(
            "M 0 {} L 1280 {} L 1280 {} L 0 {} Z",
            rail_top_y(0.0) + 162.0, rail_top_y(1280.0) + 162.0,
            rail_top_y(1280.0) + 178.0, rail_top_y(0.0) + 178.0
        ),
        Some("#243E3C"), 1.0, Some(("#142424", 1.2)),
    ));
    flush_batch(&reg, &mut ctx, &mut calls);

    // 选区锁定栏杆，集中于扶手顶面与焊缝处铺陈真实海风剥落锈蚀（告别零散波点！）
    set_alpha_lock(&reg, &mut ctx, "fg_rail_metal", true);
    for i in 0..95 {
        let rx = rng.range(10.0, 1270.0);
        let ry = rail_top_y(rx) + rng.range(1.0, 23.0);
        let rust_col = match i % 3 {
            0 => [124, 68, 44, 255],
            1 => [86, 44, 30, 255],
            _ => [164, 96, 62, 255],
        };
        calls.push(locked_dab(
            "fg_rail_metal", rx, ry, rng.range(8.0, 26.0), rng.range(-1.0, 3.0),
            rng.range(10.0, 22.0), rust_col, 0.14, rng.range(0.32, 0.62),
        ));
    }
    calls.push(locked_bezier(
        "fg_rail_metal",
        [0.0, rail_top_y(0.0) + 2.0], [420.0, rail_top_y(420.0) + 2.0], [860.0, rail_top_y(860.0) + 2.0], [1280.0, rail_top_y(1280.0) + 2.0],
        18, 0.40, 0.75, 1.0, [255, 224, 162, 255], 4.6, 0.30, 0.76
    ));
    flush_batch(&reg, &mut ctx, &mut calls);
    set_alpha_lock(&reg, &mut ctx, "fg_rail_metal", false);

    // (f) 少女搭扶在栏杆顶面的暖光右手（girl_hand_front，位于栏杆之上，真实物理触碰！）
    must_call(
        &reg,
        &mut ctx,
        "create_layer",
        json!({ "layer_id": "girl_hand_front", "name": "少女搭扶栏杆右手" }),
    );
    // 手掌自然按在 rail_top_y(635) ≈ 584 的顶面上，手指微微垂扣栏杆前棱
    calls.push(path_call(
        "girl_hand_front",
        "M 604 568 C 624 564 648 570 666 584 C 674 592 670 604 654 606 C 636 608 612 598 598 584 Z",
        Some("#F2C8B2"), 1.0, Some(("#7A4E44", 1.3)),
    ));
    calls.push(soft_stroke("girl_hand_front", vec![[634.0, 580.0, 0.7], [652.0, 594.0, 0.4]], [162, 108, 96, 220], 1.3, 0.75, 0.72, true));
    calls.push(soft_stroke("girl_hand_front", vec![[644.0, 576.0, 0.7], [660.0, 590.0, 0.4]], [162, 108, 96, 220], 1.3, 0.75, 0.72, true));
    calls.push(soft_stroke("girl_hand_front", vec![[614.0, 569.0, 0.7], [652.0, 578.0, 0.9]], [255, 234, 200, 245], 2.2, 0.35, 0.78, true));
    flush_batch(&reg, &mut ctx, &mut calls);

    // ========================================================================
    // 9. 静态画质预览图导出
    // ========================================================================
    let preview_path = out_dir.join("mcp_twilight_seaside_station_preview.png");
    must_call(
        &reg,
        &mut ctx,
        "export_png",
        json!({ "path": preview_path.to_string_lossy() }),
    );
    println!("[PREVIEW] exported -> {}", preview_path.display());
    if preview_only {
        return;
    }

    // ========================================================================
    // 10. 动画装配（导入全手绘图层 + wind_warp 柔波风动 + Puppet25D + 丁达尔光 + Foley）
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
            "background_rgba": [22, 37, 80, 255],
            "paper_grain_strength": 0.0,
            "import_doc_layers": false,
            "camera_preset": {
                "kind": "slow_push_in",
                "start_zoom": 1.0,
                "end_zoom": 1.06
            },
            "post_process": {
                "bloom_strength": 0.30,
                "bloom_threshold": 0.72,
                "bloom_radius": 10,
                "filmic_tone_map": true,
                "warmth": 0.08,
                "saturation": 1.06,
                "contrast": 1.04,
                "vignette_strength": 0.22,
                "grain_strength": 0.016,
                "letterbox_ratio": 2.15
            }
        }),
    );

    for &(tid, name, lid, z, par) in &[
        ("bg_sky_track", "暮色天空", "bg_sky", -50, 0.04),
        ("bg_cirrus_track", "高空柔云", "bg_cirrus", -46, 0.08),
        ("bg_clouds_track", "暮色雕塑积雨云", "bg_clouds", -42, 0.14),
        ("bg_hills_track", "层叠海滨远山", "bg_hills", -30, 0.28),
        ("bg_ocean_track", "暮色波光海面", "bg_ocean", -20, 0.42),
        ("mid_bridge_track", "跨海高架桥与接触网", "mid_bridge", -10, 0.62),
        ("fg_bushes_track", "前景海风灌木", "fg_railing", 32, 1.0),
    ] {
        must_call(
            &reg,
            &mut ctx,
            "add_animation_track",
            json!({
                "track_id": tid,
                "name": name,
                "kind": "bitmap",
                "z_index": z,
                "parallax_factor": par,
                "from_layer_id": lid,
                "auto_bleed_px": 2
            }),
        );
    }

    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "sunset_rays",
            "name": "暮色斜射丁达尔光束",
            "kind": "volumetric_rays",
            "z_index": -38,
            "blend_mode": "screen",
            "origin_x": 1140.0,
            "origin_y": -20.0,
            "angle_deg": 124.0,
            "spread_deg": 44.0,
            "ray_count": 7,
            "length": 920.0,
            "color": [255, 224, 162, 112],
            "intensity": 0.26,
            "shimmer_hz": 0.30,
            "dust_strength": 0.26,
            "seed": 2026
        }),
    );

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
                { "frame": 0, "tx": -280.0, "ty": 0.0, "easing": "linear" },
                { "frame": 143, "tx": 240.0, "ty": 0.0, "easing": "linear" }
            ]
        }),
    );

    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "ocean_glints",
            "name": "海面碎金闪烁",
            "kind": "particles",
            "z_index": -14,
            "blend_mode": "add",
            "particle_kind": "sparkle",
            "count": 64,
            "color": "#FFF6CA",
            "secondary_color": "#FFB870",
            "min_size": 1.6,
            "max_size": 5.0,
            "speed_px_per_sec": 7.0,
            "region": [820.0, 405.0, 440.0, 290.0]
        }),
    );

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
            "breath_cycle_sec": 3.6
        }),
    );
    for &(f, yaw) in &[(0, -0.10), (56, 0.16), (108, 0.06), (143, -0.08)] {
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

    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "hero_hair_painted",
            "name": "海风柔顺长发",
            "kind": "bitmap",
            "z_index": 29,
            "parallax_factor": 1.0,
            "from_layer_id": "girl_hair_back",
            "auto_bleed_px": 2,
            "wind_warp": {
                "amp_x": 3.0,
                "amp_y": 8.0,
                "spatial_freq": 0.020,
                "speed_hz": 0.92,
                "angle_deg": 172.0,
                "region_x_min": 0.0,
                "region_x_max": 1.0,
                "region_y_min": 0.0,
                "region_y_max": 1.0,
                "feather": 0.08,
                "anchor_mode": 1
            }
        }),
    );

    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "hero_scarf_right_painted",
            "name": "朱红围巾右飘尾",
            "kind": "bitmap",
            "z_index": 34,
            "parallax_factor": 1.0,
            "from_layer_id": "girl_scarf_right",
            "auto_bleed_px": 2,
            "wind_warp": {
                "amp_x": 3.6,
                "amp_y": 10.0,
                "spatial_freq": 0.025,
                "speed_hz": 1.12,
                "angle_deg": 12.0,
                "region_x_min": 0.25,
                "region_x_max": 1.0,
                "region_y_min": 0.0,
                "region_y_max": 1.0,
                "feather": 0.10,
                "anchor_mode": 2
            }
        }),
    );

    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "hero_scarf_left_painted",
            "name": "朱红围巾左飘尾",
            "kind": "bitmap",
            "z_index": 33,
            "parallax_factor": 1.0,
            "from_layer_id": "girl_scarf_left",
            "auto_bleed_px": 2,
            "wind_warp": {
                "amp_x": 3.0,
                "amp_y": 8.0,
                "spatial_freq": 0.024,
                "speed_hz": 1.02,
                "angle_deg": 168.0,
                "region_x_min": 0.0,
                "region_x_max": 0.88,
                "region_y_min": 0.0,
                "region_y_max": 1.0,
                "feather": 0.10,
                "anchor_mode": 1
            }
        }),
    );

    // 铁栏杆在少女裙身前（z=36），少女搭扶的右手在栏杆顶面上（z=38），精确还原空间遮挡！
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "fg_rail_bar",
            "name": "斑驳锈绿铁栏杆",
            "kind": "bitmap",
            "z_index": 36,
            "parallax_factor": 1.0,
            "from_layer_id": "fg_rail_metal",
            "auto_bleed_px": 2
        }),
    );
    must_call(
        &reg,
        &mut ctx,
        "add_animation_track",
        json!({
            "track_id": "hero_hand_top",
            "name": "少女搭扶栏杆右手",
            "kind": "bitmap",
            "z_index": 38,
            "parallax_factor": 1.0,
            "from_layer_id": "girl_hand_front",
            "auto_bleed_px": 2
        }),
    );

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
            "count": 18,
            "color": "#FFE8A8",
            "secondary_color": "#FFB78A",
            "min_size": 2.4,
            "max_size": 8.0,
            "speed_px_per_sec": 18.0,
            "drift_x": -15.0,
            "drift_y": -4.5
        }),
    );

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
                { "kind": "harbor_bell", "time_sec": 0.35, "gain": 0.40, "pitch": 1.05, "pan": 0.25 },
                { "kind": "whoosh_transition", "time_sec": 2.20, "duration_sec": 1.1, "gain": 0.45, "pitch": 0.85, "pan": -0.15 },
                { "kind": "jade_chime", "time_sec": 3.85, "gain": 0.46, "pitch": 1.08, "pan": 0.15 },
                { "kind": "water_ripple", "time_sec": 4.90, "gain": 0.40, "pitch": 0.96, "pan": 0.30 }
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
