#![recursion_limit = "512"]
//! 通过 `yanshi-server` 真实 MCP 工具链（`ToolRegistry::full()`）制作《什么是偃师？ / Meet Yanshi》苹果广告风品牌宣传片。
//!
//! 8 幕分镜（1280×720 @ 24fps，约 34 秒 / 816 帧）：
//! - Shot 1: 抛出问题「什么是偃师？」+ 趣味错误答案快切与红笔划除（Apple "Don't Blink" 极简白底黑字动能排版）
//! - Shot 2: 典故「偃师造人」（《列子·汤问》暗金博物馆风 + 2D 弹簧骨骼木偶舞袖）
//! - Shot 3: 偃师是…… 自动暗房精修（Lightroom 风格 Before/After 实时滑块分屏 + 参数仪表）
//! - Shot 4: 偃师是…… 像素转高精 SVG（矢量形变 + 贝塞尔锚点手柄 + Trim Paths 描边生长）
//! - Shot 5: 偃师是…… 物理水墨画室（生宣纸真流体 `ink_physics` 渐进落笔晕染 + 竖排宋体题跋）
//! - Shot 6: 偃师是…… 古典油画工坊（真实 Yanshi AI 绘制古典油画 + 2.5D 视差 + 博物馆聚光灯）
//! - Shot 7: 反转高潮「甚至，你正在看的这部宣传片——也是由偃师逐帧渲染的。」（深色专业时间轴 UI 回拉）
//! - Shot 8: 品牌终幕「偃师 Yanshi」官方图标 + 扫光 + 核心标语

use std::path::{Path, PathBuf};
use serde_json::{json, Value};
use yanshi_server::document::{DocumentSettings, NewDocument};
use yanshi_server::service::Workspace;
use yanshi_server::tools::{ToolContext, ToolRegistry};

const W: u32 = 1280;
const H: u32 = 720;
const FPS: u32 = 24;

fn mcp(registry: &ToolRegistry, ctx: &mut ToolContext<'_>, tool: &str, args: Value) -> Value {
    let res = registry.call(ctx, tool, &args);
    if res.get("ok").and_then(Value::as_bool) == Some(false) {
        panic!("MCP 工具 `{tool}` 调用失败:\n{}\n参数:\n{}", res, args);
    }
    res
}

fn copy_asset_to_sandbox(repo_root: &Path, rel: &str, sandbox_dir: &Path, dst_name: &str) -> String {
    let src = repo_root.join(rel);
    let dst = sandbox_dir.join(dst_name);
    std::fs::copy(&src, &dst)
        .unwrap_or_else(|e| panic!("复制素材失败 {} -> {}: {e}", src.display(), dst.display()));
    dst.to_string_lossy().into_owned()
}

fn main() {
    let out_dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/working_dir/c_ecf0249697babe20/artifacts/file_generation/ttl=63d/output"));
    std::fs::create_dir_all(&out_dir).expect("create out_dir");

    // 将导出目录设为 out_dir 以便 MCP 沙箱安全写入最终视频与预览图
    std::env::set_var("YANSHI_EXPORT_DIR", &out_dir);

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("repo root")
        .to_path_buf();

    let asset_sandbox = std::env::temp_dir().join("yanshi_promo_assets");
    std::fs::create_dir_all(&asset_sandbox).expect("asset sandbox");

    let img_portrait = copy_asset_to_sandbox(
        &repo_root,
        "web/showcase/painting-teal-portrait-poster.jpg",
        &asset_sandbox,
        "portrait.jpg",
    );
    let img_oil_1 = copy_asset_to_sandbox(
        &repo_root,
        "web/showcase/degas-backstage-oil.png",
        &asset_sandbox,
        "oil_backstage.png",
    );
    let img_oil_2 = copy_asset_to_sandbox(
        &repo_root,
        "web/showcase/degas-four-dancers-oil.png",
        &asset_sandbox,
        "oil_dancers.png",
    );
    let img_logo = copy_asset_to_sandbox(
        &repo_root,
        "assets/brand/png/yanshi-icon-512.png",
        &asset_sandbox,
        "yanshi_icon.png",
    );

    let mut ws = Workspace::in_memory(DocumentSettings::default());
    ws.create_document(NewDocument::new("promo_master", W, H), "director:ai", "promo_s1")
        .expect("create doc");
    let registry = ToolRegistry::full();
    let mut ctx = ToolContext::new(&mut ws, "promo_master", "director:ai", "promo_s1");

    // =========================================================================
    // SHOT 1 (156 frames / 6.5s): 「什么是偃师？」+ 趣味错误答案快切 & 红笔划除
    // Apple "Don't Blink" 极简白底黑字动能排版
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_1_question",
        "title": "Shot 1 - What is Yanshi",
        "width": W, "height": H, "fps": FPS, "total_frames": 156,
        "background_rgba": [245, 245, 247, 255],
        "paper_lock": "none",
        "paper_grain_strength": 0.0,
        "post_process": {
            "contrast": 1.04,
            "vignette_strength": 0.08,
            "vignette_softness": 0.75
        },
        "tracks": [
            // 极简顶部眉标
            {
                "track_id": "s1_eyebrow",
                "kind": "text",
                "z_index": 10,
                "in_frame": 0, "out_frame": 156,
                "text": "MEET YANSHI",
                "x": "50%", "y": 110,
                "font_size": 20, "font_family": "sans-regular",
                "color": [134, 134, 139, 255],
                "align": "center", "letter_spacing": 6.0,
                "keyframes": [
                    { "frame": 0, "opacity": 0.0, "ty": 10.0 },
                    { "frame": 12, "opacity": 1.0, "ty": 0.0, "easing": "apple_ease" }
                ]
            },
            // 主问题：什么是偃师？（0..42 帧）
            {
                "track_id": "s1_q_main",
                "kind": "text",
                "z_index": 20,
                "in_frame": 0, "out_frame": 44,
                "text": "什么是偃师？",
                "x": "50%", "y": 310,
                "font_size": 92, "font_family": "sans-bold",
                "color": [17, 18, 22, 255],
                "align": "center", "letter_spacing": 4.0,
                "stagger_mode": "clip_slide_up",
                "stagger_start_frame": 2,
                "stagger_delay_frames": 1.8,
                "keyframes": [
                    { "frame": 0, "sx": 0.96, "sy": 0.96, "pivot_x": 640, "pivot_y": 355, "opacity": 1.0 },
                    { "frame": 28, "sx": 1.0, "sy": 1.0, "pivot_x": 640, "pivot_y": 355, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 42, "ty": -40.0, "opacity": 0.0, "easing": "ease_in_cubic" }
                ]
            },
            // 错误答案 1：一位会做菜的老师傅？（44..78 帧）
            {
                "track_id": "s1_wrong_1_tag",
                "kind": "text", "z_index": 18, "in_frame": 44, "out_frame": 78,
                "text": "猜想 01",
                "x": "50%", "y": 235, "font_size": 24, "font_family": "sans-regular",
                "color": [134, 134, 139, 255], "align": "center", "letter_spacing": 4.0
            },
            {
                "track_id": "s1_wrong_1",
                "kind": "text", "z_index": 20, "in_frame": 44, "out_frame": 78,
                "text": "一位深藏不露的老师傅？",
                "x": "50%", "y": 300, "font_size": 72, "font_family": "sans-bold",
                "color": [29, 29, 31, 255], "align": "center",
                "keyframes": [
                    { "frame": 44, "ty": 28.0, "opacity": 0.0 },
                    { "frame": 51, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 72, "opacity": 0.35 },
                    { "frame": 77, "ty": -24.0, "opacity": 0.0, "easing": "ease_in_cubic" }
                ]
            },
            {
                "track_id": "s1_slash_1",
                "kind": "static_shapes", "z_index": 30, "in_frame": 56, "out_frame": 77,
                "shapes": [
                    { "type": "polyline", "points": [[245, 344], [1035, 332]], "start_width": 10.0, "end_width": 10.0, "color": [255, 59, 48, 245] }
                ],
                "effects": { "trim_start_frame": 56, "trim_end_frame": 63 }
            },
            {
                "track_id": "s1_nope_1",
                "kind": "text", "z_index": 32, "in_frame": 60, "out_frame": 77,
                "text": "不是。",
                "x": "50%", "y": 420, "font_size": 34, "font_family": "sans-bold",
                "color": [255, 59, 48, 255], "align": "center",
                "keyframes": [
                    { "frame": 60, "sx": 0.82, "sy": 0.82, "pivot_x": 640, "pivot_y": 438, "opacity": 0.0 },
                    { "frame": 65, "sx": 1.0, "sy": 1.0, "pivot_x": 640, "pivot_y": 438, "opacity": 1.0, "easing": "spring" }
                ]
            },
            // 错误答案 2：新出的国风联名奶茶？（78..112 帧）
            {
                "track_id": "s1_wrong_2_tag",
                "kind": "text", "z_index": 18, "in_frame": 78, "out_frame": 112,
                "text": "猜想 02",
                "x": "50%", "y": 235, "font_size": 24, "font_family": "sans-regular",
                "color": [134, 134, 139, 255], "align": "center", "letter_spacing": 4.0
            },
            {
                "track_id": "s1_wrong_2",
                "kind": "text", "z_index": 20, "in_frame": 78, "out_frame": 112,
                "text": "新出的国风联名奶茶？",
                "x": "50%", "y": 300, "font_size": 72, "font_family": "sans-bold",
                "color": [29, 29, 31, 255], "align": "center",
                "keyframes": [
                    { "frame": 78, "ty": 28.0, "opacity": 0.0 },
                    { "frame": 85, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 106, "opacity": 0.35 },
                    { "frame": 111, "ty": -24.0, "opacity": 0.0, "easing": "ease_in_cubic" }
                ]
            },
            {
                "track_id": "s1_slash_2",
                "kind": "static_shapes", "z_index": 30, "in_frame": 90, "out_frame": 111,
                "shapes": [
                    { "type": "polyline", "points": [[275, 342], [1005, 334]], "start_width": 10.0, "end_width": 10.0, "color": [255, 59, 48, 245] }
                ],
                "effects": { "trim_start_frame": 90, "trim_end_frame": 97 }
            },
            {
                "track_id": "s1_nope_2",
                "kind": "text", "z_index": 32, "in_frame": 94, "out_frame": 111,
                "text": "也不是。",
                "x": "50%", "y": 420, "font_size": 34, "font_family": "sans-bold",
                "color": [255, 59, 48, 255], "align": "center",
                "keyframes": [
                    { "frame": 94, "sx": 0.82, "sy": 0.82, "pivot_x": 640, "pivot_y": 438, "opacity": 0.0 },
                    { "frame": 99, "sx": 1.0, "sy": 1.0, "pivot_x": 640, "pivot_y": 438, "opacity": 1.0, "easing": "spring" }
                ]
            },
            // 错误答案 3：只卖一两的街角理发店？（112..142 帧）
            {
                "track_id": "s1_wrong_3_tag",
                "kind": "text", "z_index": 18, "in_frame": 112, "out_frame": 144,
                "text": "猜想 03",
                "x": "50%", "y": 235, "font_size": 24, "font_family": "sans-regular",
                "color": [134, 134, 139, 255], "align": "center", "letter_spacing": 4.0
            },
            {
                "track_id": "s1_wrong_3",
                "kind": "text", "z_index": 20, "in_frame": 112, "out_frame": 144,
                "text": "某个武侠门派的掌门？",
                "x": "50%", "y": 300, "font_size": 72, "font_family": "sans-bold",
                "color": [29, 29, 31, 255], "align": "center",
                "keyframes": [
                    { "frame": 112, "ty": 28.0, "opacity": 0.0 },
                    { "frame": 119, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" },
                    { "frame": 138, "opacity": 0.35 },
                    { "frame": 143, "opacity": 0.0 }
                ]
            },
            {
                "track_id": "s1_slash_3",
                "kind": "static_shapes", "z_index": 30, "in_frame": 124, "out_frame": 143,
                "shapes": [
                    { "type": "polyline", "points": [[275, 344], [1005, 332]], "start_width": 10.0, "end_width": 10.0, "color": [255, 59, 48, 245] }
                ],
                "effects": { "trim_start_frame": 124, "trim_end_frame": 131 }
            },
            {
                "track_id": "s1_nope_3",
                "kind": "text", "z_index": 32, "in_frame": 128, "out_frame": 156,
                "text": "其实，要从三千年前说起。",
                "x": "50%", "y": 420, "font_size": 36, "font_family": "serif-bold",
                "color": [17, 18, 22, 255], "align": "center",
                "keyframes": [
                    { "frame": 128, "ty": 14.0, "opacity": 0.0 },
                    { "frame": 138, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            }
        ]
    }));

    // =========================================================================
    // SHOT 2 (120 frames / 5.0s): 典故「偃师造人」
    // 暗金博物馆美学 + 2D 弹簧骨骼木偶舞袖（Rig2D + SpringBone + SkinnedRibbon）
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_2_legend",
        "title": "Shot 2 - Legend of Yanshi",
        "width": W, "height": H, "fps": FPS, "total_frames": 120,
        "background_rgba": [11, 12, 16, 255],
        "paper_lock": "screen_space",
        "paper_grain_strength": 0.08,
        "post_process": {
            "contrast": 1.08,
            "warmth": 0.08,
            "bloom_strength": 0.22,
            "bloom_threshold": 0.72,
            "bloom_radius": 12,
            "vignette_strength": 0.36,
            "vignette_softness": 0.65,
            "letterbox_ratio": 2.20
        },
        "camera_keyframes": [
            { "frame": 0, "x": "50%", "y": "50%", "zoom": 1.0 },
            { "frame": 119, "x": "50%", "y": "50%", "zoom": 1.06, "easing": "ease_in_out_cubic" }
        ],
        "tracks": [
            // 暖金博物馆聚光灯
            {
                "track_id": "s2_spotlight",
                "kind": "point_light", "z_index": 5, "blend_mode": "screen",
                "x": 920, "y": 320, "radius": 420,
                "color": [235, 192, 118, 170], "intensity": 0.85,
                "flicker_hz": 2.2, "flicker_amp": 0.05
            },
            // 暗金圆环月轮背板（衬托右侧偃师木偶）
            {
                "track_id": "s2_halo",
                "kind": "static_shapes", "z_index": 8,
                "shapes": [
                    { "type": "ring", "cx": 920.0, "cy": 360.0, "radius": 185.0, "thickness": 2.0, "color": [228, 195, 135, 95] },
                    { "type": "ring", "cx": 920.0, "cy": 360.0, "radius": 140.0, "thickness": 1.2, "color": [228, 195, 135, 55] }
                ],
                "oscillate": { "scale_amp": 0.015, "scale_hz": 0.35 }
            },
            // 2D 骨骼机关木偶（弹簧链水袖 + 颔首起舞）
            {
                "track_id": "s2_automaton_rig",
                "kind": "rigged", "z_index": 20,
                "rig": {
                    "bones": [
                        {
                            "id": "torso",
                            "parent": null,
                            "local_x": 920.0, "local_y": 475.0, "length": 115.0,
                            "angle_deg": {
                                "default_value": -90.0,
                                "keyframes": [
                                    { "frame": 0.0, "value": -94.0, "easing": "ease_in_out_cubic" },
                                    { "frame": 50.0, "value": -86.0, "easing": "ease_in_out_cubic" },
                                    { "frame": 110.0, "value": -92.0, "easing": "ease_in_out_cubic" }
                                ]
                            }
                        },
                        {
                            "id": "head",
                            "parent": "torso",
                            "local_x": 118.0, "local_y": 0.0, "length": 44.0,
                            "angle_deg": {
                                "default_value": 0.0,
                                "keyframes": [
                                    { "frame": 0.0, "value": -12.0, "easing": "ease_in_out_cubic" },
                                    { "frame": 45.0, "value": 10.0, "easing": "ease_in_out_cubic" },
                                    { "frame": 95.0, "value": -6.0, "easing": "ease_in_out_cubic" }
                                ]
                            }
                        },
                        {
                            "id": "arm_l",
                            "parent": "torso",
                            "local_x": 94.0, "local_y": -16.0, "length": 80.0,
                            "angle_deg": {
                                "default_value": -125.0,
                                "keyframes": [
                                    { "frame": 0.0, "value": -148.0, "easing": "ease_in_out_cubic" },
                                    { "frame": 55.0, "value": -92.0, "easing": "ease_in_out_cubic" },
                                    { "frame": 115.0, "value": -135.0, "easing": "ease_in_out_cubic" }
                                ]
                            }
                        },
                        {
                            "id": "sleeve_l1",
                            "parent": "arm_l",
                            "local_x": 80.0, "local_y": 0.0, "length": 62.0,
                            "angle_deg": { "default_value": 24.0, "keyframes": [] },
                            "spring": { "stiffness": 24.0, "damping": 5.5, "gravity_y": 18.0, "wind_x": -12.0, "wind_hz": 1.6 }
                        },
                        {
                            "id": "sleeve_l2",
                            "parent": "sleeve_l1",
                            "local_x": 62.0, "local_y": 0.0, "length": 62.0,
                            "angle_deg": { "default_value": 12.0, "keyframes": [] },
                            "spring": { "stiffness": 18.0, "damping": 5.0, "gravity_y": 24.0, "wind_x": -16.0, "wind_hz": 1.6 }
                        },
                        {
                            "id": "arm_r",
                            "parent": "torso",
                            "local_x": 94.0, "local_y": 16.0, "length": 80.0,
                            "angle_deg": {
                                "default_value": 125.0,
                                "keyframes": [
                                    { "frame": 0.0, "value": 98.0, "easing": "ease_in_out_cubic" },
                                    { "frame": 60.0, "value": 152.0, "easing": "ease_in_out_cubic" },
                                    { "frame": 115.0, "value": 112.0, "easing": "ease_in_out_cubic" }
                                ]
                            }
                        },
                        {
                            "id": "sleeve_r1",
                            "parent": "arm_r",
                            "local_x": 80.0, "local_y": 0.0, "length": 62.0,
                            "angle_deg": { "default_value": -24.0, "keyframes": [] },
                            "spring": { "stiffness": 24.0, "damping": 5.5, "gravity_y": 18.0, "wind_x": 12.0, "wind_hz": 1.4 }
                        },
                        {
                            "id": "sleeve_r2",
                            "parent": "sleeve_r1",
                            "local_x": 62.0, "local_y": 0.0, "length": 62.0,
                            "angle_deg": { "default_value": -12.0, "keyframes": [] },
                            "spring": { "stiffness": 18.0, "damping": 5.0, "gravity_y": 24.0, "wind_x": 16.0, "wind_hz": 1.4 }
                        }
                    ],
                    "attachments": [
                        {
                            "bone_id": "torso",
                            "z_order": 5,
                            "visual": {
                                "shape": "polygon",
                                "points": [[0.0, -30.0], [106.0, -18.0], [106.0, 18.0], [0.0, 30.0], [-42.0, 48.0], [-42.0, -48.0]],
                                "fill": [212, 174, 112, 238],
                                "stroke": [248, 226, 178, 200],
                                "stroke_width": 2.0
                            }
                        },
                        {
                            "bone_id": "torso",
                            "z_order": 6,
                            "visual": { "shape": "capsule", "radius_start": 22.0, "radius_end": 16.0, "color": [228, 194, 134, 240] }
                        },
                        {
                            "bone_id": "head",
                            "z_order": 10,
                            "visual": { "shape": "circle", "offset_x": 22.0, "offset_y": 0.0, "radius": 22.0, "color": [244, 220, 172, 248] }
                        },
                        {
                            "bone_id": "arm_l",
                            "z_order": 8,
                            "visual": { "shape": "capsule", "radius_start": 9.0, "radius_end": 7.0, "color": [232, 198, 138, 240] }
                        },
                        {
                            "bone_id": "arm_r",
                            "z_order": 8,
                            "visual": { "shape": "capsule", "radius_start": 9.0, "radius_end": 7.0, "color": [232, 198, 138, 240] }
                        },
                        {
                            "bone_id": "arm_l",
                            "z_order": 4,
                            "visual": {
                                "shape": "skinned_ribbon",
                                "bone_ids": ["arm_l", "sleeve_l1", "sleeve_l2"],
                                "width_start": 20.0,
                                "width_end": 6.0,
                                "color": [244, 222, 178, 210],
                                "stroke": [196, 152, 78, 180],
                                "stroke_width": 1.6
                            }
                        },
                        {
                            "bone_id": "arm_r",
                            "z_order": 4,
                            "visual": {
                                "shape": "skinned_ribbon",
                                "bone_ids": ["arm_r", "sleeve_r1", "sleeve_r2"],
                                "width_start": 20.0,
                                "width_end": 6.0,
                                "color": [244, 222, 178, 210],
                                "stroke": [196, 152, 78, 180],
                                "stroke_width": 1.6
                            }
                        }
                    ]
                },
                "effects": {
                    "rim_light": { "follow_point_light": true, "color": "#FFE8B8", "width_px": 3.0, "intensity": 0.9 }
                }
            },
            // 左侧典故文案
            {
                "track_id": "s2_eyebrow",
                "kind": "text", "z_index": 25,
                "text": "《列子 · 汤问》 · 公元前 10 世纪",
                "x": 110, "y": 170, "font_size": 22, "font_family": "sans-regular",
                "color": [228, 195, 135, 220], "align": "left", "letter_spacing": 3.0,
                "keyframes": [
                    { "frame": 4, "opacity": 0.0, "ty": 14.0 },
                    { "frame": 18, "opacity": 1.0, "ty": 0.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s2_title",
                "kind": "text", "z_index": 26,
                "text": "偃师造人",
                "x": 110, "y": 225, "font_size": 86, "font_family": "serif-bold",
                "color": [248, 245, 238, 255], "align": "left", "letter_spacing": 8.0,
                "stagger_mode": "fade_up", "stagger_start_frame": 10, "stagger_delay_frames": 3.0
            },
            {
                "track_id": "s2_body",
                "kind": "text", "z_index": 26,
                "text": "周穆王西巡，巧匠偃师献上一尊木偶。\n能歌善舞，俯仰应节，举手投足宛若真人。\n拆解观之，不过木革胶漆——\n那是人类对「造物智能」最早的想象。",
                "x": 110, "y": 355, "font_size": 28, "font_family": "sans-regular",
                "color": [196, 198, 208, 245], "align": "left", "line_height": 1.55,
                "keyframes": [
                    { "frame": 26, "opacity": 0.0, "ty": 18.0 },
                    { "frame": 44, "opacity": 1.0, "ty": 0.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s2_turn",
                "kind": "text", "z_index": 28, "in_frame": 74, "out_frame": 120,
                "text": "三千年后，偃师醒了。",
                "x": 110, "y": 545, "font_size": 34, "font_family": "sans-bold",
                "color": [242, 206, 138, 255], "align": "left",
                "keyframes": [
                    { "frame": 74, "opacity": 0.0, "ty": 14.0 },
                    { "frame": 88, "opacity": 1.0, "ty": 0.0, "easing": "apple_ease" }
                ]
            }
        ]
    }));

    // =========================================================================
    // SHOT 3 (108 frames / 4.5s): 偃师是…… 自动暗房精修（Lightroom Before/After 实时滑块）
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_3_lightroom",
        "title": "Shot 3 - Auto Photo Retouching",
        "width": W, "height": H, "fps": FPS, "total_frames": 108,
        "background_rgba": [12, 14, 18, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": { "contrast": 1.04, "vignette_strength": 0.22 },
        "tracks": [
            {
                "track_id": "s3_eyebrow",
                "kind": "text", "z_index": 30,
                "text": "01 / 智能暗房 · AUTO RETOUCH",
                "x": 84, "y": 82, "font_size": 20, "font_family": "sans-regular",
                "color": [100, 210, 255, 255], "align": "left", "letter_spacing": 3.0
            },
            {
                "track_id": "s3_head",
                "kind": "text", "z_index": 30,
                "text": "偃师是……\n像 Lightroom 一样\n自动精修照片的暗房。",
                "x": 84, "y": 136, "font_size": 46, "font_family": "sans-bold",
                "color": [245, 246, 250, 255], "align": "left", "line_height": 1.32,
                "stagger_mode": "fade_up", "stagger_start_frame": 2, "stagger_delay_frames": 1.0
            },
            {
                "track_id": "s3_sub",
                "kind": "text", "z_index": 30,
                "text": "RAW 线性解译 · 影调曲线 · 自动白平衡\n每一笔调色都是可逆的原子记录。",
                "x": 84, "y": 360, "font_size": 22, "font_family": "sans-regular",
                "color": [152, 158, 172, 240], "align": "left", "line_height": 1.55
            },
            // 实时动态调色滑条仪表（3 条进度条）
            {
                "track_id": "s3_gauge_exp",
                "kind": "procedural_gauge", "z_index": 32,
                "gauge_kind": "progress_bar",
                "x": 84, "y": 470, "width": 390, "height": 34,
                "value": 0.18,
                "value_keyframes": [
                    { "frame": 10, "value": 0.18, "easing": "apple_ease" },
                    { "frame": 64, "value": 0.84, "easing": "apple_ease" }
                ],
                "primary_color": [100, 210, 255, 255],
                "accent_color": [245, 247, 250, 255],
                "bg_color": [30, 34, 44, 240],
                "outline_color": [68, 76, 94, 200]
            },
            {
                "track_id": "s3_gauge_sat",
                "kind": "procedural_gauge", "z_index": 32,
                "gauge_kind": "progress_bar",
                "x": 84, "y": 532, "width": 390, "height": 34,
                "value": 0.25,
                "value_keyframes": [
                    { "frame": 16, "value": 0.25, "easing": "apple_ease" },
                    { "frame": 72, "value": 0.76, "easing": "apple_ease" }
                ],
                "primary_color": [255, 196, 92, 255],
                "accent_color": [255, 245, 225, 255],
                "bg_color": [30, 34, 44, 240],
                "outline_color": [68, 76, 94, 200]
            },
            {
                "track_id": "s3_lbl_1",
                "kind": "text", "z_index": 34,
                "text": "EXPOSURE +0.85 EV",
                "x": 84, "y": 444, "font_size": 15, "font_family": "sans-regular",
                "color": [155, 165, 182, 230], "align": "left", "letter_spacing": 2.0
            },
            {
                "track_id": "s3_lbl_2",
                "kind": "text", "z_index": 34,
                "text": "VIBRANCE +28 · FILMIC CURVE",
                "x": 84, "y": 508, "font_size": 15, "font_family": "sans-regular",
                "color": [155, 165, 182, 230], "align": "left", "letter_spacing": 2.0
            },
            // 右侧画框背板
            {
                "track_id": "s3_frame_bg",
                "kind": "static_shapes", "z_index": 10,
                "shapes": [
                    { "type": "rounded_rect", "x": 556.0, "y": 76.0, "w": 644.0, "h": 568.0, "radius": 18.0, "fill": [24, 27, 35, 255], "stroke": [64, 72, 88, 220], "stroke_width": 2.0 }
                ]
            },
            // Before（底层：灰暗欠曝原片）
            {
                "track_id": "s3_photo_before",
                "z_index": 15,
                "image_path": img_portrait,
                "dst_rect": [572.0, 92.0, 612.0, 536.0],
                "effects": {
                    "color_adjust": { "brightness": -0.18, "contrast": 0.68, "saturation": 0.25, "hue_shift_deg": 0.0 }
                }
            },
            // After（顶层：高光通透精修片 + 实时右扫分屏遮罩）
            {
                "track_id": "s3_photo_after",
                "z_index": 18,
                "image_path": img_portrait,
                "dst_rect": [572.0, 92.0, 612.0, 536.0],
                "effects": {
                    "color_adjust": { "brightness": 0.08, "contrast": 1.24, "saturation": 1.32, "hue_shift_deg": 0.0 }
                },
                "reveal_mask": {
                    "kind": "wipe_right",
                    "feather_px": 2.5,
                    "keyframes": [
                        { "frame": 8, "value": 0.48, "easing": "apple_ease" },
                        { "frame": 62, "value": 0.92, "easing": "apple_ease" },
                        { "frame": 96, "value": 0.86, "easing": "ease_in_out_cubic" }
                    ]
                }
            },
            // 与 wipe_right 实时同步的白色分屏滑块线
            {
                "track_id": "s3_divider",
                "kind": "static_shapes", "z_index": 24,
                "shapes": [
                    { "type": "rounded_rect", "x": 612.9, "y": 92.0, "w": 3.0, "h": 536.0, "radius": 1.5, "fill": [255, 255, 255, 235] },
                    { "type": "circle", "cx": 614.4, "cy": 360.0, "radius": 14.0, "fill": [255, 255, 255, 245], "stroke": [24, 28, 36, 200], "stroke_width": 2.5 }
                ],
                "keyframes": [
                    { "frame": 0, "tx": 0.0 },
                    { "frame": 8, "tx": 0.0, "easing": "apple_ease" },
                    { "frame": 62, "tx": 563.2, "easing": "apple_ease" },
                    { "frame": 96, "tx": 486.4, "easing": "ease_in_out_cubic" }
                ]
            },
            // Before / After 胶囊标签
            {
                "track_id": "s3_pill_after",
                "kind": "text", "z_index": 26,
                "text": "AUTO GRADED",
                "x": 592, "y": 112, "font_size": 16, "font_family": "sans-bold",
                "color": [100, 210, 255, 255], "align": "left", "letter_spacing": 2.0
            },
            {
                "track_id": "s3_pill_before",
                "kind": "text", "z_index": 26,
                "text": "RAW",
                "x": 1154, "y": 112, "font_size": 16, "font_family": "sans-bold",
                "color": [190, 195, 205, 220], "align": "right", "letter_spacing": 2.0
            }
        ]
    }));

    // =========================================================================
    // SHOT 4 (108 frames / 4.5s): 偃师是…… 图片转高精 SVG（矢量形变 + 锚点手柄 + Trim Paths）
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_4_svg",
        "title": "Shot 4 - High Precision SVG Vectorization",
        "width": W, "height": H, "fps": FPS, "total_frames": 108,
        "background_rgba": [246, 247, 250, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": { "contrast": 1.03, "vignette_strength": 0.06 },
        "tracks": [
            // 极浅精密工程网格底板（右侧展示区）
            {
                "track_id": "s4_card",
                "kind": "static_shapes", "z_index": 5,
                "shapes": [
                    { "type": "rounded_rect", "x": 580.0, "y": 76.0, "w": 620.0, "h": 568.0, "radius": 24.0, "fill": [15, 17, 24, 255], "stroke": [210, 216, 228, 255], "stroke_width": 2.0 },
                    { "type": "polyline", "points": [[620, 360], [1160, 360]], "start_width": 1.0, "end_width": 1.0, "color": [55, 65, 86, 130] },
                    { "type": "polyline", "points": [[890, 110], [890, 610]], "start_width": 1.0, "end_width": 1.0, "color": [55, 65, 86, 130] },
                    { "type": "ring", "cx": 890.0, "cy": 360.0, "radius": 190.0, "thickness": 1.2, "color": [74, 158, 255, 80] }
                ]
            },
            // 矢量形变：从粗像素块平滑重采样为精致六瓣几何徽章
            {
                "track_id": "s4_morph_emblem",
                "kind": "vector_morph", "z_index": 18,
                "closed": true,
                "morph_keyframes": [
                    {
                        "frame": 0.0,
                        "points": [
                            [760, 230], [1020, 230], [1020, 490], [760, 490]
                        ],
                        "fill": [92, 102, 122, 160],
                        "stroke": [140, 152, 175, 220],
                        "stroke_width": 3.0,
                        "easing": "apple_ease"
                    },
                    {
                        "frame": 42.0,
                        "points": [
                            [890, 175], [970, 255], [1055, 360], [970, 465],
                            [890, 545], [810, 465], [725, 360], [810, 255]
                        ],
                        "fill": [52, 132, 255, 225],
                        "stroke": [155, 225, 255, 255],
                        "stroke_width": 4.0,
                        "easing": "apple_ease"
                    },
                    {
                        "frame": 88.0,
                        "points": [
                            [890, 168], [942, 268], [1062, 298], [972, 382],
                            [1002, 502], [890, 446], [778, 502], [808, 382],
                            [718, 298], [838, 268]
                        ],
                        "fill": [88, 101, 242, 235],
                        "stroke": [175, 240, 255, 255],
                        "stroke_width": 4.5,
                        "easing": "spring"
                    }
                ]
            },
            // 贝塞尔路径与控制手柄（Trim Paths 逐帧生长）
            {
                "track_id": "s4_bezier_stroke",
                "kind": "static_shapes", "z_index": 24,
                "shapes": [
                    {
                        "type": "tapered_stroke",
                        "points": [[718, 298, 2.5], [785, 212, 5.5], [890, 168, 7.5], [995, 212, 5.5], [1062, 298, 2.5]],
                        "color": [100, 232, 255, 255]
                    },
                    { "type": "polyline", "points": [[740, 168], [1040, 168]], "start_width": 2.0, "end_width": 2.0, "color": [255, 196, 72, 230] },
                    { "type": "circle", "cx": 890.0, "cy": 168.0, "radius": 8.0, "fill": [255, 255, 255, 255], "stroke": [52, 132, 255, 255], "stroke_width": 3.0 },
                    { "type": "circle", "cx": 740.0, "cy": 168.0, "radius": 6.0, "fill": [255, 196, 72, 255] },
                    { "type": "circle", "cx": 1040.0, "cy": 168.0, "radius": 6.0, "fill": [255, 196, 72, 255] }
                ],
                "effects": { "trim_start_frame": 28, "trim_end_frame": 72 }
            },
            // 左侧 Apple 极简文案
            {
                "track_id": "s4_eyebrow",
                "kind": "text", "z_index": 30,
                "text": "02 / 矢量炼金 · PIXEL TO SVG",
                "x": 84, "y": 118, "font_size": 20, "font_family": "sans-regular",
                "color": [0, 113, 227, 255], "align": "left", "letter_spacing": 3.0
            },
            {
                "track_id": "s4_head",
                "kind": "text", "z_index": 30,
                "text": "偃师是……\n将任意图像化为\n高精 SVG 的引擎。",
                "x": 84, "y": 172, "font_size": 48, "font_family": "sans-bold",
                "color": [17, 18, 22, 255], "align": "left", "line_height": 1.32,
                "stagger_mode": "clip_slide_up", "stagger_start_frame": 4, "stagger_delay_frames": 1.1
            },
            {
                "track_id": "s4_sub",
                "kind": "text", "z_index": 30,
                "text": "精准拟合每一段三次贝塞尔曲线。\n放大一万倍，依然锐利如初。",
                "x": 84, "y": 402, "font_size": 24, "font_family": "sans-regular",
                "color": [70, 74, 86, 255], "align": "left", "line_height": 1.55
            },
            {
                "track_id": "s4_badge",
                "kind": "text", "z_index": 30,
                "text": "∞ SCALABLE  ·  BEZIER FIT  ·  SUB-PIXEL",
                "x": 84, "y": 540, "font_size": 16, "font_family": "sans-bold",
                "color": [0, 113, 227, 220], "align": "left", "letter_spacing": 2.5
            }
        ]
    }));

    // =========================================================================
    // SHOT 5 (108 frames / 4.5s): 偃师是…… 懂宣纸与流体的物理水墨画室
    // 真物理 `ink_physics` 渐进落笔晕染 + 竖排宋体题跋 + 朱砂印章
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_5_ink",
        "title": "Shot 5 - Physical Ink Painting",
        "width": W, "height": H, "fps": FPS, "total_frames": 108,
        "background_rgba": [244, 239, 226, 255],
        "paper_lock": "screen_space",
        "paper_grain_strength": 0.28,
        "post_process": {
            "contrast": 1.05,
            "warmth": 0.05,
            "vignette_strength": 0.16,
            "vignette_softness": 0.72
        },
        "tracks": [
            {
                "track_id": "s5_ink_canvas",
                "kind": "ink_physics", "z_index": 12,
                "paper_kind": "xuan_raw",
                "seed": 202605,
                "live_wet_bloom": true,
                "bloom_substeps_per_frame": 2,
                "strokes": [
                    // 远山淡墨云峦（平滑多点曲线，避免折角）
                    {
                        "start_frame": 2, "draw_frames": 28,
                        "size_px": 62.0, "brush_name": "maobi-yanghao-wash",
                        "pigment_type": "pine_soot",
                        "tip_rgb": [62, 68, 66], "belly_rgb": [138, 144, 140],
                        "tip_ink": 0.46, "belly_ink": 0.22, "water": 0.94, "evolve_steps": 5,
                        "points": [
                            [420, 515, 0.35], [475, 455, 0.65], [535, 395, 0.85], [600, 345, 0.95],
                            [665, 322, 0.92], [735, 348, 0.80], [805, 368, 0.72], [875, 328, 0.88],
                            [945, 286, 0.95], [1015, 305, 0.85], [1090, 365, 0.68], [1175, 440, 0.35]
                        ]
                    },
                    // 中景青黛山脊（柔和起伏）
                    {
                        "start_frame": 22, "draw_frames": 24,
                        "size_px": 38.0, "brush_name": "maobi-yanghao-wash",
                        "pigment_type": "pine_soot",
                        "tip_rgb": [24, 28, 28], "belly_rgb": [66, 72, 70],
                        "tip_ink": 0.82, "belly_ink": 0.42, "water": 0.84, "evolve_steps": 4,
                        "points": [
                            [465, 575, 0.45], [540, 520, 0.78], [620, 468, 0.92], [705, 432, 0.90],
                            [790, 425, 0.85], [875, 452, 0.78], [960, 488, 0.72], [1050, 515, 0.58], [1145, 535, 0.32]
                        ]
                    },
                    // 墨竹主竿（优雅微弧）
                    {
                        "start_frame": 42, "draw_frames": 18,
                        "size_px": 14.0, "brush_name": "maobi-langhao-line",
                        "pigment_type": "pine_soot",
                        "tip_rgb": [16, 18, 18], "belly_rgb": [36, 40, 38],
                        "tip_ink": 0.92, "belly_ink": 0.65, "water": 0.66, "evolve_steps": 2,
                        "points": [
                            [990, 665, 0.88], [982, 560, 0.82], [984, 450, 0.76], [998, 340, 0.68], [1024, 225, 0.52]
                        ]
                    },
                    // 飞白竹叶组（左撇二叶 + 右撇二叶）
                    {
                        "start_frame": 56, "draw_frames": 10,
                        "size_px": 16.0, "brush_name": "maobi-langhao-line",
                        "pigment_type": "pine_soot",
                        "tip_rgb": [16, 18, 18], "belly_rgb": [42, 46, 44],
                        "tip_ink": 0.90, "belly_ink": 0.50, "water": 0.70, "evolve_steps": 2,
                        "points": [
                            [996, 358, 0.85], [935, 326, 0.72], [868, 336, 0.35], [824, 355, 0.15]
                        ]
                    },
                    {
                        "start_frame": 62, "draw_frames": 10,
                        "size_px": 14.0, "brush_name": "maobi-langhao-line",
                        "pigment_type": "pine_soot",
                        "tip_rgb": [18, 20, 20], "belly_rgb": [46, 50, 48],
                        "tip_ink": 0.88, "belly_ink": 0.48, "water": 0.72, "evolve_steps": 2,
                        "points": [
                            [994, 362, 0.80], [925, 368, 0.65], [860, 402, 0.22]
                        ]
                    },
                    {
                        "start_frame": 68, "draw_frames": 10,
                        "size_px": 14.0, "brush_name": "maobi-langhao-line",
                        "pigment_type": "pine_soot",
                        "tip_rgb": [18, 20, 20], "belly_rgb": [44, 48, 46],
                        "tip_ink": 0.86, "belly_ink": 0.46, "water": 0.72, "evolve_steps": 2,
                        "points": [
                            [1014, 272, 0.80], [1072, 248, 0.68], [1135, 265, 0.20]
                        ]
                    },
                    {
                        "start_frame": 73, "draw_frames": 10,
                        "size_px": 13.0, "brush_name": "maobi-langhao-line",
                        "pigment_type": "pine_soot",
                        "tip_rgb": [20, 22, 22], "belly_rgb": [48, 52, 50],
                        "tip_ink": 0.84, "belly_ink": 0.44, "water": 0.74, "evolve_steps": 2,
                        "points": [
                            [1012, 276, 0.78], [1078, 294, 0.62], [1132, 330, 0.18]
                        ]
                    }
                ]
            },
            // 左侧现代极简文案 + 竖排题跋
            {
                "track_id": "s5_eyebrow",
                "kind": "text", "z_index": 26,
                "text": "03 / 真物理水墨 · FLUID INK",
                "x": 84, "y": 102, "font_size": 20, "font_family": "sans-regular",
                "color": [138, 52, 42, 235], "align": "left", "letter_spacing": 3.0
            },
            {
                "track_id": "s5_head",
                "kind": "text", "z_index": 26,
                "text": "偃师是……\n懂生宣、懂水墨的\n流体画室。",
                "x": 84, "y": 156, "font_size": 48, "font_family": "serif-bold",
                "color": [22, 24, 24, 255], "align": "left", "line_height": 1.35,
                "stagger_mode": "fade_up", "stagger_start_frame": 4, "stagger_delay_frames": 1.5
            },
            {
                "track_id": "s5_sub",
                "kind": "text", "z_index": 26,
                "text": "实时流体力学模拟宣纸毛细渗透。\n落笔生韵，湿墨自然晕染。",
                "x": 84, "y": 405, "font_size": 23, "font_family": "sans-regular",
                "color": [78, 76, 70, 240], "align": "left", "line_height": 1.55
            },
            // 朱砂闲章
            {
                "track_id": "s5_seal",
                "kind": "static_shapes", "z_index": 28, "in_frame": 66, "out_frame": 108,
                "shapes": [
                    { "type": "rounded_rect", "x": 1152.0, "y": 118.0, "w": 42.0, "h": 42.0, "radius": 5.0, "fill": [188, 42, 34, 235] }
                ],
                "keyframes": [
                    { "frame": 66, "sx": 1.25, "sy": 1.25, "pivot_x": 1173, "pivot_y": 139, "opacity": 0.0 },
                    { "frame": 74, "sx": 1.0, "sy": 1.0, "pivot_x": 1173, "pivot_y": 139, "opacity": 1.0, "easing": "spring" }
                ]
            },
            {
                "track_id": "s5_seal_txt",
                "kind": "text", "z_index": 30, "in_frame": 68, "out_frame": 108,
                "text": "偃",
                "x": 1173, "y": 124, "font_size": 24, "font_family": "serif-bold",
                "color": [248, 243, 234, 255], "align": "center"
            }
        ]
    }));

    // =========================================================================
    // SHOT 6 (108 frames / 4.5s): 偃师是…… 古典油画工坊（真实 Yanshi AI 油画 + 聚光灯）
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_6_oil",
        "title": "Shot 6 - Classical Oil Painting Studio",
        "width": W, "height": H, "fps": FPS, "total_frames": 108,
        "background_rgba": [14, 15, 20, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": {
            "contrast": 1.06,
            "warmth": 0.06,
            "bloom_strength": 0.16,
            "bloom_threshold": 0.76,
            "vignette_strength": 0.34
        },
        "camera_keyframes": [
            { "frame": 0, "x": "50%", "y": "50%", "zoom": 1.0 },
            { "frame": 107, "x": 656, "y": 356, "zoom": 1.05, "easing": "ease_in_out_cubic" }
        ],
        "tracks": [
            // 博物馆暖光扫射
            {
                "track_id": "s6_spot",
                "kind": "point_light", "z_index": 35, "blend_mode": "screen",
                "x": 860, "y": 240, "radius": 460,
                "color": [255, 224, 172, 130], "intensity": 0.62,
                "flicker_hz": 0.0, "flicker_amp": 0.0,
                "keyframes": [
                    { "frame": 0, "tx": -100.0 },
                    { "frame": 107, "tx": 90.0, "easing": "ease_in_out_cubic" }
                ]
            },
            // 画作 1（远景偏左，真实 Yanshi AI 绘制 Degas 风格古典油画）
            {
                "track_id": "s6_oil_bg_frame",
                "kind": "static_shapes", "z_index": 10, "parallax_factor": 0.85,
                "shapes": [
                    { "type": "rounded_rect", "x": 548.0, "y": 98.0, "w": 392.0, "h": 460.0, "radius": 10.0, "fill": [30, 27, 24, 255], "stroke": [195, 162, 108, 180], "stroke_width": 2.5 }
                ]
            },
            {
                "track_id": "s6_oil_1",
                "z_index": 12, "parallax_factor": 0.85,
                "image_path": img_oil_1,
                "dst_rect": [562.0, 112.0, 364.0, 432.0],
                "effects": {
                    "drop_shadow": { "dx": 0.0, "dy": 14.0, "blur_px": 18.0, "color": [0, 0, 0, 175] }
                }
            },
            // 画作 2（前景偏右，2.5D 视差交叠）
            {
                "track_id": "s6_oil_fg_frame",
                "kind": "static_shapes", "z_index": 18, "parallax_factor": 1.15,
                "shapes": [
                    { "type": "rounded_rect", "x": 774.0, "y": 248.0, "w": 436.0, "h": 368.0, "radius": 10.0, "fill": [30, 27, 24, 255], "stroke": [220, 188, 128, 220], "stroke_width": 3.0 }
                ],
                "keyframes": [
                    { "frame": 0, "ty": 28.0, "opacity": 0.0 },
                    { "frame": 22, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s6_oil_2",
                "z_index": 20, "parallax_factor": 1.15,
                "image_path": img_oil_2,
                "dst_rect": [788.0, 262.0, 408.0, 340.0],
                "effects": {
                    "light_sweep": { "angle_deg": 24.0, "width_px": 72.0, "intensity": 0.35, "start_frame": 24, "end_frame": 84, "repeat": false }
                },
                "keyframes": [
                    { "frame": 0, "ty": 28.0, "opacity": 0.0 },
                    { "frame": 22, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            // 左侧文字
            {
                "track_id": "s6_eyebrow",
                "kind": "text", "z_index": 30,
                "text": "04 / 古典油画 · IMPASTO OIL",
                "x": 84, "y": 124, "font_size": 20, "font_family": "sans-regular",
                "color": [228, 195, 135, 245], "align": "left", "letter_spacing": 3.0
            },
            {
                "track_id": "s6_head",
                "kind": "text", "z_index": 30,
                "text": "偃师是……\n有厚涂与罩染的\n古典油画工坊。",
                "x": 84, "y": 178, "font_size": 48, "font_family": "serif-bold",
                "color": [248, 245, 238, 255], "align": "left", "line_height": 1.35,
                "stagger_mode": "fade_up", "stagger_start_frame": 4, "stagger_delay_frames": 1.4
            },
            {
                "track_id": "s6_sub",
                "kind": "text", "z_index": 30,
                "text": "右侧两幅油画，全部由 AI 驱动\n偃师画笔逐笔绘制，零位图贴图。",
                "x": 84, "y": 420, "font_size": 22, "font_family": "sans-regular",
                "color": [182, 186, 198, 240], "align": "left", "line_height": 1.55
            }
        ]
    }));

    // =========================================================================
    // SHOT 7 (108 frames / 4.5s): 终极反转（Apple "One More Thing"）
    // 「甚至，你正在看的这部宣传片——也是由偃师逐帧渲染的。」+ 深色时间轴 UI
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_7_meta",
        "title": "Shot 7 - Made with Yanshi",
        "width": W, "height": H, "fps": FPS, "total_frames": 108,
        "background_rgba": [7, 8, 12, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": {
            "contrast": 1.06,
            "bloom_strength": 0.24,
            "bloom_threshold": 0.72,
            "bloom_radius": 14,
            "vignette_strength": 0.28
        },
        "tracks": [
            {
                "track_id": "s7_glow",
                "kind": "point_light", "z_index": 4, "blend_mode": "screen",
                "x": "50%", "y": 290, "radius": 440,
                "color": [80, 165, 255, 130], "intensity": 0.68,
                "flicker_hz": 0.0, "flicker_amp": 0.0
            },
            {
                "track_id": "s7_eyebrow",
                "kind": "text", "z_index": 25,
                "text": "ONE MORE THING",
                "x": "50%", "y": 115, "font_size": 20, "font_family": "sans-regular",
                "color": [100, 210, 255, 240], "align": "center", "letter_spacing": 6.0,
                "keyframes": [
                    { "frame": 0, "opacity": 0.0 },
                    { "frame": 12, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s7_line1",
                "kind": "text", "z_index": 26,
                "text": "甚至，你正在看的这部宣传片",
                "x": "50%", "y": 182, "font_size": 58, "font_family": "sans-bold",
                "color": [248, 250, 255, 255], "align": "center",
                "stagger_mode": "clip_slide_up", "stagger_start_frame": 6, "stagger_delay_frames": 1.2
            },
            {
                "track_id": "s7_line2",
                "kind": "text", "z_index": 26, "in_frame": 34, "out_frame": 108,
                "text": "也是由偃师逐帧渲染的。",
                "x": "50%", "y": 268, "font_size": 62, "font_family": "sans-bold",
                "color": [110, 214, 255, 255], "align": "center",
                "fill_gradient": [
                    { "pos": 0.0, "color": "#74D4FF" },
                    { "pos": 0.55, "color": "#A78BFA" },
                    { "pos": 1.0, "color": "#F9A8D4" }
                ],
                "gradient_angle_deg": 0.0,
                "keyframes": [
                    { "frame": 34, "ty": 22.0, "opacity": 0.0 },
                    { "frame": 48, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            // 底部 Apple Pro 深色时间轴 UI 面板（展现多轨道关键帧与实时播放头）
            {
                "track_id": "s7_timeline_ui",
                "kind": "static_shapes", "z_index": 18, "in_frame": 38, "out_frame": 108,
                "shapes": [
                    { "type": "rounded_rect", "x": 140.0, "y": 405.0, "w": 1000.0, "h": 220.0, "radius": 18.0, "fill": [20, 23, 32, 245], "stroke": [58, 66, 86, 220], "stroke_width": 2.0 },
                    // 4 条轨道色条
                    { "type": "rounded_rect", "x": 280.0, "y": 438.0, "w": 220.0, "h": 28.0, "radius": 7.0, "fill": [52, 132, 255, 220] },
                    { "type": "rounded_rect", "x": 512.0, "y": 438.0, "w": 290.0, "h": 28.0, "radius": 7.0, "fill": [139, 92, 246, 220] },
                    { "type": "rounded_rect", "x": 814.0, "y": 438.0, "w": 285.0, "h": 28.0, "radius": 7.0, "fill": [236, 72, 153, 215] },
                    { "type": "rounded_rect", "x": 320.0, "y": 482.0, "w": 410.0, "h": 28.0, "radius": 7.0, "fill": [245, 158, 11, 215] },
                    { "type": "rounded_rect", "x": 744.0, "y": 482.0, "w": 320.0, "h": 28.0, "radius": 7.0, "fill": [16, 185, 129, 215] },
                    { "type": "rounded_rect", "x": 280.0, "y": 526.0, "w": 780.0, "h": 28.0, "radius": 7.0, "fill": [56, 189, 248, 185] },
                    { "type": "rounded_rect", "x": 280.0, "y": 570.0, "w": 640.0, "h": 24.0, "radius": 6.0, "fill": [148, 163, 184, 150] }
                ],
                "keyframes": [
                    { "frame": 38, "ty": 34.0, "opacity": 0.0 },
                    { "frame": 54, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s7_track_labels",
                "kind": "text", "z_index": 22, "in_frame": 42, "out_frame": 108,
                "text": "CAMERA 2.5D\nINK PHYSICS\nVECTOR MORPH\nPOST GRADE",
                "x": 168, "y": 442, "font_size": 15, "font_family": "sans-regular",
                "color": [152, 162, 182, 235], "align": "left", "line_height": 2.95
            },
            // 实时扫过的青白色播放头
            {
                "track_id": "s7_playhead",
                "kind": "static_shapes", "z_index": 30, "in_frame": 44, "out_frame": 108,
                "shapes": [
                    { "type": "polyline", "points": [[280, 412], [280, 618]], "start_width": 3.0, "end_width": 3.0, "color": [255, 255, 255, 255] },
                    { "type": "circle", "cx": 280.0, "cy": 414.0, "radius": 6.0, "fill": [255, 59, 48, 255] }
                ],
                "keyframes": [
                    { "frame": 44, "tx": 0.0 },
                    { "frame": 106, "tx": 800.0, "easing": "linear" }
                ]
            }
        ]
    }));

    // =========================================================================
    // SHOT 8 (96 frames / 4.0s): 品牌终幕「偃师 Yanshi」
    // =========================================================================
    mcp(&registry, &mut ctx, "create_animation", json!({
        "doc_id": "shot_8_finale",
        "title": "Shot 8 - Yanshi Brand Finale",
        "width": W, "height": H, "fps": FPS, "total_frames": 96,
        "background_rgba": [9, 10, 14, 255],
        "paper_lock": "none", "paper_grain_strength": 0.0,
        "post_process": {
            "contrast": 1.05,
            "bloom_strength": 0.28,
            "bloom_threshold": 0.70,
            "bloom_radius": 16,
            "vignette_strength": 0.28
        },
        "tracks": [
            {
                "track_id": "s8_ambient",
                "kind": "point_light", "z_index": 4, "blend_mode": "screen",
                "x": "50%", "y": 270, "radius": 420,
                "color": [235, 200, 145, 130], "intensity": 0.65,
                "flicker_hz": 0.0, "flicker_amp": 0.0
            },
            {
                "track_id": "s8_logo",
                "z_index": 18,
                "image_path": img_logo,
                "dst_rect": [556.0, 128.0, 168.0, 168.0],
                "effects": {
                    "light_sweep": { "angle_deg": 28.0, "width_px": 56.0, "intensity": 0.52, "start_frame": 18, "end_frame": 62, "repeat": false }
                },
                "keyframes": [
                    { "frame": 0, "sx": 0.86, "sy": 0.86, "pivot_x": 640, "pivot_y": 212, "opacity": 0.0 },
                    { "frame": 22, "sx": 1.0, "sy": 1.0, "pivot_x": 640, "pivot_y": 212, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s8_brand",
                "kind": "text", "z_index": 24,
                "text": "偃师  Yanshi",
                "x": "50%", "y": 332, "font_size": 76, "font_family": "sans-bold",
                "color": [250, 250, 252, 255], "align": "center", "letter_spacing": 4.0,
                "stagger_mode": "fade_up", "stagger_start_frame": 14, "stagger_delay_frames": 1.4
            },
            {
                "track_id": "s8_tagline",
                "kind": "text", "z_index": 24,
                "text": "为人类与 AI 共创而生的原生创作引擎",
                "x": "50%", "y": 442, "font_size": 30, "font_family": "sans-regular",
                "color": [182, 186, 198, 245], "align": "center", "letter_spacing": 2.5,
                "keyframes": [
                    { "frame": 28, "ty": 14.0, "opacity": 0.0 },
                    { "frame": 44, "ty": 0.0, "opacity": 1.0, "easing": "apple_ease" }
                ]
            },
            {
                "track_id": "s8_url",
                "kind": "text", "z_index": 24,
                "text": "yanshi-online.wangda.today",
                "x": "50%", "y": 546, "font_size": 22, "font_family": "sans-regular",
                "color": [110, 210, 255, 225], "align": "center", "letter_spacing": 2.0,
                "keyframes": [
                    { "frame": 42, "opacity": 0.0 },
                    { "frame": 58, "opacity": 1.0, "easing": "apple_ease" }
                ]
            }
        ]
    }));

    // =========================================================================
    // 导出各幕关键帧审图联系表 + 通过 MCP `export_animation_video(shot_sequence)` 串片导出成片
    // =========================================================================
    let shot_ids = [
        ("shot_1_question", "fade_black", 10),
        ("shot_2_legend", "fade_black", 12),
        ("shot_3_lightroom", "blur_slide", 10),
        ("shot_4_svg", "ink_wash_wipe", 12),
        ("shot_5_ink", "fade_black", 12),
        ("shot_6_oil", "fade_black", 10),
        ("shot_7_meta", "fade_black", 12),
        ("shot_8_finale", "fade_black", 14),
    ];

    // 先导出每幕代表帧（便于快速视觉 QA）
    let qa_dir = out_dir.join("promo_qa");
    std::fs::create_dir_all(&qa_dir).expect("qa_dir");
    for (sid, _, _) in &shot_ids {
        let qa_path = qa_dir.join(format!("{sid}_sheet.png"));
        let _ = mcp(&registry, &mut ctx, "render_animation_frame", json!({
            "doc_id": sid,
            "contact_sheet": true,
            "samples": 4,
            "cols": 2,
            "thumb_max_w": 360,
            "want_image": false,
            "output_path": qa_path.to_string_lossy()
        }));
    }

    let mp4_path = out_dir.join("yanshi_apple_promo.mp4");
    let cache_dir = std::env::temp_dir().join("yanshi_promo_shot_cache");
    let shots_json: Vec<Value> = shot_ids
        .iter()
        .map(|(sid, tr_kind, dur)| {
            json!({
                "id": sid,
                "doc_id": sid,
                "transition_out": {
                    "kind": tr_kind,
                    "duration_frames": dur
                }
            })
        })
        .collect();

    let exp = mcp(&registry, &mut ctx, "export_animation_video", json!({
        "path": mp4_path.to_string_lossy(),
        "format": "mp4",
        "crf": 18,
        "cache_dir": cache_dir.to_string_lossy(),
        "shot_sequence": {
            "title": "Meet Yanshi — 什么是偃师",
            "width": W,
            "height": H,
            "fps": FPS,
            "shots": shots_json
        }
    }));

    println!("=== PROMO EXPORT REPORT ===\n{}", serde_json::to_string_pretty(&exp).unwrap());
}
