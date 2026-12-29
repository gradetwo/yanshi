//! 时间轴、曝光表（Exposure Sheet）、图层轨道与洋葱皮配置。

use serde::{Deserialize, Serialize};

use crate::atmosphere_and_gauges::GaugeKind;

use crate::camera::Camera2D;
use crate::keyframe::{AnimTrack, Easing, Transform2D};
use crate::rig::Rig2D;
use crate::text_and_fx::{CastShadow, LayerEffects, ParticleKind, RimLight, TextAlign, TextStaggerMode};

/// 传统动画曝光表拍数（1拍1 / 1拍2 / 1拍3 / 自定义保持帧数）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ExposureMode {
    /// 一拍一（每帧更新，24fps 丝滑运镜/流体演化）。
    #[default]
    OnOnes,
    /// 一拍二（每 2 帧更新一次原画，经典手绘水墨/赛璐璐韵律）。
    OnTwos,
    /// 一拍三（每 3 帧更新一次原画）。
    OnThrees,
    /// 自定义每 `hold` 帧保持同一画面。
    Custom { hold: u32 },
}

impl ExposureMode {
    /// 将连续时间轴帧号映射为曝光表量化后的有效帧号。
    #[must_use]
    pub fn quantize_frame(self, frame: u32) -> u32 {
        let step = match self {
            Self::OnOnes => 1,
            Self::OnTwos => 2,
            Self::OnThrees => 3,
            Self::Custom { hold } => hold.max(1),
        };
        (frame / step) * step
    }
}

/// 逐帧序列循环模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LoopMode {
    #[default]
    HoldLast,
    Loop,
    PingPong,
}

/// 图层混合模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BlendMode {
    /// 标准 Alpha 覆盖。
    #[default]
    SrcOver,
    /// 正片叠底（水墨透明层叠在生宣纸上的天然模式）。
    Multiply,
    /// 滤色（适合水波反光、高光粒子）。
    Screen,
    /// 线性减淡/叠加发光（适合扫光、镜头光斑、高光轮廓）。
    Add,
    /// 叠加混合（增强明暗对比与材质反差）。
    Overlay,
    /// 柔光混合（柔和影棚补光与氛围色晕，不爆高光）。
    SoftLight,
    /// 变暗（逐通道取最小，适合线稿叠加与暗部锁边）。
    Darken,
    /// 变亮（逐通道取最大，适合高光/星光通道合成）。
    Lighten,
    /// 颜色减淡（日漫强光晕、魔法火焰与逆光透射核心模式）。
    ColorDodge,
    /// 颜色加深（厚重暗部压色与焦墨烧灼感）。
    ColorBurn,
    /// 强光（高反差戏剧主光/轮廓光合成）。
    HardLight,
    /// 差值（反色标题动效、故障艺术与视觉差异对比）。
    Difference,
}

/// 轨道蒙版（Track Matte）采样通道模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MatteMode {
    /// 按蒙版轨道 Alpha 通道裁剪（默认）。
    #[default]
    Alpha,
    /// 按蒙版轨道 Rec.709 亮度（`Luma * Alpha`）裁剪，适合灰度渐变、墨韵晕染与烧灼转场。
    Luma,
}

/// 宣纸纹理空间锁定策略（解决水墨动画帧间纸纹闪烁问题）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PaperLockMode {
    /// 屏幕空间锁纸（上美影传统赛璐璐叠宣纸质感，运镜时纸纹零闪烁）。
    #[default]
    ScreenSpace,
    /// 世界空间锁纸（镜头移动时纸纹随画卷一起平移）。
    WorldSpace,
    /// 无纸纹（透明/纯色背景，适合卡通或导出 Alpha 视频）。
    None,
}

/// 洋葱皮预览配置（前后帧半透明叠影，便于逐帧原画校对）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OnionSkinConfig {
    pub enabled: bool,
    pub prev_frames: u32,
    pub next_frames: u32,
    pub prev_tint: [u8; 3],
    pub next_tint: [u8; 3],
    pub max_opacity: f32,
}

impl Default for OnionSkinConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            prev_frames: 2,
            next_frames: 2,
            prev_tint: [40, 140, 220],
            next_tint: [220, 70, 70],
            max_opacity: 0.32,
        }
    }
}

/// 时间轴标记（供节拍对齐、分镜切换或后期配音/口型同步使用）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelineMarker {
    pub frame: u32,
    pub label: String,
    #[serde(default)]
    pub kind: String,
}

/// 矢量图元（用于静态背景、赛璐璐逐帧原画与矢量变形）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum VectorShape {
    Circle {
        cx: f32,
        cy: f32,
        radius: f32,
        fill: [u8; 4],
        #[serde(default)]
        stroke: Option<[u8; 4]>,
        #[serde(default)]
        stroke_width: f32,
    },
    Ellipse {
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        #[serde(default)]
        rot_deg: f32,
        fill: [u8; 4],
        #[serde(default)]
        stroke: Option<[u8; 4]>,
        #[serde(default)]
        stroke_width: f32,
    },
    Capsule {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        r0: f32,
        r1: f32,
        color: [u8; 4],
    },
    Polygon {
        points: Vec<[f32; 2]>,
        fill: [u8; 4],
        #[serde(default)]
        stroke: Option<[u8; 4]>,
        #[serde(default)]
        stroke_width: f32,
    },
    Polyline {
        points: Vec<[f32; 2]>,
        width_start: f32,
        width_end: f32,
        color: [u8; 4],
    },
    /// 抗锯齿等弧长虚线折线（支持地图路线、工程标注与流动蚂蚁线）。
    DashedPolyline {
        points: Vec<[f32; 2]>,
        width_start: f32,
        width_end: f32,
        color: [u8; 4],
        dash_length: f32,
        dash_gap: f32,
        #[serde(default)]
        dash_offset: f32,
    },
    /// 抗锯齿圆角矩形（适合产品广告卡片、按钮与标签）。
    RoundedRect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        #[serde(default)]
        rx: f32,
        fill: [u8; 4],
        #[serde(default)]
        stroke: Option<[u8; 4]>,
        #[serde(default)]
        stroke_width: f32,
    },
    /// 抗锯齿圆环/圆弧（适合产品广告光环、进度环与装饰圆弧）。
    Ring {
        cx: f32,
        cy: f32,
        radius: f32,
        thickness: f32,
        #[serde(default)]
        start_deg: f32,
        #[serde(default = "default_full_circle_deg")]
        end_deg: f32,
        fill: [u8; 4],
    },
    /// 程序化原生媒介手绘笔触（支持水墨/水彩/马克笔/油画/铅笔材质与 Trim Paths 实时运笔）。
    BrushStroke {
        points: Vec<[f32; 2]>,
        width: f32,
        color: [u8; 4],
        #[serde(default)]
        medium: BrushMedium,
        #[serde(default = "default_brush_seed")]
        seed: u32,
    },
    /// 压感变宽矢量描边（支持逐点宽度插值、起笔/收笔笔锋收尖与手绘边缘微糙，适合工笔线稿/木刻版画）。
    TaperedStroke {
        points: Vec<[f32; 2]>,
        /// 与 points 对齐的逐点宽度（若为空或不足则回退到最后值或 6.0）。
        #[serde(default)]
        widths: Vec<f32>,
        color: [u8; 4],
        #[serde(default)]
        closed: bool,
        /// 起笔收尖占比（0..0.45，默认 0.15）。
        #[serde(default = "default_taper_frac")]
        taper_start: f32,
        /// 收笔收尖占比（0..0.45，默认 0.15）。
        #[serde(default = "default_taper_frac")]
        taper_end: f32,
        /// 手绘边缘轻微粗糙扰动（0..1，默认 0.0）。
        #[serde(default)]
        roughness: f32,
        #[serde(default)]
        seed: u64,
    },
    /// 渐变填充多边形（支持线性与径向多色标渐变 + 抗锯齿描边，原生承接 SVG 渐变与商业矢量插画光影）。
    GradientPolygon {
        points: Vec<[f32; 2]>,
        /// 线性渐变起点 `[x0, y0]`，或径向渐变圆心 `[cx, cy]`。
        p0: [f32; 2],
        /// 线性渐变终点 `[x1, y1]`，或径向渐变外半径点 `[cx + r, cy]`。
        p1: [f32; 2],
        /// `false` = 线性渐变，`true` = 径向渐变。
        #[serde(default)]
        radial: bool,
        /// 多色标列表 `(offset 0..=1, [r, g, b, a])`。
        stops: Vec<(f32, [u8; 4])>,
        #[serde(default)]
        stroke: Option<[u8; 4]>,
        #[serde(default)]
        stroke_width: f32,
    },
}

fn default_taper_frac() -> f32 { 0.15 }

/// 程序化手绘动画媒介材质。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BrushMedium {
    /// 书法水墨（首尾笔锋提按 + 飞白枯笔丝痕）。
    #[default]
    Ink,
    /// 湿润水彩（柔和羽化 + 边缘水渍回流暗边）。
    Watercolor,
    /// 扁头马克笔（斜切笔头半透明叠色）。
    Marker,
    /// 厚涂油画（多股鬃毛肌理与微亮高光脊）。
    Oil,
    /// 石墨素描铅笔（纸纹噪点颗粒感）。
    Pencil,
}

fn default_brush_seed() -> u32 {
    42
}

fn default_full_circle_deg() -> f32 {
    360.0
}

/// 渐变类型（线性/径向聚光）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GradientKind {
    #[default]
    Linear,
    Radial,
    /// OKLCH 感知均匀色彩空间线性渐变（无发灰中间态）。
    LinearOklch,
    /// OKLCH 感知均匀色彩空间径向渐变。
    RadialOklch,
}

/// 渐变色标（位置 `0..=1` 与 RGBA8 颜色）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GradientStop {
    pub pos: f32,
    #[serde(deserialize_with = "crate::keyframe::deserialize_rgba4_flexible")]
    pub color: [u8; 4],
}

/// 赛璐璐单帧原画（可指定保持帧数 `hold`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CelFrame {
    pub hold: u32,
    pub shapes: Vec<VectorShape>,
}

/// 矢量变形关键帧（点列自动重采样对齐并插值）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MorphKeyframe {
    pub frame: f32,
    pub points: Vec<[f32; 2]>,
    pub fill: [u8; 4],
    #[serde(default)]
    pub stroke: Option<[u8; 4]>,
    #[serde(default)]
    pub stroke_width: f32,
    /// 本段形变缓动曲线（默认 `Easing::Linear` 保持向后兼容，推荐使用 `Easing::EaseInOutCubic` 获得有机流畅形变）。
    #[serde(default)]
    pub easing: Easing,
}

/// 水墨物理笔触片段（在指定时间区间落笔并逐帧晕染）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InkStrokeClip {
    /// 开始落笔的帧号。
    pub start_frame: u32,
    /// 逐帧书写持续帧数（`1` 表示瞬间落笔，`>1` 表示按帧逐步延长笔触）。
    #[serde(default = "default_one")]
    pub draw_frames: u32,
    /// 笔触路径点 `[x, y, pressure]`。
    pub points: Vec<[f32; 3]>,
    /// 笔刷像素宽度。
    pub size_px: f32,
    /// 笔刷名称（如 `"maobi-yanghao-wash"`, `"maobi-langhao"`）。
    #[serde(default = "default_brush_name")]
    pub brush_name: String,
    /// 笔锋墨色 RGB。
    pub tip_rgb: [u8; 3],
    /// 笔肚墨色 RGB。
    pub belly_rgb: [u8; 3],
    /// 笔锋墨浓度 `0..=1`。
    pub tip_ink: f32,
    /// 笔肚墨浓度 `0..=1`。
    pub belly_ink: f32,
    /// 含水量 `0..=1`。
    pub water: f32,
    /// 颜料名称（`"pine_soot"`, `"yan_zhi"`, `"hua_qing"`, `"teng_huang"`, `"zhe_shi"` 等）。
    #[serde(default = "default_pigment")]
    pub pigment_type: String,
    /// 落笔初始演进步数。
    #[serde(default = "default_evolve_steps")]
    pub evolve_steps: usize,
    /// 毛笔侧锋 X 倾角（`-1..=1`，默认 `0.0`）。
    #[serde(default)]
    pub tilt_x: f32,
    /// 毛笔侧锋 Y 倾角（`-1..=1`，默认 `0.12`）。
    #[serde(default = "default_ink_tilt_y")]
    pub tilt_y: f32,
    /// 非对称湿墨晕边羽化强度（`0..=1`，默认 `0.45`）。
    #[serde(default = "default_asymmetric_feather")]
    pub asymmetric_feather: f32,
    /// 泼墨湿润扩散门控（`true` 启用大水湿压湿泼墨晕染）。
    #[serde(default)]
    pub po_mo_wet_gate: bool,
    /// 启用笔腹蓄墨自然消耗（长笔自然出枯笔飞白）。
    #[serde(default)]
    pub use_reservoir: bool,
}

fn default_ink_tilt_y() -> f32 {
    0.12
}

fn default_asymmetric_feather() -> f32 {
    0.45
}

impl Default for InkStrokeClip {
    fn default() -> Self {
        Self {
            start_frame: 0,
            draw_frames: 1,
            points: Vec::new(),
            size_px: 28.0,
            brush_name: default_brush_name(),
            tip_rgb: [20, 22, 20],
            belly_rgb: [48, 54, 50],
            tip_ink: 0.80,
            belly_ink: 0.45,
            water: 0.86,
            pigment_type: default_pigment(),
            evolve_steps: default_evolve_steps(),
            tilt_x: 0.0,
            tilt_y: default_ink_tilt_y(),
            asymmetric_feather: default_asymmetric_feather(),
            po_mo_wet_gate: false,
            use_reservoir: false,
        }
    }
}

fn default_one() -> u32 {
    1
}

fn default_brush_name() -> String {
    "maobi-yanghao-wash".to_owned()
}

fn default_pigment() -> String {
    "pine_soot".to_owned()
}

fn default_evolve_steps() -> usize {
    2
}

/// 轨道内容类型。
/// 角色部件替换槽位资源（支持矢量图形或位图切图，适合口型/眨眼/手势切换）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "asset_kind", rename_all = "snake_case")]
pub enum SlotAsset {
    Shapes {
        shapes: Vec<VectorShape>,
    },
    Bitmap {
        #[serde(default)]
        file_path: Option<String>,
        #[serde(default)]
        rgba_b64: Option<String>,
        #[serde(default)]
        width: u32,
        #[serde(default)]
        height: u32,
    },
}

/// 部件替换时间点（在 `frame` 帧切换至指定 `slot` 名称）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SlotCue {
    pub frame: f32,
    pub slot: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TrackKind {
    /// 元素组容器（本身不绘制像素，其平移/旋转/缩放/不透明度会递归继承给所有子元素与子组）。
    Group,
    /// 位图贴图图层（可直接承接偃师画布/图层渲染结果，支持任意平移、旋转、缩放与元素组继承）。
    BitmapRgba {
        #[serde(default)]
        width: u32,
        #[serde(default)]
        height: u32,
        /// 原始 RGBA8 或 PNG 字节的 Base64 编码（当提供 `file_path` 时可留空）。
        #[serde(default)]
        rgba_b64: String,
        /// 可选磁盘图像路径（PNG/JPG/WebP，避免长片 JSON Base64 膨胀）。
        #[serde(default)]
        file_path: Option<String>,
        /// 可选画布联动图层 ID（用于 Live-Link 刷新最新画布像素）。
        #[serde(default)]
        source_layer_id: Option<String>,
    },
    /// 磁盘位图逐帧序列轨（支持 PNG/JPG 目录扫描或显式路径列表，带 hold 与循环模式）。
    BitmapSequence {
        canvas_w: u32,
        canvas_h: u32,
        #[serde(default)]
        frames_dir: Option<String>,
        #[serde(default)]
        frame_paths: Vec<String>,
        #[serde(default = "default_one_u32")]
        hold: u32,
        #[serde(default)]
        loop_mode: LoopMode,
        #[serde(default)]
        start_frame_offset: u32,
        /// 可选非线性时间重映射曲线（时间轴帧号 → 源序列帧号，支持变速、定格、倒放）。
        #[serde(default)]
        time_remap: Option<AnimTrack<f32>>,
    },
    /// 外部视频片段轨（通过 ffmpeg 按帧率缓存抽帧，支持起止裁剪、倍速与循环）。
    VideoClip {
        canvas_w: u32,
        canvas_h: u32,
        path: String,
        #[serde(default)]
        trim_in_sec: f32,
        #[serde(default = "default_one_f32")]
        speed: f32,
        #[serde(default)]
        loop_mode: LoopMode,
        #[serde(default)]
        source_fps: Option<u32>,
        /// 可选非线性时间重映射曲线（时间轴帧号 → 源视频帧索引，支持慢动作/定格/倒放）。
        #[serde(default)]
        time_remap: Option<AnimTrack<f32>>,
    },
    /// 部件替换轨（Slot/Switch：口型 A/I/U/E/O、眨眼、表情与手势按帧瞬切）。
    SlotSwitch {
        canvas_w: u32,
        canvas_h: u32,
        slots: std::collections::BTreeMap<String, SlotAsset>,
        cues: Vec<SlotCue>,
        #[serde(default)]
        default_slot: Option<String>,
    },
    /// 嵌套预合成轨（Precomp：在子时间轴独立渲染完整工程，支持漫画分格裁切与时间偏移/变速）。
    Precomp {
        canvas_w: u32,
        canvas_h: u32,
        project: Box<AnimationProject>,
        #[serde(default)]
        time_offset: f32,
        #[serde(default = "default_one_f32")]
        time_scale: f32,
        #[serde(default)]
        clip_rect: Option<[f32; 4]>,
    },
    /// 可复用动画元件定义（借鉴 Adobe Animate Symbol / Toon Boom Template）：
    /// 本轨道不直接绘制，而是以 `track.id` 注册到元件库中，供任意数量的 `SymbolInstance` 轨道在任意帧、
    /// 任意位置/缩放/旋转/错切/水平翻转、变速或关键帧点播（`frame_override`）下无限复用。
    SymbolDef {
        canvas_w: u32,
        canvas_h: u32,
        /// 元件内部循环周期（帧数）。
        duration_frames: u32,
        /// 元件内部轨道列表（支持 Group、Rigged、Vector、Bitmap、Particles 等任意组合）。
        tracks: Vec<Track>,
    },
    /// 可复用元件实例：引用 `SymbolDef` 轨道的 `track.id`，独立控制变换、时间偏移、变速、循环或关键帧点播。
    SymbolInstance {
        /// 引用的 `SymbolDef` 轨道 ID。
        symbol_id: String,
        /// 实例在主时间轴上的起始时间偏移（帧，默认 0.0）。
        #[serde(default)]
        time_offset: f32,
        /// 播放倍率（1.0 = 原速，2.0 = 两倍速，-1.0 = 倒放，默认 1.0）。
        #[serde(default = "default_speed_scale")]
        speed_scale: f32,
        /// 循环模式（`Loop` / `PingPong` / `HoldLast`）。
        #[serde(default)]
        loop_mode: LoopMode,
        /// 可选内部帧号关键帧覆盖轨道（类似 Flash Graphic Symbol 帧选择器，可在任意关键帧定格/抽帧/倒放）。
        #[serde(default)]
        frame_override: Option<AnimTrack<f32>>,
    },
    /// 实景摇曳点光源轨（烛火、火盆、霓虹灯晕、LED 指示灯）。
    PointLight {
        canvas_w: u32,
        canvas_h: u32,
        x: f32,
        y: f32,
        #[serde(default = "default_light_radius")]
        radius: f32,
        #[serde(default = "default_light_color")]
        color: [u8; 4],
        #[serde(default = "default_one_f32")]
        intensity: f32,
        /// 可选光强关键帧曲线（非空时覆盖静态 `intensity`，支持烛火骤亮/灯笼渐灭/LED 脉冲）。
        #[serde(default)]
        intensity_keyframes: Option<AnimTrack<f32>>,
        #[serde(default = "default_flicker_hz")]
        flicker_hz: f32,
        #[serde(default = "default_flicker_amp")]
        flicker_amp: f32,
        #[serde(default = "default_falloff_pow")]
        falloff_power: f32,
        #[serde(default = "default_particle_seed")]
        seed: u64,
    },
    /// 流转烟雾 / 鬼雾 / 气场云雾轨（Domain-Warped fBM）。
    SmokeFlow {
        canvas_w: u32,
        canvas_h: u32,
        #[serde(default = "default_smoke_primary")]
        primary_color: [u8; 4],
        #[serde(default = "default_smoke_secondary")]
        secondary_color: [u8; 4],
        #[serde(default = "default_smoke_flow_x")]
        flow_x: f32,
        #[serde(default)]
        flow_y: f32,
        #[serde(default = "default_smoke_scale")]
        scale: f32,
        #[serde(default = "default_one_f32")]
        turbulence: f32,
        #[serde(default = "default_one_f32")]
        density: f32,
        #[serde(default)]
        region: Option<[f32; 4]>,
        #[serde(default = "default_particle_seed")]
        seed: u64,
    },
    /// 程序化复古仪表 / 合成器控件轨（VU 表、旋钮、CRT 示波器、进度条）。
    ProceduralGauge {
        canvas_w: u32,
        canvas_h: u32,
        #[serde(default)]
        gauge_kind: GaugeKind,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        value: AnimTrack<f32>,
        #[serde(default = "default_gauge_primary")]
        primary_color: [u8; 4],
        #[serde(default = "default_gauge_accent")]
        accent_color: [u8; 4],
        #[serde(default = "default_gauge_bg")]
        bg_color: [u8; 4],
        #[serde(default = "default_gauge_outline")]
        outline_color: [u8; 4],
        #[serde(default = "default_particle_seed")]
        seed: u64,
    },
    /// 物理垂悬线缆轨（模块化合成器跳线、电线、灯笼绳）。
    Cable {
        canvas_w: u32,
        canvas_h: u32,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        #[serde(default = "default_cable_sag")]
        sag_px: f32,
        #[serde(default = "default_cable_sway")]
        sway_amp: f32,
        #[serde(default = "default_cable_hz")]
        sway_hz: f32,
        #[serde(default = "default_cable_thick")]
        thickness: f32,
        #[serde(default = "default_gauge_accent")]
        color: [u8; 4],
        #[serde(default)]
        outline_color: Option<[u8; 4]>,
        #[serde(default = "default_particle_seed")]
        seed: u64,
    },
    /// 参数化 2.5D 分层人偶轨（Live2D / Inochi2D 架构：支持部件树、1D/2D 参数双线性网格形变、部件内 Alpha 裁切遮罩与摆锤物理）。
    Puppet25D {
        puppet: Box<crate::puppet25d::Puppet25D>,
    },
    /// Tier 2 3D 二次元三渲二（MToon 卡通着色 / VRM）透明通道合成轨，用于 360° 转身、步态与裙摆离心飞扬等大角度 3D 镜头。
    Npr3DClip {
        spec: crate::npr3d::Npr3DClipSpec,
    },
    /// Sakuga 冲击帧轨（仅在指定触发帧渲染 1–3 帧高反差黑白/反色/放射线剪影爆发）。
    ImpactFrame {
        params: crate::sakuga::ImpactFrameParams,
    },
    /// 日式赛璐璐二阶硬边特效轨（描边烟尘、锐角闪电、方向火花、中村丰方块碎石）。
    CelFx {
        params: crate::sakuga::CelFxParams,
    },
    /// 世界空间统一光影遮罩轨（铁丝网/百叶窗/树影 Gobo，推荐 `BlendMode::Multiply` 置于角色之上，把角色与背景焊入同一光影）。
    GoboShadow {
        canvas_w: u32,
        canvas_h: u32,
        #[serde(default)]
        pattern: crate::atmosphere_and_gauges::GoboPattern,
        #[serde(default = "default_gobo_angle")]
        angle_deg: f32,
        #[serde(default = "default_gobo_spacing")]
        spacing_px: f32,
        #[serde(default = "default_gobo_bar")]
        bar_width_px: f32,
        #[serde(default = "default_gobo_soft")]
        softness_px: f32,
        #[serde(default = "default_gobo_color")]
        shadow_color: [u8; 4],
        #[serde(default)]
        drift_speed: f32,
    },
    /// 体积光柱 / 丁达尔光束轨（适合暗室窗光、天降神光与领域展开氛围）。
    VolumetricRays {
        canvas_w: u32,
        canvas_h: u32,
        origin_x: f32,
        origin_y: f32,
        #[serde(default = "default_rays_angle")]
        angle_deg: f32,
        #[serde(default = "default_rays_spread")]
        spread_deg: f32,
        #[serde(default = "default_rays_count")]
        ray_count: u32,
        #[serde(default = "default_rays_len")]
        length: f32,
        #[serde(default = "default_rays_color")]
        color: [u8; 4],
        #[serde(default = "default_one_f32")]
        intensity: f32,
        #[serde(default = "default_rays_shimmer")]
        shimmer_hz: f32,
        #[serde(default = "default_rays_dust")]
        dust_strength: f32,
        #[serde(default = "default_particle_seed")]
        seed: u64,
    },
    /// 光学雨窗水珠与滑落水痕轨（内部折光高光 + 暗边 + 重力蜿蜒滑落水痕）。
    RainGlass {
        canvas_w: u32,
        canvas_h: u32,
        #[serde(default = "default_rain_drop_count")]
        drop_count: u32,
        #[serde(default = "default_one_f32")]
        speed: f32,
        #[serde(default = "default_rain_streak_len")]
        streak_length: f32,
        #[serde(default = "default_rain_refraction")]
        refraction_tint: [u8; 4],
        #[serde(default = "default_rain_bokeh")]
        bokeh_tint: [u8; 4],
        #[serde(default = "default_one_f32")]
        intensity: f32,
        #[serde(default = "default_particle_seed")]
        seed: u64,
    },
    /// 实时湿润路面/雨水河倒影轨（在当前 z_index 采样已合成画布，生成透视波纹与霓虹拉丝倒影）。
    WaterReflection {
        canvas_w: u32,
        canvas_h: u32,
        horizon_y: f32,
        #[serde(default = "default_ripple_amp")]
        ripple_amp: f32,
        #[serde(default = "default_ripple_freq")]
        ripple_freq: f32,
        #[serde(default = "default_one_f32")]
        ripple_speed: f32,
        #[serde(default = "default_water_tint")]
        tint: [u8; 4],
        #[serde(default = "default_water_refl")]
        reflection_strength: f32,
        #[serde(default = "default_water_sheen")]
        sheen_strength: f32,
    },
    /// 原生 SRT / ASS 双语字幕轨。
    Subtitle {
        canvas_w: u32,
        canvas_h: u32,
        #[serde(default)]
        srt_path: Option<String>,
        #[serde(default)]
        srt_content: Option<String>,
        #[serde(default = "default_sub_font_size")]
        font_size: f32,
        #[serde(default = "default_sub_sec_size")]
        secondary_font_size: f32,
        #[serde(default)]
        font_family: Option<String>,
        #[serde(default)]
        font_path: Option<String>,
        #[serde(default = "default_white_rgba")]
        color: [u8; 4],
        #[serde(default = "default_sub_sec_rgba")]
        secondary_color: [u8; 4],
        #[serde(default = "default_black_rgba_opt")]
        stroke_color: Option<[u8; 4]>,
        #[serde(default = "default_sub_stroke_w")]
        stroke_width: f32,
        #[serde(default)]
        bg_box_color: Option<[u8; 4]>,
        #[serde(default = "default_sub_margin_px")]
        bottom_margin_px: f32,
        #[serde(default = "default_sub_line_spacing")]
        line_spacing: f32,
    },
    /// 静态缓存图层（全片仅光栅化一次，适合远景/中景静态绘景）。
    StaticShapes {
        canvas_w: u32,
        canvas_h: u32,
        shapes: Vec<VectorShape>,
    },
    /// 赛璐璐逐帧动画轨（支持每帧 `hold` 与循环模式）。
    CelSequence {
        canvas_w: u32,
        canvas_h: u32,
        #[serde(default)]
        loop_mode: LoopMode,
        cels: Vec<CelFrame>,
    },
    /// 矢量路径形变补间轨（自动点列重采样对齐 + 闭合填充/描边插值）。
    VectorMorph {
        canvas_w: u32,
        canvas_h: u32,
        closed: bool,
        keyframes: Vec<MorphKeyframe>,
    },
    /// 2D 骨骼绑定角色轨（FK + 2-Bone IK）。
    Rigged {
        canvas_w: u32,
        canvas_h: u32,
        rig: Rig2D,
    },
    /// 真物理水墨演化轨（接入 `yanshi-ink-physics` 双相流体 + 实时湿墨晕染）。
    InkPhysics {
        canvas_w: u32,
        canvas_h: u32,
        seed: u64,
        /// `"xuan_raw"` / `"xuan_semi_sized"` / `"xuan_sized"`。
        #[serde(default = "default_paper_kind")]
        paper_kind: String,
        /// 是否启用帧间实时湿墨晕染推进。
        #[serde(default = "default_true")]
        live_wet_bloom: bool,
        /// 每帧推进的流体子步数。
        #[serde(default = "default_bloom_substeps")]
        bloom_substeps_per_frame: usize,
        /// 可选帧间轻微水流/云雾平流偏移（像素/帧）。
        #[serde(default)]
        advection_px_per_frame: [f32; 2],
        strokes: Vec<InkStrokeClip>,
    },
    /// 动态文字/题跋轨（真字体中英文渲染，支持横排/竖排国画题跋/逐字打字机/描边）。
    Text {
        canvas_w: u32,
        canvas_h: u32,
        text: String,
        x: f32,
        y: f32,
        #[serde(default = "default_font_size")]
        font_size: f32,
        #[serde(default)]
        font_family: Option<String>,
        #[serde(default)]
        font_path: Option<String>,
        color: [u8; 4],
        #[serde(default)]
        stroke_color: Option<[u8; 4]>,
        #[serde(default)]
        stroke_width: f32,
        #[serde(default)]
        align: TextAlign,
        #[serde(default)]
        vertical: bool,
        #[serde(default)]
        letter_spacing: f32,
        #[serde(default = "default_line_height")]
        line_height: f32,
        #[serde(default)]
        typewriter: bool,
        #[serde(default)]
        typewriter_start_frame: u32,
        #[serde(default = "default_typewriter_cps")]
        typewriter_chars_per_sec: f32,
        #[serde(default)]
        max_width: Option<f32>,
        #[serde(default)]
        stagger_mode: TextStaggerMode,
        #[serde(default)]
        stagger_start_frame: u32,
        #[serde(default = "default_stagger_delay")]
        stagger_delay_frames: f32,
        /// 可选路径文字折线点集（Text on a Path，沿弧长排布并按切线自动旋转字形）。
        #[serde(default)]
        path_points: Option<Vec<[f32; 2]>>,
        /// 可选文字渐变填充色标（如日漫招式字红金/蓝白渐变）。
        #[serde(default)]
        fill_gradient: Option<Vec<GradientStop>>,
        #[serde(default = "default_text_grad_angle")]
        gradient_angle_deg: f32,
        /// 可选第二层外描边颜色（日漫经典“白内描边 + 黑厚外描边”）。
        #[serde(default)]
        outer_stroke_color: Option<[u8; 4]>,
        #[serde(default)]
        outer_stroke_width: f32,
        /// 动漫动感斜切角（度，如 -12.0）。
        #[serde(default)]
        skew_x_deg: f32,
    },
    /// 确定性程序化粒子轨（水波涟漪/墨雾/花瓣/星芒/散景光斑/气泡）。
    Particles {
        canvas_w: u32,
        canvas_h: u32,
        #[serde(default)]
        particle_kind: ParticleKind,
        #[serde(default = "default_particle_seed")]
        seed: u64,
        #[serde(default = "default_particle_count")]
        count: u32,
        color: [u8; 4],
        #[serde(default)]
        secondary_color: Option<[u8; 4]>,
        #[serde(default = "default_min_size")]
        min_size: f32,
        #[serde(default = "default_max_size")]
        max_size: f32,
        #[serde(default = "default_speed")]
        speed_px_per_sec: f32,
        #[serde(default)]
        drift_x: f32,
        #[serde(default)]
        drift_y: f32,
        #[serde(default)]
        region: Option<[f32; 4]>,
        /// 自定义位图粒子文件路径（配合 `ParticleKind::CustomSprite`）。
        #[serde(default)]
        sprite_path: Option<String>,
        /// 自定义位图粒子 Base64（PNG 或 RGBA）。
        #[serde(default)]
        sprite_b64: Option<String>,
        /// 贴图粒子自转角速度（度/秒）。
        #[serde(default = "default_spin_dps")]
        spin_deg_per_sec: f32,
        /// 重力加速度（像素/秒²，正值向下抛物线坠落，如火星/水滴/落叶，默认 0）。
        #[serde(default)]
        gravity_y: f32,
        /// 涡流/湍流扰动振幅（像素，默认 0）。
        #[serde(default)]
        turbulence_amp: f32,
        /// 涡流/湍流频率（Hz，默认 1.5）。
        #[serde(default)]
        turbulence_freq: f32,
    },
    /// 程序化线性/径向渐变背景与聚光灯层（启动时预烘焙至静态缓存，零拷贝合成）。
    Gradient {
        canvas_w: u32,
        canvas_h: u32,
        #[serde(default)]
        gradient_kind: GradientKind,
        #[serde(default)]
        angle_deg: f32,
        #[serde(default)]
        center_x: f32,
        #[serde(default)]
        center_y: f32,
        #[serde(default)]
        radius: f32,
        stops: Vec<GradientStop>,
    },
}

fn default_font_size() -> f32 {
    32.0
}
fn default_line_height() -> f32 {
    1.28
}
fn default_typewriter_cps() -> f32 {
    12.0
}
fn default_stagger_delay() -> f32 {
    2.0
}
fn default_particle_seed() -> u64 {
    2026
}
fn default_particle_count() -> u32 {
    24
}
fn default_min_size() -> f32 {
    4.0
}
fn default_max_size() -> f32 {
    16.0
}
fn default_speed() -> f32 {
    24.0
}

fn default_paper_kind() -> String {
    "xuan_raw".to_owned()
}

fn default_true() -> bool {
    true
}

fn default_bloom_substeps() -> usize {
    1
}

/// 曲线运动路径（Catmull-Rom 平滑样条 + 等弧长采样 + 自动切线朝向）。
/// 适用于小蝌蚪游动、飞鸟、产品广告光束与元素组整体沿曲线运镜。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MotionPath {
    /// 控制点列表 `[x, y]`（至少 2 点）。
    pub points: Vec<[f32; 2]>,
    pub start_frame: f32,
    pub end_frame: f32,
    #[serde(default)]
    pub easing: Easing,
    /// true ⇒ 自动按路径切线方向旋转元素/元素组。
    #[serde(default)]
    pub auto_orient: bool,
    /// 自动朝向偏置角度（度，例如原画默认朝左时传 180）。
    #[serde(default)]
    pub orient_offset_deg: f32,
    /// 是否首尾循环。
    #[serde(default)]
    pub loop_path: bool,
}

impl MotionPath {
    /// 在 `frame` 时刻按弧长均匀采样路径位置 `(x, y)` 与可选切线角度（度）。
    #[must_use]
    pub fn sample(&self, frame: f32) -> Option<(f32, f32, Option<f32>)> {
        if self.points.len() < 2 {
            return None;
        }
        let span = (self.end_frame - self.start_frame).max(1e-4);
        let raw_t = if self.loop_path {
            ((frame - self.start_frame).rem_euclid(span)) / span
        } else {
            ((frame - self.start_frame) / span).clamp(0.0, 1.0)
        };
        let u = self.easing.eval(raw_t).clamp(0.0, 1.0);

        let n = self.points.len();
        let segs = n - 1;
        const SUBS_PER_SEG: usize = 24;
        let total_steps = segs * SUBS_PER_SEG;
        let mut samples = Vec::with_capacity(total_steps + 1);
        let mut cum_len = Vec::with_capacity(total_steps + 1);

        let mut prev = self.points[0];
        samples.push(prev);
        cum_len.push(0.0f32);
        let mut acc = 0.0f32;

        for s in 0..segs {
            let p0 = if s == 0 {
                self.points[0]
            } else {
                self.points[s - 1]
            };
            let p1 = self.points[s];
            let p2 = self.points[s + 1];
            let p3 = if s + 2 < n {
                self.points[s + 2]
            } else {
                self.points[n - 1]
            };
            for k in 1..=SUBS_PER_SEG {
                let t = k as f32 / SUBS_PER_SEG as f32;
                let pt = catmull_rom(p0, p1, p2, p3, t);
                let dx = pt[0] - prev[0];
                let dy = pt[1] - prev[1];
                acc += (dx * dx + dy * dy).sqrt();
                samples.push(pt);
                cum_len.push(acc);
                prev = pt;
            }
        }

        if acc < 1e-5 {
            let p = self.points[0];
            return Some((
                p[0],
                p[1],
                if self.auto_orient {
                    Some(self.orient_offset_deg)
                } else {
                    None
                },
            ));
        }

        let target_len = u * acc;
        let idx = cum_len.partition_point(|&l| l < target_len);
        let (pos, tangent) = if idx == 0 {
            let p0 = samples[0];
            let p1 = samples[1];
            (p0, [p1[0] - p0[0], p1[1] - p0[1]])
        } else if idx >= samples.len() {
            let last = samples.len() - 1;
            let p0 = samples[last - 1];
            let p1 = samples[last];
            (p1, [p1[0] - p0[0], p1[1] - p0[1]])
        } else {
            let l0 = cum_len[idx - 1];
            let l1 = cum_len[idx];
            let f = if (l1 - l0).abs() > 1e-6 {
                (target_len - l0) / (l1 - l0)
            } else {
                0.0
            };
            let p0 = samples[idx - 1];
            let p1 = samples[idx];
            let pos = [p0[0] + (p1[0] - p0[0]) * f, p0[1] + (p1[1] - p0[1]) * f];
            (pos, [p1[0] - p0[0], p1[1] - p0[1]])
        };

        let angle = if self.auto_orient {
            Some(libm::atan2f(tangent[1], tangent[0]).to_degrees() + self.orient_offset_deg)
        } else {
            None
        };
        Some((pos[0], pos[1], angle))
    }
}

#[inline]
fn catmull_rom(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2], t: f32) -> [f32; 2] {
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
    [x, y]
}

/// 轨道羽化揭示遮罩形状（用于中式手卷展开、广告扫光揭幕、卡通虹膜转场）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RevealKind {
    #[default]
    WipeRight,
    WipeLeft,
    WipeDown,
    WipeUp,
    IrisCircle,
    /// 从画幅中线向左右对称展开（水墨手卷 / 广告卡片居中揭幕）。
    ScrollUnroll,
    /// 12 点钟方向顺时针扇形扫描揭幕（表盘/雷达/转场）。
    ClockWipe,
    /// 45° 对角线斜切扫屏揭幕。
    DiagonalWipe,
    /// 水平百叶窗多条同步展开（8 条百叶）。
    BlindsHorizontal,
}

/// 轨道动画揭示遮罩配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RevealMask {
    #[serde(default)]
    pub kind: RevealKind,
    /// 揭示进度关键帧（`0.0` 全隐 → `1.0` 全显）。
    pub progress: AnimTrack<f32>,
    /// 羽化过渡宽度（像素，默认 `16.0`）。
    #[serde(default = "default_feather_px")]
    pub feather_px: f32,
    /// 是否反转遮罩。
    #[serde(default)]
    pub invert: bool,
}

fn default_feather_px() -> f32 {
    16.0
}

impl RevealMask {
    /// 简洁构造揭示遮罩（默认 `invert = false`）。
    #[must_use]
    pub fn new(kind: RevealKind, progress: AnimTrack<f32>, feather_px: f32) -> Self {
        Self {
            kind,
            progress,
            feather_px,
            invert: false,
        }
    }

    /// 快捷构造画卷展开遮罩（`RevealKind::ScrollUnroll`，默认 `invert = false`）。
    #[must_use]
    pub fn scroll_unroll(progress: AnimTrack<f32>, feather_px: f32) -> Self {
        Self::new(RevealKind::ScrollUnroll, progress, feather_px)
    }
}

/// 动画轨道定义。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub name: String,
    /// 父轨道 ID（`Some("group_id")` 继承父轨道变换；`Some("rig_track_id::bone_id")` 零误差锁定到指定 Rig2D 骨骼的世界矩阵以防拆件撕裂）。
    #[serde(default, alias = "parent")]
    pub parent_id: Option<String>,
    /// 图层排序（数值越大越靠前）。
    pub z_index: i32,
    /// 深度值（供景深模糊计算：负=远景，0=中景主平面，正=近景）。
    #[serde(default)]
    pub depth: f32,
    /// 多平面视差系数（0=锁屏，0.3=远景，1.0=主平面，1.4=前景）。
    #[serde(default = "default_parallax")]
    pub parallax_factor: f32,
    /// 是否锁定到屏幕空间（true 时完全免疫 Camera2D 平移与缩放，适合字幕、片头文字与 HUD 叠层）。
    #[serde(default)]
    pub screen_space: bool,
    #[serde(default)]
    pub blend_mode: BlendMode,
    #[serde(default)]
    pub exposure: ExposureMode,
    /// 轨道整体 2D 变换与不透明度关键帧。
    pub transform: AnimTrack<Transform2D>,
    #[serde(default = "default_true")]
    pub visible: bool,
    /// 可选轨道生效起始帧（含）；早于此帧自动隐藏并向下传递给子轨道。
    #[serde(default)]
    pub in_frame: Option<u32>,
    /// 可选轨道生效结束帧（含）；晚于此帧自动隐藏并向下传递给子轨道。
    #[serde(default)]
    pub out_frame: Option<u32>,
    /// 可选曲线运动路径（叠加在轨道变换之上，支持自动切线朝向）。
    #[serde(default)]
    pub motion_path: Option<MotionPath>,
    /// 可选羽化揭示遮罩（支持擦除、虹膜与手卷展开）。
    #[serde(default)]
    pub reveal_mask: Option<RevealMask>,
    /// 可选图层视觉特效（投影、外发光、独立模糊）。
    #[serde(default)]
    pub effects: LayerEffects,
    /// 可选程序化周期律动（正弦飘浮、摇曳、呼吸脉冲与匀速自转，免去手工打大量重复关键帧）。
    #[serde(default)]
    pub oscillate: Option<Oscillate2D>,
    /// 可选轨道 Alpha 蒙版（Track Matte）：引用另一轨道 ID 作为本轨道的裁剪遮罩（支持隐藏蒙版轨）。
    #[serde(default)]
    pub matte_track_id: Option<String>,
    /// true ⇒ 反向 Alpha 蒙版（抠除蒙版轨所在区域）。
    #[serde(default)]
    pub matte_inverted: bool,
    /// 可选轨道蒙版边缘软羽化半径（像素，0=硬边，>0.5 启用可分离羽化模糊）。
    #[serde(default)]
    pub matte_feather_px: f32,
    /// 轨道蒙版采样模式（`Alpha` 或 `Luma`，默认 `Alpha`）。
    #[serde(default)]
    pub matte_mode: MatteMode,
    /// 可选轨道级非线性时间重映射（输入时间轴帧 → 轨道内部采样帧，支持单轨变速坡道、定格与倒放）。
    #[serde(default)]
    pub time_remap: Option<AnimTrack<f32>>,
    /// 可选逐像素流体风场形变（让手绘原画中的围巾、发丝、芦苇、水面与云雾柔顺飘动）。
    #[serde(default)]
    pub wind_warp: Option<WindWarp>,
    pub content: TrackKind,
}

impl Track {
    /// 计算轨道在全局时间轴 `frame_f` 下的实际采样帧（先应用 `time_remap`，再按 `exposure` 拍数采样）。
    #[must_use]
    pub fn effective_frame(&self, frame_f: f32) -> f32 {
        let mapped = self
            .time_remap
            .as_ref()
            .map(|tr| tr.sample(frame_f).max(0.0))
            .unwrap_or(frame_f);
        match self.exposure {
            ExposureMode::OnOnes => mapped,
            other => other.quantize_frame(mapped.max(0.0).round() as u32) as f32,
        }
    }
}

impl Default for Track {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            parent_id: None,
            z_index: 0,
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
            matte_mode: MatteMode::Alpha,
            time_remap: None,
            wind_warp: None,
            content: TrackKind::Group,
        }
    }
}

/// 轨道程序化周期律动配置（叠加在关键帧变换之上，自动向下传递给子轨道）。
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Oscillate2D {
    #[serde(default)]
    pub tx_amp: f32,
    #[serde(default = "default_osc_hz")]
    pub tx_hz: f32,
    #[serde(default)]
    pub ty_amp: f32,
    #[serde(default = "default_osc_hz")]
    pub ty_hz: f32,
    #[serde(default)]
    pub rot_amp_deg: f32,
    #[serde(default = "default_osc_hz")]
    pub rot_hz: f32,
    #[serde(default)]
    pub scale_amp: f32,
    #[serde(default = "default_osc_hz")]
    pub scale_hz: f32,
    #[serde(default)]
    pub opacity_amp: f32,
    #[serde(default = "default_osc_hz")]
    pub opacity_hz: f32,
    /// 匀速旋转角速度（度/秒，适合光环旋转、齿轮或缓慢飘旋）。
    #[serde(default)]
    pub spin_deg_per_sec: f32,
    /// 初始相位偏移（度）。
    #[serde(default)]
    pub phase_deg: f32,
    /// 非周期有机平滑噪波位移振幅（像素，After Effects 风格 `wiggle()`，0 关闭）。
    #[serde(default)]
    pub wiggle_amp_px: f32,
    /// 非周期有机旋转抖动振幅（度，0 关闭）。
    #[serde(default)]
    pub wiggle_rot_deg: f32,
    /// 非周期有机缩放呼吸振幅（倍率增量，如 0.04 表示 ±4%，0 关闭）。
    #[serde(default)]
    pub wiggle_scale_amp: f32,
    /// 有机 Wiggle 基频（Hz，默认 1.2）。
    #[serde(default = "default_wiggle_hz")]
    pub wiggle_hz: f32,
    /// 有机 Wiggle 叠加倍频层数（1..=4，默认 2）。
    #[serde(default = "default_wiggle_octaves")]
    pub wiggle_octaves: u8,
    /// 有机 Wiggle 随机种子（默认 2026）。
    #[serde(default = "default_wiggle_seed")]
    pub wiggle_seed: u64,
}

fn default_osc_hz() -> f32 {
    0.5
}
fn default_wiggle_hz() -> f32 {
    1.2
}
fn default_wiggle_octaves() -> u8 {
    2
}
fn default_wiggle_seed() -> u64 {
    2026
}

impl Oscillate2D {
    /// 计算确定性多倍频 1D 平滑 fBm 噪波（输出约在 `[-1.0, 1.0]`）。
    #[must_use]
    pub fn fbm_wiggle_1d(t_sec: f32, hz: f32, octaves: u8, seed: u64) -> f32 {
        let octs = octaves.clamp(1, 4);
        let mut amp = 1.0f32;
        let mut freq = hz.clamp(0.05, 30.0);
        let mut sum = 0.0f32;
        let mut norm = 0.0f32;
        for o in 0..octs {
            let x = t_sec * freq + (o as f32) * 17.31;
            let i0 = x.floor() as i64;
            let f = x - x.floor();
            let u = f * f * (3.0 - 2.0 * f);
            let s = seed.wrapping_add((o as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let hash = |idx: i64| -> f32 {
                let mut h = (idx as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ s;
                h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                h = (h ^ (h >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                h ^= h >> 31;
                ((h & 0xFFFF) as f32 / 32767.5) - 1.0
            };
            let v = hash(i0) + (hash(i0 + 1) - hash(i0)) * u;
            sum += v * amp;
            norm += amp;
            amp *= 0.5;
            freq *= 2.03;
        }
        if norm > 1e-6 { sum / norm } else { 0.0 }
    }
}

/// 内置电影级 3D LUT 调色预设（`Copy` 枚举，便于零分配参与 `PostProcess` 关键帧插值）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorLutPreset {
    #[default]
    None,
    /// 好莱坞青橙调色（暗部偏冷青，高光偏暖橙）。
    TealOrange,
    /// 柯达 2383 胶片印片（柔和 S 曲线 + 温润肤色 + 略带青绿暗部）。
    Kodak2383,
    /// 吉卜力暖阳手绘感（明快暖黄绿与通透天空）。
    GhibliWarm,
    /// 高反差水墨宣纸单色调。
    InkMonochrome,
}

impl ColorLutPreset {
    /// 从字符串别名解析内置 3D LUT 预设。
    #[must_use]
    pub fn from_name(name: &str) -> Self {
        match name.trim().to_ascii_lowercase().as_str() {
            "teal_orange" | "teal-orange" | "cinema_teal_orange" => Self::TealOrange,
            "kodak_2383" | "kodak2383" | "film_2383" => Self::Kodak2383,
            "ghibli_warm" | "ghibli" | "anime_warm" => Self::GhibliWarm,
            "ink_monochrome" | "ink_bw" | "monochrome" => Self::InkMonochrome,
            _ => Self::None,
        }
    }

    /// 构造对应的 `ColorLut3D`（`None` 时返回 `None`）。
    #[must_use]
    pub fn build_lut(self) -> Option<ColorLut3D> {
        match self {
            Self::None => None,
            Self::TealOrange => Some(ColorLut3D::preset_teal_orange()),
            Self::Kodak2383 => Some(ColorLut3D::preset_kodak_2383()),
            Self::GhibliWarm => Some(ColorLut3D::preset_ghibli_warm()),
            Self::InkMonochrome => Some(ColorLut3D::preset_ink_monochrome()),
        }
    }
}

/// 3D 电影色彩查找表（支持标准 Adobe / DaVinci `.cube` 解析与三线性插值）。
#[derive(Debug, Clone, PartialEq)]
pub struct ColorLut3D {
    /// 立方体边长 `N`（常见 9 / 17 / 33）。
    pub size: usize,
    /// 按 `R` 最内层、`G` 中层、`B` 最外层排列的 `N^3` RGB 浮点条目（`0.0..=1.0`）。
    pub table: Vec<[f32; 3]>,
}

impl ColorLut3D {
    /// 解析标准 `.cube` 3D LUT 文本（支持 `TITLE`、`LUT_3D_SIZE`、`DOMAIN_MIN`/`DOMAIN_MAX` 与 `#` 注释）。
    pub fn from_cube_str(cube_text: &str) -> Result<Self, String> {
        let mut size: usize = 0;
        let mut table: Vec<[f32; 3]> = Vec::new();
        for raw in cube_text.lines() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix("LUT_3D_SIZE") {
                size = rest
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| format!("无效 LUT_3D_SIZE: {line}"))?;
                if !(2..=65).contains(&size) {
                    return Err(format!("LUT_3D_SIZE 超出合理范围 2..=65: {size}"));
                }
                table.reserve(size * size * size);
                continue;
            }
            if line.starts_with("TITLE")
                || line.starts_with("DOMAIN_MIN")
                || line.starts_with("DOMAIN_MAX")
                || line.starts_with("LUT_1D_SIZE")
            {
                continue;
            }
            let mut parts = line.split_whitespace();
            if let (Some(rs), Some(gs), Some(bs)) = (parts.next(), parts.next(), parts.next()) {
                if let (Ok(r), Ok(g), Ok(b)) = (rs.parse::<f32>(), gs.parse::<f32>(), bs.parse::<f32>()) {
                    table.push([r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0)]);
                }
            }
        }
        if size == 0 {
            return Err("缺少 LUT_3D_SIZE 声明".into());
        }
        let expected = size * size * size;
        if table.len() != expected {
            return Err(format!("LUT 条目数不匹配: 期望 {expected}，实际 {}", table.len()));
        }
        Ok(Self { size, table })
    }

    /// 按函数生成边长为 `size` 的程序化 3D LUT。
    #[must_use]
    pub fn from_fn(size: usize, f: impl Fn(f32, f32, f32) -> [f32; 3]) -> Self {
        let n = size.clamp(2, 33);
        let denom = (n - 1) as f32;
        let mut table = Vec::with_capacity(n * n * n);
        for bi in 0..n {
            let b = bi as f32 / denom;
            for gi in 0..n {
                let g = gi as f32 / denom;
                for ri in 0..n {
                    let r = ri as f32 / denom;
                    let [or, og, ob] = f(r, g, b);
                    table.push([or.clamp(0.0, 1.0), og.clamp(0.0, 1.0), ob.clamp(0.0, 1.0)]);
                }
            }
        }
        Self { size: n, table }
    }

    /// 内置电影青橙调色 LUT（Teal & Orange）。
    #[must_use]
    pub fn preset_teal_orange() -> Self {
        Self::from_fn(9, |r, g, b| {
            let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let sh = (1.0 - luma).powi(2);
            let hi = luma.powi(2);
            let nr = (r + hi * 0.14 - sh * 0.08).clamp(0.0, 1.0);
            let ng = (g + hi * 0.04 + sh * 0.03).clamp(0.0, 1.0);
            let nb = (b - hi * 0.10 + sh * 0.14).clamp(0.0, 1.0);
            [nr, ng, nb]
        })
    }

    /// 内置柯达 2383 胶片印片 LUT（柔和 S 曲线 + 温润肤色 + 略带青绿暗部）。
    #[must_use]
    pub fn preset_kodak_2383() -> Self {
        Self::from_fn(9, |r, g, b| {
            let s_curve = |x: f32| {
                let c = x.clamp(0.0, 1.0);
                (c * c * (3.0 - 2.0 * c)) * 0.45 + c * 0.55
            };
            let sr = s_curve(r);
            let sg = s_curve(g);
            let sb = s_curve(b);
            [
                (sr * 1.04 + 0.01).clamp(0.0, 1.0),
                (sg * 1.00 + 0.005).clamp(0.0, 1.0),
                (sb * 0.94 + 0.025).clamp(0.0, 1.0),
            ]
        })
    }

    /// 内置吉卜力暖阳手绘感 LUT（明快黄绿与柔和天青）。
    #[must_use]
    pub fn preset_ghibli_warm() -> Self {
        Self::from_fn(9, |r, g, b| {
            [
                (r * 1.05 + 0.02).clamp(0.0, 1.0),
                (g * 1.04 + 0.015).clamp(0.0, 1.0),
                (b * 0.96 + 0.01).clamp(0.0, 1.0),
            ]
        })
    }

    /// 内置高反差水墨单色宣纸 LUT。
    #[must_use]
    pub fn preset_ink_monochrome() -> Self {
        Self::from_fn(9, |r, g, b| {
            let y = (0.299 * r + 0.587 * g + 0.114 * b).clamp(0.0, 1.0);
            let c = ((y - 0.5) * 1.18 + 0.5).clamp(0.0, 1.0);
            [(c * 1.02).clamp(0.0, 1.0), (c * 1.00).clamp(0.0, 1.0), (c * 0.94).clamp(0.0, 1.0)]
        })
    }

    /// 三线性插值采样 3D LUT（输入输出均为 `0.0..=1.0`）。
    #[must_use]
    pub fn sample_trilinear(&self, r: f32, g: f32, b: f32) -> [f32; 3] {
        let n = self.size;
        if n < 2 || self.table.len() != n * n * n {
            return [r, g, b];
        }
        let max_f = (n - 1) as f32;
        let rf = r.clamp(0.0, 1.0) * max_f;
        let gf = g.clamp(0.0, 1.0) * max_f;
        let bf = b.clamp(0.0, 1.0) * max_f;
        let r0 = (rf.floor() as usize).min(n - 2);
        let g0 = (gf.floor() as usize).min(n - 2);
        let b0 = (bf.floor() as usize).min(n - 2);
        let dr = rf - r0 as f32;
        let dg = gf - g0 as f32;
        let db = bf - b0 as f32;
        let at = |ri: usize, gi: usize, bi: usize| -> [f32; 3] { self.table[(bi * n + gi) * n + ri] };
        let lerp3 = |a: [f32; 3], b: [f32; 3], t: f32| -> [f32; 3] {
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
        };
        let c00 = lerp3(at(r0, g0, b0), at(r0 + 1, g0, b0), dr);
        let c10 = lerp3(at(r0, g0 + 1, b0), at(r0 + 1, g0 + 1, b0), dr);
        let c01 = lerp3(at(r0, g0, b0 + 1), at(r0 + 1, g0, b0 + 1), dr);
        let c11 = lerp3(at(r0, g0 + 1, b0 + 1), at(r0 + 1, g0 + 1, b0 + 1), dr);
        let c0 = lerp3(c00, c10, dg);
        let c1 = lerp3(c01, c11, dg);
        lerp3(c0, c1, db)
    }
}

/// 电影级全局后期处理（暗角、调色与程序化镜头震动）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PostProcess {
    /// 暗角强度 `0..=1`（0=关闭）。
    #[serde(default)]
    pub vignette_strength: f32,
    /// 暗角羽化柔和度 `0.1..=1.0`（默认 `0.55`）。
    #[serde(default = "default_vignette_softness")]
    pub vignette_softness: f32,
    /// 对比度倍率（默认 `1.0`，建议 `0.7..=1.4`）。
    #[serde(default = "default_one_f32")]
    pub contrast: f32,
    /// 饱和度倍率（默认 `1.0`，`0.0` 为水墨黑白，`1.2` 为广告高饱和）。
    #[serde(default = "default_one_f32")]
    pub saturation: f32,
    /// 色温偏暖/偏冷 `-1.0..=1.0`（正=暖金古画，负=冷青科技感）。
    #[serde(default)]
    pub warmth: f32,
    /// 程序化镜头震动幅度（像素，0=关闭）。
    #[serde(default)]
    pub shake_amplitude: f32,
    /// 镜头震动频率（Hz，默认 `6.0`）。
    #[serde(default = "default_shake_freq")]
    pub shake_frequency: f32,
    /// 震动随机种子。
    #[serde(default = "default_particle_seed")]
    pub shake_seed: u64,
    /// 光学泛光（Bloom / Halation）强度（0..1.5，默认 0 关闭）。
    #[serde(default)]
    pub bloom_strength: f32,
    /// 光学泛光提取亮度阈值（0.3..1.0，默认 0.72）。
    #[serde(default = "default_bloom_threshold")]
    pub bloom_threshold: f32,
    /// 光学泛光模糊半径（像素，2..24，默认 8）。
    #[serde(default = "default_bloom_radius")]
    pub bloom_radius: u32,
    /// 胶片微颗粒强度（0..0.25，默认 0 关闭；同时消除 8-bit 渐变色带）。
    #[serde(default, alias = "film_grain")]
    pub grain_strength: f32,
    /// 径向镜头色散强度（像素，0..4.0，默认 0 关闭）。
    #[serde(default)]
    pub chromatic_aberration: f32,
    /// 电影级 ACES 高光柔和滚降色调映射（默认 false）。
    #[serde(default)]
    pub filmic_tone_map: bool,
    /// 美漫/蜘蛛侠平行宇宙 Ben-Day 半调网点强度（0..1，默认 0 关闭）。
    #[serde(default)]
    pub halftone_strength: f32,
    /// 半调网点间距（像素，3..24，默认 7.0）。
    #[serde(default = "default_halftone_scale")]
    pub halftone_scale: f32,
    /// 漫画/赛璐璐色阶量化层数（0=关闭，3..16 开启硬边赛璐璐色块感）。
    #[serde(default)]
    pub posterize_levels: u32,
    /// 打击闪白/过曝冲击强度（0..1，适合招式命中瞬帧）。
    #[serde(default)]
    pub exposure_flash: f32,
    /// 全屏氛围染色叠加 `[r, g, b, a]`（`a=0` 关闭，适合蓝天→幽绿暗室→血红末日分段调色）。
    #[serde(default)]
    pub tint_rgba: [u8; 4],
    /// 选择性留色目标色相角（0..360 度，None=关闭；如 24° 仅保留橙色毛线帽，背景其余色彩压低）。
    #[serde(default)]
    pub selective_hue_deg: Option<f32>,
    /// 选择性留色色相容差（度，默认 28.0）。
    #[serde(default = "default_selective_tol")]
    pub selective_hue_tolerance: f32,
    /// 选择性留色开启时的背景饱和度倍率（0.0..1.0，默认 0.12）。
    #[serde(default = "default_selective_bg_sat")]
    pub selective_bg_saturation: f32,
    /// 径向缩放冲击模糊强度（0..1，适合破门冲刺/镜头急推爆点）。
    #[serde(default)]
    pub radial_blur_strength: f32,
    /// 径向缩放模糊归一化焦点 `[cx, cy]`（默认 `[0.5, 0.5]`）。
    #[serde(default = "default_radial_center")]
    pub radial_blur_center: [f32; 2],
    /// 复古丝网印/16mm 胶片灰尘斑点强度（0..1，默认 0 关闭）。
    #[serde(default)]
    pub dust_specks_strength: f32,
    /// 电影宽银幕黑边比例（如 2.39、2.2、2.0；<= 0 关闭，支持关键帧平滑开合）。
    #[serde(default)]
    pub letterbox_ratio: f32,
    /// 复古 CRT 水平扫描线强度（0..1，默认 0 关闭）。
    #[serde(default)]
    pub scanline_strength: f32,
    /// 复古丝网印/孔版印刷红青套色错位偏移（像素，0=关闭，推荐 1.0..3.0）。
    #[serde(default)]
    pub riso_misalign_px: f32,
    /// 王家卫抽帧拖影强度（仅提取高光并按角度柔光拖尾，0=关闭，推荐 0.2..0.9）。
    #[serde(default)]
    pub step_print_smear: f32,
    /// 抽帧拖影方向角度（度，默认 -7.0）。
    #[serde(default = "default_step_print_angle")]
    pub step_print_angle_deg: f32,
    /// 按轨道 `depth` 自动景深虚化的焦平面深度（默认 `0.0`，即前景角色所在平面清晰）。
    #[serde(default)]
    pub dof_focus_depth: f32,
    /// 自动景深虚化强度（像素/单位深度差，0=关闭；推荐 10.0..24.0，自动虚化背景层无需离线双图）。
    #[serde(default)]
    pub dof_strength: f32,
    /// 电影级分离色调阴影着色 `[r, g, b]`（如青蓝 `[24, 58, 92]`，`None` 关闭）。
    #[serde(default)]
    pub shadows_tint: Option<[u8; 3]>,
    /// 电影级分离色调高光着色 `[r, g, b]`（如暖金 `[255, 218, 168]`，`None` 关闭）。
    #[serde(default)]
    pub highlights_tint: Option<[u8; 3]>,
    /// 分离色调融合强度（0.0..=1.0，默认 0.0 关闭；推荐 0.15..=0.45）。
    #[serde(default)]
    pub split_tone_strength: f32,
    /// 内置 3D LUT 调色预设（默认 `ColorLutPreset::None`）。
    #[serde(default)]
    pub lut_preset: ColorLutPreset,
    /// 3D LUT 调色混合强度（`0.0..=1.0`，默认 `0.0` 关闭）。
    #[serde(default)]
    pub lut_strength: f32,
}

fn default_step_print_angle() -> f32 { -7.0 }
fn default_rain_drop_count() -> u32 { 85 }
fn default_rain_streak_len() -> f32 { 48.0 }
fn default_rain_refraction() -> [u8; 4] { [188, 224, 246, 255] }
fn default_rain_bokeh() -> [u8; 4] { [252, 206, 138, 255] }
fn default_ripple_amp() -> f32 { 5.0 }
fn default_ripple_freq() -> f32 { 0.42 }
fn default_water_tint() -> [u8; 4] { [16, 28, 42, 255] }
fn default_water_refl() -> f32 { 0.82 }
fn default_water_sheen() -> f32 { 0.55 }

/// 后处理关键帧（允许震屏、闪白、色调、暗角、泛光等随时间或按镜头变化）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PostProcessKeyframe {
    pub frame: f32,
    pub value: PostProcess,
    #[serde(default)]
    pub easing: Easing,
}

fn default_halftone_scale() -> f32 {
    7.0
}

fn default_bloom_threshold() -> f32 {
    0.72
}
fn default_bloom_radius() -> u32 {
    8
}

fn default_vignette_softness() -> f32 {
    0.55
}
fn default_one_f32() -> f32 {
    1.0
}
fn default_shake_freq() -> f32 {
    6.0
}

impl Default for PostProcess {
    fn default() -> Self {
        Self {
            vignette_strength: 0.0,
            vignette_softness: 0.55,
            contrast: 1.0,
            saturation: 1.0,
            warmth: 0.0,
            shake_amplitude: 0.0,
            shake_frequency: 6.0,
            shake_seed: 2026,
            bloom_strength: 0.0,
            bloom_threshold: default_bloom_threshold(),
            bloom_radius: default_bloom_radius(),
            grain_strength: 0.0,
            chromatic_aberration: 0.0,
            filmic_tone_map: false,
            halftone_strength: 0.0,
            halftone_scale: default_halftone_scale(),
            posterize_levels: 0,
            exposure_flash: 0.0,
            tint_rgba: [0, 0, 0, 0],
            selective_hue_deg: None,
            selective_hue_tolerance: default_selective_tol(),
            selective_bg_saturation: default_selective_bg_sat(),
            radial_blur_strength: 0.0,
            radial_blur_center: default_radial_center(),
            dust_specks_strength: 0.0,
            letterbox_ratio: 0.0,
            scanline_strength: 0.0,
            riso_misalign_px: 0.0,
            step_print_smear: 0.0,
            step_print_angle_deg: -7.0,
            dof_focus_depth: 0.0,
            dof_strength: 0.0,
            shadows_tint: None,
            highlights_tint: None,
            split_tone_strength: 0.0,
            lut_preset: ColorLutPreset::None,
            lut_strength: 0.0,
        }
    }
}

impl PostProcess {
    #[must_use]
    pub fn has_color_or_vignette(&self) -> bool {
        self.vignette_strength > 0.002
            || (self.contrast - 1.0).abs() > 0.002
            || (self.saturation - 1.0).abs() > 0.002
            || self.warmth.abs() > 0.002
            || self.bloom_strength > 0.002
            || self.grain_strength > 0.001
            || self.chromatic_aberration > 0.05
            || self.filmic_tone_map
            || self.halftone_strength > 0.001
            || self.posterize_levels >= 2
            || self.exposure_flash > 0.002
            || self.tint_rgba[3] > 0
            || self.selective_hue_deg.is_some()
            || self.radial_blur_strength > 0.002
            || self.dust_specks_strength > 0.002
            || self.letterbox_ratio > 0.01
            || self.scanline_strength > 0.002
            || self.riso_misalign_px > 0.1
            || self.step_print_smear > 0.005
            || (self.split_tone_strength > 0.002 && (self.shadows_tint.is_some() || self.highlights_tint.is_some()))
            || (self.lut_strength > 0.002 && self.lut_preset != ColorLutPreset::None)
    }

    /// 在指定帧 `frame` 采样后处理状态（若 `keyframes` 为空则直接返回静态 `self`）。
    #[must_use]
    pub fn sample_at(&self, keyframes: &[PostProcessKeyframe], frame: f32) -> PostProcess {
        if keyframes.is_empty() {
            return *self;
        }
        let mut sorted: Vec<&PostProcessKeyframe> = keyframes.iter().collect();
        sorted.sort_by(|a, b| a.frame.total_cmp(&b.frame));
        if frame <= sorted[0].frame {
            return sorted[0].value;
        }
        let last = sorted[sorted.len() - 1];
        if frame >= last.frame {
            return last.value;
        }
        for pair in sorted.windows(2) {
            let a = pair[0];
            let b = pair[1];
            if frame >= a.frame && frame <= b.frame {
                let span = (b.frame - a.frame).max(1e-5);
                let t = b.easing.eval(((frame - a.frame) / span).clamp(0.0, 1.0));
                let lerp = |x: f32, y: f32| x + (y - x) * t;
                let lerp_u8 = |x: u8, y: u8| {
                    (f32::from(x) + (f32::from(y) - f32::from(x)) * t)
                        .round()
                        .clamp(0.0, 255.0) as u8
                };
                let va = a.value;
                let vb = b.value;
                return PostProcess {
                    vignette_strength: lerp(va.vignette_strength, vb.vignette_strength),
                    vignette_softness: lerp(va.vignette_softness, vb.vignette_softness),
                    contrast: lerp(va.contrast, vb.contrast),
                    saturation: lerp(va.saturation, vb.saturation),
                    warmth: lerp(va.warmth, vb.warmth),
                    shake_amplitude: lerp(va.shake_amplitude, vb.shake_amplitude),
                    shake_frequency: lerp(va.shake_frequency, vb.shake_frequency),
                    shake_seed: if t < 0.5 { va.shake_seed } else { vb.shake_seed },
                    bloom_strength: lerp(va.bloom_strength, vb.bloom_strength),
                    bloom_threshold: lerp(va.bloom_threshold, vb.bloom_threshold),
                    bloom_radius: lerp(va.bloom_radius as f32, vb.bloom_radius as f32).round() as u32,
                    grain_strength: lerp(va.grain_strength, vb.grain_strength),
                    chromatic_aberration: lerp(va.chromatic_aberration, vb.chromatic_aberration),
                    filmic_tone_map: if t < 0.5 { va.filmic_tone_map } else { vb.filmic_tone_map },
                    halftone_strength: lerp(va.halftone_strength, vb.halftone_strength),
                    halftone_scale: lerp(va.halftone_scale, vb.halftone_scale),
                    posterize_levels: if t < 0.5 { va.posterize_levels } else { vb.posterize_levels },
                    exposure_flash: lerp(va.exposure_flash, vb.exposure_flash),
                    tint_rgba: [
                        lerp_u8(va.tint_rgba[0], vb.tint_rgba[0]),
                        lerp_u8(va.tint_rgba[1], vb.tint_rgba[1]),
                        lerp_u8(va.tint_rgba[2], vb.tint_rgba[2]),
                        lerp_u8(va.tint_rgba[3], vb.tint_rgba[3]),
                    ],
                    selective_hue_deg: match (va.selective_hue_deg, vb.selective_hue_deg) {
                        (Some(ha), Some(hb)) => Some(lerp(ha, hb)),
                        (Some(h), None) if t < 0.5 => Some(h),
                        (None, Some(h)) if t >= 0.5 => Some(h),
                        _ => None,
                    },
                    selective_hue_tolerance: lerp(va.selective_hue_tolerance, vb.selective_hue_tolerance),
                    selective_bg_saturation: lerp(va.selective_bg_saturation, vb.selective_bg_saturation),
                    radial_blur_strength: lerp(va.radial_blur_strength, vb.radial_blur_strength),
                    radial_blur_center: [
                        lerp(va.radial_blur_center[0], vb.radial_blur_center[0]),
                        lerp(va.radial_blur_center[1], vb.radial_blur_center[1]),
                    ],
                    dust_specks_strength: lerp(va.dust_specks_strength, vb.dust_specks_strength),
                    letterbox_ratio: lerp(va.letterbox_ratio, vb.letterbox_ratio),
                    scanline_strength: lerp(va.scanline_strength, vb.scanline_strength),
                    riso_misalign_px: lerp(va.riso_misalign_px, vb.riso_misalign_px),
                    step_print_smear: lerp(va.step_print_smear, vb.step_print_smear),
                    step_print_angle_deg: lerp(va.step_print_angle_deg, vb.step_print_angle_deg),
                    dof_focus_depth: lerp(va.dof_focus_depth, vb.dof_focus_depth),
                    dof_strength: lerp(va.dof_strength, vb.dof_strength),
                    shadows_tint: match (va.shadows_tint, vb.shadows_tint) {
                        (Some(ca), Some(cb)) => Some([lerp_u8(ca[0], cb[0]), lerp_u8(ca[1], cb[1]), lerp_u8(ca[2], cb[2])]),
                        (Some(ca), None) => if t < 0.5 { Some(ca) } else { None },
                        (None, Some(cb)) => if t >= 0.5 { Some(cb) } else { None },
                        (None, None) => None,
                    },
                    highlights_tint: match (va.highlights_tint, vb.highlights_tint) {
                        (Some(ca), Some(cb)) => Some([lerp_u8(ca[0], cb[0]), lerp_u8(ca[1], cb[1]), lerp_u8(ca[2], cb[2])]),
                        (Some(ca), None) => if t < 0.5 { Some(ca) } else { None },
                        (None, Some(cb)) => if t >= 0.5 { Some(cb) } else { None },
                        (None, None) => None,
                    },
                    split_tone_strength: lerp(va.split_tone_strength, vb.split_tone_strength),
                    lut_preset: if t < 0.5 { va.lut_preset } else { vb.lut_preset },
                    lut_strength: lerp(va.lut_strength, vb.lut_strength),
                };
            }
        }
        *self
    }
}

fn default_parallax() -> f32 {
    1.0
}

/// 完整动画工程定义（可直接序列化为 JSON 供 AI/MCP 或 CLI 驱动）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimationProject {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub total_frames: u32,
    /// 底色 RGBA8（宣纸模式建议暖白 `[245, 240, 228, 255]`，透明输出可设 `[0, 0, 0, 0]`）。
    pub background_rgba: [u8; 4],
    #[serde(default)]
    pub paper_lock: PaperLockMode,
    /// 宣纸纹理强度 `0..=1`（仅在 `PaperLockMode != None` 时生效）。
    #[serde(default = "default_paper_grain")]
    pub paper_grain_strength: f32,
    pub camera: Camera2D,
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub markers: Vec<TimelineMarker>,
    #[serde(default)]
    pub post_process: PostProcess,
    /// 可选后处理关键帧轨道（按时间动态驱动震屏、闪白、色调、泛光与暗角）。
    #[serde(default)]
    pub post_process_keyframes: Vec<PostProcessKeyframe>,
    /// 多镜头转场片段（叠化/水墨晕染转场/圆形虹膜/方向擦除），按帧范围自动合成。
    #[serde(default)]
    pub transitions: Vec<TransitionClip>,
    /// 数据驱动参数化变量表（渲染前自动替换文本与标题中的 `{{key}}` 占位符，适合 CSV/JSON 批量出片）。
    #[serde(default)]
    pub variables: std::collections::HashMap<String, String>,
}

/// 镜头转场类型（借鉴 Remotion / DaVinci Resolve 与传统水墨晕染美学）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TransitionKind {
    /// 过色转场（黑场/白闪/宣纸色渐入渐出）。
    #[default]
    FadeColor,
    /// 水墨云岚晕染转场（程序化有机墨晕漫过画面再退散）。
    InkWashWipe,
    /// 圆形虹膜开合转场。
    IrisCircle,
    /// 向左羽化擦除过场。
    WipeLeft,
    /// 向右羽化擦除过场。
    WipeRight,
    /// 电影级方向动感模糊横甩过场（借鉴 Remotion `blurSlide`）。
    BlurSlide,
    /// 径向缩放动感模糊过场（借鉴 Remotion `zoomBlur`）。
    ZoomBlur,
    /// 胶片漏光灼烧过场（借鉴 Remotion `filmBurn`）。
    FilmBurn,
    /// 发光高亮边缘溶解过场（借鉴 Remotion `dissolve`）。
    GlowDissolve,
    /// 闪光灯快门瞬切覆盖层（非缩短型接缝 Overlay，适合三连闪切/高对比硬切）。
    FlashCut,
    /// 黄昏/逆光暖色镜头漏光扫过转场（适合日系 PV 情绪切镜）。
    LightLeak,
}

fn default_gobo_angle() -> f32 { 35.0 }
fn default_gobo_spacing() -> f32 { 44.0 }
fn default_gobo_bar() -> f32 { 6.0 }
fn default_gobo_soft() -> f32 { 3.5 }
fn default_gobo_color() -> [u8; 4] { [62, 52, 74, 185] }

/// 单段转场配置（峰值在 `(start_frame + end_frame)/2` 处，适合覆盖镜头切点）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransitionClip {
    pub start_frame: f32,
    pub end_frame: f32,
    #[serde(default)]
    pub kind: TransitionKind,
    #[serde(default = "default_transition_color")]
    pub color: [u8; 4],
}

fn default_transition_color() -> [u8; 4] {
    [8, 10, 14, 255]
}

fn default_paper_grain() -> f32 {
    0.18
}

impl AnimationProject {
    /// 将 `self.variables` 中的 `{{key}}` 占位符批量替换到标题、轨道名与所有 `TrackKind::Text` 文本内容中。
    pub fn apply_variables(&mut self) -> usize {
        if self.variables.is_empty() {
            return 0;
        }
        let mut count = 0usize;
        let subst = |s: &mut String, vars: &std::collections::HashMap<String, String>| -> usize {
            let mut n = 0usize;
            for (k, v) in vars {
                let needle = format!("{{{{{k}}}}}");
                if s.contains(&needle) {
                    *s = s.replace(&needle, v);
                    n += 1;
                }
            }
            n
        };
        count += subst(&mut self.title, &self.variables);
        for track in &mut self.tracks {
            count += subst(&mut track.name, &self.variables);
            if let TrackKind::Text { text, .. } = &mut track.content {
                count += subst(text, &self.variables);
            }
        }
        count
    }

    /// 导出项目为格式化 JSON 字符串。
    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// 从 JSON 字符串反序列化动画项目。
    pub fn from_json_str(s: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(s)
    }
}

const B64_CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// 将原始字节编码为标准 Base64 字符串。
#[must_use]
pub fn encode_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_CHARS[((n >> 18) & 0x3F) as usize] as char);
        out.push(B64_CHARS[((n >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            B64_CHARS[((n >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64_CHARS[(n & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// 解码标准 Base64 字符串为原始字节。
pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    if clean.len() % 4 != 0 {
        return Err(format!("invalid base64 length: {}", clean.len()));
    }
    let val = |c: u8| -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.chunks_exact(4) {
        let a = val(chunk[0]).ok_or_else(|| "invalid base64 char".to_owned())?;
        let b = val(chunk[1]).ok_or_else(|| "invalid base64 char".to_owned())?;
        let pad2 = chunk[2] == b'=';
        let pad3 = chunk[3] == b'=';
        let c = if pad2 {
            0
        } else {
            val(chunk[2]).ok_or_else(|| "invalid base64 char".to_owned())?
        };
        let d = if pad3 {
            0
        } else {
            val(chunk[3]).ok_or_else(|| "invalid base64 char".to_owned())?
        };
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((n >> 16) & 0xFF) as u8);
        if !pad2 {
            out.push(((n >> 8) & 0xFF) as u8);
        }
        if !pad3 {
            out.push((n & 0xFF) as u8);
        }
    }
    Ok(out)
}

impl AnimationProject {
    /// 添加或按 `track.id` 替换轨道。
    pub fn upsert_track(&mut self, track: Track) {
        if let Some(existing) = self.tracks.iter_mut().find(|t| t.id == track.id) {
            *existing = track;
        } else {
            self.tracks.push(track);
        }
    }

    /// 按 `track_id` 删除轨道，返回是否找到并删除。
    pub fn remove_track(&mut self, track_id: &str) -> bool {
        let before = self.tracks.len();
        self.tracks.retain(|t| t.id != track_id);
        self.tracks.len() != before
    }

    /// 为指定轨道设置变换关键帧（未找到轨道返回 `false`）。
    pub fn set_track_keyframe(
        &mut self,
        track_id: &str,
        frame: f32,
        tf: Transform2D,
        easing: crate::keyframe::Easing,
    ) -> bool {
        let Some(track) = self.tracks.iter_mut().find(|t| t.id == track_id) else {
            return false;
        };
        track.transform.set_keyframe(frame, tf, easing);
        true
    }

    /// 为指定轨道设置揭示遮罩进度关键帧（若轨道尚未配置遮罩，自动初始化默认 `WipeRight` 遮罩）。
    pub fn set_track_reveal_keyframe(
        &mut self,
        track_id: &str,
        frame: f32,
        progress: f32,
        easing: Easing,
    ) -> bool {
        let Some(track) = self.tracks.iter_mut().find(|t| t.id == track_id) else {
            return false;
        };
        let clamped = progress.clamp(0.0, 1.0);
        let mask = track.reveal_mask.get_or_insert_with(|| RevealMask {
            kind: RevealKind::WipeRight,
            progress: AnimTrack::constant(clamped),
            feather_px: 16.0,
            invert: false,
        });
        mask.progress.set_keyframe(frame, clamped, easing);
        true
    }

    /// 向指定 `InkPhysics` 轨道追加一条水墨笔触片段。
    /// 克隆指定轨道（完整复制其内容、样式与关键帧，并支持可选时间偏移与变速重映射）。
    /// 将工程内所有轨道与摄影机关键帧一键吸附到指定 BPM 节拍网格，并可选自动生成小节/节拍标记。
    /// 返回被对齐调整的关键帧总数。
    /// 非破坏性裁切整个工程的时间范围到 `[start_frame, end_frame]`（含端点），
    /// 自动平移轨道关键帧、入出点、摄影机、转场、后期关键帧与标记。
    pub fn trim_range(&mut self, start_frame: u32, end_frame: u32) {
        let s = start_frame.min(self.total_frames.saturating_sub(1));
        let e = end_frame.max(s).min(self.total_frames.saturating_sub(1));
        let shift = -(s as f32);
        let new_total = (e - s + 1).max(1);
        for t in &mut self.tracks {
            t.transform.shift_frames(shift);
            if let Some(tr) = &mut t.time_remap {
                tr.shift_frames(shift);
            }
            if let Some(mp) = &mut t.motion_path {
                mp.start_frame = (mp.start_frame + shift).max(0.0);
                mp.end_frame = (mp.end_frame + shift).max(0.0);
            }
            if let Some(rm) = &mut t.reveal_mask {
                rm.progress.shift_frames(shift);
            }
            t.in_frame = t.in_frame.map(|v| v.saturating_sub(s));
            t.out_frame = t.out_frame.map(|v| v.saturating_sub(s).min(new_total - 1));
        }
        self.camera.x.shift_frames(shift);
        self.camera.y.shift_frames(shift);
        self.camera.zoom.shift_frames(shift);
        self.camera.rotation_deg.shift_frames(shift);
        self.camera.focus_depth.shift_frames(shift);
        for tr in &mut self.transitions {
            tr.start_frame += shift;
            tr.end_frame += shift;
        }
        self.transitions.retain(|tr| tr.end_frame >= 0.0 && tr.start_frame <= new_total as f32);
        for ppk in &mut self.post_process_keyframes {
            ppk.frame += shift;
        }
        self.post_process_keyframes.retain(|p| p.frame >= 0.0 && p.frame <= new_total as f32);
        for m in &mut self.markers {
            m.frame = m.frame.saturating_sub(s);
        }
        self.markers.retain(|m| m.frame < new_total);
        self.total_frames = new_total;
    }

    /// 全局工程变速重定时：`speed_factor > 1.0` 整体加速缩短时长，`0 < speed_factor < 1.0` 整体慢放拉长时长。
    pub fn time_scale(&mut self, speed_factor: f32) {
        let sf = speed_factor.clamp(0.1, 10.0);
        let stretch = 1.0 / sf;
        for t in &mut self.tracks {
            t.transform.time_stretch(stretch, 0.0);
            if let Some(tr) = &mut t.time_remap {
                tr.time_stretch(stretch, 0.0);
            }
            if let Some(mp) = &mut t.motion_path {
                mp.start_frame *= stretch;
                mp.end_frame *= stretch;
            }
            if let Some(rm) = &mut t.reveal_mask {
                rm.progress.time_stretch(stretch, 0.0);
            }
            t.in_frame = t.in_frame.map(|v| (v as f32 * stretch).round() as u32);
            t.out_frame = t.out_frame.map(|v| (v as f32 * stretch).round() as u32);
        }
        self.camera.x.time_stretch(stretch, 0.0);
        self.camera.y.time_stretch(stretch, 0.0);
        self.camera.zoom.time_stretch(stretch, 0.0);
        self.camera.rotation_deg.time_stretch(stretch, 0.0);
        self.camera.focus_depth.time_stretch(stretch, 0.0);
        for tr in &mut self.transitions {
            tr.start_frame *= stretch;
            tr.end_frame *= stretch;
        }
        for ppk in &mut self.post_process_keyframes {
            ppk.frame *= stretch;
        }
        for m in &mut self.markers {
            m.frame = (m.frame as f32 * stretch).round() as u32;
        }
        self.total_frames = ((self.total_frames as f32) * stretch).round().max(1.0) as u32;
    }

    pub fn snap_keyframes_to_beat_grid(
        &mut self,
        bpm: f32,
        offset_sec: f32,
        beats_per_bar: u32,
        subdivision: f32,
        add_markers: bool,
    ) -> usize {
        let grid = crate::pv_kit::BeatGrid::new(bpm, offset_sec, beats_per_bar);
        let fps = self.fps.max(1);
        let sub = subdivision.max(0.25);
        let snap = |f: f32| grid.snap_frame(f, fps, sub);
        let mut count = 0usize;
        for t in &mut self.tracks {
            count += t.transform.quantize_frames_with(snap);
        }
        count += self.camera.x.quantize_frames_with(snap);
        count += self.camera.y.quantize_frames_with(snap);
        count += self.camera.zoom.quantize_frames_with(snap);
        count += self.camera.rotation_deg.quantize_frames_with(snap);
        count += self.camera.focus_depth.quantize_frames_with(snap);
        count += self.camera.dof_strength.quantize_frames_with(snap);
        if add_markers {
            let gen = grid.generate_markers(self.total_frames, fps);
            for m in gen {
                if !self.markers.iter().any(|e| e.frame == m.frame && e.label == m.label) {
                    self.markers.push(m);
                }
            }
            self.markers.sort_by_key(|m| m.frame);
        }
        count
    }

    pub fn clone_track(
        &mut self,
        src_track_id: &str,
        new_track_id: &str,
        new_name: Option<&str>,
        time_offset: f32,
        time_scale: f32,
        reverse: bool,
    ) -> Result<usize, String> {
        if self.tracks.iter().any(|t| t.id == new_track_id) {
            return Err(format!("目标轨道 ID `{new_track_id}` 已存在"));
        }
        let Some(mut cloned) = self.tracks.iter().find(|t| t.id == src_track_id).cloned() else {
            return Err(format!("找不到源轨道 `{src_track_id}`"));
        };
        cloned.id = new_track_id.to_owned();
        if let Some(n) = new_name {
            cloned.name = n.to_owned();
        }
        if time_offset.abs() > 1e-4 || (time_scale - 1.0).abs() > 1e-4 || reverse {
            cloned.transform.time_remap(time_scale, time_offset, reverse);
            if let TrackKind::InkPhysics { strokes, .. } = &mut cloned.content {
                let s = time_scale.clamp(0.05, 20.0);
                for st in strokes.iter_mut() {
                    st.start_frame = ((st.start_frame as f32) * s + time_offset).max(0.0).round() as u32;
                    st.draw_frames = ((st.draw_frames as f32) * s).max(1.0).round() as u32;
                }
            }
        }
        self.tracks.push(cloned);
        Ok(self.tracks.len())
    }

    pub fn append_ink_stroke(
        &mut self,
        track_id: &str,
        stroke: InkStrokeClip,
    ) -> Result<usize, String> {
        let Some(track) = self.tracks.iter_mut().find(|t| t.id == track_id) else {
            return Err(format!("找不到轨道 {track_id}"));
        };
        match &mut track.content {
            TrackKind::InkPhysics { strokes, .. } => {
                strokes.push(stroke);
                Ok(strokes.len())
            }
            _ => Err(format!("轨道 {track_id} 不是 ink_physics 类型")),
        }
    }
}


fn default_one_u32() -> u32 { 1 }
fn default_light_radius() -> f32 { 220.0 }
fn default_light_color() -> [u8; 4] { [255, 190, 96, 230] }
fn default_flicker_hz() -> f32 { 6.5 }
fn default_flicker_amp() -> f32 { 0.14 }
fn default_falloff_pow() -> f32 { 2.0 }
fn default_smoke_primary() -> [u8; 4] { [48, 168, 180, 185] }
fn default_smoke_secondary() -> [u8; 4] { [195, 232, 235, 215] }
fn default_smoke_flow_x() -> f32 { 38.0 }
fn default_smoke_scale() -> f32 { 86.0 }
fn default_gauge_primary() -> [u8; 4] { [26, 24, 22, 255] }
fn default_gauge_accent() -> [u8; 4] { [224, 78, 72, 255] }
fn default_gauge_bg() -> [u8; 4] { [238, 226, 200, 255] }
fn default_gauge_outline() -> [u8; 4] { [20, 18, 16, 255] }
fn default_cable_sag() -> f32 { 64.0 }
fn default_cable_sway() -> f32 { 8.0 }
fn default_cable_hz() -> f32 { 0.9 }
fn default_cable_thick() -> f32 { 4.5 }
fn default_selective_tol() -> f32 { 28.0 }
fn default_selective_bg_sat() -> f32 { 0.12 }
fn default_radial_center() -> [f32; 2] { [0.5, 0.5] }

fn default_rays_angle() -> f32 { 75.0 }
fn default_rays_spread() -> f32 { 50.0 }
fn default_rays_count() -> u32 { 9 }
fn default_rays_len() -> f32 { 650.0 }
fn default_rays_color() -> [u8; 4] { [255, 242, 205, 220] }
fn default_rays_shimmer() -> f32 { 0.45 }
fn default_rays_dust() -> f32 { 0.6 }
fn default_sub_font_size() -> f32 { 34.0 }
fn default_sub_sec_size() -> f32 { 24.0 }
fn default_white_rgba() -> [u8; 4] { [255, 255, 255, 255] }
fn default_sub_sec_rgba() -> [u8; 4] { [235, 238, 245, 255] }
fn default_black_rgba_opt() -> Option<[u8; 4]> { Some([10, 12, 16, 255]) }
fn default_sub_stroke_w() -> f32 { 3.5 }
fn default_sub_margin_px() -> f32 { 26.0 }
fn default_sub_line_spacing() -> f32 { 6.0 }
fn default_text_grad_angle() -> f32 { 90.0 }
fn default_spin_dps() -> f32 { 140.0 }


/// AI Agent 友好的粒子轨道 Fluent Builder（消除 `TrackKind::Particles` 14 个裸字段记忆负担）。
#[derive(Debug, Clone)]
pub struct ParticleTrackBuilder {
    canvas_w: u32,
    canvas_h: u32,
    particle_kind: ParticleKind,
    seed: u64,
    count: u32,
    color: [u8; 4],
    secondary_color: Option<[u8; 4]>,
    min_size: f32,
    max_size: f32,
    speed_px_per_sec: f32,
    drift_x: f32,
    drift_y: f32,
    region: Option<[f32; 4]>,
    blend_mode: BlendMode,
    depth: f32,
    gravity_y: f32,
    turbulence_amp: f32,
    turbulence_freq: f32,
}

impl ParticleTrackBuilder {
    pub fn new(canvas_w: u32, canvas_h: u32) -> Self {
        Self {
            canvas_w,
            canvas_h,
            particle_kind: ParticleKind::Bokeh,
            seed: 2026,
            count: 20,
            color: [255, 220, 160, 72],
            secondary_color: None,
            min_size: 3.0,
            max_size: 10.0,
            speed_px_per_sec: 16.0,
            drift_x: -12.0,
            drift_y: -6.0,
            region: None,
            blend_mode: BlendMode::Add,
            depth: 0.0,
            gravity_y: 0.0,
            turbulence_amp: 0.0,
            turbulence_freq: 1.5,
        }
    }

    pub fn kind(mut self, kind: ParticleKind) -> Self { self.particle_kind = kind; self }
    pub fn seed(mut self, seed: u64) -> Self { self.seed = seed; self }
    pub fn count(mut self, count: u32) -> Self { self.count = count; self }
    pub fn color(mut self, rgba: [u8; 4]) -> Self { self.color = rgba; self }
    pub fn secondary_color(mut self, rgba: [u8; 4]) -> Self { self.secondary_color = Some(rgba); self }
    pub fn size(mut self, min_px: f32, max_px: f32) -> Self {
        self.min_size = min_px.max(0.5);
        self.max_size = max_px.max(self.min_size);
        self
    }
    pub fn speed(mut self, speed_px_per_sec: f32) -> Self { self.speed_px_per_sec = speed_px_per_sec; self }
    pub fn drift(mut self, dx: f32, dy: f32) -> Self { self.drift_x = dx; self.drift_y = dy; self }
    pub fn region(mut self, rect: [f32; 4]) -> Self { self.region = Some(rect); self }
    pub fn blend_mode(mut self, mode: BlendMode) -> Self { self.blend_mode = mode; self }
    pub fn depth(mut self, depth: f32) -> Self { self.depth = depth; self }
    /// 设置粒子重力加速度（像素/秒²，正值向下抛物线加速坠落）。
    pub fn gravity_y(mut self, g: f32) -> Self { self.gravity_y = g; self }
    /// 设置粒子涡流/湍流风场扰动（振幅像素与频率 Hz）。
    pub fn turbulence(mut self, amp_px: f32, freq_hz: f32) -> Self {
        self.turbulence_amp = amp_px.max(0.0);
        self.turbulence_freq = freq_hz.max(0.05);
        self
    }

    pub fn build(self, id: impl Into<String>, name: impl Into<String>, z_index: i32) -> Track {
        Track {
            id: id.into(),
            name: name.into(),
            z_index,
            depth: self.depth,
            blend_mode: self.blend_mode,
            content: TrackKind::Particles {
                canvas_w: self.canvas_w,
                canvas_h: self.canvas_h,
                particle_kind: self.particle_kind,
                seed: self.seed,
                count: self.count,
                color: self.color,
                secondary_color: self.secondary_color,
                min_size: self.min_size,
                max_size: self.max_size,
                speed_px_per_sec: self.speed_px_per_sec,
                drift_x: self.drift_x,
                drift_y: self.drift_y,
                region: self.region,
                sprite_path: None,
                sprite_b64: None,
                spin_deg_per_sec: 0.0,
                gravity_y: self.gravity_y,
                turbulence_amp: self.turbulence_amp,
                turbulence_freq: self.turbulence_freq,
            },
            ..Track::default()
        }
    }
}

/// 精灵图角色原生朝向（用于行走方向防呆校验与自动水平镜像，杜绝面朝左却向右滑步的 Moonwalk）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SpriteFacing {
    /// 不强制翻转，保持精灵原始朝向。
    #[default]
    Auto,
    /// 精灵图中角色面朝左侧（-X）。
    Left,
    /// 精灵图中角色面朝右侧（+X）。
    Right,
}

/// 透视地面贴合行走构造器：按起止脚底地平坐标与透视缩放自动生成无滑步、不切底边、自动方向校验的步态轨道。
#[derive(Debug, Clone)]
pub struct WalkOnGroundPlane {
    pub frame_paths: Vec<String>,
    pub sprite_w: u32,
    pub sprite_h: u32,
    pub hold: u32,
    pub start_foot_xy: [f32; 2],
    pub end_foot_xy: [f32; 2],
    pub start_scale: f32,
    pub end_scale: f32,
    pub total_frames: u32,
    pub rim_light: Option<RimLight>,
    pub cast_shadow: Option<CastShadow>,
    /// 精灵原生朝向（配合 `auto_flip_to_velocity` 彻底杜绝倒退滑步）。
    pub sprite_facing: SpriteFacing,
    /// 当 `sprite_facing` 与水平速度方向相反时自动水平镜像（默认 `true`）。
    pub auto_flip_to_velocity: bool,
    /// 场景感知逆光环境光包边强度（0.0..=1.0，默认 0.32）。
    pub light_wrap: f32,
}

impl Default for WalkOnGroundPlane {
    fn default() -> Self {
        Self {
            frame_paths: Vec::new(),
            sprite_w: 440,
            sprite_h: 720,
            hold: 2,
            start_foot_xy: [320.0, 500.0],
            end_foot_xy: [640.0, 520.0],
            start_scale: 0.48,
            end_scale: 0.54,
            total_frames: 72,
            rim_light: None,
            cast_shadow: None,
            sprite_facing: SpriteFacing::Auto,
            auto_flip_to_velocity: true,
            light_wrap: 0.32,
        }
    }
}

impl WalkOnGroundPlane {
    /// 构建自动贴合地平面、方向防呆且鞋底不越界的步态 `Track`（`ty` 自动由脚底坐标反推，彻底杜绝肉眼试错）。
    pub fn build_track(self, id: impl Into<String>, name: impl Into<String>, z_index: i32, canvas_h: u32) -> Track {
        let dx = self.end_foot_xy[0] - self.start_foot_xy[0];
        let should_flip = self.auto_flip_to_velocity
            && match self.sprite_facing {
                SpriteFacing::Left => dx > 4.0,
                SpriteFacing::Right => dx < -4.0,
                SpriteFacing::Auto => false,
            };

        let mut tr = Track {
            id: id.into(),
            name: name.into(),
            z_index,
            content: TrackKind::BitmapSequence {
                canvas_w: self.sprite_w,
                canvas_h: self.sprite_h,
                frames_dir: None,
                frame_paths: self.frame_paths,
                hold: self.hold.max(1),
                loop_mode: LoopMode::Loop,
                start_frame_offset: 0,
                time_remap: None,
            },
            effects: LayerEffects {
                defringe_strength: 0.65,
                cast_shadow: self.cast_shadow,
                rim_light: self.rim_light,
                light_wrap: self.light_wrap,
                ..LayerEffects::default()
            },
            ..Track::default()
        };

        // 脚底距离画布底边保留安全余量（避免透视放大后鞋底被画布切掉）
        let max_foot_y = (canvas_h as f32 - 8.0).max(0.0);
        let fy0 = self.start_foot_xy[1].min(max_foot_y);
        let fy1 = self.end_foot_xy[1].min(max_foot_y);
        let sh = self.sprite_h as f32;
        let sw = self.sprite_w as f32;

        // 当水平镜像（sx < 0）时，左上角映射至 foot_x + sw*scale/2，保持脚底中心严格对齐 foot_x
        let (sx0, tx0) = if should_flip {
            (-self.start_scale, self.start_foot_xy[0] + sw * self.start_scale * 0.5)
        } else {
            (self.start_scale, self.start_foot_xy[0] - sw * self.start_scale * 0.5)
        };
        let (sx1, tx1) = if should_flip {
            (-self.end_scale, self.end_foot_xy[0] + sw * self.end_scale * 0.5)
        } else {
            (self.end_scale, self.end_foot_xy[0] - sw * self.end_scale * 0.5)
        };

        tr.transform.set_keyframe(
            0.0,
            Transform2D {
                tx: tx0,
                ty: fy0 - sh * self.start_scale,
                sx: sx0,
                sy: self.start_scale,
                ..Transform2D::default()
            },
            Easing::Linear,
        );
        tr.transform.set_keyframe(
            self.total_frames.saturating_sub(1) as f32,
            Transform2D {
                tx: tx1,
                ty: fy1 - sh * self.end_scale,
                sx: sx1,
                sy: self.end_scale,
                ..Transform2D::default()
            },
            Easing::Linear,
        );
        tr
    }
}


/// 流畅文字轨道构造器（替代手写 24 个 `TrackKind::Text` 字段，支持竖排书法标题、逐字动画与描边）。
#[derive(Debug, Clone)]
pub struct TextTrackBuilder {
    canvas_w: u32,
    canvas_h: u32,
    text: String,
    x: f32,
    y: f32,
    font_size: f32,
    color: [u8; 4],
    stroke_color: Option<[u8; 4]>,
    stroke_width: f32,
    align: TextAlign,
    vertical: bool,
    letter_spacing: f32,
    stagger_mode: TextStaggerMode,
    stagger_start_frame: u32,
    stagger_delay_frames: f32,
    max_width: Option<f32>,
    in_frame: Option<u32>,
    out_frame: Option<u32>,
    outer_glow: Option<crate::text_and_fx::OuterGlow>,
    drop_shadow: Option<crate::text_and_fx::DropShadow>,
    blend_mode: BlendMode,
    fill_gradient: Option<Vec<GradientStop>>,
    gradient_angle_deg: f32,
    outer_stroke_color: Option<[u8; 4]>,
    outer_stroke_width: f32,
    skew_x_deg: f32,
    font_family: Option<String>,
    font_path: Option<String>,
    screen_space: bool,
}

impl TextTrackBuilder {
    pub fn new(canvas_w: u32, canvas_h: u32, text: impl Into<String>, x: f32, y: f32) -> Self {
        Self {
            canvas_w,
            canvas_h,
            text: text.into(),
            x,
            y,
            font_size: 42.0,
            color: [255, 255, 255, 255],
            stroke_color: None,
            stroke_width: 0.0,
            align: TextAlign::Center,
            vertical: false,
            letter_spacing: 2.0,
            stagger_mode: TextStaggerMode::None,
            stagger_start_frame: 0,
            stagger_delay_frames: 3.0,
            max_width: None,
            in_frame: None,
            out_frame: None,
            outer_glow: None,
            drop_shadow: None,
            blend_mode: BlendMode::default(),
            fill_gradient: None,
            gradient_angle_deg: 90.0,
            outer_stroke_color: None,
            outer_stroke_width: 0.0,
            skew_x_deg: 0.0,
            font_family: None,
            font_path: None,
            screen_space: false,
        }
    }

    /// 链式设置文字锚点位置（与构造函数传入的 `(x, y)` 等价）。
    pub fn position(mut self, x: f32, y: f32) -> Self {
        self.x = x;
        self.y = y;
        self
    }
    pub fn font_size(mut self, sz: f32) -> Self { self.font_size = sz; self }
    pub fn color(mut self, rgba: [u8; 4]) -> Self { self.color = rgba; self }
    pub fn stroke(mut self, rgba: [u8; 4], width: f32) -> Self {
        self.stroke_color = Some(rgba);
        self.stroke_width = width;
        self
    }
    pub fn align(mut self, a: TextAlign) -> Self { self.align = a; self }
    pub fn vertical(mut self, v: bool) -> Self { self.vertical = v; self }
    pub fn letter_spacing(mut self, sp: f32) -> Self { self.letter_spacing = sp; self }
    pub fn stagger(mut self, mode: TextStaggerMode, start_frame: u32, delay_frames: f32) -> Self {
        self.stagger_mode = mode;
        self.stagger_start_frame = start_frame;
        self.stagger_delay_frames = delay_frames;
        self
    }
    pub fn range(mut self, in_f: u32, out_f: u32) -> Self {
        self.in_frame = Some(in_f);
        self.out_frame = Some(out_f);
        self
    }

    pub fn max_width(mut self, w: f32) -> Self {
        self.max_width = Some(w);
        self
    }

    pub fn outer_glow(mut self, color: [u8; 4], radius: f32, intensity: f32) -> Self {
        self.outer_glow = Some(crate::text_and_fx::OuterGlow { color, radius_px: radius, intensity });
        self
    }

    pub fn drop_shadow(mut self, color: [u8; 4], offset_x: f32, offset_y: f32, blur_radius: f32) -> Self {
        self.drop_shadow = Some(crate::text_and_fx::DropShadow { color, dx: offset_x, dy: offset_y, blur_px: blur_radius });
        self
    }

    pub fn blend_mode(mut self, mode: BlendMode) -> Self {
        self.blend_mode = mode;
        self
    }

    pub fn fill_gradient(mut self, stops: Vec<GradientStop>, angle_deg: f32) -> Self {
        self.fill_gradient = Some(stops);
        self.gradient_angle_deg = angle_deg;
        self
    }

    pub fn outer_stroke(mut self, rgba: [u8; 4], width: f32) -> Self {
        self.outer_stroke_color = Some(rgba);
        self.outer_stroke_width = width;
        self
    }

    pub fn skew_x(mut self, deg: f32) -> Self {
        self.skew_x_deg = deg;
        self
    }

    /// 指定字体族（如 `"serif"` / `"song"` / `"sans-regular"` / `"mono"`）。
    pub fn font_family(mut self, family: impl Into<String>) -> Self {
        self.font_family = Some(family.into());
        self
    }

    /// 指定显式字体文件路径（如 `Inter-Light.otf` / `PlayfairDisplay-Regular.ttf` / `NotoSerifCJK-Regular.ttc`）。
    pub fn font_path(mut self, path: impl Into<String>) -> Self {
        self.font_path = Some(path.into());
        self
    }

    /// 锁定到屏幕空间，免疫相机缩放与平移（适合电影标题、角落角标与 UI 文字）。
    pub fn screen_space(mut self, enabled: bool) -> Self {
        self.screen_space = enabled;
        self
    }

    pub fn build(self, id: impl Into<String>, name: impl Into<String>, z_index: i32) -> Track {
        let mut effects = LayerEffects::default();
        effects.glow = self.outer_glow;
        effects.drop_shadow = self.drop_shadow;
        Track {
            id: id.into(),
            name: name.into(),
            z_index,
            blend_mode: self.blend_mode,
            effects,
            in_frame: self.in_frame,
            out_frame: self.out_frame,
            screen_space: self.screen_space,
            content: TrackKind::Text {
                canvas_w: self.canvas_w,
                canvas_h: self.canvas_h,
                text: self.text,
                x: self.x,
                y: self.y,
                font_size: self.font_size,
                font_family: self.font_family,
                font_path: self.font_path,
                color: self.color,
                stroke_color: self.stroke_color,
                stroke_width: self.stroke_width,
                align: self.align,
                vertical: self.vertical,
                letter_spacing: self.letter_spacing,
                line_height: 1.2,
                typewriter: false,
                typewriter_start_frame: 0,
                typewriter_chars_per_sec: 12.0,
                max_width: self.max_width,
                stagger_mode: self.stagger_mode,
                stagger_start_frame: self.stagger_start_frame,
                stagger_delay_frames: self.stagger_delay_frames,
                path_points: None,
                fill_gradient: self.fill_gradient,
                gradient_angle_deg: self.gradient_angle_deg,
                outer_stroke_color: self.outer_stroke_color,
                outer_stroke_width: self.outer_stroke_width,
                skew_x_deg: self.skew_x_deg,
            },
            ..Track::default()
        }
    }
}

/// 流畅字幕轨道构造器（直接按秒添加单语/双语台词，自动生成规范 SRT 内容，告别手拼 SRT 字符串与 15 个原始字段）。
#[derive(Debug, Clone)]
pub struct SubtitleTrackBuilder {
    canvas_w: u32,
    canvas_h: u32,
    cues: Vec<(f32, f32, String, Option<String>)>,
    font_size: f32,
    secondary_font_size: f32,
    color: [u8; 4],
    secondary_color: [u8; 4],
    stroke_color: Option<[u8; 4]>,
    stroke_width: f32,
    bg_box_color: Option<[u8; 4]>,
    bottom_margin_px: f32,
    font_family: Option<String>,
    font_path: Option<String>,
}

impl SubtitleTrackBuilder {
    pub fn new(canvas_w: u32, canvas_h: u32) -> Self {
        Self {
            canvas_w,
            canvas_h,
            cues: Vec::new(),
            font_size: 24.0,
            secondary_font_size: 13.0,
            color: [252, 246, 234, 248],
            secondary_color: [224, 212, 192, 215],
            stroke_color: Some([20, 18, 16, 225]),
            stroke_width: 2.2,
            bg_box_color: Some([18, 16, 16, 130]),
            bottom_margin_px: 20.0,
            font_family: None,
            font_path: None,
        }
    }

    pub fn add_line(mut self, start_sec: f32, end_sec: f32, primary: impl Into<String>, secondary: Option<&str>) -> Self {
        self.cues.push((start_sec.max(0.0), end_sec.max(start_sec + 0.1), primary.into(), secondary.map(ToString::to_string)));
        self
    }

    pub fn font_size(mut self, primary: f32, secondary: f32) -> Self {
        self.font_size = primary;
        self.secondary_font_size = secondary;
        self
    }

    /// 设置字幕底部安全边距（像素），适配宽银幕遮幅（letterbox）避免字幕被黑边裁切。
    pub fn bottom_margin(mut self, px: f32) -> Self {
        self.bottom_margin_px = px.max(0.0);
        self
    }

    pub fn font_family(mut self, family: impl Into<String>) -> Self {
        self.font_family = Some(family.into());
        self
    }

    pub fn font_path(mut self, path: impl Into<String>) -> Self {
        self.font_path = Some(path.into());
        self
    }

    /// 自定义或关闭字幕底框（传入 `None` 可去掉半透明灰底，仅保留干净文字描边）。
    pub fn bg_box(mut self, rgba: Option<[u8; 4]>) -> Self {
        self.bg_box_color = rgba;
        self
    }

    pub fn build(self, id: impl Into<String>, name: impl Into<String>, z_index: i32) -> Track {
        let fmt_ts = |sec: f32| -> String {
            let ms_total = (sec.max(0.0) * 1000.0).round() as u64;
            let h = ms_total / 3_600_000;
            let m = (ms_total % 3_600_000) / 60_000;
            let s = (ms_total % 60_000) / 1000;
            let ms = ms_total % 1000;
            format!("{h:02}:{m:02}:{s:02},{ms:03}")
        };
        let mut srt = String::new();
        for (idx, (s0, s1, p, sec)) in self.cues.iter().enumerate() {
            srt.push_str(&format!("{}\n{} --> {}\n{}\n", idx + 1, fmt_ts(*s0), fmt_ts(*s1), p));
            if let Some(sub) = sec {
                srt.push_str(sub);
                srt.push('\n');
            }
            srt.push('\n');
        }
        Track {
            id: id.into(),
            name: name.into(),
            z_index,
            content: TrackKind::Subtitle {
                canvas_w: self.canvas_w,
                canvas_h: self.canvas_h,
                srt_path: None,
                srt_content: Some(srt),
                font_size: self.font_size,
                secondary_font_size: self.secondary_font_size,
                font_family: self.font_family,
                font_path: self.font_path,
                color: self.color,
                secondary_color: self.secondary_color,
                stroke_color: self.stroke_color,
                stroke_width: self.stroke_width,
                bg_box_color: self.bg_box_color,
                bottom_margin_px: self.bottom_margin_px,
                line_spacing: 1.25,
            },
            screen_space: true,
            ..Track::default()
        }
    }
}


/// 内置有机水滴轮廓（48 点顺时针闭合，供 `TrackKind::VectorMorph` 无扭结丝滑形变）。
#[must_use]
pub fn morph_droplet(cx: f32, cy: f32, radius: f32) -> Vec<[f32; 2]> {
    let n = 48usize;
    (0..n)
        .map(|i| {
            let a = (i as f32 / n as f32) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
            let s = (a + std::f32::consts::FRAC_PI_2).sin();
            let top_pinch = if a < 0.0 { 0.48 + 0.52 * (a.cos().abs()) } else { 1.0 };
            let rx = radius * 0.86 * top_pinch;
            let ry = if a < 0.0 { radius * 1.42 } else { radius * 0.96 };
            [cx + rx * a.cos(), cy + ry * a.sin() + s * radius * 0.04]
        })
        .collect()
}

/// 内置饱满种子轮廓（48 点闭合，平滑过渡水滴→嫩芽）。
#[must_use]
pub fn morph_seed(cx: f32, cy: f32, rx: f32, ry: f32) -> Vec<[f32; 2]> {
    let n = 48usize;
    (0..n)
        .map(|i| {
            let a = (i as f32 / n as f32) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
            let taper = 0.78 + 0.22 * a.sin().abs();
            [cx + rx * taper * a.cos(), cy + ry * a.sin()]
        })
        .collect()
}

/// 内置莲瓣/新芽轮廓（48 点闭合，尖端收束、中腹饱满）。
#[must_use]
pub fn morph_lotus_petal(cx: f32, cy: f32, rx: f32, ry: f32) -> Vec<[f32; 2]> {
    let n = 48usize;
    let mut pts = Vec::with_capacity(n);
    for i in 0..n {
        let a = (i as f32 / n as f32) * std::f32::consts::TAU;
        // 优雅尖顶丰润荷瓣（顶部修长收尖、中下部柔和饱满，无菱形折角）
        let s = a.sin();
        let c = a.cos();
        let y_norm = -c; // -1 at tip (top), +1 at base (bottom)
        let taper = if y_norm < 0.0 {
            // 顶部优雅收尖（平滑三次曲线）
            (1.0 + y_norm).clamp(0.0, 1.0).powf(0.72)
        } else {
            // 底部圆润收敛
            (1.0 - y_norm * 0.45).clamp(0.3, 1.0)
        };
        let x = cx + s * rx * taper;
        let y = cy + y_norm * ry;
        pts.push([x, y]);
    }
    pts
}

/// 内置展翅飞鹤/飞鸟剪影轮廓（48 点闭合，避免“双翼色块”单调感）。
#[must_use]
pub fn morph_flying_bird(cx: f32, cy: f32, wingspan: f32, wing_flap: f32) -> Vec<[f32; 2]> {
    // 48 点舒展国风仙鹤剪影（修长鹤颈与喙、拱形大展翼、柔美尾羽，告别生硬三角块）
    let hw = wingspan * 0.5;
    let flap = wing_flap.clamp(-1.0, 1.0);
    let lift = flap * hw * 0.42;
    let ctrl: &[[f32; 2]] = &[
        // 鹤喙尖 -> 鹤头 -> 修长颈部上缘
        [cx + hw * 0.56, cy - hw * 0.06],
        [cx + hw * 0.44, cy - hw * 0.11],
        [cx + hw * 0.28, cy - hw * 0.07],
        [cx + hw * 0.14, cy - hw * 0.06],
        // 前翼（左/上展翼）优雅弧形前缘 -> 翼尖
        [cx + hw * 0.04, cy - hw * 0.24 - lift * 0.55],
        [cx - hw * 0.22, cy - hw * 0.42 - lift * 0.92],
        [cx - hw * 0.62, cy - hw * 0.34 - lift],
        [cx - hw * 0.96, cy - hw * 0.14 - lift * 0.85],
        // 翼尖飞羽收弧 -> 后缘回收到鹤背
        [cx - hw * 0.72, cy - hw * 0.04 - lift * 0.48],
        [cx - hw * 0.42, cy - hw * 0.02 - lift * 0.22],
        // 柔美尾羽
        [cx - hw * 0.64, cy + hw * 0.12],
        [cx - hw * 0.46, cy + hw * 0.16],
        [cx - hw * 0.22, cy + hw * 0.10],
        // 后翼（下掠翼）舒展弧度
        [cx - hw * 0.36, cy + hw * 0.32 + lift * 0.55],
        [cx - hw * 0.14, cy + hw * 0.44 + lift * 0.72],
        [cx + hw * 0.08, cy + hw * 0.26 + lift * 0.38],
        // 鹤腹 -> 颈部下缘回到鹤喙
        [cx + hw * 0.18, cy + hw * 0.07],
        [cx + hw * 0.36, cy + hw * 0.01],
    ];
    // 沿闭合控制多边形均匀重采样至 48 点，确保与其它 48 点轮廓无缝形变
    let m = ctrl.len();
    let mut seg_lens = Vec::with_capacity(m);
    let mut total = 0.0f32;
    for i in 0..m {
        let a = ctrl[i];
        let b = ctrl[(i + 1) % m];
        let d = (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-4);
        seg_lens.push(d);
        total += d;
    }
    let mut out = Vec::with_capacity(48);
    for k in 0..48 {
        let mut target = (k as f32 / 48.0) * total;
        let mut idx = 0usize;
        while idx + 1 < m && target > seg_lens[idx] {
            target -= seg_lens[idx];
            idx += 1;
        }
        let t = (target / seg_lens[idx]).clamp(0.0, 1.0);
        let a = ctrl[idx];
        let b = ctrl[(idx + 1) % m];
        out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
    }
    out
}

/// 内置圆满明月轮廓（48 点顺时针闭合）。
#[must_use]
pub fn morph_full_moon(cx: f32, cy: f32, radius: f32) -> Vec<[f32; 2]> {
    let n = 48usize;
    (0..n)
        .map(|i| {
            let a = (i as f32 / n as f32) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
            [cx + radius * a.cos(), cy + radius * a.sin()]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposure_modes_quantize_frames() {
        assert_eq!(ExposureMode::OnOnes.quantize_frame(5), 5);
        assert_eq!(ExposureMode::OnTwos.quantize_frame(5), 4);
        assert_eq!(ExposureMode::OnTwos.quantize_frame(6), 6);
        assert_eq!(ExposureMode::OnThrees.quantize_frame(8), 6);
        assert_eq!(ExposureMode::Custom { hold: 4 }.quantize_frame(7), 4);
    }

    #[test]
    fn motion_path_arc_length_and_auto_orient_work() {
        let mp = MotionPath {
            points: vec![[0.0, 0.0], [100.0, 0.0], [200.0, 100.0]],
            start_frame: 0.0,
            end_frame: 20.0,
            easing: Easing::Linear,
            auto_orient: true,
            orient_offset_deg: 0.0,
            loop_path: false,
        };
        let (x0, y0, a0) = mp.sample(0.0).expect("start");
        let (xm, ym, am) = mp.sample(10.0).expect("mid");
        let (x1, y1, a1) = mp.sample(20.0).expect("end");
        assert!((x0 - 0.0).abs() < 1e-2 && (y0 - 0.0).abs() < 1e-2);
        assert!((x1 - 200.0).abs() < 1e-2 && (y1 - 100.0).abs() < 1e-2);
        assert!(xm > 70.0 && xm < 150.0 && ym > 0.0 && ym < 60.0);
        assert!(a0.unwrap().abs() < 20.0);
        assert!(am.unwrap() > 10.0 && a1.unwrap() > 25.0);
    }
}

/// 逐像素流体风场形变配置（适用于手绘水彩/原画位图中的围巾、发丝、芦苇、水面与云海）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindWarp {
    /// 水平最大位移幅度（像素，默认 0.0）。
    #[serde(default)]
    pub amp_x: f32,
    /// 垂直最大位移幅度（像素，默认 6.0）。
    #[serde(default = "default_wind_amp_y")]
    pub amp_y: f32,
    /// 空间波频（弧度/像素，默认 0.018）。
    #[serde(default = "default_wind_spatial_freq")]
    pub spatial_freq: f32,
    /// 时间波频（Hz，默认 0.9）。
    #[serde(default = "default_wind_speed_hz")]
    pub speed_hz: f32,
    /// 风波传播方向角（度，0=向右，180=向左飘动，默认 180.0）。
    #[serde(default = "default_wind_angle_deg")]
    pub angle_deg: f32,
    /// 生效区域边界（归一化 0.0..1.0，外部平滑衰减至 0，保证主体/窗框稳固不动）。
    #[serde(default)]
    pub region_x_min: f32,
    #[serde(default = "default_wind_one")]
    pub region_x_max: f32,
    #[serde(default)]
    pub region_y_min: f32,
    #[serde(default = "default_wind_one")]
    pub region_y_max: f32,
    /// 区域边缘羽化宽度（归一化 0.0..0.5，默认 0.10）。
    #[serde(default = "default_wind_feather")]
    pub feather: f32,
    /// 锚定梯度模式：0=均匀，1=右锚向左渐强（向左飘围巾），2=左锚向右渐强，3=底锚向上渐强（芦苇/树冠）。
    #[serde(default)]
    pub anchor_mode: u8,
}

fn default_wind_amp_y() -> f32 { 6.0 }
fn default_wind_spatial_freq() -> f32 { 0.018 }
fn default_wind_speed_hz() -> f32 { 0.9 }
fn default_wind_angle_deg() -> f32 { 180.0 }
fn default_wind_one() -> f32 { 1.0 }
fn default_wind_feather() -> f32 { 0.10 }

impl Default for WindWarp {
    fn default() -> Self {
        Self {
            amp_x: 0.0,
            amp_y: 6.0,
            spatial_freq: 0.018,
            speed_hz: 0.9,
            angle_deg: 180.0,
            region_x_min: 0.0,
            region_x_max: 1.0,
            region_y_min: 0.0,
            region_y_max: 1.0,
            feather: 0.10,
            anchor_mode: 0,
        }
    }
}

fn default_speed_scale() -> f32 {
    1.0
}


// ── 跨类型动画高阶构建器（漫画对话气泡、口型切换、水墨曲线、动效/氛围轨道快捷构造） ──

impl InkStrokeClip {
    /// 基于二次贝塞尔曲线自动采样生成带自然起笔/收笔压感渐变的真物理水墨笔触，避免手写数十个 `[x, y, pressure]` 点。
    #[allow(clippy::too_many_arguments)]
    pub fn quadratic_brush_curve(
        start_frame: u32,
        draw_frames: u32,
        p0: [f32; 2],
        p1: [f32; 2],
        p2: [f32; 2],
        samples: usize,
        size_px: f32,
        brush_name: impl Into<String>,
    ) -> Self {
        let n = samples.max(4);
        let mut points = Vec::with_capacity(n);
        for i in 0..n {
            let t = i as f32 / (n - 1) as f32;
            let u = 1.0 - t;
            let x = u * u * p0[0] + 2.0 * u * t * p1[0] + t * t * p2[0];
            let y = u * u * p0[1] + 2.0 * u * t * p1[1] + t * t * p2[1];
            // 起笔蓄力 -> 中锋饱满 -> 收笔出锋
            let pressure = (0.35 + 0.65 * (std::f32::consts::PI * t).sin().powf(0.65)).clamp(0.2, 1.0);
            points.push([x, y, pressure]);
        }
        Self {
            start_frame,
            draw_frames: draw_frames.max(1),
            points,
            size_px,
            brush_name: brush_name.into(),
            tip_rgb: [18, 20, 24],
            belly_rgb: [46, 52, 60],
            tip_ink: 0.92,
            belly_ink: 0.56,
            water: 0.44,
            pigment_type: default_pigment(),
            evolve_steps: 2,
            ..Self::default()
        }
    }
}

/// 漫画/动画对话气泡视觉风格。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeechBubbleStyle {
    /// 经典白底深墨描边圆角漫画气泡。
    Classic,
    /// 赛博/HUD 深色半透明霓虹边框对话框。
    CyberHud,
    /// 暖纸感绘本对白气泡。
    Storybook,
}

/// 漫画/动画对话气泡一键构建器：自动同步气泡底板、指向说话者的尾巴、居中文本与弹性弹出动画。
#[derive(Debug, Clone)]
pub struct SpeechBubbleBuilder {
    canvas_w: u32,
    canvas_h: u32,
    text: String,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    tail_tip: Option<[f32; 2]>,
    style: SpeechBubbleStyle,
    font_size: f32,
    in_frame: u32,
    out_frame: u32,
    pop_in_frames: u32,
    fill: Option<[u8; 4]>,
    stroke: Option<[u8; 4]>,
    text_color: Option<[u8; 4]>,
}

impl SpeechBubbleBuilder {
    pub fn new(
        canvas_w: u32,
        canvas_h: u32,
        text: impl Into<String>,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    ) -> Self {
        Self {
            canvas_w,
            canvas_h,
            text: text.into(),
            x,
            y,
            w: w.max(60.0),
            h: h.max(40.0),
            tail_tip: None,
            style: SpeechBubbleStyle::Classic,
            font_size: 28.0,
            in_frame: 0,
            out_frame: 71,
            pop_in_frames: 7,
            fill: None,
            stroke: None,
            text_color: None,
        }
    }

    pub fn tail_at(mut self, tip_x: f32, tip_y: f32) -> Self {
        self.tail_tip = Some([tip_x, tip_y]);
        self
    }

    pub fn style(mut self, style: SpeechBubbleStyle) -> Self {
        self.style = style;
        self
    }

    pub fn font_size(mut self, sz: f32) -> Self {
        self.font_size = sz;
        self
    }

    pub fn range(mut self, in_f: u32, out_f: u32) -> Self {
        self.in_frame = in_f;
        self.out_frame = out_f;
        self
    }

    pub fn pop_in(mut self, frames: u32) -> Self {
        self.pop_in_frames = frames;
        self
    }

    pub fn colors(mut self, fill: [u8; 4], stroke: [u8; 4], text_color: [u8; 4]) -> Self {
        self.fill = Some(fill);
        self.stroke = Some(stroke);
        self.text_color = Some(text_color);
        self
    }

    /// 生成同步的 `[气泡底板轨道, 对白文字轨道]`，可直接 `tracks.extend(...)` 接入项目。
    pub fn build_tracks(self, id_prefix: &str, base_z_index: i32) -> Vec<Track> {
        let (def_fill, def_stroke, def_text, corner_rx) = match self.style {
            SpeechBubbleStyle::Classic => ([252, 250, 245, 246], [28, 30, 38, 255], [24, 26, 34, 255], 24.0),
            SpeechBubbleStyle::CyberHud => ([14, 22, 38, 232], [56, 232, 255, 255], [225, 248, 255, 255], 10.0),
            SpeechBubbleStyle::Storybook => ([252, 243, 224, 246], [96, 68, 46, 255], [58, 40, 26, 255], 28.0),
        };
        let fill = self.fill.unwrap_or(def_fill);
        let stroke = self.stroke.unwrap_or(def_stroke);
        let text_color = self.text_color.unwrap_or(def_text);

        let mut shapes = Vec::new();
        // 先画指向尾巴（被圆角底板盖住根部接缝，轮廓自然）
        if let Some([tx, ty]) = self.tail_tip {
                        let cy = self.y + self.h * 0.5;
            let bx = tx.clamp(self.x + 28.0, self.x + self.w - 28.0);
            let by = if ty >= cy { self.y + self.h - 4.0 } else { self.y + 4.0 };
            let half_base = (self.w * 0.08).clamp(12.0, 24.0);
            let p1 = [(bx - half_base).max(self.x + 12.0), by];
            let p2 = [(bx + half_base).min(self.x + self.w - 12.0), by];
            let tip = [tx.clamp(2.0, self.canvas_w as f32 - 2.0), ty.clamp(2.0, self.canvas_h as f32 - 2.0)];
            shapes.push(VectorShape::Polygon {
                points: vec![p1, p2, tip],
                fill,
                stroke: Some(stroke),
                stroke_width: 3.2,
            });
        }
        shapes.push(VectorShape::RoundedRect {
            x: self.x.max(2.0),
            y: self.y.max(2.0),
            w: self.w,
            h: self.h,
            rx: corner_rx,
            fill,
            stroke: Some(stroke),
            stroke_width: 3.2,
        });

        let pivot_x = self.x + self.w * 0.5;
        let pivot_y = self.y + self.h * 0.5;
        let tf = if self.pop_in_frames > 0 {
            let f0 = self.in_frame as f32;
            let f_peak = f0 + (self.pop_in_frames as f32) * 0.65;
            let f_end = f0 + self.pop_in_frames as f32;
            let make_tf = |s: f32| Transform2D {
                tx: 0.0,
                ty: 0.0,
                sx: s,
                sy: s,
                rot_deg: 0.0,
                skew_x_deg: 0.0,
                skew_y_deg: 0.0,
                pivot_x,
                pivot_y,
                opacity: 1.0,
            };
            AnimTrack {
                default_value: make_tf(1.0),
                keyframes: vec![
                    crate::keyframe::Keyframe::new(f0, make_tf(0.18), Easing::EaseOutCubic),
                    crate::keyframe::Keyframe::new(f_peak, make_tf(1.07), Easing::EaseOutCubic),
                    crate::keyframe::Keyframe::new(f_end, make_tf(1.0), Easing::EaseInOutCubic),
                ], extrapolation: crate::keyframe::ExtrapolationMode::Clamp }
        } else {
            AnimTrack::constant(Transform2D::default())
        };

        let mut bubble_effects = LayerEffects::default();
        bubble_effects.drop_shadow = Some(crate::text_and_fx::DropShadow {
            color: [10, 14, 24, 90],
            dx: 0.0,
            dy: 6.0,
            blur_px: 10.0,
        });

        let bubble_track = Track {
            id: format!("{id_prefix}_bg"),
            name: format!("{id_prefix}_bg"),
            z_index: base_z_index,
            in_frame: Some(self.in_frame),
            out_frame: Some(self.out_frame),
            transform: tf.clone(),
            effects: bubble_effects,
            content: TrackKind::StaticShapes {
                canvas_w: self.canvas_w,
                canvas_h: self.canvas_h,
                shapes,
            },
            ..Default::default()
        };

        let line_count = self.text.lines().count().max(1) as f32;
        let total_text_h = (line_count - 1.0) * self.font_size * 1.2 + self.font_size;
        let text_y = self.y + ((self.h - total_text_h) * 0.5).max(8.0);
        let mut text_track = TextTrackBuilder::new(
            self.canvas_w,
            self.canvas_h,
            self.text,
            self.x + self.w * 0.5,
            text_y,
        )
        .font_size(self.font_size)
        .color(text_color)
        .align(TextAlign::Center)
        .max_width((self.w - 36.0).max(60.0))
        .range(self.in_frame, self.out_frame)
        .build(format!("{id_prefix}_txt"), format!("{id_prefix}_txt"), base_z_index + 1);
        text_track.transform = tf;

        vec![bubble_track, text_track]
    }
}

/// 2D 角色对话口型与表情切换（`TrackKind::SlotSwitch`）流式构建器。
#[derive(Debug, Clone)]
pub struct LipSyncTrackBuilder {
    canvas_w: u32,
    canvas_h: u32,
    slots: std::collections::BTreeMap<String, SlotAsset>,
    cues: Vec<SlotCue>,
    idle_slot: Option<String>,
}

impl LipSyncTrackBuilder {
    pub fn new(canvas_w: u32, canvas_h: u32) -> Self {
        Self {
            canvas_w,
            canvas_h,
            slots: std::collections::BTreeMap::new(),
            cues: Vec::new(),
            idle_slot: None,
        }
    }

    pub fn slot_shapes(mut self, name: impl Into<String>, shapes: Vec<VectorShape>) -> Self {
        self.slots.insert(name.into(), SlotAsset::Shapes { shapes });
        self
    }

    pub fn slot_file(mut self, name: impl Into<String>, path: impl Into<String>) -> Self {
        self.slots.insert(
            name.into(),
            SlotAsset::Bitmap {
                file_path: Some(path.into()),
                rgba_b64: None,
                width: 0,
                height: 0,
            },
        );
        self
    }

    pub fn slot_rgba_b64(mut self, name: impl Into<String>, width: u32, height: u32, rgba_b64: String) -> Self {
        self.slots.insert(
            name.into(),
            SlotAsset::Bitmap {
                file_path: None,
                rgba_b64: Some(rgba_b64),
                width,
                height,
            },
        );
        self
    }

    pub fn idle_slot(mut self, name: impl Into<String>) -> Self {
        self.idle_slot = Some(name.into());
        self
    }

    pub fn cue(mut self, frame: u32, slot_name: impl Into<String>) -> Self {
        self.cues.push(SlotCue {
            frame: frame as f32,
            slot: slot_name.into(),
        });
        self
    }

    /// 在 `[start_frame, end_frame]` 对话区间内自动按节拍循环切换口型槽位，结束后自动闭合回 `idle_slot`。
    pub fn speak_span(
        mut self,
        start_frame: u32,
        end_frame: u32,
        open_slots: &[&str],
        cadence_frames: u32,
    ) -> Self {
        if open_slots.is_empty() || end_frame <= start_frame {
            return self;
        }
        let step = cadence_frames.max(2);
        let idle = self.idle_slot.clone().unwrap_or_else(|| open_slots[0].to_string());
        let mut f = start_frame;
        let mut idx = 0usize;
        while f < end_frame {
            let slot = if idx % 3 == 2 {
                idle.clone()
            } else {
                open_slots[(idx + (idx / 3)) % open_slots.len()].to_string()
            };
            self.cues.push(SlotCue { frame: f as f32, slot });
            f = f.saturating_add(step);
            idx += 1;
        }
        self.cues.push(SlotCue {
            frame: end_frame as f32,
            slot: idle,
        });
        self
    }

    pub fn build(mut self, id: impl Into<String>, name: impl Into<String>, z_index: i32) -> Track {
        self.cues.sort_by(|a, b| a.frame.partial_cmp(&b.frame).unwrap_or(std::cmp::Ordering::Equal));
        Track {
            id: id.into(),
            name: name.into(),
            z_index,
            content: TrackKind::SlotSwitch {
                canvas_w: self.canvas_w,
                canvas_h: self.canvas_h,
                slots: self.slots,
                cues: self.cues,
                default_slot: self.idle_slot,
            },
            ..Default::default()
        }
    }
}

// ── Motion Graphics / 氛围 / 物理仪表快捷 Track 构造器 ──

impl Track {
    /// 快捷创建程序化仪表轨道（VU 表 / 合成器旋钮 / CRT 示波器 / 极简进度条）。
    #[allow(clippy::too_many_arguments)]
    pub fn procedural_gauge(
        id: impl Into<String>,
        z_index: i32,
        canvas_w: u32,
        canvas_h: u32,
        gauge_kind: crate::atmosphere_and_gauges::GaugeKind,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        value: AnimTrack<f32>,
    ) -> Self {
        let id_s = id.into();
        Track {
            id: id_s.clone(),
            name: id_s,
            z_index,
            content: TrackKind::ProceduralGauge {
                canvas_w,
                canvas_h,
                gauge_kind,
                x,
                y,
                width,
                height,
                value,
                primary_color: default_gauge_primary(),
                accent_color: default_gauge_accent(),
                bg_color: default_gauge_bg(),
                outline_color: default_gauge_outline(),
                seed: default_particle_seed(),
            },
            ..Default::default()
        }
    }

    /// 覆盖程序化仪表的配色主题（如深色赛博 CRT 示波器、霓虹旋钮、暖金表盘）。
    pub fn with_gauge_colors(
        mut self,
        primary: [u8; 4],
        accent: [u8; 4],
        bg: [u8; 4],
        outline: [u8; 4],
    ) -> Self {
        if let TrackKind::ProceduralGauge {
            primary_color,
            accent_color,
            bg_color,
            outline_color,
            ..
        } = &mut self.content
        {
            *primary_color = primary;
            *accent_color = accent;
            *bg_color = bg;
            *outline_color = outline;
        }
        self
    }

    /// 快捷创建垂挂物理电缆/合成器跳线轨道。
    #[allow(clippy::too_many_arguments)]
    pub fn cable(
        id: impl Into<String>,
        z_index: i32,
        canvas_w: u32,
        canvas_h: u32,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        sag_px: f32,
        color: [u8; 4],
    ) -> Self {
        let id_s = id.into();
        Track {
            id: id_s.clone(),
            name: id_s,
            z_index,
            content: TrackKind::Cable {
                canvas_w,
                canvas_h,
                x0,
                y0,
                x1,
                y1,
                sag_px,
                sway_amp: default_cable_sway(),
                sway_hz: default_cable_hz(),
                thickness: default_cable_thick(),
                color,
                outline_color: Some([12, 16, 26, 220]),
                seed: default_particle_seed(),
            },
            ..Default::default()
        }
    }

    /// 快捷创建动态点光源（支持 Add/Screen 混合与自然微闪）。
    #[allow(clippy::too_many_arguments)]
    pub fn point_light(
        id: impl Into<String>,
        z_index: i32,
        canvas_w: u32,
        canvas_h: u32,
        x: f32,
        y: f32,
        radius: f32,
        color: [u8; 4],
        intensity: f32,
    ) -> Self {
        let id_s = id.into();
        Track {
            id: id_s.clone(),
            name: id_s,
            z_index,
            blend_mode: BlendMode::Add,
            content: TrackKind::PointLight {
                canvas_w,
                canvas_h,
                x,
                y,
                radius,
                color,
                intensity,
                intensity_keyframes: None,
                flicker_hz: 1.8,
                flicker_amp: 0.08,
                falloff_power: 2.0,
                seed: default_particle_seed(),
            },
            ..Default::default()
        }
    }

    /// 快捷创建雨滴玻璃折射与散景光斑轨道。
    pub fn rain_glass(
        id: impl Into<String>,
        z_index: i32,
        canvas_w: u32,
        canvas_h: u32,
        drop_count: u32,
        intensity: f32,
    ) -> Self {
        let id_s = id.into();
        Track {
            id: id_s.clone(),
            name: id_s,
            z_index,
            blend_mode: BlendMode::Screen,
            content: TrackKind::RainGlass {
                canvas_w,
                canvas_h,
                drop_count,
                speed: 1.0,
                streak_length: default_rain_streak_len(),
                refraction_tint: default_rain_refraction(),
                bokeh_tint: default_rain_bokeh(),
                intensity,
                seed: default_particle_seed(),
            },
            ..Default::default()
        }
    }

    /// 快捷创建屏幕空间水面倒影与动态波纹轨道。
    /// 若 `horizon_y` 在 `(0.0, 1.0]` 区间，自动按画布高度比例换算为像素纵坐标，防止误传比例导致全屏条纹。
    pub fn water_reflection(
        id: impl Into<String>,
        z_index: i32,
        canvas_w: u32,
        canvas_h: u32,
        horizon_y: f32,
        reflection_strength: f32,
    ) -> Self {
        Self::water_reflection_tinted(
            id,
            z_index,
            canvas_w,
            canvas_h,
            horizon_y,
            reflection_strength,
            default_water_tint(),
            default_ripple_amp(),
            default_water_sheen(),
        )
    }

    /// 快捷创建带自定义水色与波纹参数的屏幕空间水面倒影轨道（适配宣纸暖调、熟绢古金色与暮色江水）。
    #[allow(clippy::too_many_arguments)]
    pub fn water_reflection_tinted(
        id: impl Into<String>,
        z_index: i32,
        canvas_w: u32,
        canvas_h: u32,
        horizon_y: f32,
        reflection_strength: f32,
        tint: [u8; 4],
        ripple_amp: f32,
        sheen_strength: f32,
    ) -> Self {
        let id_s = id.into();
        let resolved_y = if horizon_y > 0.0 && horizon_y <= 1.0 {
            horizon_y * canvas_h as f32
        } else {
            horizon_y.clamp(0.0, canvas_h as f32)
        };
        Track {
            id: id_s.clone(),
            name: id_s,
            z_index,
            content: TrackKind::WaterReflection {
                canvas_w,
                canvas_h,
                horizon_y: resolved_y,
                ripple_amp: ripple_amp.max(0.0),
                ripple_freq: default_ripple_freq(),
                ripple_speed: 0.75,
                tint,
                reflection_strength: reflection_strength.clamp(0.0, 1.0),
                sheen_strength: sheen_strength.clamp(0.0, 1.0),
            },
            ..Default::default()
        }
    }

    /// 快捷创建百叶窗/树影/窗格投影轨道（默认 Multiply 混合）。
    pub fn gobo_shadow(
        id: impl Into<String>,
        z_index: i32,
        canvas_w: u32,
        canvas_h: u32,
        pattern: crate::atmosphere_and_gauges::GoboPattern,
        angle_deg: f32,
        spacing_px: f32,
    ) -> Self {
        let id_s = id.into();
        Track {
            id: id_s.clone(),
            name: id_s,
            z_index,
            blend_mode: BlendMode::Multiply,
            content: TrackKind::GoboShadow {
                canvas_w,
                canvas_h,
                pattern,
                angle_deg,
                spacing_px,
                bar_width_px: (spacing_px * 0.34).max(8.0),
                softness_px: default_gobo_soft(),
                shadow_color: default_gobo_color(),
                drift_speed: 8.0,
            },
            ..Default::default()
        }
    }

    /// 快捷创建丁达尔体积光束轨道（默认 Screen 混合）。
    #[allow(clippy::too_many_arguments)]
        /// 完整可调光影投影（GoboShadow）便捷构造器：显式开放阴影强度、柔边模糊与影色，避免默认过重。
    #[allow(clippy::too_many_arguments)]
    pub fn gobo_shadow_styled(
        id: impl Into<String>,
        z_index: i32,
        canvas_w: u32,
        canvas_h: u32,
        pattern: crate::atmosphere_and_gauges::GoboPattern,
        angle_deg: f32,
        spacing_px: f32,
        intensity: f32,
        softness_px: f32,
        shadow_color: [u8; 4],
    ) -> Self {
        let id_s = id.into();
        Track {
            id: id_s.clone(),
            name: id_s,
            z_index,
            blend_mode: BlendMode::Multiply,
            transform: AnimTrack::constant(Transform2D { opacity: intensity.clamp(0.0, 1.0), ..Default::default() }),
            content: TrackKind::GoboShadow {
                canvas_w,
                canvas_h,
                pattern,
                angle_deg,
                spacing_px,
                bar_width_px: (spacing_px * 0.34).max(8.0),
                softness_px: softness_px.clamp(0.5, 48.0),
                shadow_color,
                drift_speed: 8.0,
            },
            ..Default::default()
        }
    }

    pub fn volumetric_rays(
        id: impl Into<String>,
        z_index: i32,
        canvas_w: u32,
        canvas_h: u32,
        origin_x: f32,
        origin_y: f32,
        angle_deg: f32,
        color: [u8; 4],
    ) -> Self {
        let id_s = id.into();
        Track {
            id: id_s.clone(),
            name: id_s,
            z_index,
            blend_mode: BlendMode::Screen,
            content: TrackKind::VolumetricRays {
                canvas_w,
                canvas_h,
                origin_x,
                origin_y,
                angle_deg,
                spread_deg: default_rays_spread(),
                ray_count: default_rays_count(),
                length: default_rays_len(),
                color,
                intensity: 0.72,
                shimmer_hz: default_rays_shimmer(),
                dust_strength: default_rays_dust(),
                seed: default_particle_seed(),
            },
            ..Default::default()
        }
    }



    /// 快捷创建赛璐璐手绘特效轨道（烟尘 / 闪电 / 火花 / 中村方块 / 月牙斩击）。
    #[allow(clippy::too_many_arguments)]
    /// 快捷创建国风传统朱文印章轨道组（朱砂圆角外框 + 宋体印文），适配青绿山水/水墨卷轴落款。
    #[allow(clippy::too_many_arguments)]
    pub fn vermilion_seal_tracks(
        id_prefix: impl Into<String>,
        z_index: i32,
        canvas_w: u32,
        canvas_h: u32,
        x: f32,
        y: f32,
        size: f32,
        glyph: impl Into<String>,
        start_frame: u32,
    ) -> Vec<Track> {
        let prefix = id_prefix.into();
        let crimson = [178, 38, 28, 228];
        let mut frame_track = Track {
            id: format!("{prefix}_box"),
            name: format!("{prefix}_box"),
            z_index,
            in_frame: Some(start_frame),
            content: TrackKind::StaticShapes {
                canvas_w,
                canvas_h,
                shapes: vec![
                    VectorShape::RoundedRect {
                        x,
                        y,
                        w: size,
                        h: size,
                        rx: (size * 0.10).max(2.0),
                        fill: [178, 38, 28, 24],
                        stroke: Some(crimson),
                        stroke_width: (size * 0.075).max(2.0),
                    },
                ],
            },
            ..Default::default()
        };
        let mut tf_in = Transform2D::default();
        tf_in.opacity = 0.0;
        let mut tf_on = Transform2D::default();
        tf_on.opacity = 0.92;
        frame_track.transform = AnimTrack {
            default_value: tf_on,
            keyframes: vec![
                crate::keyframe::Keyframe::new(start_frame as f32, tf_in, Easing::EaseOutCubic),
                crate::keyframe::Keyframe::new((start_frame + 12) as f32, tf_on, Easing::EaseOutCubic),
            ], extrapolation: crate::keyframe::ExtrapolationMode::Clamp };
        let text_track = TextTrackBuilder::new(
            canvas_w,
            canvas_h,
            glyph,
            x + size * 0.5,
            y + size * 0.16,
        )
        .font_size(size * 0.62)
        .font_family("serif")
        .color(crimson)
        .align(TextAlign::Center)
        .stagger(TextStaggerMode::FadeUp, start_frame, 1.0)
        .build(format!("{prefix}_char"), format!("{prefix}_char"), z_index + 1);
        vec![frame_track, text_track]
    }

    pub fn cel_fx(
        id: impl Into<String>,
        z_index: i32,
        canvas_w: u32,
        canvas_h: u32,
        kind: crate::sakuga::CelFxKind,
        start_frame: u32,
        duration_frames: u32,
        origin_uv: [f32; 2],
        scale: f32,
    ) -> Self {
        let id_s = id.into();
        Track {
            id: id_s.clone(),
            name: id_s,
            z_index,
            content: TrackKind::CelFx {
                params: crate::sakuga::CelFxParams {
                    canvas_w,
                    canvas_h,
                    kind,
                    start_frame,
                    duration_frames,
                    origin_uv,
                    lit_color: [248, 240, 224, 240],
                    shade_color: [198, 180, 156, 230],
                    outline_color: [42, 34, 28, 225],
                    count: 9,
                    scale,
                    seed: 99,
                },
            },
            ..Default::default()
        }
    }

    /// 快捷创建真物理水墨宣纸轨道（默认生宣 + 湿墨实时晕染）。
    pub fn ink_physics(
        id: impl Into<String>,
        z_index: i32,
        canvas_w: u32,
        canvas_h: u32,
        strokes: Vec<InkStrokeClip>,
    ) -> Self {
        let id_s = id.into();
        Track {
            id: id_s.clone(),
            name: id_s,
            z_index,
            content: TrackKind::InkPhysics {
                canvas_w,
                canvas_h,
                seed: 42,
                paper_kind: "sheng_xuan".to_string(),
                live_wet_bloom: true,
                bloom_substeps_per_frame: 1,
                advection_px_per_frame: [0.0, 0.0],
                strokes,
            },
            ..Default::default()
        }
    }

    /// 快捷创建飘动烟雾/咖啡热气/霓虹薄雾轨道。
    #[allow(clippy::too_many_arguments)]
    pub fn smoke_flow(
        id: impl Into<String>,
        z_index: i32,
        canvas_w: u32,
        canvas_h: u32,
        primary_color: [u8; 4],
        secondary_color: [u8; 4],
        density: f32,
        region: Option<[f32; 4]>,
    ) -> Self {
        let id_s = id.into();
        Track {
            id: id_s.clone(),
            name: id_s,
            z_index,
            blend_mode: BlendMode::Screen,
            content: TrackKind::SmokeFlow {
                canvas_w,
                canvas_h,
                primary_color,
                secondary_color,
                flow_x: 16.0,
                flow_y: -26.0,
                scale: default_smoke_scale(),
                turbulence: 1.0,
                density,
                region,
                seed: default_particle_seed(),
            },
            ..Default::default()
        }
    }
}


impl AnimationProject {
    /// 快捷创建单镜头工程（自动居中摄影机并填充默认后处理与宣纸参数，消除样板结构体错误）。
    pub fn new(title: impl Into<String>, width: u32, height: u32, fps: u32, total_frames: u32) -> Self {
        Self {
            title: title.into(),
            width,
            height,
            fps,
            total_frames,
            background_rgba: [12, 14, 22, 255],
            paper_lock: PaperLockMode::WorldSpace,
            paper_grain_strength: 0.0,
            camera: Camera2D::centered(width, height),
            tracks: Vec::new(),
            markers: Vec::new(),
            post_process: PostProcess::default(),
            post_process_keyframes: Vec::new(),
            transitions: Vec::new(),
            variables: std::collections::HashMap::new(),
        }
    }

    pub fn with_background(mut self, rgba: [u8; 4]) -> Self {
        self.background_rgba = rgba;
        self
    }

    pub fn with_tracks(mut self, tracks: Vec<Track>) -> Self {
        self.tracks = tracks;
        self
    }

    pub fn with_post_process(mut self, pp: PostProcess) -> Self {
        self.post_process = pp;
        self
    }
}


// ── 矢量形变、运动路径与遮罩揭示流式构建器（科普/动态图形高阶原语） ──

/// 生成闭合正圆多边形控制点（用于 `VectorMorphBuilder` 平滑形变）。
pub fn morph_circle(cx: f32, cy: f32, radius: f32, segments: usize) -> Vec<[f32; 2]> {
    let n = segments.max(8);
    (0..n)
        .map(|i| {
            let a = std::f32::consts::TAU * (i as f32) / (n as f32) - std::f32::consts::FRAC_PI_2;
            [cx + radius * a.cos(), cy + radius * a.sin()]
        })
        .collect()
}

/// 生成闭合多角星形控制点（用于 `VectorMorphBuilder` 平滑形变）。
pub fn morph_star(cx: f32, cy: f32, r_outer: f32, r_inner: f32, spikes: usize) -> Vec<[f32; 2]> {
    let s = spikes.max(3);
    let n = s * 2;
    (0..n)
        .map(|i| {
            let a = std::f32::consts::TAU * (i as f32) / (n as f32) - std::f32::consts::FRAC_PI_2;
            let r = if i % 2 == 0 { r_outer } else { r_inner };
            [cx + r * a.cos(), cy + r * a.sin()]
        })
        .collect()
}

/// 生成闭合圆角矩形轮廓点（用于卡片/芯片/舱体与圆形平滑形变）。
pub fn morph_rounded_rect(cx: f32, cy: f32, w: f32, h: f32, corner_r: f32, per_corner: usize) -> Vec<[f32; 2]> {
    let hw = (w * 0.5).max(4.0);
    let hh = (h * 0.5).max(4.0);
    let r = corner_r.clamp(1.0, hw.min(hh) * 0.95);
    let steps = per_corner.max(3);
    let corners = [
        (cx + hw - r, cy - hh + r, -std::f32::consts::FRAC_PI_2, 0.0),
        (cx + hw - r, cy + hh - r, 0.0, std::f32::consts::FRAC_PI_2),
        (cx - hw + r, cy + hh - r, std::f32::consts::FRAC_PI_2, std::f32::consts::PI),
        (cx - hw + r, cy - hh + r, std::f32::consts::PI, std::f32::consts::PI * 1.5),
    ];
    let mut pts = Vec::with_capacity(steps * 4);
    for (kx, ky, a0, a1) in corners {
        for i in 0..steps {
            let t = i as f32 / steps as f32;
            let a = a0 + (a1 - a0) * t;
            pts.push([kx + r * a.cos(), ky + r * a.sin()]);
        }
    }
    pts
}

/// 生成简洁火箭轮廓点（适合科普/科技形变动画）。
pub fn morph_rocket(cx: f32, cy: f32, scale: f32) -> Vec<[f32; 2]> {
    let raw: &[[f32; 2]] = &[
        [0.0, -96.0],
        [24.0, -56.0],
        [34.0, -10.0],
        [34.0, 38.0],
        [58.0, 68.0],
        [30.0, 64.0],
        [20.0, 84.0],
        [0.0, 74.0],
        [-20.0, 84.0],
        [-30.0, 64.0],
        [-58.0, 68.0],
        [-34.0, 38.0],
        [-34.0, -10.0],
        [-24.0, -56.0],
    ];
    raw.iter().map(|[x, y]| [cx + x * scale, cy + y * scale]).collect()
}


/// 将任意折线/闭合多边形按等弧长均匀重采样为 `target_count` 个顶点，消除不同顶点数形状形变时的顶点堆积。
#[must_use]
pub fn morph_resample_polygon(points: &[[f32; 2]], target_count: usize, closed: bool) -> Vec<[f32; 2]> {
    let n = points.len();
    let count = target_count.max(2);
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![points[0]; count];
    }
    let segs = if closed { n } else { n - 1 };
    let mut cum = Vec::with_capacity(segs + 1);
    cum.push(0.0_f32);
    let mut total = 0.0_f32;
    for i in 0..segs {
        let a = points[i];
        let b = points[(i + 1) % n];
        let len = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
        total += len;
        cum.push(total);
    }
    if total <= 1e-6 {
        return vec![points[0]; count];
    }
    let mut out = Vec::with_capacity(count);
    let denom = if closed { count as f32 } else { (count - 1).max(1) as f32 };
    let mut seg_idx = 0usize;
    for k in 0..count {
        let target_d = (k as f32 / denom) * total;
        while seg_idx + 1 < segs && cum[seg_idx + 1] < target_d {
            seg_idx += 1;
        }
        let d0 = cum[seg_idx];
        let d1 = cum[seg_idx + 1];
        let t = if (d1 - d0) > 1e-6 { ((target_d - d0) / (d1 - d0)).clamp(0.0, 1.0) } else { 0.0 };
        let a = points[seg_idx];
        let b = points[(seg_idx + 1) % n];
        out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
    }
    out
}

/// 在保持闭合多边形几何不变的前提下，搜索最优循环起始索引与绕向（顺/逆时针），
/// 使 `candidate` 到 `reference` 的逐点总位移平方和最小，彻底消除形变过程中的“拧麻花”翻转伪影。
#[must_use]
pub fn morph_align_phase(reference: &[[f32; 2]], candidate: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let n = reference.len();
    if n == 0 || candidate.len() != n {
        return candidate.to_vec();
    }
    let mut best_cost = f32::INFINITY;
    let mut best_shift = 0usize;
    let mut best_rev = false;
    for rev in [false, true] {
        for shift in 0..n {
            let mut cost = 0.0_f32;
            for i in 0..n {
                let ci = if rev { (n + shift - i) % n } else { (i + shift) % n };
                let dx = reference[i][0] - candidate[ci][0];
                let dy = reference[i][1] - candidate[ci][1];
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
            let ci = if best_rev { (n + best_shift - i) % n } else { (i + best_shift) % n };
            candidate[ci]
        })
        .collect()
}

/// 矢量形状平滑形变（`TrackKind::VectorMorph`）流式构建器。
#[derive(Debug, Clone)]
pub struct VectorMorphBuilder {
    canvas_w: u32,
    canvas_h: u32,
    closed: bool,
    keyframes: Vec<MorphKeyframe>,
    glow: Option<crate::text_and_fx::OuterGlow>,
}

impl VectorMorphBuilder {
    pub fn new(canvas_w: u32, canvas_h: u32) -> Self {
        Self {
            canvas_w,
            canvas_h,
            closed: true,
            keyframes: Vec::new(),
            glow: None,
        }
    }

    pub fn closed(mut self, closed: bool) -> Self {
        self.closed = closed;
        self
    }

    pub fn keyframe(
        mut self,
        frame: f32,
        points: Vec<[f32; 2]>,
        fill: [u8; 4],
        stroke: Option<[u8; 4]>,
        stroke_width: f32,
    ) -> Self {
        self.keyframes.push(MorphKeyframe {
            frame,
            points,
            fill,
            stroke,
            stroke_width,
            easing: Easing::Linear,
        });
        self
    }

    pub fn keyframe_eased(
        mut self,
        frame: f32,
        points: Vec<[f32; 2]>,
        fill: [u8; 4],
        stroke: Option<[u8; 4]>,
        stroke_width: f32,
        easing: Easing,
    ) -> Self {
        self.keyframes.push(MorphKeyframe {
            frame,
            points,
            fill,
            stroke,
            stroke_width,
            easing,
        });
        self
    }

    pub fn outer_glow(mut self, color: [u8; 4], radius_px: f32, intensity: f32) -> Self {
        self.glow = Some(crate::text_and_fx::OuterGlow { color, radius_px, intensity });
        self
    }

    /// 统一将所有关键帧多边形等弧长重采样为 `target_vertices` 个顶点，并按时间顺序做最优相位/绕向对齐，消除形变扭曲。
    pub fn normalize_keyframes(mut self, target_vertices: usize) -> Self {
        self.keyframes.sort_by(|a, b| a.frame.partial_cmp(&b.frame).unwrap_or(std::cmp::Ordering::Equal));
        let count = target_vertices.max(3);
        for kf in &mut self.keyframes {
            kf.points = morph_resample_polygon(&kf.points, count, self.closed);
        }
        if self.closed && self.keyframes.len() >= 2 {
            for i in 1..self.keyframes.len() {
                let prev = self.keyframes[i - 1].points.clone();
                self.keyframes[i].points = morph_align_phase(&prev, &self.keyframes[i].points);
            }
        }
        self
    }

    pub fn build(mut self, id: impl Into<String>, name: impl Into<String>, z_index: i32) -> Track {
        self.keyframes.sort_by(|a, b| a.frame.partial_cmp(&b.frame).unwrap_or(std::cmp::Ordering::Equal));
        let mut effects = LayerEffects::default();
        effects.glow = self.glow;
        Track {
            id: id.into(),
            name: name.into(),
            z_index,
            effects,
            content: TrackKind::VectorMorph {
                canvas_w: self.canvas_w,
                canvas_h: self.canvas_h,
                closed: self.closed,
                keyframes: self.keyframes,
            },
            ..Default::default()
        }
    }
}

impl MotionPath {
    /// 快捷生成椭圆轨道运动路径（适合行星公转、卫星环绕与环形运镜）。
    #[allow(clippy::too_many_arguments)]
    pub fn orbit_ellipse(
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        samples: usize,
        start_frame: f32,
        end_frame: f32,
        auto_orient: bool,
    ) -> Self {
        let n = samples.max(12);
        let points = (0..=n)
            .map(|i| {
                let a = std::f32::consts::TAU * (i as f32) / (n as f32);
                [cx + rx * a.cos(), cy + ry * a.sin()]
            })
            .collect();
        Self {
            points,
            start_frame,
            end_frame,
            easing: Easing::Linear,
            auto_orient,
            orient_offset_deg: 0.0,
            loop_path: true,
        }
    }

    /// 快捷生成三次贝塞尔平滑运动路径（标准 AE/SVG 曲线控制点）。
    #[allow(clippy::too_many_arguments)]
    pub fn cubic_bezier(
        p0: [f32; 2],
        p1: [f32; 2],
        p2: [f32; 2],
        p3: [f32; 2],
        samples: usize,
        start_frame: f32,
        end_frame: f32,
        auto_orient: bool,
    ) -> Self {
        let n = samples.max(8);
        let points = (0..=n)
            .map(|i| {
                let t = i as f32 / n as f32;
                let u = 1.0 - t;
                let b0 = u * u * u;
                let b1 = 3.0 * u * u * t;
                let b2 = 3.0 * u * t * t;
                let b3 = t * t * t;
                [
                    b0 * p0[0] + b1 * p1[0] + b2 * p2[0] + b3 * p3[0],
                    b0 * p0[1] + b1 * p1[1] + b2 * p2[1] + b3 * p3[1],
                ]
            })
            .collect();
        Self {
            points,
            start_frame,
            end_frame,
            easing: Easing::EaseInOutCubic,
            auto_orient,
            orient_offset_deg: 0.0,
            loop_path: false,
        }
    }

    /// 快捷生成 8 字形（Lissajous / ∞）循环飘浮路径（适合萤火虫、蝴蝶、花灯与灵动悬浮）。
    #[allow(clippy::too_many_arguments)]
    pub fn figure_eight(
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        samples: usize,
        start_frame: f32,
        end_frame: f32,
        auto_orient: bool,
    ) -> Self {
        let n = samples.max(16);
        let points = (0..=n)
            .map(|i| {
                let a = std::f32::consts::TAU * (i as f32) / (n as f32);
                [cx + rx * a.sin(), cy + ry * (2.0 * a).sin() * 0.5]
            })
            .collect();
        Self {
            points,
            start_frame,
            end_frame,
            easing: Easing::Linear,
            auto_orient,
            orient_offset_deg: 0.0,
            loop_path: true,
        }
    }

    /// 快捷生成任意起止角度圆弧/椭圆弧路径（适合飞鸟俯冲、抛物弧线与扇形绕飞）。
    #[allow(clippy::too_many_arguments)]
    pub fn arc(
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        start_deg: f32,
        sweep_deg: f32,
        samples: usize,
        start_frame: f32,
        end_frame: f32,
        auto_orient: bool,
    ) -> Self {
        let n = samples.max(8);
        let points = (0..=n)
            .map(|i| {
                let deg = start_deg + sweep_deg * (i as f32 / n as f32);
                let rad = deg.to_radians();
                [cx + rx * rad.cos(), cy + ry * rad.sin()]
            })
            .collect();
        Self {
            points,
            start_frame,
            end_frame,
            easing: Easing::EaseInOutSine,
            auto_orient,
            orient_offset_deg: 0.0,
            loop_path: false,
        }
    }

    /// 快捷生成二次贝塞尔平滑飞行/跃动路径。
    #[allow(clippy::too_many_arguments)]
    pub fn quadratic_curve(
        p0: [f32; 2],
        p1: [f32; 2],
        p2: [f32; 2],
        samples: usize,
        start_frame: f32,
        end_frame: f32,
        auto_orient: bool,
    ) -> Self {
        let n = samples.max(8);
        let points = (0..n)
            .map(|i| {
                let t = i as f32 / (n - 1) as f32;
                let u = 1.0 - t;
                [
                    u * u * p0[0] + 2.0 * u * t * p1[0] + t * t * p2[0],
                    u * u * p0[1] + 2.0 * u * t * p1[1] + t * t * p2[1],
                ]
            })
            .collect();
        Self {
            points,
            start_frame,
            end_frame,
            easing: Easing::EaseInOutCubic,
            auto_orient,
            orient_offset_deg: 0.0,
            loop_path: false,
        }
    }
}

impl RevealMask {
    /// 快捷创建擦除/虹膜揭示遮罩（`start_frame` 全隐 → `end_frame` 全显）。
    pub fn wipe(kind: RevealKind, start_frame: f32, end_frame: f32, feather_px: f32) -> Self {
        Self {
            kind,
            progress: AnimTrack {
                default_value: 0.0,
                keyframes: vec![
                    crate::keyframe::Keyframe::new(start_frame, 0.0, Easing::EaseOutCubic),
                    crate::keyframe::Keyframe::new(end_frame.max(start_frame + 1.0), 1.0, Easing::EaseOutCubic),
                ], extrapolation: crate::keyframe::ExtrapolationMode::Clamp },
            feather_px: feather_px.max(1.0),
            invert: false,
        }
    }
}


/// 商业级动态漫画分格 / 斜切分屏遮罩构建器（Spider-Verse / 番剧 OP 风格）：
/// 自动生成隐藏多边形遮罩轨道，将任意背景/动画轨道安全裁切到斜切分格内部，并在外缘叠加高对比描边与霓虹辉光。
#[derive(Debug, Clone)]
pub struct ComicPanelBuilder {
    canvas_w: u32,
    canvas_h: u32,
    polygon: Vec<[f32; 2]>,
    border_color: [u8; 4],
    border_width: f32,
    glow: Option<crate::text_and_fx::OuterGlow>,
    feather_px: f32,
}

impl ComicPanelBuilder {
    pub fn new(canvas_w: u32, canvas_h: u32, polygon: Vec<[f32; 2]>) -> Self {
        Self {
            canvas_w,
            canvas_h,
            polygon,
            border_color: [248, 250, 255, 255],
            border_width: 6.0,
            glow: None,
            feather_px: 1.5,
        }
    }

    pub fn border(mut self, color: [u8; 4], width: f32) -> Self {
        self.border_color = color;
        self.border_width = width;
        self
    }

    pub fn outer_glow(mut self, color: [u8; 4], radius_px: f32, intensity: f32) -> Self {
        self.glow = Some(crate::text_and_fx::OuterGlow { color, radius_px, intensity });
        self
    }

    /// 包装传入的内容轨道 `content_track`，返回 `[遮罩轨道, 绑定遮罩后的内容轨道, 分格边框轨道]`。
    pub fn wrap_track(self, panel_id: &str, mut content_track: Track, border_z_index: i32) -> Vec<Track> {
        let mask_id = format!("{panel_id}_mask");
        let mask_track = Track {
            id: mask_id.clone(),
            name: mask_id.clone(),
            z_index: content_track.z_index - 1,
            visible: false,
            content: TrackKind::StaticShapes {
                canvas_w: self.canvas_w,
                canvas_h: self.canvas_h,
                shapes: vec![VectorShape::Polygon {
                    points: self.polygon.clone(),
                    fill: [255, 255, 255, 255],
                    stroke: None,
                    stroke_width: 0.0,
                }],
            },
            ..Default::default()
        };

        content_track.matte_track_id = Some(mask_id);
        content_track.matte_feather_px = self.feather_px;

        let mut border_effects = LayerEffects::default();
        border_effects.glow = self.glow;
        let border_track = Track {
            id: format!("{panel_id}_border"),
            name: format!("{panel_id}_border"),
            z_index: border_z_index,
            effects: border_effects,
            content: TrackKind::StaticShapes {
                canvas_w: self.canvas_w,
                canvas_h: self.canvas_h,
                shapes: vec![VectorShape::Polygon {
                    points: self.polygon,
                    fill: [0, 0, 0, 0],
                    stroke: Some(self.border_color),
                    stroke_width: self.border_width,
                }],
            },
            ..Default::default()
        };

        vec![mask_track, content_track, border_track]
    }
}

impl Track {
    /// 将当前轨道零误差挂载到指定 `Rig2D` 轨道的某根骨骼上（共骨骼防裂锚定 Seam-Lock）。
    pub fn attach_to_bone(mut self, rig_track_id: &str, bone_id: &str) -> Self {
        self.parent_id = Some(format!("{rig_track_id}::{bone_id}"));
        self
    }
}


#[cfg(test)]
mod wiggle_tests {
    use super::*;

    #[test]
    fn fbm_wiggle_is_deterministic_bounded_and_non_periodic() {
        let a = Oscillate2D::fbm_wiggle_1d(1.25, 1.5, 3, 2026);
        let a_repeat = Oscillate2D::fbm_wiggle_1d(1.25, 1.5, 3, 2026);
        assert!((a - a_repeat).abs() < 1e-6);
        let b = Oscillate2D::fbm_wiggle_1d(1.25 + 1.0 / 1.5, 1.5, 3, 2026);
        assert!((a - b).abs() > 1e-3, "wiggle should not trivially repeat every 1/hz");
        for i in 0..40 {
            let v = Oscillate2D::fbm_wiggle_1d(i as f32 * 0.13, 1.2, 3, 99);
            assert!((-1.05..=1.05).contains(&v), "wiggle out of bounds: {v}");
        }
    }

    #[test]
    fn snap_keyframes_to_beat_grid_aligns_tracks_and_generates_markers() {
        let mut proj = AnimationProject::new("beat_test", 160, 90, 24, 96);
        proj.camera.x.set_keyframe(11.3, 80.0, Easing::Linear);
        proj.camera.x.set_keyframe(24.7, 120.0, Easing::Linear);
        let snapped = proj.snap_keyframes_to_beat_grid(120.0, 0.0, 4, 1.0, true);
        assert_eq!(snapped, 2);
        assert!((proj.camera.x.keyframes[0].frame - 12.0).abs() < 1e-4);
        assert!((proj.camera.x.keyframes[1].frame - 24.0).abs() < 1e-4);
        assert!(!proj.markers.is_empty(), "beat markers should be generated");
    }

    #[test]
    fn morph_resample_and_phase_align_prevent_twist() {
        let circle = morph_circle(100.0, 100.0, 50.0, 24);
        let star = morph_star(100.0, 100.0, 60.0, 25.0, 5);
        assert_ne!(circle.len(), star.len());
        let resampled_star = morph_resample_polygon(&star, 24, true);
        assert_eq!(resampled_star.len(), 24);
        // Reverse & shift circle to simulate opposite winding
        let mut twisted = circle.clone();
        twisted.reverse();
        twisted.rotate_left(9);
        let aligned = morph_align_phase(&circle, &twisted);
        let cost_before: f32 = circle.iter().zip(&twisted).map(|(a, b)| (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sum();
        let cost_after: f32 = circle.iter().zip(&aligned).map(|(a, b)| (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sum();
        assert!(cost_after < 1e-2 && cost_after < cost_before * 0.01, "expected twist eliminated: before={cost_before}, after={cost_after}");
    }

    #[test]
    fn color_lut_3d_parses_cube_and_interpolates_trilinearly() {
        let cube = "TITLE \"Test Identity\"\nLUT_3D_SIZE 2\n0.0 0.0 0.0\n1.0 0.0 0.0\n0.0 1.0 0.0\n1.0 1.0 0.0\n0.0 0.0 1.0\n1.0 0.0 1.0\n0.0 1.0 1.0\n1.0 1.0 1.0\n";
        let lut = ColorLut3D::from_cube_str(cube).expect("parse cube");
        assert_eq!(lut.size, 2);
        let mid = lut.sample_trilinear(0.25, 0.5, 0.75);
        assert!((mid[0] - 0.25).abs() < 1e-4);
        assert!((mid[1] - 0.50).abs() < 1e-4);
        assert!((mid[2] - 0.75).abs() < 1e-4);

        let to = ColorLutPreset::from_name("teal_orange").build_lut().expect("teal_orange preset");
        let sh = to.sample_trilinear(0.1, 0.1, 0.1);
        let hi = to.sample_trilinear(0.9, 0.9, 0.9);
        assert!(sh[2] > sh[0], "teal_orange shadows should lean cool blue/teal: {sh:?}");
        assert!(hi[0] > hi[2], "teal_orange highlights should lean warm orange: {hi:?}");
    }

    #[test]
    fn track_time_remap_supports_speed_ramp_and_reverse() {
        let mut tr = Track::default();
        tr.time_remap = Some(AnimTrack::from_keyframes(
            0.0,
            vec![
                crate::keyframe::Keyframe::new(0.0, 20.0, Easing::Linear),
                crate::keyframe::Keyframe::new(10.0, 0.0, Easing::Linear),
            ],
        ));
        assert!((tr.effective_frame(0.0) - 20.0).abs() < 1e-3);
        assert!((tr.effective_frame(5.0) - 10.0).abs() < 1e-3);
        assert!((tr.effective_frame(10.0) - 0.0).abs() < 1e-3);
    }

    #[test]
    fn analytical_motion_paths_sample_expected_endpoints() {
        let bez = MotionPath::cubic_bezier([0.0, 0.0], [30.0, 90.0], [70.0, 90.0], [100.0, 0.0], 24, 0.0, 24.0, true);
        let (x0, y0, _) = bez.sample(0.0).unwrap();
        let (x1, y1, _) = bez.sample(24.0).unwrap();
        assert!((x0 - 0.0).abs() < 1e-2 && (y0 - 0.0).abs() < 1e-2);
        assert!((x1 - 100.0).abs() < 1e-2 && (y1 - 0.0).abs() < 1e-2);

        let f8 = MotionPath::figure_eight(50.0, 50.0, 40.0, 30.0, 32, 0.0, 32.0, false);
        let (fx0, fy0, _) = f8.sample(0.0).unwrap();
        let (fxm, fym, _) = f8.sample(16.0).unwrap();
        assert!((fx0 - 50.0).abs() < 1e-2 && (fy0 - 50.0).abs() < 1e-2);
        assert!((fxm - 50.0).abs() < 1.5 && (fym - 50.0).abs() < 1.5);

        let arc = MotionPath::arc(0.0, 0.0, 100.0, 100.0, 0.0, 90.0, 16, 0.0, 10.0, false);
        let (ax0, ay0, _) = arc.sample(0.0).unwrap();
        let (ax1, ay1, _) = arc.sample(10.0).unwrap();
        assert!((ax0 - 100.0).abs() < 1e-2 && ay0.abs() < 1e-2);
        assert!(ax1.abs() < 1e-2 && (ay1 - 100.0).abs() < 1e-2);
    }

    #[test]
    fn project_trim_range_and_time_scale_retime_cleanly() {
        let mut proj = AnimationProject::new("nle", 320, 180, 24, 100);
        proj.camera.zoom.set_keyframe(10.0, 1.0, Easing::Linear);
        proj.camera.zoom.set_keyframe(50.0, 2.0, Easing::Linear);
        proj.markers.push(TimelineMarker { frame: 30, label: "mid".to_owned(), kind: "beat".to_owned() });

        proj.trim_range(10, 59);
        assert_eq!(proj.total_frames, 50);
        assert!((proj.camera.sample(0.0).zoom - 1.0).abs() < 1e-3);
        assert!((proj.camera.sample(40.0).zoom - 2.0).abs() < 1e-3);
        assert_eq!(proj.markers[0].frame, 20);

        proj.time_scale(2.0);
        assert_eq!(proj.total_frames, 25);
        assert!((proj.camera.sample(20.0).zoom - 2.0).abs() < 1e-3);
        assert_eq!(proj.markers[0].frame, 10);
    }
}
