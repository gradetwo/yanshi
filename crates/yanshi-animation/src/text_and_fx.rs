//! 真字体中英文动态排版（支持横排/传统竖排题跋/逐字打字机/描边）、
//! 确定性程序化粒子系统（水波/墨雾/花瓣/星芒/光斑/气泡）与图层视觉特效（投影/外发光/模糊）。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use serde::{Deserialize, Serialize};

use crate::keyframe::oklch_lerp_rgba;
use crate::media::SubtitleCue;
use crate::timeline::GradientStop;
use crate::warp_and_vfx::{MeshWarp, PerspectiveQuad};

/// 文本对齐方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// 逐字弹性交错入场模式（借鉴 After Effects Text Animator / Manim）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TextStaggerMode {
    #[default]
    None,
    /// 逐字自下而上柔和浮现（商业广告最经典动效）。
    FadeUp,
    /// 逐字回弹放大显现。
    PopScale,
    /// 逐字自右向左滑入显现。
    SlideLeft,
    /// 逐字基线裁切遮罩滑出（苹果发布会与 Kinetic Typography 经典动效）。
    ClipSlideUp,
    /// 按词柔和上浮错峰。
    WordFadeUp,
    /// 按词基线裁切遮罩滑出。
    WordClipSlideUp,
    /// 按行基线裁切遮罩滑出。
    LineClipSlideUp,
    /// 逐字毛笔落墨揭示（轻微下沉落笔 + 柔和墨色浸润渐显，适合诗词与国风标题）。
    InkBrushReveal,
    /// 逐字波浪弹性跃动入场（带过冲回弹，适合轻快 PV 与商业标语）。
    WaveBounce,
}

/// 程序化粒子类型（确定性无状态求值，支持任意帧随机跳转）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ParticleKind {
    /// 水墨涟漪（同心圆随生命周期渐扩渐淡，适合水墨池塘）。
    #[default]
    WaterRipple,
    /// 柔化墨雾/云岚微粒。
    InkMist,
    /// 飘落花瓣/柳叶。
    Petal,
    /// 四角星芒高光（适合产品广告）。
    Sparkle,
    /// 柔和散景光斑 / 微尘 / 萤火虫（支持 `dust` / `firefly` 语义别名）。
    #[serde(alias = "dust", alias = "firefly", alias = "Dust", alias = "Firefly")]
    Bokeh,
    /// 上浮水下气泡（适合水下/卡通场景）。
    Bubble,
    /// 日漫/蜘蛛侠平行宇宙放射状动感速度线。
    SpeedLines,
    /// 自定义位图贴图粒子（飞舞钞票、碎石、火星、树叶、烟雾团）。
    CustomSprite,
    /// 斜向高速雨丝（适合暴雨山坡、雨夜街景）。
    #[serde(alias = "rain_streak", alias = "rain_streaks")]
    Rain,
    /// 多景深轻盈飘雪/灰烬微粒。
    Snow,
    /// 黑白漫画强冲击放射尖刺线（粗细渐变、边缘直刺画面中心）。
    ComicImpact,
    /// 炽热上升火星/余烬（高亮白黄核心 + 橙红光晕尾迹，适合篝火、战斗与锻造场景）。
    #[serde(alias = "embers", alias = "sparks", alias = "fire_sparks")]
    Ember,
    /// 旋转翻飞彩带/五彩纸屑（3D 翻滚压缩投影，适合庆典、开奖与欢快转场）。
    Confetti,
}

/// 图层投影特效。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DropShadow {
    pub dx: f32,
    pub dy: f32,
    pub blur_px: f32,
    pub color: [u8; 4],
}

/// 图层外发光特效。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OuterGlow {
    pub radius_px: f32,
    pub color: [u8; 4],
    #[serde(default = "default_glow_intensity")]
    pub intensity: f32,
}

fn default_glow_intensity() -> f32 {
    1.0
}

/// 动态扫光/镜面高光特效（严格受图层自身 Alpha 轮廓遮罩，适合产品广告金属/玻璃质感）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LightSweep {
    /// 扫光带倾斜角度（度，默认 28°）。
    #[serde(default = "default_sweep_angle")]
    pub angle_deg: f32,
    /// 扫光带宽度（像素，默认 56）。
    #[serde(default = "default_sweep_width")]
    pub width_px: f32,
    /// 扫光高光颜色（默认暖白 `[255, 248, 232, 255]`）。
    #[serde(default = "default_sweep_color")]
    pub color: [u8; 4],
    /// 扫光强度（0..2，默认 0.55）。
    #[serde(default = "default_sweep_intensity")]
    pub intensity: f32,
    /// 扫光起始帧（默认 0）。
    #[serde(default)]
    pub start_frame: f32,
    /// 扫光结束帧（默认 48）。
    #[serde(default = "default_sweep_end")]
    pub end_frame: f32,
    /// 是否周期性循环扫过（默认 true）。
    #[serde(default = "default_sweep_repeat")]
    pub repeat: bool,
    /// 可选亮度门控阈值（0.0=关闭，仅按 Alpha 遮罩；0.15..0.35=仅在金属/玻璃高光区扫光，避免暗黑棚拍背景出现硬光带）。
    #[serde(default)]
    pub luma_threshold: f32,
}

fn default_sweep_angle() -> f32 {
    28.0
}
fn default_sweep_width() -> f32 {
    56.0
}
fn default_sweep_color() -> [u8; 4] {
    [255, 248, 232, 255]
}
fn default_sweep_intensity() -> f32 {
    0.55
}
fn default_sweep_end() -> f32 {
    48.0
}
fn default_sweep_repeat() -> bool {
    true
}

/// 桌面镜面倒影特效（自动以主体底边为轴垂直翻转、线性淡出并可选微模糊，适合高端产品广告）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Reflection {
    #[serde(default = "default_refl_gap")]
    pub gap_px: f32,
    #[serde(default = "default_refl_height")]
    pub height_ratio: f32,
    #[serde(default = "default_refl_opacity")]
    pub opacity: f32,
    #[serde(default = "default_refl_blur")]
    pub blur_px: f32,
}

fn default_refl_gap() -> f32 { 4.0 }
fn default_refl_height() -> f32 { 0.42 }
fn default_refl_opacity() -> f32 { 0.34 }
fn default_refl_blur() -> f32 { 3.0 }

/// 基于 Alpha 边缘梯度的 2D 动态轮廓光（可固定角度或自动追踪场景中最近的 PointLight）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RimLight {
    /// 固定光照来向角（度，0°=右侧来光，90°=下方，180°=左侧，-90°=上方）。
    #[serde(default)]
    pub angle_deg: f32,
    /// 为 true 时自动追踪当前帧最亮的 `TrackKind::PointLight` 实时更新受光角度。
    #[serde(default, alias = "follow_light", alias = "track_point_light")]
    pub follow_point_light: bool,
    /// 轮廓高光颜色（默认暖烛光 `[255, 224, 156, 255]`）。
    #[serde(default = "default_rim_color", deserialize_with = "crate::keyframe::deserialize_rgba4_flexible")]
    pub color: [u8; 4],
    /// 轮廓光内侵宽度（像素，默认 6.0）。
    #[serde(default = "default_rim_width")]
    pub width_px: f32,
    /// 强度倍率（0..2，默认 0.9）。
    #[serde(default = "default_rim_intensity")]
    pub intensity: f32,
}

fn default_rim_color() -> [u8; 4] { [255, 224, 156, 255] }
fn default_rim_width() -> f32 { 6.0 }
fn default_rim_intensity() -> f32 { 0.9 }

/// 角色脚底斜向地面投影（以主体底边为锚点做错切压扁并柔和模糊）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CastShadow {
    /// 水平错切系数（正值向右倒影，负值向左，默认 0.45）。
    #[serde(default = "default_cs_skew")]
    pub skew_x: f32,
    /// 纵向压扁比例（0.08..0.8，默认 0.28）。
    #[serde(default = "default_cs_scale_y")]
    pub scale_y: f32,
    /// 相对脚底的垂直微调（像素，默认 0.0）。
    #[serde(default)]
    pub offset_y: f32,
    /// 阴影不透明度（0..1，默认 0.42）。
    #[serde(default = "default_cs_opacity")]
    pub opacity: f32,
    /// 阴影柔和模糊半径（像素，默认 4.0）。
    #[serde(default = "default_cs_blur")]
    pub blur_px: f32,
    /// 阴影颜色（默认深青黑 `[10, 14, 22, 255]`）。
    #[serde(default = "default_cs_color", deserialize_with = "crate::keyframe::deserialize_rgba4_flexible")]
    pub color: [u8; 4],
}

fn default_cs_skew() -> f32 { 0.45 }
fn default_cs_scale_y() -> f32 { 0.28 }
fn default_cs_opacity() -> f32 { 0.42 }
fn default_cs_blur() -> f32 { 4.0 }
fn default_cs_color() -> [u8; 4] { [10, 14, 22, 255] }

/// 单轨道独立调色（方便远/中/近景分层压暗、去饱和或色相偏移）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TrackColorAdjust {
    /// 亮度偏移（-1.0..1.0，默认 0.0）。
    #[serde(default)]
    pub brightness: f32,
    /// 对比度倍率（0.2..2.5，默认 1.0）。
    #[serde(default = "default_one_adj")]
    pub contrast: f32,
    /// 饱和度倍率（0.0..2.5，默认 1.0）。
    #[serde(default = "default_one_adj")]
    pub saturation: f32,
    /// 色相偏移（度，-180..180，默认 0.0）。
    #[serde(default)]
    pub hue_shift_deg: f32,
}

fn default_one_adj() -> f32 { 1.0 }

impl Default for TrackColorAdjust {
    fn default() -> Self {
        Self {
            brightness: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            hue_shift_deg: 0.0,
        }
    }
}

/// 轨道级视觉特效组合（在仿射变换之前作用于图层缓冲）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct LayerEffects {
    #[serde(default)]
    pub drop_shadow: Option<DropShadow>,
    #[serde(default)]
    pub glow: Option<OuterGlow>,
    #[serde(default)]
    pub blur_px: f32,
    #[serde(default)]
    pub light_sweep: Option<LightSweep>,
    #[serde(default)]
    pub reflection: Option<Reflection>,
    /// 手绘/水墨边缘呼吸抖动幅度（像素，0=关闭，推荐 0.8..2.2）。
    #[serde(default)]
    pub boil_px: f32,
    /// 手绘抖动更新频率（Hz，默认 8.0，模拟传统 1拍3 手绘沸腾感）。
    #[serde(default = "default_boil_fps")]
    pub boil_fps: f32,
    /// 矢量路径修剪（Trim Paths）起始帧：配合 `trim_end_frame` 让 Polyline / Ring / Capsule 按弧长渐进绘出。
    #[serde(default)]
    pub trim_start_frame: Option<f32>,
    /// 矢量路径修剪（Trim Paths）完成帧。
    #[serde(default)]
    pub trim_end_frame: Option<f32>,
    /// 轨道级电影快门运动模糊（0.0=关闭，0.5=180° 标准电影快门，上限 1.0）。
    #[serde(default)]
    pub motion_blur_shutter: f32,
    /// 启用 Remotion 风格感知面积线性缩放（`sx`/`sy` 按视觉面积均匀过渡）。
    #[serde(default)]
    pub perceptual_scale: bool,
    /// 2.5D 卡片透视投影（支持俯仰/偏航/焦距或显式四角偏移）。
    #[serde(default)]
    pub perspective: Option<PerspectiveQuad>,
    /// 2D 网格自由变形（支持随时间关键帧插值）。
    #[serde(default)]
    pub mesh_warp: Option<MeshWarp>,
    /// 日漫高速动作残影/拖尾层数（0=关闭，推荐 2..5）。
    #[serde(default)]
    pub afterimage_count: u32,
    /// 相邻残影回溯帧间隔（默认 0.65 帧）。
    #[serde(default = "default_afterimage_step")]
    pub afterimage_step_frames: f32,
    /// 残影着色（None=保留原色，Some=如电光青/品红残影）。
    #[serde(default)]
    pub afterimage_tint: Option<[u8; 4]>,
    /// 每层残影不透明度衰减系数（0.2..0.85，默认 0.55）。
    #[serde(default = "default_afterimage_decay")]
    pub afterimage_decay: f32,
    /// 有机湍流位移幅度（像素，0=关闭；适合幽灵晃动、烛火热浪、丝网印水波）。
    #[serde(default)]
    pub turbulence_amp: f32,
    /// 有机湍流空间尺度（像素，默认 48.0）。
    #[serde(default = "default_turb_scale")]
    pub turbulence_scale: f32,
    /// 有机湍流动画频率（Hz，默认 1.5）。
    #[serde(default = "default_turb_hz")]
    pub turbulence_hz: f32,
    /// 图层着色/受击闪白覆色（RGB 为目标色，A 为混合强度 0..255，保留原图层 Alpha）。
    #[serde(default)]
    pub tint_color: Option<[u8; 4]>,
    /// 基于 Alpha 边缘梯度的 2D 动态轮廓光。
    #[serde(default)]
    pub rim_light: Option<RimLight>,
    /// 角色脚底斜向地面投影。
    #[serde(default)]
    pub cast_shadow: Option<CastShadow>,
    /// 单轨道独立调色（亮度/对比度/饱和度/色相偏移）。
    #[serde(default)]
    pub color_adjust: Option<TrackColorAdjust>,
    /// 实时绿幕/蓝幕/白纸色度抠像（支持溢色抑制与可选边缘洪泛去背，在投影/轮廓光之前生效）。
    #[serde(default)]
    pub chroma_key: Option<ChromaKey>,
    /// 白底抠图半透明边缘去白边强度（0.0..=1.0，默认 0.0 关闭；推荐 0.65..0.90 消除浅色毛边光晕）。
    #[serde(default)]
    pub defringe_strength: f32,
    /// 速度驱动的 Sakuga 动态残影拉扯变形（SmearFrame）。
    #[serde(default)]
    pub smear: Option<crate::sakuga::SmearConfig>,
    /// 场景感知逆光环境光包边强度（Light Wrap，0.0..=1.0，默认 0.0 关闭；推荐 0.35..0.65 让夕阳/高亮背景自然渗透发丝与肩部边缘）。
    #[serde(default)]
    pub light_wrap: f32,
    /// 场景感知逆光包边渗透半径（像素，默认 6.0）。
    #[serde(default = "default_light_wrap_radius")]
    pub light_wrap_radius_px: f32,
    /// 图层级故障色散/RGB 通道分离偏移距离（像素，0=关闭，推荐 2..12）。
    #[serde(default)]
    pub rgb_split_px: f32,
    /// 图层级 RGB 通道分离方向角（度，默认 0° 水平分离）。
    #[serde(default)]
    pub rgb_split_angle_deg: f32,
    /// 图层级马赛克/像素画量化块尺寸（像素，<=1.0 关闭，推荐 4..24）。
    #[serde(default)]
    pub pixelate_px: f32,
}

fn default_light_wrap_radius() -> f32 { 6.0 }

/// 绿幕/蓝幕/白纸实时色度抠像配置。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ChromaKey {
    /// 目标抠除色 RGB（默认纯绿 `[0, 255, 0]`；白纸手绘稿可设 `[255, 255, 255]`）。
    #[serde(default = "default_chroma_key_color")]
    pub key_color: [u8; 3],
    /// 归一化欧氏色距容差 `0.0..=1.0`（默认 0.18）。
    #[serde(default = "default_chroma_tolerance")]
    pub tolerance: f32,
    /// 边缘羽化过渡带宽 `0.0..=0.5`（默认 0.08）。
    #[serde(default = "default_chroma_softness")]
    pub softness: f32,
    /// 溢色抑制强度 `0.0..=1.0`（消除绿/蓝幕边缘色边，默认 0.65）。
    #[serde(default = "default_chroma_despill")]
    pub despill: f32,
    /// 为 `true` 时仅抠除与画面四边连通的背景区域（保护白纸手绘角色内部的白毛/眼白）。
    #[serde(default)]
    pub border_flood_only: bool,
}

fn default_chroma_key_color() -> [u8; 3] { [0, 255, 0] }
fn default_chroma_tolerance() -> f32 { 0.18 }
fn default_chroma_softness() -> f32 { 0.08 }
fn default_chroma_despill() -> f32 { 0.65 }

impl Default for ChromaKey {
    fn default() -> Self {
        Self {
            key_color: default_chroma_key_color(),
            tolerance: default_chroma_tolerance(),
            softness: default_chroma_softness(),
            despill: default_chroma_despill(),
            border_flood_only: false,
        }
    }
}

fn default_turb_scale() -> f32 { 48.0 }
fn default_turb_hz() -> f32 { 1.5 }

fn default_afterimage_step() -> f32 { 0.65 }
fn default_afterimage_decay() -> f32 { 0.55 }

fn default_boil_fps() -> f32 { 8.0 }

impl LayerEffects {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.drop_shadow.is_none()
            && self.glow.is_none()
            && self.blur_px < 0.5
            && self.light_sweep.is_none()
            && self.reflection.is_none()
            && self.boil_px < 0.1
            && !self.has_trim_path()
            && self.motion_blur_shutter < 0.01
            && self.perspective.is_none()
            && self.mesh_warp.is_none()
            && self.afterimage_count == 0
            && self.turbulence_amp.abs() < 0.05
            && self.tint_color.is_none_or(|c| c[3] == 0)
            && self.rim_light.is_none()
            && self.cast_shadow.is_none()
            && self.color_adjust.is_none()
            && self.chroma_key.is_none()
            && self.defringe_strength < 0.01
            && self.smear.is_none()
            && self.light_wrap < 0.01
            && self.rgb_split_px < 0.25
            && self.pixelate_px <= 1.0
    }

    #[must_use]
    pub fn has_trim_path(&self) -> bool {
        self.trim_start_frame.is_some() || self.trim_end_frame.is_some()
    }

    /// 计算当前帧的 Trim Paths 绘出进度 `0.0..=1.0`（三次平滑缓入缓出）。
    #[must_use]
    pub fn eval_trim_progress(&self, frame: f32) -> f32 {
        let start = self.trim_start_frame.unwrap_or(0.0);
        let end = self.trim_end_frame.unwrap_or(start + 24.0);
        if end <= start + 1e-3 {
            return if frame >= start { 1.0 } else { 0.0 };
        }
        let u = ((frame - start) / (end - start)).clamp(0.0, 1.0);
        u * u * (3.0 - 2.0 * u)
    }

    #[must_use]
    pub fn has_static_effects(&self) -> bool {
        self.drop_shadow.is_some()
            || self.glow.is_some()
            || self.blur_px >= 0.5
            || self.reflection.is_some()
            || self.tint_color.is_some_and(|c| c[3] > 0)
            || self.cast_shadow.is_some()
            || self.color_adjust.is_some()
            || self.chroma_key.is_some()
            || self.defringe_strength >= 0.01
            || self.rim_light.is_some_and(|r| !r.follow_point_light)
            || self.rgb_split_px >= 0.25
            || self.pixelate_px > 1.0
    }
}

/// 传统手绘/水墨线稿沸腾抖动（Line Boil）：按低帧率分档对图层做确定性 2D 微位移扰动。
pub fn apply_line_boil_in_place(
    buf: &mut [u8],
    w: u32,
    h: u32,
    boil_px: f32,
    boil_fps: f32,
    frame: f32,
    project_fps: u32,
) {
    let amp = boil_px.clamp(0.0, 8.0);
    if amp < 0.1 || w < 4 || h < 4 {
        return;
    }
    let t_sec = frame / project_fps.max(1) as f32;
    let step = (t_sec * boil_fps.clamp(1.0, 24.0)).floor() as u64;
    let wi = w as usize;
    let hi = h as usize;
    // 先求非透明包围盒，跳过大面积透明区域
    let mut min_x = wi;
    let mut min_y = hi;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut found = false;
    for y in 0..hi {
        let row = y * wi * 4;
        for x in 0..wi {
            if buf[row + x * 4 + 3] > 0 {
                found = true;
                if x < min_x { min_x = x; }
                if x >= max_x { max_x = x + 1; }
                if y < min_y { min_y = y; }
                if y >= max_y { max_y = y + 1; }
            }
        }
    }
    if !found {
        return;
    }
    let pad = amp.ceil() as usize + 2;
    let bx0 = min_x.saturating_sub(pad);
    let by0 = min_y.saturating_sub(pad);
    let bx1 = (max_x + pad).min(wi);
    let by1 = (max_y + pad).min(hi);

    // 仅拷贝采样可能覆盖到的局部 ROI，避免小主体触发整画布 8MB 堆拷贝
    let s_pad = pad;
    let sx0 = bx0.saturating_sub(s_pad);
    let sy0 = by0.saturating_sub(s_pad);
    let sx1 = (bx1 + s_pad).min(wi);
    let sy1 = (by1 + s_pad).min(hi);
    let sw = sx1 - sx0;
    let sh = sy1 - sy0;
    let mut roi_src = vec![0u8; sw * sh * 4];
    for ry in 0..sh {
        let src_start = ((sy0 + ry) * wi + sx0) * 4;
        let dst_start = ry * sw * 4;
        roi_src[dst_start..dst_start + sw * 4].copy_from_slice(&buf[src_start..src_start + sw * 4]);
    }

    let phase_x = (hash_u64(step.wrapping_mul(0x9E37_79B9) ^ 0x1234_5678) & 0xFFFF) as f32 * 0.001;
    let phase_y = (hash_u64(step.wrapping_mul(0xBF58_476D) ^ 0x8765_4321) & 0xFFFF) as f32 * 0.001;

    // 预计算 1D 分离三角表
    let mut sin_x = Vec::with_capacity(bx1 - bx0);
    let mut cos_x = Vec::with_capacity(bx1 - bx0);
    for x in bx0..bx1 {
        let fx = x as f32;
        sin_x.push((fx * 0.09 + phase_x).sin() * amp);
        cos_x.push((fx * 0.12 - phase_y).cos() * amp);
    }
    let mut cos_y = Vec::with_capacity(by1 - by0);
    let mut sin_y = Vec::with_capacity(by1 - by0);
    for y in by0..by1 {
        let fy = y as f32;
        cos_y.push((fy * 0.11 + phase_y).cos());
        sin_y.push((fy * 0.08 + phase_x).sin());
    }

    let max_lx = (sw - 1) as f32;
    let max_ly = (sh - 1) as f32;
    for (yi, y) in (by0..by1).enumerate() {
        let ly = (y - sy0) as f32;
        let cy = cos_y[yi];
        let sy_t = sin_y[yi];
        let row = y * wi * 4;
        let roi_row = (y - sy0) * sw * 4;
        for (xi, x) in (bx0..bx1).enumerate() {
            let lx = x - sx0;
            let roff = roi_row + lx * 4;
            if roi_src[roff + 3] == 0
                && roi_src[roi_row + (lx + 2).min(sw - 1) * 4 + 3] == 0
                && roi_src[roi_row + lx.saturating_sub(2) * 4 + 3] == 0
            {
                continue;
            }
            let off = row + x * 4;
            let dx = sin_x[xi] * cy;
            let dy = cos_x[xi] * sy_t;
            let sx = (lx as f32 + dx).clamp(0.0, max_lx);
            let sy = (ly + dy).clamp(0.0, max_ly);
            let x0 = sx.floor() as usize;
            let y0 = sy.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let y1 = (y0 + 1).min(sh - 1);
            let wx = sx - x0 as f32;
            let wy = sy - y0 as f32;
            let i00 = (y0 * sw + x0) * 4;
            let i10 = (y0 * sw + x1) * 4;
            let i01 = (y1 * sw + x0) * 4;
            let i11 = (y1 * sw + x1) * 4;
            let a00 = roi_src[i00 + 3] as f32 * ((1.0 - wx) * (1.0 - wy));
            let a10 = roi_src[i10 + 3] as f32 * (wx * (1.0 - wy));
            let a01 = roi_src[i01 + 3] as f32 * ((1.0 - wx) * wy);
            let a11 = roi_src[i11 + 3] as f32 * (wx * wy);
            let a = a00 + a10 + a01 + a11;
            if a <= 0.5 {
                buf[off..off + 4].fill(0);
            } else {
                let inv_a = 1.0 / a;
                for c in 0..3 {
                    let pm = roi_src[i00 + c] as f32 * a00
                        + roi_src[i10 + c] as f32 * a10
                        + roi_src[i01 + c] as f32 * a01
                        + roi_src[i11 + c] as f32 * a11;
                    buf[off + c] = (pm * inv_a).clamp(0.0, 255.0).round() as u8;
                }
                buf[off + 3] = a.clamp(0.0, 255.0).round() as u8;
            }
        }
    }
}

/// 对图层非透明轮廓叠加随时间斜向扫过的镜面高光带（严格受源 Alpha 约束，不污染透明背景）。
pub fn apply_light_sweep_in_place(
    buf: &mut [u8],
    w: u32,
    h: u32,
    sweep: &LightSweep,
    frame: f32,
) {
    let intensity = sweep.intensity.clamp(0.0, 2.5);
    if intensity <= 0.005 || w == 0 || h == 0 {
        return;
    }
    let dur = (sweep.end_frame - sweep.start_frame).max(1.0);
    let progress = if sweep.repeat {
        if frame < sweep.start_frame {
            return;
        }
        ((frame - sweep.start_frame) % dur) / dur
    } else {
        if frame < sweep.start_frame || frame > sweep.end_frame {
            return;
        }
        ((frame - sweep.start_frame) / dur).clamp(0.0, 1.0)
    };

    // 计算非透明包围盒，使扫光精准横穿产品主体
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for y in 0..h {
        let row = (y * w) as usize * 4;
        for x in 0..w {
            if buf[row + (x as usize) * 4 + 3] > 8 {
                if x < min_x { min_x = x; }
                if x >= max_x { max_x = x + 1; }
                if y < min_y { min_y = y; }
                if y >= max_y { max_y = y + 1; }
            }
        }
    }
    if min_x >= max_x || min_y >= max_y {
        return;
    }

    let rad = sweep.angle_deg.to_radians();
    let nx = rad.cos();
    let ny = rad.sin();
    let corners = [
        (min_x as f32, min_y as f32),
        (max_x as f32, min_y as f32),
        (min_x as f32, max_y as f32),
        (max_x as f32, max_y as f32),
    ];
    let mut p_min = f32::INFINITY;
    let mut p_max = f32::NEG_INFINITY;
    for (cx, cy) in corners {
        let proj = cx * nx + cy * ny;
        p_min = p_min.min(proj);
        p_max = p_max.max(proj);
    }
    let half_w = (sweep.width_px * 0.5).max(4.0);
    let band_center = (p_min - half_w * 1.4) + progress * ((p_max - p_min) + half_w * 2.8);
    const INV_255: f32 = 1.0 / 255.0;
    let col_a = sweep.color[3] as f32 * INV_255;
    let base_gain = intensity * col_a;
    let sr = sweep.color[0] as f32;
    let sg = sweep.color[1] as f32;
    let sb = sweep.color[2] as f32;
    let use_luma = sweep.luma_threshold > 0.001;
    let luma_lo = sweep.luma_threshold.clamp(0.0, 0.95);
    let inv_luma_span = 1.0 / ((luma_lo + 0.26).min(1.0) - luma_lo).max(0.01);

    // 预计算 256 槽 1D 扫光剖面查找表，消除内循环逐像素 cos() 与 powi(6)
    const SPEC_LUT_N: usize = 256;
    let mut spec_lut = [0.0f32; SPEC_LUT_N];
    for (i, slot) in spec_lut.iter_mut().enumerate() {
        let u = i as f32 / (SPEC_LUT_N - 1) as f32;
        let sm = 0.5 * (1.0 + (std::f32::consts::PI * u).cos());
        let sm2 = sm * sm;
        *slot = (sm2 * 0.68 + sm2 * sm2 * sm2 * 0.32) * base_gain;
    }
    let u_scale = (SPEC_LUT_N - 1) as f32 / half_w;
    let x_start_f = min_x as f32 + 0.5;

    for y in min_y..max_y {
        let row = (y as usize) * (w as usize) * 4;
        let fy = y as f32 + 0.5;
        let mut proj = x_start_f * nx + fy * ny - band_center;
        for x in min_x..max_x {
            let dist = proj.abs();
            proj += nx;
            if dist >= half_w {
                continue;
            }
            let off = row + (x as usize) * 4;
            let a = buf[off + 3];
            // 仅照亮不透明主体核心，避免扫光溢出到图层外围柔和投影/外发光的半透明区
            if a <= 148 {
                continue;
            }
            let mut alpha_core = ((a as f32 * INV_255 - 0.58) * (1.0 / 0.42)).clamp(0.0, 1.0);
            if alpha_core <= 0.002 {
                continue;
            }
            if use_luma {
                let luma = (0.299 * buf[off] as f32
                    + 0.587 * buf[off + 1] as f32
                    + 0.114 * buf[off + 2] as f32)
                    * INV_255;
                let t = ((luma - luma_lo) * inv_luma_span).clamp(0.0, 1.0);
                alpha_core *= t * t * (3.0 - 2.0 * t);
                if alpha_core <= 0.002 {
                    continue;
                }
            }
            let li = (dist * u_scale) as usize;
            let spec = spec_lut[li.min(SPEC_LUT_N - 1)] * alpha_core;
            if spec <= 0.002 {
                continue;
            }
            // 滤色 + 轻度加法，既提亮金属高光又不破坏暗部层次
            let dr = buf[off] as f32;
            let dg = buf[off + 1] as f32;
            let db = buf[off + 2] as f32;
            buf[off] = (dr + sr * spec * (1.0 - dr / 340.0)).clamp(0.0, 255.0).round() as u8;
            buf[off + 1] = (dg + sg * spec * (1.0 - dg / 340.0)).clamp(0.0, 255.0).round() as u8;
            buf[off + 2] = (db + sb * spec * (1.0 - db / 340.0)).clamp(0.0, 255.0).round() as u8;
        }
    }
}

/// 动态文本光栅化参数。
pub struct TextRenderParams<'a> {
    pub text: &'a str,
    pub x: f32,
    pub y: f32,
    pub font_size: f32,
    pub font_family: Option<&'a str>,
    pub font_path: Option<&'a str>,
    pub color: [u8; 4],
    pub stroke_color: Option<[u8; 4]>,
    pub stroke_width: f32,
    pub fill_gradient: Option<&'a [GradientStop]>,
    pub gradient_angle_deg: f32,
    pub outer_stroke_color: Option<[u8; 4]>,
    pub outer_stroke_width: f32,
    pub skew_x_deg: f32,
    pub align: TextAlign,
    pub vertical: bool,
    pub letter_spacing: f32,
    pub line_height: f32,
    pub typewriter: bool,
    pub typewriter_start_frame: u32,
    pub typewriter_chars_per_sec: f32,
    pub max_width: Option<f32>,
    pub stagger_mode: TextStaggerMode,
    pub stagger_start_frame: u32,
    pub stagger_delay_frames: f32,
    pub path_points: Option<&'a [[f32; 2]]>,
    pub frame: f32,
    pub fps: u32,
}

static FONT_CACHE: OnceLock<Mutex<HashMap<String, Arc<FontVec>>>> = OnceLock::new();

fn load_font(font_family: Option<&str>, font_path: Option<&str>) -> Option<Arc<FontVec>> {
    let key = format!(
        "{}|{}",
        font_path.unwrap_or(""),
        font_family.unwrap_or("default")
    );
    let cache = FONT_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(f) = guard.get(&key) {
            return Some(Arc::clone(f));
        }
    }

    let font = resolve_font_bytes(font_family, font_path)
        .and_then(|(bytes, face_index)| FontVec::try_from_vec_and_index(bytes, face_index).ok())
        .map(Arc::new)?;

    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, Arc::clone(&font));
    }
    Some(font)
}

fn pick_ttc_face_index(path: &str, bytes: &[u8]) -> u32 {
    if path.ends_with(".ttc") && path.contains("Noto") {
        // Noto CJK .ttc 中 index 2 通常是 SC（简体中文），若加载失败则回退 index 0
        if FontVec::try_from_vec_and_index(bytes.to_vec(), 2).is_ok() {
            return 2;
        }
    }
    0
}

/// 仓库自带字体（Inter、JetBrainsMono）的查找路径：工作目录优先，其次构建时的源码目录。
const BUNDLED_FONTS: [[&str; 3]; 2] = [
    [
        "assets/fonts/Inter.ttf",
        "../../assets/fonts/Inter.ttf",
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/fonts/Inter.ttf"),
    ],
    [
        "assets/fonts/JetBrainsMono.ttf",
        "../../assets/fonts/JetBrainsMono.ttf",
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/fonts/JetBrainsMono.ttf"),
    ],
];

fn resolve_font_bytes(
    font_family: Option<&str>,
    font_path: Option<&str>,
) -> Option<(Vec<u8>, u32)> {
    // 1. 显式字体路径优先（兼容 Noto CJK .ttc 简体中文 face index）
    if let Some(p) = font_path {
        if let Ok(bytes) = std::fs::read(p) {
            let idx = pick_ttc_face_index(p, &bytes);
            return Some((bytes, idx));
        }
    }

    let fam = font_family.unwrap_or("sans").to_ascii_lowercase();
    let want_serif =
        fam.contains("serif") || fam.contains("song") || fam.contains("kai") || fam.contains("ink");
    let want_mono = fam.contains("mono") || fam.contains("code");
    let want_bold = fam.contains("bold") || fam.contains("heavy") || fam.contains("black") || fam.contains("display");
    let want_regular = fam.contains("regular") || fam.contains("light") || fam.contains("thin") || fam.contains("book");

    // 2. 常见中文字体与系统字体快速路径（优先 Noto Serif/Sans CJK，支持字重区分，确保中文零豆腐块）
    let mut candidates: Vec<&str> = Vec::new();
    if want_serif {
        if want_bold {
            candidates.extend([
                "/usr/share/fonts/opentype/noto/NotoSerifCJK-Bold.ttc",
                "/usr/share/fonts/noto-cjk/NotoSerifCJK-Bold.ttc",
                "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc",
            ]);
        } else {
            candidates.extend([
                "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc",
                "/usr/share/fonts/opentype/noto/NotoSerifCJK-Bold.ttc",
                "/usr/share/fonts/noto-cjk/NotoSerifCJK-Regular.ttc",
            ]);
        }
        candidates.extend([
            "/System/Library/Fonts/STHeiti Medium.ttc",
            "/System/Library/Fonts/Songti.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
            "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
            "C:/Windows/Fonts/simsun.ttc",
            "C:/Windows/Fonts/msyh.ttc",
        ]);
        candidates.extend(BUNDLED_FONTS[0]);
    } else if want_mono {
        candidates.extend(BUNDLED_FONTS[1]);
        candidates.extend([
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        ]);
    } else {
        if want_regular && !want_bold {
            candidates.extend([
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
            ]);
        } else {
            candidates.extend([
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc",
            ]);
        }
        candidates.extend([
            "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc",
            "/System/Library/Fonts/PingFang.ttc",
            "/System/Library/Fonts/STHeiti Medium.ttc",
            "C:/Windows/Fonts/msyh.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
            "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
        ]);
        candidates.extend(BUNDLED_FONTS[0]);
        candidates.push("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf");
    }

    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            // Noto CJK .ttc 中 index 2 通常是 SC（简体中文），若加载失败则回退 index 0
            let idx = if path.ends_with(".ttc") && path.contains("Noto") {
                if FontVec::try_from_vec_and_index(bytes.clone(), 2).is_ok() {
                    2
                } else {
                    0
                }
            } else {
                0
            };
            return Some((bytes, idx));
        }
    }

    // 3. 回退到 fontdb 系统扫描
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    let mut best_path: Option<(PathBuf, u32)> = None;
    for face in db.faces() {
        if let fontdb::Source::File(ref p) = face.source {
            let fname = p.to_string_lossy().to_ascii_lowercase();
            if !fam.is_empty() && fam != "sans" && fam != "serif" && fname.contains(&fam) {
                best_path = Some((p.clone(), face.index));
                break;
            }
            if best_path.is_none() {
                best_path = Some((p.clone(), face.index));
            }
        }
    }
    if let Some((p, idx)) = best_path {
        if let Ok(bytes) = std::fs::read(p) {
            return Some((bytes, idx));
        }
    }
    None
}

static LATIN_FALLBACK_FONT: OnceLock<Option<Arc<FontVec>>> = OnceLock::new();
static CJK_FALLBACK_FONT: OnceLock<Option<Arc<FontVec>>> = OnceLock::new();

/// 主字体缺少拉丁字形时的回退字体（内置 Inter，随二进制分发）。
fn latin_fallback_font() -> Option<&'static Arc<FontVec>> {
    LATIN_FALLBACK_FONT
        .get_or_init(|| {
            let bytes = include_bytes!("../../../assets/fonts/Inter.ttf").to_vec();
            FontVec::try_from_vec(bytes).ok().map(Arc::new)
        })
        .as_ref()
}

/// 主字体缺少中日韩等字形时的回退字体。
fn cjk_fallback_font() -> Option<&'static Arc<FontVec>> {
    CJK_FALLBACK_FONT
        .get_or_init(|| {
            [
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
                "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
                "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
                "/System/Library/Fonts/PingFang.ttc",
                "/System/Library/Fonts/STHeiti Medium.ttc",
                "C:/Windows/Fonts/msyh.ttc",
            ]
            .into_iter()
            .find_map(|path| {
                let bytes = std::fs::read(path).ok()?;
                let idx = pick_ttc_face_index(path, &bytes);
                let font = FontVec::try_from_vec_and_index(bytes, idx).ok()?;
                (font.glyph_id('中').0 != 0).then(|| Arc::new(font))
            })
        })
        .as_ref()
}

type GlyphSource<'a> = (&'a Arc<FontVec>, ab_glyph::GlyphId);

/// 按字符挑选字体：主字体缺字形时依次尝试拉丁与中日韩回退字体。
struct GlyphFonts<'a> {
    primary: &'a Arc<FontVec>,
    scale: PxScale,
}

impl<'a> GlyphFonts<'a> {
    fn glyph(&self, ch: char) -> GlyphSource<'a> {
        let gid = self.primary.glyph_id(ch);
        if gid.0 != 0 || ch.is_control() {
            return (self.primary, gid);
        }
        let order = if ch.is_ascii() {
            [latin_fallback_font, cjk_fallback_font]
        } else {
            [cjk_fallback_font, latin_fallback_font]
        };
        for pick in order {
            if let Some(font) = pick() {
                let fallback = font.glyph_id(ch);
                if fallback.0 != 0 {
                    return (font, fallback);
                }
            }
        }
        (self.primary, gid)
    }

    /// 让回退字体与主字体保持相同的 em 尺寸。
    fn scale_for(&self, font: &Arc<FontVec>, scale: PxScale) -> PxScale {
        if Arc::ptr_eq(font, self.primary) {
            return scale;
        }
        let em_ratio = |f: &Arc<FontVec>| f.height_unscaled() / f.units_per_em().unwrap_or(1000.0).max(1.0);
        let k = em_ratio(font) / em_ratio(self.primary).max(1e-3);
        PxScale { x: scale.x * k, y: scale.y * k }
    }

    fn advance(&self, (font, gid): GlyphSource<'a>) -> f32 {
        font.as_scaled(self.scale_for(font, self.scale)).h_advance(gid)
    }

    fn kern(&self, prev: GlyphSource<'a>, cur: GlyphSource<'a>) -> f32 {
        if !Arc::ptr_eq(prev.0, cur.0) {
            return 0.0;
        }
        cur.0.as_scaled(self.scale_for(cur.0, self.scale)).kern(prev.1, cur.1)
    }
}

/// 将动态文本光栅化到 RGBA8 缓冲（支持横排、传统竖排右起列、逐字打字机与描边）。
pub fn rasterize_text_rgba(buf: &mut [u8], w: u32, h: u32, params: &TextRenderParams<'_>) {
    if params.text.is_empty() || params.color[3] == 0 {
        return;
    }
    let Some(font) = load_font(params.font_family, params.font_path) else {
        return;
    };

    // 计算打字机模式下可见字符数
    let visible_chars: usize = if params.typewriter {
        if params.frame < params.typewriter_start_frame as f32 {
            0
        } else {
            let elapsed_sec =
                (params.frame - params.typewriter_start_frame as f32) / params.fps.max(1) as f32;
            let cps = params.typewriter_chars_per_sec.max(0.5);
            (elapsed_sec * cps).floor() as usize + 1
        }
    } else {
        usize::MAX
    };
    if visible_chars == 0 {
        return;
    }

    let scale = PxScale::from(params.font_size.clamp(6.0, 512.0));
    let scaled = font.as_scaled(scale);
    let glyphs = GlyphFonts { primary: &font, scale };
    let line_step = (params.font_size * params.line_height.clamp(0.8, 3.0)).max(8.0);
    let ascent = scaled.ascent();

    // 先将文字覆盖度写入单通道 alpha 蒙版，便于生成干净无重叠伪影的外描边
    let mut mask = vec![0.0f32; (w as usize) * (h as usize)];
    let mut emitted = 0usize;

    if params.vertical {
        // 传统中式竖排：从右向左排列，每列从上向下排字
        let cols: Vec<&str> = params.text.split('\n').collect();
        let col_step = line_step;
        let char_step = (params.font_size * 1.08 + params.letter_spacing).max(6.0);
        for (col_idx, col_str) in cols.iter().enumerate() {
            let cx = params.x - col_idx as f32 * col_step;
            let mut cy = params.y + ascent;
            for ch in col_str.chars() {
                if emitted >= visible_chars {
                    break;
                }
                emitted += 1;
                if ch.is_whitespace() {
                    cy += char_step * 0.6;
                    continue;
                }
                let gid = glyphs.glyph(ch);
                let adv = glyphs.advance(gid);
                let gx = cx - adv * 0.5;
                let glyph = gid.1.with_scale_and_position(glyphs.scale_for(gid.0, scale), ab_glyph::point(gx, cy));
                if let Some(outlined) = gid.0.outline_glyph(glyph) {
                    let bb = outlined.px_bounds();
                    outlined.draw(|px, py, cov| {
                        let ix = bb.min.x as i32 + px as i32;
                        let iy = bb.min.y as i32 + py as i32;
                        if ix >= 0 && iy >= 0 && (ix as u32) < w && (iy as u32) < h {
                            let idx = (iy as u32 * w + ix as u32) as usize;
                            if cov > mask[idx] {
                                mask[idx] = cov;
                            }
                        }
                    });
                }
                cy += char_step;
            }
            if emitted >= visible_chars {
                break;
            }
        }
    } else {
        // 标准横排（支持 max_width 自动折行 + Left/Center/Right 对齐 + 逐字交错动效）
        let mut lines: Vec<String> = Vec::new();
        for raw_line in params.text.split('\n') {
            if let Some(max_w) = params.max_width.filter(|&mw| mw > params.font_size) {
                let mut cur = String::new();
                let mut cur_w = 0.0f32;
                let mut prev_gid = None;
                for ch in raw_line.chars() {
                    let gid = glyphs.glyph(ch);
                    let kern = prev_gid.map(|pg| glyphs.kern(pg, gid)).unwrap_or(0.0);
                    let adv = glyphs.advance(gid) + params.letter_spacing;
                    if !cur.is_empty() && cur_w + kern + adv > max_w {
                        lines.push(cur);
                        cur = String::new();
                        cur_w = 0.0;
                        prev_gid = None;
                        if ch == ' ' {
                            continue;
                        }
                    }
                    cur.push(ch);
                    cur_w += kern + adv;
                    prev_gid = Some(gid);
                }
                lines.push(cur);
            } else {
                lines.push(raw_line.to_owned());
            }
        }
        for (line_idx, line) in lines.iter().enumerate() {
            let mut line_w = 0.0f32;
            let mut prev_gid = None;
            for ch in line.chars() {
                let gid = glyphs.glyph(ch);
                if let Some(pg) = prev_gid {
                    line_w += glyphs.kern(pg, gid);
                }
                line_w += glyphs.advance(gid) + params.letter_spacing;
                prev_gid = Some(gid);
            }
            if !line.is_empty() {
                line_w -= params.letter_spacing;
            }

            let start_x = match params.align {
                TextAlign::Left => params.x,
                TextAlign::Center => params.x - line_w * 0.5,
                TextAlign::Right => params.x - line_w,
            };
            let baseline_y = params.y + ascent + line_idx as f32 * line_step;
            let mut pen_x = start_x;
            let mut prev_gid = None;
            let mut word_idx: usize = 0;
            let mut in_word = false;
            let clip_y_max = (baseline_y + (-scaled.descent()).max(params.font_size * 0.22)).ceil() as i32;
            let clip_y_min = (baseline_y - scaled.ascent() - params.font_size * 0.12).floor() as i32;
            let is_clipped = matches!(
                params.stagger_mode,
                TextStaggerMode::ClipSlideUp
                    | TextStaggerMode::WordClipSlideUp
                    | TextStaggerMode::LineClipSlideUp
            );

            let path_cum: Option<(Vec<f32>, f32)> = params.path_points.and_then(|pts| {
                if pts.len() < 2 {
                    return None;
                }
                let mut cum = Vec::with_capacity(pts.len());
                cum.push(0.0f32);
                let mut total = 0.0f32;
                for seg in pts.windows(2) {
                    total += (seg[1][0] - seg[0][0]).hypot(seg[1][1] - seg[0][1]);
                    cum.push(total);
                }
                if total > 1e-3 { Some((cum, total)) } else { None }
            });
            let mut path_dist = if let Some((_, total_len)) = &path_cum {
                match params.align {
                    TextAlign::Center => ((total_len - line_w) * 0.5).max(0.0),
                    TextAlign::Right => (total_len - line_w).max(0.0),
                    TextAlign::Left => 0.0,
                }
            } else {
                0.0
            };

            for ch in line.chars() {
                if emitted >= visible_chars {
                    break;
                }
                if ch.is_whitespace() {
                    if in_word {
                        word_idx += 1;
                        in_word = false;
                    }
                } else {
                    in_word = true;
                }
                let char_idx = emitted;
                emitted += 1;
                let gid = glyphs.glyph(ch);
                if let Some(pg) = prev_gid {
                    let k = glyphs.kern(pg, gid);
                    pen_x += k;
                    path_dist += k;
                }
                let adv = glyphs.advance(gid) + params.letter_spacing;
                let (dx_off, dy_off, char_alpha, char_scale) =
                    if params.stagger_mode != TextStaggerMode::None {
                        let delay = params.stagger_delay_frames.max(0.5);
                        let unit_idx = match params.stagger_mode {
                            TextStaggerMode::WordFadeUp | TextStaggerMode::WordClipSlideUp => word_idx,
                            TextStaggerMode::LineClipSlideUp => line_idx,
                            _ => char_idx,
                        };
                        let char_start = params.stagger_start_frame as f32 + unit_idx as f32 * delay;
                        let dur = match params.stagger_mode {
                            TextStaggerMode::ClipSlideUp
                            | TextStaggerMode::WordClipSlideUp
                            | TextStaggerMode::LineClipSlideUp => 12.0f32,
                            _ => 10.0f32,
                        };
                        let u = ((params.frame - char_start) / dur).clamp(0.0, 1.0);
                        if u <= 0.001 {
                            pen_x += adv;
                            path_dist += adv;
                            prev_gid = Some(gid);
                            continue;
                        }
                        let e = 1.0 - (1.0 - u).powi(3);
                        match params.stagger_mode {
                            TextStaggerMode::FadeUp | TextStaggerMode::WordFadeUp => {
                                (0.0, (1.0 - e) * params.font_size * 0.55, e, 1.0)
                            }
                            TextStaggerMode::ClipSlideUp
                            | TextStaggerMode::WordClipSlideUp
                            | TextStaggerMode::LineClipSlideUp => {
                                (0.0, (1.0 - e) * params.font_size * 1.15, (u * 3.0).min(1.0), 1.0)
                            }
                            TextStaggerMode::PopScale => {
                                let sc = if u < 0.7 {
                                    0.4 + 0.72 * (u / 0.7)
                                } else {
                                    1.12 - 0.12 * ((u - 0.7) / 0.3)
                                };
                                (0.0, (1.0 - e) * params.font_size * 0.15, e, sc)
                            }
                            TextStaggerMode::SlideLeft => ((1.0 - e) * params.font_size * 0.85, 0.0, e, 1.0),
                            TextStaggerMode::InkBrushReveal => {
                                let ink_e = u * u * (3.0 - 2.0 * u);
                                let settle_y = -(1.0 - ink_e) * params.font_size * 0.22;
                                let brush_scale = 1.0 + (1.0 - ink_e) * 0.14;
                                (0.0, settle_y, ink_e.powf(0.85), brush_scale)
                            }
                            TextStaggerMode::WaveBounce => {
                                let wave = (-u * 3.8).exp() * (u * std::f32::consts::PI * 2.5).sin();
                                let dy = (1.0 - e) * params.font_size * 0.65 - wave * params.font_size * 0.28;
                                let sc = (0.75 + 0.25 * e + wave * 0.12).max(0.2);
                                (0.0, dy, (u * 2.4).min(1.0), sc)
                            }
                            TextStaggerMode::None => (0.0, 0.0, 1.0, 1.0),
                        }
                    } else {
                        (0.0, 0.0, 1.0, 1.0)
                    };
                let g_scale = glyphs.scale_for(gid.0, PxScale::from((params.font_size * char_scale).clamp(6.0, 512.0)));
                if let (Some(pts), Some((cum, total_len))) = (params.path_points, &path_cum) {
                    let s = (path_dist + adv * 0.5).clamp(0.0, *total_len);
                    let mut seg_i = cum.partition_point(|&d| d < s).saturating_sub(1);
                    if seg_i >= pts.len() - 1 {
                        seg_i = pts.len() - 2;
                    }
                    let d0 = cum[seg_i];
                    let d1 = cum[seg_i + 1];
                    let frac = ((s - d0) / (d1 - d0).max(1e-5)).clamp(0.0, 1.0);
                    let p0 = pts[seg_i];
                    let p1 = pts[seg_i + 1];
                    let anchor_x = p0[0] + (p1[0] - p0[0]) * frac;
                    let anchor_y = p0[1] + (p1[1] - p0[1]) * frac;
                    let angle = (p1[1] - p0[1]).atan2(p1[0] - p0[0]);
                    let (sin_a, cos_a) = angle.sin_cos();
                    let glyph = gid.1.with_scale_and_position(g_scale, ab_glyph::point(0.0, 0.0));
                    if let Some(outlined) = gid.0.outline_glyph(glyph) {
                        let bb = outlined.px_bounds();
                        let gx_mid = (bb.min.x + bb.max.x) * 0.5;
                        outlined.draw(|px, py, cov| {
                            let lx = bb.min.x + px as f32 - gx_mid + dx_off;
                            let ly = bb.min.y + py as f32 + dy_off;
                            let wx = anchor_x + lx * cos_a - ly * sin_a;
                            let wy = anchor_y + lx * sin_a + ly * cos_a;
                            let ix = wx.round() as i32;
                            let iy = wy.round() as i32;
                            if ix >= 0 && iy >= 0 && (ix as u32) < w && (iy as u32) < h {
                                let idx = (iy as u32 * w + ix as u32) as usize;
                                let v = cov * char_alpha;
                                if v > mask[idx] {
                                    mask[idx] = v;
                                }
                            }
                        });
                    }
                } else {
                    let glyph = gid.1.with_scale_and_position(
                        g_scale,
                        ab_glyph::point(pen_x + dx_off, baseline_y + dy_off),
                    );
                    if let Some(outlined) = gid.0.outline_glyph(glyph) {
                        let bb = outlined.px_bounds();
                        outlined.draw(|px, py, cov| {
                            let ix = bb.min.x as i32 + px as i32;
                            let iy = bb.min.y as i32 + py as i32;
                            if is_clipped && (iy > clip_y_max || iy < clip_y_min) {
                                return;
                            }
                            if ix >= 0 && iy >= 0 && (ix as u32) < w && (iy as u32) < h {
                                let idx = (iy as u32 * w + ix as u32) as usize;
                                let v = cov * char_alpha;
                                if v > mask[idx] {
                                    mask[idx] = v;
                                }
                            }
                        });
                    }
                }
                pen_x += adv;
                path_dist += adv;
                prev_gid = Some(gid);
            }
            if emitted >= visible_chars {
                break;
            }
        }
    }

    let mut min_x = w;
    let mut max_x = 0u32;
    let mut min_y = h;
    let mut max_y = 0u32;
    for y in 0..h {
        let row = (y * w) as usize;
        for x in 0..w {
            if mask[row + x as usize] > 0.01 {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    if min_x > max_x || min_y > max_y {
        return;
    }

    // 动漫动感斜切
    if params.skew_x_deg.abs() > 0.1 {
        let tan_s = params.skew_x_deg.clamp(-45.0, 45.0).to_radians().tan();
        let cy = (min_y + max_y) as f32 * 0.5;
        let mut sheared = vec![0.0f32; mask.len()];
        for y in 0..h {
            let shift = (y as f32 - cy) * tan_s;
            let row = (y * w) as usize;
            for x in 0..w {
                let sx = x as f32 + shift;
                let x0 = sx.floor() as i32;
                let fx = sx - x0 as f32;
                let mut v = 0.0f32;
                if x0 >= 0 && x0 < w as i32 {
                    v += mask[row + x0 as usize] * (1.0 - fx);
                }
                if x0 + 1 >= 0 && x0 + 1 < w as i32 {
                    v += mask[row + (x0 + 1) as usize] * fx;
                }
                sheared[row + x as usize] = v;
            }
        }
        mask = sheared;
        // 扩展包围盒容纳斜切偏移
        let extra = ((max_y - min_y) as f32 * 0.5 * tan_s.abs()).ceil() as u32 + 2;
        min_x = min_x.saturating_sub(extra);
        max_x = (max_x + extra).min(w.saturating_sub(1));
    }

    let dilate_and_paint = |buf: &mut [u8], mask: &[f32], radius_px: f32, sc: [u8; 4]| {
        if sc[3] == 0 || radius_px < 0.5 {
            return;
        }
        let r = radius_px.ceil().clamp(1.0, 18.0) as i32;
        let r2 = (radius_px + 0.5) * (radius_px + 0.5);
        let pad = r as u32 + 1;
        let y0 = min_y.saturating_sub(pad);
        let y1 = (max_y + pad).min(h.saturating_sub(1));
        let x0 = min_x.saturating_sub(pad);
        let x1 = (max_x + pad).min(w.saturating_sub(1));
        for y in y0..=y1 {
            let yi = y as i32;
            for x in x0..=x1 {
                let xi = x as i32;
                let mut m = 0.0f32;
                for dy in -r..=r {
                    let yy = yi + dy;
                    if yy < 0 || yy >= h as i32 {
                        continue;
                    }
                    let row = (yy as u32 * w) as usize;
                    for dx in -r..=r {
                        if (dx * dx + dy * dy) as f32 > r2 {
                            continue;
                        }
                        let xx = xi + dx;
                        if xx < 0 || xx >= w as i32 {
                            continue;
                        }
                        let v = mask[row + xx as usize];
                        if v > m {
                            m = v;
                        }
                    }
                }
                if m > 0.002 {
                    blend_pixel_over(buf, ((y * w + x) * 4) as usize, sc, m);
                }
            }
        }
    };

    if let Some(osc) = params.outer_stroke_color {
        if osc[3] > 0 && params.outer_stroke_width >= 0.5 {
            let total_r = params.stroke_width.max(0.0) + params.outer_stroke_width;
            dilate_and_paint(buf, &mask, total_r, osc);
        }
    }
    if let Some(sc) = params.stroke_color {
        dilate_and_paint(buf, &mask, params.stroke_width, sc);
    }

    if let Some(stops) = params.fill_gradient.filter(|s| s.len() >= 2) {
        let mut sorted = stops.to_vec();
        sorted.sort_by(|a, b| a.pos.total_cmp(&b.pos));
        let rad = params.gradient_angle_deg.to_radians();
        let (sin_a, cos_a) = rad.sin_cos();
        let bw = (max_x - min_x).max(1) as f32;
        let bh = (max_y - min_y).max(1) as f32;
        for y in 0..h {
            let ny = ((y as f32 - min_y as f32) / bh).clamp(0.0, 1.0) - 0.5;
            let row = (y * w) as usize;
            for x in 0..w {
                let cov = mask[row + x as usize];
                if cov <= 0.002 {
                    continue;
                }
                let nx = ((x as f32 - min_x as f32) / bw).clamp(0.0, 1.0) - 0.5;
                let t = (nx * cos_a + ny * sin_a + 0.5).clamp(0.0, 1.0);
                let col = sample_text_gradient(&sorted, t);
                blend_pixel_over(buf, (row + x as usize) * 4, col, cov);
            }
        }
    } else {
        for (idx, &cov) in mask.iter().enumerate() {
            if cov > 0.002 {
                blend_pixel_over(buf, idx * 4, params.color, cov);
            }
        }
    }
}

fn sample_text_gradient(sorted: &[GradientStop], t: f32) -> [u8; 4] {
    if t <= sorted[0].pos {
        return sorted[0].color;
    }
    let last = &sorted[sorted.len() - 1];
    if t >= last.pos {
        return last.color;
    }
    for pair in sorted.windows(2) {
        if t >= pair[0].pos && t <= pair[1].pos {
            let u = ((t - pair[0].pos) / (pair[1].pos - pair[0].pos).max(1e-5)).clamp(0.0, 1.0);
            return oklch_lerp_rgba(pair[0].color, pair[1].color, u);
        }
    }
    last.color
}

/// 渲染 SRT/ASS 双语底部字幕（居中排版、主/副行字号与高对比描边 + 可选半透明底条）。
#[allow(clippy::too_many_arguments)]
pub fn rasterize_subtitle_rgba(
    buf: &mut [u8],
    w: u32,
    h: u32,
    cues: &[SubtitleCue],
    t_sec: f32,
    font_size: f32,
    secondary_font_size: f32,
    font_family: Option<&str>,
    font_path: Option<&str>,
    color: [u8; 4],
    secondary_color: [u8; 4],
    stroke_color: Option<[u8; 4]>,
    stroke_width: f32,
    bg_box_color: Option<[u8; 4]>,
    bottom_margin_px: f32,
    line_spacing: f32,
) {
    let Some(cue) = cues
        .iter()
        .rev()
        .find(|c| t_sec >= c.start_sec && t_sec <= c.end_sec)
    else {
        return;
    };
    if cue.lines.is_empty() {
        return;
    }

    let primary_sz = font_size.max(12.0);
    let sec_sz = secondary_font_size.max(10.0);
    let mut total_h = 0.0f32;
    for (idx, _) in cue.lines.iter().enumerate() {
        let sz = if idx == 0 { primary_sz } else { sec_sz };
        total_h += sz;
        if idx + 1 < cue.lines.len() {
            total_h += line_spacing;
        }
    }

    let top_y = (h as f32 - bottom_margin_px - total_h).max(8.0);

    if let Some(bg) = bg_box_color {
        if bg[3] > 0 {
            let max_chars = cue
                .lines
                .iter()
                .map(|l| l.chars().count())
                .max()
                .unwrap_or(1) as f32;
            let est_w = (max_chars * primary_sz * 0.72 + 48.0).min(w as f32 * 0.92);
            let bx0 = ((w as f32 - est_w) * 0.5).max(8.0) as u32;
            let bx1 = ((w as f32 + est_w) * 0.5).min((w - 8) as f32) as u32;
            let by0 = (top_y - 10.0).max(0.0) as u32;
            let by1 = (top_y + total_h + 10.0).min(h.saturating_sub(1) as f32) as u32;
            for yy in by0..=by1 {
                for xx in bx0..=bx1 {
                    blend_pixel_over(buf, ((yy * w + xx) * 4) as usize, bg, 1.0);
                }
            }
        }
    }

    let mut cur_y = top_y;
    for (idx, line) in cue.lines.iter().enumerate() {
        let sz = if idx == 0 { primary_sz } else { sec_sz };
        let col = if idx == 0 { color } else { secondary_color };
        rasterize_text_rgba(
            buf,
            w,
            h,
            &TextRenderParams {
                text: line,
                x: w as f32 * 0.5,
                y: cur_y,
                font_size: sz,
                font_family,
                font_path,
                color: col,
                stroke_color,
                stroke_width: if idx == 0 {
                    stroke_width
                } else {
                    (stroke_width * 0.8).max(1.5)
                },
                fill_gradient: None,
                gradient_angle_deg: 90.0,
                outer_stroke_color: None,
                outer_stroke_width: 0.0,
                skew_x_deg: 0.0,
                align: TextAlign::Center,
                vertical: false,
                letter_spacing: 0.5,
                line_height: 1.15,
                typewriter: false,
                typewriter_start_frame: 0,
                typewriter_chars_per_sec: 12.0,
                max_width: Some(w as f32 * 0.9),
                stagger_mode: TextStaggerMode::None,
                stagger_start_frame: 0,
                stagger_delay_frames: 0.0,
                path_points: None,
                frame: 0.0,
                fps: 24,
            },
        );
        cur_y += sz + line_spacing;
    }
}

/// 确定性程序化粒子系统参数。
pub struct ParticleRenderParams {
    pub kind: ParticleKind,
    pub seed: u64,
    pub count: u32,
    pub color: [u8; 4],
    pub secondary_color: Option<[u8; 4]>,
    pub min_size: f32,
    pub max_size: f32,
    pub speed_px_per_sec: f32,
    pub drift_x: f32,
    pub drift_y: f32,
    pub gravity_y: f32,
    pub turbulence_amp: f32,
    pub turbulence_freq: f32,
    pub region: Option<[f32; 4]>,
    pub frame: f32,
    pub fps: u32,
}

/// 渲染确定性无状态粒子帧（支持任意帧跳转）。
pub fn rasterize_particles_rgba(buf: &mut [u8], w: u32, h: u32, p: &ParticleRenderParams) {
    let count = p.count.clamp(1, 512);
    let t_sec = p.frame / p.fps.max(1) as f32;
    let [rx, ry, rw, rh] = p.region.unwrap_or([0.0, 0.0, w as f32, h as f32]);
    let rw = rw.max(16.0);
    let rh = rh.max(16.0);
    let min_s = p.min_size.max(1.0);
    let max_s = p.max_size.max(min_s);

    for i in 0..count {
        let h0 = hash_u64(p.seed ^ ((i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)));
        let r0 = hash_f32(h0);
        let r1 = hash_f32(hash_u64(h0 ^ 0xA076_1D64_78BD_642F));
        let r2 = hash_f32(hash_u64(h0 ^ 0xE703_7ED1_A0B4_28DB));
        let r3 = hash_f32(hash_u64(h0 ^ 0x8EBC_6AF0_9C88_C6E3));
        let r4 = hash_f32(hash_u64(h0 ^ 0x5899_65CC_7537_4CC3));

        let col = if let Some(sc) = p.secondary_color {
            if r4 > 0.5 {
                sc
            } else {
                p.color
            }
        } else {
            p.color
        };

        let size = min_s + (max_s - min_s) * r2;
        let life_period = 1.6 + r3 * 2.4;
        let phase = ((t_sec / life_period) + r0).fract();
        let life_t = phase * life_period;
        let grav_dy = 0.5 * p.gravity_y * life_t * life_t;
        let (turb_dx, turb_dy) = if p.turbulence_amp.abs() > 0.01 {
            let tf = if p.turbulence_freq > 0.01 { p.turbulence_freq } else { 1.5 };
            let ang = t_sec * tf * std::f32::consts::TAU + r0 * 11.3 + r1 * 7.1;
            let dx = libm::sinf(ang) * p.turbulence_amp + libm::cosf(ang * 0.53 + r2 * std::f32::consts::TAU) * (p.turbulence_amp * 0.45);
            let dy = libm::cosf(ang * 0.87 + r3 * std::f32::consts::TAU) * (p.turbulence_amp * 0.7);
            (dx, dy)
        } else {
            (0.0, 0.0)
        };
        let fade = libm::sinf(phase * std::f32::consts::PI).clamp(0.0, 1.0);

        match p.kind {
            ParticleKind::WaterRipple => {
                let cx = rx + r0 * rw + p.drift_x * phase * 10.0;
                let cy = ry + r1 * rh + p.drift_y * phase * 10.0;
                let radius = size * (0.25 + phase * 1.45);
                let ring_w = (1.6 + size * 0.06).clamp(1.2, 4.0);
                let a = (fade * (1.0 - phase * 0.45)).clamp(0.0, 1.0);
                draw_soft_ring(buf, w, h, cx, cy, radius, ring_w, col, a);
                if radius > 8.0 {
                    draw_soft_ring(
                        buf,
                        w,
                        h,
                        cx,
                        cy,
                        radius * 0.58,
                        ring_w * 0.7,
                        col,
                        a * 0.55,
                    );
                }
            }
            ParticleKind::InkMist => {
                let px = rx
                    + ((r0 * rw + (p.drift_x + (r3 - 0.5) * p.speed_px_per_sec) * t_sec + turb_dx)
                        .rem_euclid(rw));
                let py = ry
                    + ((r1 * rh + (p.drift_y + (r4 - 0.5) * p.speed_px_per_sec * 0.5) * t_sec + grav_dy + turb_dy)
                        .rem_euclid(rh));
                draw_soft_disc(buf, w, h, px, py, size * 1.4, col, fade * 0.45, true);
            }
            ParticleKind::Petal => {
                let px = rx
                    + ((r0 * rw
                        + (p.drift_x + p.speed_px_per_sec * 0.7) * t_sec
                        + libm::sinf(t_sec * 2.2 + r1 * std::f32::consts::TAU) * 14.0
                        + turb_dx)
                        .rem_euclid(rw));
                let py = ry
                    + ((r1 * rh + (p.drift_y + p.speed_px_per_sec * 0.55) * t_sec + grav_dy + turb_dy).rem_euclid(rh));
                let ang = t_sec * (1.2 + r3 * 1.8) + r0 * std::f32::consts::TAU;
                draw_petal(buf, w, h, px, py, size, size * 0.48, ang, col, 0.85);
            }
            ParticleKind::Sparkle => {
                let cx = rx + ((r0 * rw + p.drift_x * t_sec).rem_euclid(rw));
                let cy = ry + ((r1 * rh + p.drift_y * t_sec).rem_euclid(rh));
                let twinkle =
                    (0.5 + 0.5 * libm::sinf(t_sec * (4.0 + r3 * 5.0) + r0 * 12.0)).powi(2);
                let s = size * (0.45 + 0.75 * twinkle);
                draw_sparkle(buf, w, h, cx, cy, s, col, twinkle);
            }
            ParticleKind::Bokeh => {
                let px = rx
                    + ((r0 * rw + (p.drift_x + (r3 - 0.5) * p.speed_px_per_sec * 0.4) * t_sec)
                        .rem_euclid(rw));
                let py = ry
                    + ((r1 * rh + (p.drift_y - p.speed_px_per_sec * 0.25) * t_sec).rem_euclid(rh));
                draw_soft_disc(buf, w, h, px, py, size, col, 0.22 + 0.35 * fade, true);
                draw_soft_ring(buf, w, h, px, py, size * 0.88, 1.4, col, 0.18 * fade);
            }
            ParticleKind::Bubble => {
                let px = rx
                    + ((r0 * rw
                        + libm::sinf(t_sec * 2.5 + r2 * std::f32::consts::TAU) * 8.0
                        + p.drift_x * t_sec)
                        .rem_euclid(rw));
                let py = ry
                    + ((r1 * rh - (p.speed_px_per_sec.max(12.0) - p.drift_y) * t_sec)
                        .rem_euclid(rh));
                draw_soft_disc(buf, w, h, px, py, size, col, 0.18, false);
                draw_soft_ring(buf, w, h, px, py, size, 1.4, col, 0.72);
                draw_soft_disc(
                    buf,
                    w,
                    h,
                    px - size * 0.32,
                    py - size * 0.32,
                    (size * 0.24).max(1.2),
                    [255, 255, 255, 230],
                    0.85,
                    false,
                );
            }
            ParticleKind::CustomSprite => {}
            ParticleKind::SpeedLines => {
                let step = (t_sec * 12.0).floor() as u64;
                let s_idx = (i as u64).wrapping_add(step.wrapping_mul(131));
                let a0 = (hash_u64(p.seed ^ s_idx.wrapping_mul(0x9E37_79B9_7F4A_7C15)) as f32) / (u64::MAX as f32);
                let a1 = (hash_u64(p.seed ^ s_idx.wrapping_mul(0xBF58_476D_1CE4_E5B9)) as f32) / (u64::MAX as f32);
                let angle = a0 * std::f32::consts::TAU;
                let fcx = rx + rw * 0.5 + p.drift_x;
                let fcy = ry + rh * 0.5 + p.drift_y;
                let max_r = rw.hypot(rh) * 0.62;
                let inner_r = max_r * (0.34 + 0.30 * a1);
                let ca = libm::cosf(angle);
                let sa = libm::sinf(angle);
                let steps = ((max_r - inner_r) / 3.0).clamp(12.0, 120.0) as u32;
                let base_thick = (size * 0.14).clamp(1.0, 5.0);
                for st in 0..steps {
                    let frac = st as f32 / steps as f32;
                    let rad = inner_r + frac * (max_r - inner_r);
                    let lx = fcx + ca * rad;
                    let ly = fcy + sa * rad;
                    if lx < -8.0 || ly < -8.0 || lx > w as f32 + 8.0 || ly > h as f32 + 8.0 {
                        continue;
                    }
                    let rad_px = (base_thick * (0.25 + 0.95 * frac)).max(0.8);
                    draw_soft_disc(buf, w, h, lx, ly, rad_px, col, 0.35 + 0.65 * frac, false);
                }
            }
            ParticleKind::Rain => {
                let speed = p.speed_px_per_sec.max(180.0) * (0.75 + 0.5 * r2);
                let slant_x = if p.drift_x.abs() > 1.0 { p.drift_x } else { -speed * 0.22 };
                let vy = speed + p.drift_y.abs();
                let x_cur = rx + (r0 * rw + slant_x * t_sec).rem_euclid(rw.max(1.0));
                let y_cur = ry + (r1 * rh + vy * t_sec).rem_euclid(rh.max(1.0));
                let streak_len = (size * 3.8).clamp(14.0, 96.0);
                let mag = slant_x.hypot(vy).max(1.0);
                let ux = slant_x / mag;
                let uy = vy / mag;
                let steps = (streak_len / 2.5).clamp(5.0, 32.0) as u32;
                let alpha = (0.28 + 0.55 * r2).clamp(0.15, 0.9);
                let r_px = (size * 0.11).clamp(0.6, 2.2);
                for st in 0..steps {
                    let f = st as f32 / steps as f32;
                    let lx = x_cur - ux * streak_len * f;
                    let ly = y_cur - uy * streak_len * f;
                    draw_soft_disc(buf, w, h, lx, ly, r_px, col, alpha * (1.0 - f * 0.75), false);
                }
            }
            ParticleKind::Snow => {
                let speed = p.speed_px_per_sec.max(20.0) * (0.5 + 0.7 * r2);
                let sway = libm::sinf(t_sec * (1.2 + r1 * 1.8) + r0 * std::f32::consts::TAU) * (14.0 + size * 1.2);
                let x_cur = rx + (r0 * rw + p.drift_x * t_sec + sway).rem_euclid(rw.max(1.0));
                let y_cur = ry + (r1 * rh + (speed + p.drift_y) * t_sec).rem_euclid(rh.max(1.0));
                let r_px = (size * 0.42).clamp(1.2, 10.0);
                let alpha = (0.45 + 0.5 * r2).clamp(0.2, 0.95);
                draw_soft_disc(buf, w, h, x_cur, y_cur, r_px, col, alpha, true);
            }
            ParticleKind::ComicImpact => {
                let step = (t_sec * 12.0).floor() as u64;
                let s_idx = (i as u64).wrapping_add(step.wrapping_mul(97));
                let a0 = (hash_u64(p.seed ^ s_idx.wrapping_mul(0x9E37_79B9_7F4A_7C15)) as f32) / (u64::MAX as f32);
                let a1 = (hash_u64(p.seed ^ s_idx.wrapping_mul(0xBF58_476D_1CE4_E5B9)) as f32) / (u64::MAX as f32);
                let angle = a0 * std::f32::consts::TAU;
                let fcx = rx + rw * 0.5 + p.drift_x;
                let fcy = ry + rh * 0.5 + p.drift_y;
                let max_r = rw.hypot(rh) * 0.65;
                let inner_r = max_r * (0.24 + 0.28 * a1);
                let ca = libm::cosf(angle);
                let sa = libm::sinf(angle);
                let steps = ((max_r - inner_r) / 2.2).clamp(14.0, 150.0) as u32;
                let base_thick = (size * 0.45).clamp(2.0, 12.0);
                for st in 0..steps {
                    let frac = st as f32 / steps as f32;
                    let rad = inner_r + frac * (max_r - inner_r);
                    let lx = fcx + ca * rad;
                    let ly = fcy + sa * rad;
                    if lx < -16.0 || ly < -16.0 || lx > w as f32 + 16.0 || ly > h as f32 + 16.0 {
                        continue;
                    }
                    let rad_px = (base_thick * frac * frac).max(0.7);
                    draw_soft_disc(buf, w, h, lx, ly, rad_px, col, 0.92, false);
                }
            }
            ParticleKind::Ember => {
                let travel = (p.speed_px_per_sec * (0.65 + 0.7 * r3)).max(24.0);
                let px = rx + (r0 * rw + p.drift_x * life_t + libm::sinf(t_sec * 3.1 + r2 * std::f32::consts::TAU) * 14.0 + turb_dx).rem_euclid(rw.max(1.0));
                let py = ry + (r1 * rh - travel * life_t + p.drift_y * life_t + grav_dy + turb_dy).rem_euclid(rh.max(1.0));
                let flicker = 0.65 + 0.35 * libm::sinf(t_sec * 16.0 + r0 * 25.0);
                let halo_r = (size * 1.35).clamp(2.0, 18.0);
                let core_r = (size * 0.45).clamp(1.0, 6.0);
                let halo_col = [col[0], (col[1] as f32 * 0.55) as u8, (col[2] as f32 * 0.15) as u8, col[3]];
                let core_col = [255, 245, 200, 255];
                draw_soft_disc(buf, w, h, px, py, halo_r, halo_col, 0.48 * flicker, true);
                draw_soft_disc(buf, w, h, px, py, core_r, core_col, 0.95 * flicker, false);
            }
            ParticleKind::Confetti => {
                let fall = (p.speed_px_per_sec * (0.55 + 0.75 * r3)).max(32.0);
                let px = rx + (r0 * rw + p.drift_x * life_t + libm::sinf(t_sec * 2.4 + r1 * std::f32::consts::TAU) * 18.0 + turb_dx).rem_euclid(rw.max(1.0));
                let py = ry + (r1 * rh + fall * life_t + p.drift_y * life_t + grav_dy + turb_dy).rem_euclid(rh.max(1.0));
                let palette: [[u8; 4]; 5] = [
                    col,
                    [255, 92, 118, 255],
                    [255, 209, 64, 255],
                    [72, 207, 173, 255],
                    [92, 164, 255, 255],
                ];
                let c_col = palette[(i as usize) % palette.len()];
                let rot = t_sec * (3.0 + 3.0 * r2) + r0 * std::f32::consts::TAU;
                let tumble = (libm::cosf(t_sec * 5.5 + r3 * std::f32::consts::TAU)).abs().max(0.22);
                let half_l = (size * 0.85).clamp(2.5, 16.0);
                let half_w = (size * 0.42 * tumble).clamp(1.2, 8.0);
                let ca = libm::cosf(rot);
                let sa = libm::sinf(rot);
                let bound = (half_l + 2.0).ceil() as i32;
                let cx_i = px.round() as i32;
                let cy_i = py.round() as i32;
                for dy in -bound..=bound {
                    let yy = cy_i + dy;
                    if yy < 0 || yy >= h as i32 { continue; }
                    for dx in -bound..=bound {
                        let xx = cx_i + dx;
                        if xx < 0 || xx >= w as i32 { continue; }
                        let lx = dx as f32 * ca + dy as f32 * sa;
                        let ly = -dx as f32 * sa + dy as f32 * ca;
                        if lx.abs() <= half_l && ly.abs() <= half_w {
                            let o = ((yy as usize) * (w as usize) + (xx as usize)) * 4;
                            blend_pixel_over(buf, o, c_col, 0.92);
                        }
                    }
                }
            }
        }
    }
}

/// 图层级马赛克/像素画量化（按 `block_px × block_px` 块求 RGBA 均值）。
pub fn apply_pixelate_in_place(buf: &mut [u8], w: u32, h: u32, block_px: f32) {
    let blk = (block_px.round() as usize).clamp(2, 128);
    let wi = w as usize;
    let hi = h as usize;
    if wi == 0 || hi == 0 || buf.len() < wi * hi * 4 {
        return;
    }
    let mut by = 0usize;
    while by < hi {
        let y1 = (by + blk).min(hi);
        let mut bx = 0usize;
        while bx < wi {
            let x1 = (bx + blk).min(wi);
            let mut sr = 0u64;
            let mut sg = 0u64;
            let mut sb = 0u64;
            let mut sa = 0u64;
            let mut cnt = 0u64;
            for y in by..y1 {
                for x in bx..x1 {
                    let o = (y * wi + x) * 4;
                    let a = u64::from(buf[o + 3]);
                    sr += u64::from(buf[o]) * a;
                    sg += u64::from(buf[o + 1]) * a;
                    sb += u64::from(buf[o + 2]) * a;
                    sa += a;
                    cnt += 1;
                }
            }
            let avg_a = if cnt > 0 { (sa / cnt) as u8 } else { 0 };
            let (avg_r, avg_g, avg_b) = if sa > 0 {
                ((sr / sa) as u8, (sg / sa) as u8, (sb / sa) as u8)
            } else {
                (0, 0, 0)
            };
            for y in by..y1 {
                for x in bx..x1 {
                    let o = (y * wi + x) * 4;
                    buf[o] = avg_r;
                    buf[o + 1] = avg_g;
                    buf[o + 2] = avg_b;
                    buf[o + 3] = avg_a;
                }
            }
            bx = x1;
        }
        by = y1;
    }
}

/// 图层级 RGB 通道故障色散分离（R 沿 `+dir` 偏移，B 沿 `-dir` 偏移，保留三通道最大 Alpha 覆盖）。
pub fn apply_rgb_split_in_place(buf: &mut [u8], w: u32, h: u32, offset_px: f32, angle_deg: f32) {
    let wi = w as usize;
    let hi = h as usize;
    if wi < 2 || hi < 2 || buf.len() < wi * hi * 4 {
        return;
    }
    let rad = angle_deg.to_radians();
    let dx = (offset_px.clamp(0.0, 64.0) * rad.cos()).round() as i32;
    let dy = (offset_px.clamp(0.0, 64.0) * rad.sin()).round() as i32;
    if dx == 0 && dy == 0 {
        return;
    }
    let src = buf.to_vec();
    let sample = |x: i32, y: i32| -> [u8; 4] {
        if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
            return [0, 0, 0, 0];
        }
        let o = ((y as usize) * wi + (x as usize)) * 4;
        [src[o], src[o + 1], src[o + 2], src[o + 3]]
    };
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let pr = sample(x - dx, y - dy);
            let pg = sample(x, y);
            let pb = sample(x + dx, y + dy);
            let a = pr[3].max(pg[3]).max(pb[3]);
            let o = ((y as usize) * wi + (x as usize)) * 4;
            if a == 0 {
                buf[o..o + 4].copy_from_slice(&[0, 0, 0, 0]);
            } else {
                buf[o] = ((u32::from(pr[0]) * u32::from(pr[3])) / u32::from(a)).min(255) as u8;
                buf[o + 1] = ((u32::from(pg[1]) * u32::from(pg[3])) / u32::from(a)).min(255) as u8;
                buf[o + 2] = ((u32::from(pb[2]) * u32::from(pb[3])) / u32::from(a)).min(255) as u8;
                buf[o + 3] = a;
            }
        }
    }
}

pub fn apply_layer_effects_in_place(buf: &mut [u8], w: u32, h: u32, fx: &LayerEffects) {
    if !fx.has_static_effects() || w == 0 || h == 0 {
        return;
    }

    // -2. 实时绿幕/白纸色度抠像（最先执行，确保后续投影/轮廓光/泛光贴合抠像后的真实轮廓）
    if let Some(ck) = fx.chroma_key {
        apply_chroma_key_in_place(buf, w, h, ck);
    }

    // -1.5 白底抠图半透明边缘去白边（消除浅色抗锯齿光晕，避免角色在暖色地面上呈“贴纸白边”）
    if fx.defringe_strength >= 0.01 {
        apply_edge_defringe_in_place(buf, fx.defringe_strength);
    }

    // -1. 单轨道独立调色（亮度/对比度/饱和度/色相偏移）
    if let Some(adj) = fx.color_adjust {
        apply_track_color_adjust_in_place(buf, adj);
    }

    // 0. 图层着色 / 动漫受击闪白（纯整数定点混合，保留原 Alpha）
    if let Some([tr, tg, tb, ta]) = fx.tint_color {
        if ta > 0 {
            let ta_u = u32::from(ta);
            let inv_ta = 255 - ta_u;
            let tr_m = u32::from(tr) * ta_u;
            let tg_m = u32::from(tg) * ta_u;
            let tb_m = u32::from(tb) * ta_u;
            for px in buf.chunks_exact_mut(4) {
                if px[3] > 0 {
                    px[0] = ((u32::from(px[0]) * inv_ta + tr_m + 127) / 255) as u8;
                    px[1] = ((u32::from(px[1]) * inv_ta + tg_m + 127) / 255) as u8;
                    px[2] = ((u32::from(px[2]) * inv_ta + tb_m + 127) / 255) as u8;
                }
            }
        }
    }

    // 1. 独立高斯近似模糊
    if fx.blur_px >= 0.75 {
        box_blur_premul(buf, w, h, fx.blur_px.round() as usize);
    }

    // 1.5 静态 2D 边缘轮廓光（若 follow_point_light=true 则由合成器逐帧动态调用）
    if let Some(rim) = fx.rim_light {
        if !rim.follow_point_light {
            apply_rim_light_in_place(buf, w, h, rim, None);
        }
    }

    // 1.5 图层级马赛克/像素化块量化
    if fx.pixelate_px > 1.0 {
        apply_pixelate_in_place(buf, w, h, fx.pixelate_px);
    }

    // 1.6 图层级 RGB 通道故障色散分离
    if fx.rgb_split_px >= 0.25 {
        apply_rgb_split_in_place(buf, w, h, fx.rgb_split_px, fx.rgb_split_angle_deg);
    }

    // 1.8 若无镜面倒影，直接原地绘制角色脚底斜向地面投影 + Contact AO（零整画布拷贝）
    let defer_cast_shadow = fx.cast_shadow.is_some() && fx.reflection.is_some();
    if !defer_cast_shadow {
        if let Some(cs) = fx.cast_shadow {
            apply_cast_shadow_in_place(buf, w, h, cs);
        }
    }

    // 2. 投影、外发光与镜面倒影（均垫在原图层下方）
    if fx.drop_shadow.is_none() && fx.glow.is_none() && fx.reflection.is_none() {
        return;
    }

    let mut orig = buf.to_vec();
    let len = (w as usize) * (h as usize);
    let mut base = vec![0u8; len * 4];

    if let Some(sh) = fx.drop_shadow {
        if sh.color[3] > 0 {
            let mut sh_alpha = vec![0.0f32; len];
            let dx = sh.dx.round() as i32;
            let dy = sh.dy.round() as i32;
            for y in 0..h as i32 {
                let sy = y - dy;
                if sy < 0 || sy >= h as i32 {
                    continue;
                }
                for x in 0..w as i32 {
                    let sx = x - dx;
                    if sx < 0 || sx >= w as i32 {
                        continue;
                    }
                    let a = orig[((sy as u32 * w + sx as u32) as usize) * 4 + 3] as f32 / 255.0;
                    sh_alpha[(y as u32 * w + x as u32) as usize] = a;
                }
            }
            if sh.blur_px >= 0.75 {
                blur_alpha_channel(&mut sh_alpha, w, h, sh.blur_px.round() as usize);
            }
            for (i, &a) in sh_alpha.iter().enumerate() {
                if a > 0.002 {
                    blend_pixel_over(&mut base, i * 4, sh.color, a);
                }
            }
        }
    }

    if let Some(gl) = fx.glow {
        if gl.color[3] > 0 && gl.intensity > 0.01 {
            let mut gl_alpha: Vec<f32> = (0..len).map(|i| orig[i * 4 + 3] as f32 / 255.0).collect();
            if gl.radius_px >= 0.75 {
                blur_alpha_channel(&mut gl_alpha, w, h, gl.radius_px.round() as usize);
            }
            let inten = gl.intensity.clamp(0.0, 3.0);
            for (i, &a) in gl_alpha.iter().enumerate() {
                let cov = (a * inten).clamp(0.0, 1.0);
                if cov > 0.002 {
                    blend_pixel_over(&mut base, i * 4, gl.color, cov);
                }
            }
        }
    }

    // 桌面镜面倒影（基于原始主体底边垂直翻转、二次曲线淡出并可选微模糊）
    if let Some(refl) = fx.reflection {
        let opacity = refl.opacity.clamp(0.0, 1.0);
        let h_ratio = refl.height_ratio.clamp(0.05, 1.0);
        if opacity > 0.01 {
            let wi = w as usize;
            let hi = h as usize;
            let mut min_y = hi;
            let mut max_y = 0usize;
            for y in 0..hi {
                let row = y * wi * 4;
                for x in 0..wi {
                    if orig[row + x * 4 + 3] > 28 {
                        if y < min_y { min_y = y; }
                        if y > max_y { max_y = y; }
                    }
                }
            }
            if max_y > min_y {
                let obj_h = (max_y - min_y + 1) as f32;
                let refl_h = (obj_h * h_ratio).round().max(4.0) as usize;
                let gap = refl.gap_px.max(0.0).round() as usize;
                let refl_start_y = max_y + gap + 1;
                if refl_start_y < hi {
                    let refl_end_y = (refl_start_y + refl_h).min(hi);
                    let blur_r = if refl.blur_px >= 0.5 {
                        (refl.blur_px.round() as usize).clamp(1, 32)
                    } else {
                        0
                    };
                    let blur_pad = blur_r * 2 + 1;
                    let roi_y0 = refl_start_y.saturating_sub(blur_pad);
                    let roi_y1 = (refl_end_y + blur_pad).min(hi);
                    let roi_h = roi_y1 - roi_y0;
                    let mut rbuf = vec![0u8; wi * roi_h * 4];
                    for dy in 0..(refl_end_y - refl_start_y) {
                        let dst_y = refl_start_y + dy;
                        let src_y = max_y.saturating_sub(dy);
                        let t = 1.0 - (dy as f32 / refl_h as f32);
                        let fade = opacity * t * t;
                        let srow = src_y * wi * 4;
                        let drow = (dst_y - roi_y0) * wi * 4;
                        for x in 0..wi {
                            let so = srow + x * 4;
                            let sa = orig[so + 3];
                            if sa == 0 {
                                continue;
                            }
                            let doff = drow + x * 4;
                            rbuf[doff] = orig[so];
                            rbuf[doff + 1] = orig[so + 1];
                            rbuf[doff + 2] = orig[so + 2];
                            rbuf[doff + 3] = (sa as f32 * fade).clamp(0.0, 255.0).round() as u8;
                        }
                    }
                    if blur_r > 0 {
                        box_blur_premul(&mut rbuf, w, roi_h as u32, blur_r);
                    }
                    for ly in 0..roi_h {
                        let dst_row = (roi_y0 + ly) * wi * 4;
                        let src_row = ly * wi * 4;
                        for x in 0..wi {
                            let so = src_row + x * 4;
                            let sa = rbuf[so + 3];
                            if sa > 0 {
                                blend_pixel_over(
                                    &mut base,
                                    dst_row + x * 4,
                                    [rbuf[so], rbuf[so + 1], rbuf[so + 2], sa],
                                    1.0,
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    // 若同时开启镜面倒影与地面投影，先以纯净角色脚底生成倒影，再为角色叠加地面投影与 Contact AO，保证物理叠层顺序：倒影 -> 投影/AO -> 角色
    if defer_cast_shadow {
        if let Some(cs) = fx.cast_shadow {
            apply_cast_shadow_in_place(&mut orig, w, h, cs);
        }
    }

    // 将原始图层盖在投影/发光/倒影之上
    for i in 0..len {
        let off = i * 4;
        let sa = orig[off + 3];
        if sa > 0 {
            blend_pixel_over(
                &mut base,
                off,
                [orig[off], orig[off + 1], orig[off + 2], sa],
                1.0,
            );
        }
    }
    buf.copy_from_slice(&base);
}

#[inline]
fn blend_pixel_over(buf: &mut [u8], off: usize, src: [u8; 4], cov: f32) {
    let sa = (src[3] as f32 / 255.0) * cov.clamp(0.0, 1.0);
    if sa <= 1e-4 {
        return;
    }
    let da = buf[off + 3] as f32 / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 1e-5 {
        return;
    }
    let inv_out = 1.0 / out_a;
    for c in 0..3 {
        let sc = src[c] as f32;
        let dc = buf[off + c] as f32;
        buf[off + c] = ((sc * sa + dc * da * (1.0 - sa)) * inv_out)
            .round()
            .clamp(0.0, 255.0) as u8;
    }
    buf[off + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

#[allow(clippy::too_many_arguments)]
fn draw_soft_disc(
    buf: &mut [u8],
    w: u32,
    h: u32,
    cx: f32,
    cy: f32,
    radius: f32,
    color: [u8; 4],
    alpha_mul: f32,
    soft_falloff: bool,
) {
    let r = radius.max(0.5);
    let x0 = (cx - r - 1.5).floor().max(0.0) as u32;
    let x1 = (cx + r + 1.5).ceil().min(w as f32) as u32;
    let y0 = (cy - r - 1.5).floor().max(0.0) as u32;
    let y1 = (cy + r + 1.5).ceil().min(h as f32) as u32;
    for y in y0..y1 {
        let dy = y as f32 + 0.5 - cy;
        for x in x0..x1 {
            let dx = x as f32 + 0.5 - cx;
            let dist = (dx * dx + dy * dy).sqrt();
            let cov = if soft_falloff {
                let u = (1.0 - dist / r).clamp(0.0, 1.0);
                u * u * (3.0 - 2.0 * u)
            } else {
                (r + 0.6 - dist).clamp(0.0, 1.0)
            };
            if cov > 0.002 {
                blend_pixel_over(buf, ((y * w + x) as usize) * 4, color, cov * alpha_mul);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_soft_ring(
    buf: &mut [u8],
    w: u32,
    h: u32,
    cx: f32,
    cy: f32,
    radius: f32,
    thickness: f32,
    color: [u8; 4],
    alpha_mul: f32,
) {
    let half = (thickness * 0.5).max(0.6);
    let outer = radius + half + 1.5;
    let x0 = (cx - outer).floor().max(0.0) as u32;
    let x1 = (cx + outer).ceil().min(w as f32) as u32;
    let y0 = (cy - outer).floor().max(0.0) as u32;
    let y1 = (cy + outer).ceil().min(h as f32) as u32;
    for y in y0..y1 {
        let dy = y as f32 + 0.5 - cy;
        for x in x0..x1 {
            let dx = x as f32 + 0.5 - cx;
            let dist = (dx * dx + dy * dy).sqrt();
            let d = (dist - radius).abs();
            let cov = (1.0 - (d / (half + 0.8))).clamp(0.0, 1.0);
            if cov > 0.002 {
                blend_pixel_over(
                    buf,
                    ((y * w + x) as usize) * 4,
                    color,
                    cov * cov * alpha_mul,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_petal(
    buf: &mut [u8],
    w: u32,
    h: u32,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    angle: f32,
    color: [u8; 4],
    alpha_mul: f32,
) {
    let bound = rx.max(ry) + 2.0;
    let x0 = (cx - bound).floor().max(0.0) as u32;
    let x1 = (cx + bound).ceil().min(w as f32) as u32;
    let y0 = (cy - bound).floor().max(0.0) as u32;
    let y1 = (cy + bound).ceil().min(h as f32) as u32;
    let cos = libm::cosf(-angle);
    let sin = libm::sinf(-angle);
    for y in y0..y1 {
        let dy = y as f32 + 0.5 - cy;
        for x in x0..x1 {
            let dx = x as f32 + 0.5 - cx;
            let lx = dx * cos - dy * sin;
            let ly = dx * sin + dy * cos;
            let nx = lx / rx.max(0.5);
            let ny = ly / ry.max(0.5);
            let d = (nx * nx + ny * ny).sqrt();
            if d < 1.15 {
                let cov = ((1.05 - d) * 4.0).clamp(0.0, 1.0);
                if cov > 0.002 {
                    blend_pixel_over(buf, ((y * w + x) as usize) * 4, color, cov * alpha_mul);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_sparkle(
    buf: &mut [u8],
    w: u32,
    h: u32,
    cx: f32,
    cy: f32,
    size: f32,
    color: [u8; 4],
    alpha_mul: f32,
) {
    let r = size.max(2.0);
    let x0 = (cx - r - 1.0).floor().max(0.0) as u32;
    let x1 = (cx + r + 1.0).ceil().min(w as f32) as u32;
    let y0 = (cy - r - 1.0).floor().max(0.0) as u32;
    let y1 = (cy + r + 1.0).ceil().min(h as f32) as u32;
    for y in y0..y1 {
        let dy = (y as f32 + 0.5 - cy).abs();
        for x in x0..x1 {
            let dx = (x as f32 + 0.5 - cx).abs();
            // 4-point star SDF approximation
            let star = (dx / r).powf(0.55) + (dy / r).powf(0.55);
            let cov = (1.0 - star).clamp(0.0, 1.0);
            if cov > 0.002 {
                blend_pixel_over(buf, ((y * w + x) as usize) * 4, color, cov * alpha_mul);
            }
        }
    }
}

/// O(W * H) 半径无关滑动窗口可分离盒式模糊（借鉴 Peter Kovesi / Skia / StackBlur 思想，
/// 2–3 遍逼近真高斯模糊，720p/1080p 下比朴素双层循环快 5×–15×）。
pub fn running_sum_blur_f32<const C: usize>(
    data: &mut [f32],
    w: usize,
    h: usize,
    radius: usize,
    passes: usize,
) {
    if radius == 0 || w == 0 || h == 0 || passes == 0 || data.len() < w * h * C {
        return;
    }
    let r = radius.min(64);
    let win = (2 * r + 1) as f32;
    let inv_win = 1.0 / win;
    let mut tmp = vec![0.0f32; w * h * C];
    let mut col_acc = vec![[0.0f32; C]; w];
    let row_stride = w * C;

    for _ in 0..passes {
        // Horizontal pass (row-major)
        for y in 0..h {
            let row = y * w;
            let mut acc = [0.0f32; C];
            let first = row * C;
            for c in 0..C {
                acc[c] = data[first + c] * (r + 1) as f32;
            }
            for x in 1..=r {
                let o = (row + x.min(w - 1)) * C;
                for c in 0..C {
                    acc[c] += data[o + c];
                }
            }
            for x in 0..w {
                let dst_o = (row + x) * C;
                for c in 0..C {
                    tmp[dst_o + c] = acc[c] * inv_win;
                }
                let add_x = (x + r + 1).min(w - 1);
                let sub_x = x.saturating_sub(r);
                let add_o = (row + add_x) * C;
                let sub_o = (row + sub_x) * C;
                for c in 0..C {
                    acc[c] += data[add_o + c] - data[sub_o + c];
                }
            }
        }
        // Vertical pass (row-major cache-friendly sliding column accumulators)
        let r_plus_1 = (r + 1) as f32;
        for x in 0..w {
            let o = x * C;
            for c in 0..C {
                col_acc[x][c] = tmp[o + c] * r_plus_1;
            }
        }
        for y in 1..=r {
            let src_row = y.min(h - 1) * row_stride;
            for x in 0..w {
                let o = src_row + x * C;
                for c in 0..C {
                    col_acc[x][c] += tmp[o + c];
                }
            }
        }
        for y in 0..h {
            let dst_row = y * row_stride;
            let add_row = (y + r + 1).min(h - 1) * row_stride;
            let sub_row = y.saturating_sub(r) * row_stride;
            for x in 0..w {
                let xo = x * C;
                let dst_o = dst_row + xo;
                let add_o = add_row + xo;
                let sub_o = sub_row + xo;
                let acc = &mut col_acc[x];
                for c in 0..C {
                    data[dst_o + c] = acc[c] * inv_win;
                    acc[c] += tmp[add_o + c] - tmp[sub_o + c];
                }
            }
        }
    }
}

fn blur_alpha_channel(alpha: &mut [f32], w: u32, h: u32, radius: usize) {
    running_sum_blur_f32::<1>(alpha, w as usize, h as usize, radius.clamp(1, 32), 2);
}

fn box_blur_premul(buf: &mut [u8], w: u32, h: u32, radius: usize) {
    let wu = w as usize;
    let hu = h as usize;
    let total = wu.saturating_mul(hu);
    if total == 0 || radius == 0 || buf.len() < total * 4 {
        return;
    }
    const INV_255: f32 = 1.0 / 255.0;
    let r = radius.clamp(1, 32);
    let mut premul = vec![0.0f32; total * 4];
    for i in 0..total {
        let o = i * 4;
        let a = buf[o + 3] as f32 * INV_255;
        premul[o] = buf[o] as f32 * a;
        premul[o + 1] = buf[o + 1] as f32 * a;
        premul[o + 2] = buf[o + 2] as f32 * a;
        premul[o + 3] = buf[o + 3] as f32;
    }
    running_sum_blur_f32::<4>(&mut premul, wu, hu, r, 2);
    for i in 0..total {
        let o = i * 4;
        let a_u8 = premul[o + 3].round().clamp(0.0, 255.0);
        let a = a_u8 * INV_255;
        if a > 1e-4 {
            let inv_a = 1.0 / a;
            buf[o] = (premul[o] * inv_a).round().clamp(0.0, 255.0) as u8;
            buf[o + 1] = (premul[o + 1] * inv_a).round().clamp(0.0, 255.0) as u8;
            buf[o + 2] = (premul[o + 2] * inv_a).round().clamp(0.0, 255.0) as u8;
            buf[o + 3] = a_u8 as u8;
        } else {
            buf[o..o + 4].fill(0);
        }
    }
}

#[inline]
fn hash_u64(mut x: u64) -> u64 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    x ^= x >> 33;
    x = x.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    x ^= x >> 33;
    x
}

#[inline]
fn hash_f32(h: u64) -> f32 {
    ((h >> 40) as f32) / ((1u64 << 24) as f32)
}


/// 对图层非透明像素执行单轨道独立调色（亮度/对比度/饱和度/色相旋转）。
pub fn apply_track_color_adjust_in_place(buf: &mut [u8], adj: TrackColorAdjust) {
    let br = adj.brightness.clamp(-1.0, 1.0);
    let ct = adj.contrast.clamp(0.1, 3.0);
    let sat = adj.saturation.clamp(0.0, 3.0);
    let hue_rad = adj.hue_shift_deg.to_radians();
    let do_hue = adj.hue_shift_deg.abs() > 0.5;
    let cos_h = hue_rad.cos();
    let sin_h = hue_rad.sin();
    let k = 1.0 / 3.0;
    let s3 = (1.0f32 / 3.0).sqrt();

    for px in buf.chunks_exact_mut(4) {
        if px[3] == 0 {
            continue;
        }
        let mut r = f32::from(px[0]) / 255.0;
        let mut g = f32::from(px[1]) / 255.0;
        let mut b = f32::from(px[2]) / 255.0;
        r = (r - 0.5) * ct + 0.5 + br;
        g = (g - 0.5) * ct + 0.5 + br;
        b = (b - 0.5) * ct + 0.5 + br;
        if (sat - 1.0).abs() > 0.002 {
            let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            r = luma + (r - luma) * sat;
            g = luma + (g - luma) * sat;
            b = luma + (b - luma) * sat;
        }
        if do_hue {
            let dot = (r + g + b) * k;
            let nr = r * cos_h + (b - g) * s3 * sin_h + dot * (1.0 - cos_h);
            let ng = g * cos_h + (r - b) * s3 * sin_h + dot * (1.0 - cos_h);
            let nb = b * cos_h + (g - r) * s3 * sin_h + dot * (1.0 - cos_h);
            r = nr;
            g = ng;
            b = nb;
        }
        px[0] = (r.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        px[1] = (g.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        px[2] = (b.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    }
}

/// 基于 Alpha 边缘梯度估算 2D 法线，在朝光一侧边缘绘制定向轮廓高光（Rim Light）。
pub fn apply_rim_light_in_place(
    buf: &mut [u8],
    w: u32,
    h: u32,
    rim: RimLight,
    angle_override_deg: Option<f32>,
) {
    if w < 3 || h < 3 || rim.intensity <= 0.005 || rim.color[3] == 0 {
        return;
    }
    let wi = w as usize;
    let hi = h as usize;
    let rad = (rim.width_px.clamp(1.0, 24.0).round() as i32).max(1);
    let ang = angle_override_deg.unwrap_or(rim.angle_deg).to_radians();
    let lx = ang.cos();
    let ly = ang.sin();
    let intensity = rim.intensity.clamp(0.0, 2.5) * (f32::from(rim.color[3]) / 255.0);
    let cr = f32::from(rim.color[0]);
    let cg = f32::from(rim.color[1]);
    let cb = f32::from(rim.color[2]);

    let mut min_x = wi;
    let mut min_y = hi;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut found = false;
    for y in 0..hi {
        let row = y * wi * 4;
        for x in 0..wi {
            if buf[row + x * 4 + 3] > 24 {
                found = true;
                if x < min_x { min_x = x; }
                if x >= max_x { max_x = x + 1; }
                if y < min_y { min_y = y; }
                if y >= max_y { max_y = y + 1; }
            }
        }
    }
    if !found {
        return;
    }

    // apply_rim_light_in_place 仅修改 RGB、不修改 Alpha，因此可直接原地读取 buf 的 Alpha 通道，零整画布拷贝/分配
    let shift_x = (lx * rad as f32).round() as i32;
    let shift_y = (ly * rad as f32).round() as i32;

    for y in min_y..max_y {
        let row = y * wi * 4;
        for x in min_x..max_x {
            let a = buf[row + x * 4 + 3];
            if a < 48 {
                continue;
            }
            let sx = x as i32 + shift_x;
            let sy = y as i32 + shift_y;
            let shifted_a = if sx >= 0 && sx < wi as i32 && sy >= 0 && sy < hi as i32 {
                buf[(sy as usize * wi + sx as usize) * 4 + 3]
            } else {
                0
            };
            if shifted_a >= a.saturating_sub(16) {
                continue;
            }
            let ax_l = if x > 0 { buf[row + (x - 1) * 4 + 3] as f32 } else { 0.0 };
            let ax_r = if x + 1 < wi { buf[row + (x + 1) * 4 + 3] as f32 } else { 0.0 };
            let ay_u = if y > 0 { buf[((y - 1) * wi + x) * 4 + 3] as f32 } else { 0.0 };
            let ay_d = if y + 1 < hi { buf[((y + 1) * wi + x) * 4 + 3] as f32 } else { 0.0 };
            let gx = ax_l - ax_r;
            let gy = ay_u - ay_d;
            let glen = (gx * gx + gy * gy).sqrt();
            let dir_factor = if glen > 8.0 {
                ((gx * lx + gy * ly) / glen).clamp(0.0, 1.0)
            } else {
                0.75
            };
            let edge_mask = (f32::from(a - shifted_a) / 255.0).clamp(0.0, 1.0);
            let w_rim = (edge_mask * (0.35 + 0.65 * dir_factor) * intensity).clamp(0.0, 1.0);
            if w_rim <= 0.01 {
                continue;
            }
            let off = row + x * 4;
            buf[off] = (f32::from(buf[off]) * (1.0 - w_rim * 0.45) + cr * w_rim).clamp(0.0, 255.0) as u8;
            buf[off + 1] = (f32::from(buf[off + 1]) * (1.0 - w_rim * 0.45) + cg * w_rim).clamp(0.0, 255.0) as u8;
            buf[off + 2] = (f32::from(buf[off + 2]) * (1.0 - w_rim * 0.45) + cb * w_rim).clamp(0.0, 255.0) as u8;
        }
    }
}

/// 消除白底抠图角色半透明外轮廓上的浅色抗锯齿白边（Edge Defringe）。
pub fn apply_edge_defringe_in_place(buf: &mut [u8], strength: f32) {
    let s = strength.clamp(0.0, 1.0);
    if s <= 0.005 {
        return;
    }
    for px in buf.chunks_exact_mut(4) {
        let a = px[3];
        if a == 0 || a >= 242 {
            continue;
        }
        let af = f32::from(a) / 255.0;
        let r = f32::from(px[0]) / 255.0;
        let g = f32::from(px[1]) / 255.0;
        let b = f32::from(px[2]) / 255.0;
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        if luma > 0.52 {
            let edge_w = (1.0 - af).powf(0.75) * ((luma - 0.52) / 0.48).clamp(0.0, 1.0) * s;
            let keep = (1.0 - edge_w * 0.72).clamp(0.22, 1.0);
            px[0] = ((r * keep) * 255.0).clamp(0.0, 255.0) as u8;
            px[1] = ((g * keep) * 255.0).clamp(0.0, 255.0) as u8;
            px[2] = ((b * keep) * 255.0).clamp(0.0, 255.0) as u8;
            if a < 110 && luma > 0.78 {
                px[3] = (f32::from(a) * (1.0 - 0.55 * s)).clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// 在角色/物体脚底生成双层地面融合阴影：定向柔和长投影（带距脚渐弱半影）+ 贴地紧实接触遮蔽（Contact AO）。
pub fn apply_cast_shadow_in_place(buf: &mut [u8], w: u32, h: u32, cs: CastShadow) {
    if w < 2 || h < 2 || cs.opacity <= 0.005 || cs.color[3] == 0 {
        return;
    }
    let wi = w as usize;
    let hi = h as usize;
    let mut min_x = wi;
    let mut min_y = hi;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut found = false;
    for y in 0..hi {
        let row = y * wi * 4;
        for x in 0..wi {
            if buf[row + x * 4 + 3] > 16 {
                found = true;
                if x < min_x { min_x = x; }
                if x >= max_x { max_x = x + 1; }
                if y < min_y { min_y = y; }
                if y >= max_y { max_y = y + 1; }
            }
        }
    }
    if !found {
        return;
    }

    // 按投影紧包围盒（+ 模糊安全边距）局部裁剪分配与模糊，消除整画布 orig 克隆与全屏模糊/合成开销
    let base_y = (max_y as f32) + cs.offset_y;
    let scale_y = cs.scale_y.clamp(0.06, 0.9);
    let skew_x = cs.skew_x.clamp(-2.5, 2.5);
    let op = cs.opacity.clamp(0.0, 1.0) * (f32::from(cs.color[3]) / 255.0);
    let dy_max = (max_y - min_y) as f32;
    let blur_r = if cs.blur_px >= 0.75 { cs.blur_px.round() as usize } else { 0 };
    let blur_pad = (blur_r as i32) * 3 + 2;

    let sh_y0 = (base_y.min(base_y + dy_max * scale_y).floor() as i32 - blur_pad).clamp(0, hi as i32) as usize;
    let sh_y1 = (base_y.max(base_y + dy_max * scale_y).ceil() as i32 + 1 + blur_pad).clamp(0, hi as i32) as usize;
    let sh_x0 = ((min_x as f32 + (dy_max * skew_x).min(0.0)).floor() as i32 - blur_pad).clamp(0, wi as i32) as usize;
    let sh_x1 = ((max_x as f32 + (dy_max * skew_x).max(0.0)).ceil() as i32 + 1 + blur_pad).clamp(0, wi as i32) as usize;
    if sh_x0 >= sh_x1 || sh_y0 >= sh_y1 {
        return;
    }
    let sh_w = sh_x1 - sh_x0;
    let sh_h = sh_y1 - sh_y0;
    let mut sh_buf = vec![0u8; sh_w * sh_h * 4];

    let ao_band = (dy_max * 0.085).clamp(6.0, 26.0);
    let ao_op = (op * 1.55).clamp(0.0, 0.88);
    let ao_blur_r = if blur_r > 0 { (blur_r / 3).clamp(1, 3) } else { 0 };
    let ao_pad = (ao_blur_r as i32) * 2 + 1;
    let ao_y0 = ((base_y - 1.5).floor() as i32 - ao_pad).clamp(sh_y0 as i32, sh_y1 as i32) as usize;
    let ao_y1 = ((base_y + ao_band * (scale_y * 0.35) - 1.5).ceil() as i32 + 1 + ao_pad)
        .clamp(ao_y0 as i32, sh_y1 as i32) as usize;
    let ao_h = ao_y1 - ao_y0;
    let mut ao_buf = vec![0u8; sh_w * ao_h * 4];
    let ao_col = [
        (f32::from(cs.color[0]) * 0.65) as u8,
        (f32::from(cs.color[1]) * 0.65) as u8,
        (f32::from(cs.color[2]) * 0.65) as u8,
    ];

    for sy in min_y..max_y {
        let dy_from_feet = (max_y as f32) - (sy as f32);
        let ty = (base_y + dy_from_feet * scale_y).round() as i32;
        let sx_shift = dy_from_feet * skew_x;
        let dist_atten = (1.0 - 0.36 * (dy_from_feet / dy_max.max(1.0))).clamp(0.45, 1.0);
        let src_row = sy * wi * 4;
        let in_cast = ty >= sh_y0 as i32 && ty < sh_y1 as i32;
        let in_ao = ao_h > 0 && dy_from_feet <= ao_band;
        let dst_row = if in_cast { ((ty as usize) - sh_y0) * sh_w * 4 } else { 0 };
        let ao_ty = (base_y + dy_from_feet * (scale_y * 0.35) - 1.5).round() as i32;
        let ao_valid = in_ao && ao_ty >= ao_y0 as i32 && ao_ty < ao_y1 as i32;
        let ao_row = if ao_valid { ((ao_ty as usize) - ao_y0) * sh_w * 4 } else { 0 };

        for sx in min_x..max_x {
            let a = buf[src_row + sx * 4 + 3];
            if a == 0 {
                continue;
            }
            if in_cast {
                let tx = (sx as f32 + sx_shift).round() as i32;
                if tx >= sh_x0 as i32 && tx < sh_x1 as i32 {
                    let sa = (f32::from(a) * op * dist_atten).clamp(0.0, 255.0) as u8;
                    let doff = dst_row + ((tx as usize) - sh_x0) * 4;
                    if sa > sh_buf[doff + 3] {
                        sh_buf[doff] = cs.color[0];
                        sh_buf[doff + 1] = cs.color[1];
                        sh_buf[doff + 2] = cs.color[2];
                        sh_buf[doff + 3] = sa;
                    }
                }
            }
            if ao_valid {
                let ao_tx = (sx as f32 + sx_shift * 0.18).round() as i32;
                if ao_tx >= sh_x0 as i32 && ao_tx < sh_x1 as i32 {
                    let contact_w = (1.0 - dy_from_feet / ao_band).clamp(0.0, 1.0);
                    let ao_a = (f32::from(a) * ao_op * contact_w).clamp(0.0, 255.0) as u8;
                    let aoff = ao_row + ((ao_tx as usize) - sh_x0) * 4;
                    if ao_a > ao_buf[aoff + 3] {
                        ao_buf[aoff] = ao_col[0];
                        ao_buf[aoff + 1] = ao_col[1];
                        ao_buf[aoff + 2] = ao_col[2];
                        ao_buf[aoff + 3] = ao_a;
                    }
                }
            }
        }
    }

    if blur_r > 0 {
        box_blur_premul(&mut sh_buf, sh_w as u32, sh_h as u32, blur_r);
    }
    if ao_h > 0 {
        if ao_blur_r > 0 {
            box_blur_premul(&mut ao_buf, sh_w as u32, ao_h as u32, ao_blur_r);
        }
        let ao_y_off = ao_y0 - sh_y0;
        for ly in 0..ao_h {
            let ao_row = ly * sh_w * 4;
            let sh_row = (ao_y_off + ly) * sh_w * 4;
            for lx in 0..sh_w {
                let aoff = ao_row + lx * 4;
                let aa = ao_buf[aoff + 3];
                if aa == 0 {
                    continue;
                }
                let soff = sh_row + lx * 4;
                let a_f = f32::from(aa) / 255.0;
                let s_f = f32::from(sh_buf[soff + 3]) / 255.0;
                let out_a = a_f + s_f * (1.0 - a_f);
                if out_a > 1e-5 {
                    let inv = 1.0 / out_a;
                    let sw = s_f * (1.0 - a_f);
                    for c in 0..3 {
                        sh_buf[soff + c] = ((f32::from(ao_buf[aoff + c]) * a_f + f32::from(sh_buf[soff + c]) * sw) * inv).clamp(0.0, 255.0) as u8;
                    }
                    sh_buf[soff + 3] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }

    for ly in 0..sh_h {
        let dst_row = (sh_y0 + ly) * wi * 4;
        let sh_row = ly * sh_w * 4;
        for lx in 0..sh_w {
            let si = sh_row + lx * 4;
            let sa_u8 = sh_buf[si + 3];
            if sa_u8 == 0 {
                continue;
            }
            let di = dst_row + (sh_x0 + lx) * 4;
            let oa_u8 = buf[di + 3];
            if oa_u8 == 255 {
                continue;
            }
            let oa = f32::from(oa_u8) / 255.0;
            let sa = f32::from(sa_u8) / 255.0;
            let out_a = oa + sa * (1.0 - oa);
            if out_a <= 1e-5 {
                continue;
            }
            let inv = 1.0 / out_a;
            let s_w = sa * (1.0 - oa);
            for c in 0..3 {
                let oc = (f32::from(buf[di + c]) * oa + f32::from(sh_buf[si + c]) * s_w) * inv;
                buf[di + c] = oc.clamp(0.0, 255.0) as u8;
            }
            buf[di + 3] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
        }
    }
}


/// 实时色度/白纸抠像（支持边缘羽化、绿/蓝幕溢色抑制与可选四边连通洪泛去背）。
pub fn apply_chroma_key_in_place(buf: &mut [u8], w: u32, h: u32, ck: ChromaKey) {
    let total = (w as usize) * (h as usize);
    if total == 0 || buf.len() < total * 4 {
        return;
    }
    const INV_255: f32 = 1.0 / 255.0;
    let kr = ck.key_color[0] as f32 * INV_255;
    let kg = ck.key_color[1] as f32 * INV_255;
    let kb = ck.key_color[2] as f32 * INV_255;
    let tol = ck.tolerance.clamp(0.01, 1.0);
    let soft = ck.softness.clamp(0.0, 0.5);
    let max_d = tol + soft;
    let tol_sq = tol * tol;
    let max_d_sq = max_d * max_d;
    let despill = ck.despill.clamp(0.0, 1.0);
    const INV_3: f32 = 1.0 / 3.0;

    // 归一化 RGB 平方距离（避免全画布热循环中重复 sqrt）
    let color_dist_sq = |px: &[u8]| -> f32 {
        let dr = px[0] as f32 * INV_255 - kr;
        let dg = px[1] as f32 * INV_255 - kg;
        let db = px[2] as f32 * INV_255 - kb;
        (dr * dr + dg * dg + db * db) * INV_3
    };

    let mask: Option<Vec<bool>> = if ck.border_flood_only {
        let mut visited = vec![false; total];
        let mut queue = std::collections::VecDeque::new();
        let wi = w as usize;
        let hi = h as usize;
        let try_push = |x: usize, y: usize, vis: &mut [bool], q: &mut std::collections::VecDeque<(usize, usize)>| {
            let idx = y * wi + x;
            if !vis[idx] && color_dist_sq(&buf[idx * 4..idx * 4 + 4]) <= max_d_sq {
                vis[idx] = true;
                q.push_back((x, y));
            }
        };
        for x in 0..wi {
            try_push(x, 0, &mut visited, &mut queue);
            if hi > 1 {
                try_push(x, hi - 1, &mut visited, &mut queue);
            }
        }
        for y in 0..hi {
            try_push(0, y, &mut visited, &mut queue);
            if wi > 1 {
                try_push(wi - 1, y, &mut visited, &mut queue);
            }
        }
        while let Some((x, y)) = queue.pop_front() {
            if x > 0 { try_push(x - 1, y, &mut visited, &mut queue); }
            if x + 1 < wi { try_push(x + 1, y, &mut visited, &mut queue); }
            if y > 0 { try_push(x, y - 1, &mut visited, &mut queue); }
            if y + 1 < hi { try_push(x, y + 1, &mut visited, &mut queue); }
        }
        Some(visited)
    } else {
        None
    };

    // 泛用三主色溢色通道识别（红幕/绿幕/蓝幕）
    let despill_channel: Option<(usize, usize, usize)> =
        if ck.key_color[1] > ck.key_color[0].saturating_add(40)
            && ck.key_color[1] > ck.key_color[2].saturating_add(40)
        {
            Some((1, 0, 2))
        } else if ck.key_color[2] > ck.key_color[0].saturating_add(40)
            && ck.key_color[2] > ck.key_color[1].saturating_add(40)
        {
            Some((2, 0, 1))
        } else if ck.key_color[0] > ck.key_color[1].saturating_add(40)
            && ck.key_color[0] > ck.key_color[2].saturating_add(40)
        {
            Some((0, 1, 2))
        } else {
            None
        };

    for i in 0..total {
        if let Some(m) = &mask {
            if !m[i] {
                continue;
            }
        }
        let px = &mut buf[i * 4..i * 4 + 4];
        if px[3] == 0 {
            continue;
        }
        let d_sq = color_dist_sq(px);
        if d_sq <= tol_sq {
            px[3] = 0;
        } else if soft > 1e-5 && d_sq < max_d_sq {
            let d = d_sq.sqrt();
            let factor = ((d - tol) / soft).clamp(0.0, 1.0);
            px[3] = (px[3] as f32 * factor).round().clamp(0.0, 255.0) as u8;
            if despill > 1e-4 {
                if let Some((dom, other_a, other_b)) = despill_channel {
                    let avg_other = ((u16::from(px[other_a]) + u16::from(px[other_b])) / 2) as u8;
                    if px[dom] > avg_other {
                        let excess = (px[dom] - avg_other) as f32 * despill * (1.0 - factor);
                        px[dom] = (px[dom] as f32 - excess).clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    }
}


/// 场景感知逆光环境光包边（Light Wrap）：
/// 读取已渲染好的主画布背景 `bg_screen`，将高亮背景光沿前景 Alpha 轮廓向内柔和渗透，
/// 彻底消除强逆光/夕阳场景下的“硬抠图贴纸感”。
pub fn apply_scene_light_wrap_in_place(
    fg_screen: &mut [u8],
    bg_screen: &[u8],
    w: u32,
    h: u32,
    strength: f32,
    radius_px: f32,
) {
    let s = strength.clamp(0.0, 1.0);
    let wi = w as usize;
    let hi = h as usize;
    if s < 0.01 || wi < 4 || hi < 4 || fg_screen.len() < wi * hi * 4 || bg_screen.len() < wi * hi * 4 {
        return;
    }
    let rad = (radius_px.clamp(2.0, 18.0).round() as usize).max(2);

    // 1. 计算前景紧包围盒，避免对全画布做无效计算
    let mut min_x = wi;
    let mut min_y = hi;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut found = false;
    for y in 0..hi {
        let row = y * wi * 4;
        for x in 0..wi {
            if fg_screen[row + x * 4 + 3] > 8 {
                found = true;
                if x < min_x { min_x = x; }
                if x + 1 > max_x { max_x = x + 1; }
                if y < min_y { min_y = y; }
                if y + 1 > max_y { max_y = y + 1; }
            }
        }
    }
    if !found {
        return;
    }

    let bx0 = min_x.saturating_sub(rad);
    let by0 = min_y.saturating_sub(rad);
    let bx1 = (max_x + rad).min(wi);
    let by1 = (max_y + rad).min(hi);
    let bw = bx1 - bx0;
    let bh = by1 - by0;

    // 2. 在局部包围盒内提取反向 Alpha (1 - alpha) 并做可分离均值模糊，得到“距外部背景有多近”的柔和内边缘遮罩
    let mut inv_a = vec![0.0f32; bw * bh];
    for y in 0..bh {
        let sy = by0 + y;
        for x in 0..bw {
            let sx = bx0 + x;
            let a = fg_screen[(sy * wi + sx) * 4 + 3] as f32 / 255.0;
            inv_a[y * bw + x] = 1.0 - a;
        }
    }

    // 复用行主序缓存友好的 2-pass 可分离盒式模糊
    running_sum_blur_f32::<1>(&mut inv_a, bw, bh, rad, 2);

    // 3. 沿前景内边缘混合高亮背景色（Screen/Soft-Add，仅对中亮背景生效，暗背景不脏边）
    let sample_step = (rad / 2).max(2) as isize;
    for y in 0..bh {
        let sy = by0 + y;
        for x in 0..bw {
            let sx = bx0 + x;
            let idx = (sy * wi + sx) * 4;
            let fg_a = fg_screen[idx + 3] as f32 / 255.0;
            if fg_a < 0.05 {
                continue;
            }
            let edge = (inv_a[y * bw + x] * fg_a * 2.15).clamp(0.0, 1.0);
            if edge < 0.015 {
                continue;
            }
            // 采样周围背景平均亮度与色温
            let mut br = 0.0f32;
            let mut bg = 0.0f32;
            let mut bb = 0.0f32;
            let mut cnt = 0.0f32;
            for &(ox, oy) in &[
                (0, 0),
                (-sample_step, 0),
                (sample_step, 0),
                (0, -sample_step),
                (0, sample_step),
            ] {
                let nx = (sx as isize + ox).clamp(0, wi as isize - 1) as usize;
                let ny = (sy as isize + oy).clamp(0, hi as isize - 1) as usize;
                let bi = (ny * wi + nx) * 4;
                br += bg_screen[bi] as f32;
                bg += bg_screen[bi + 1] as f32;
                bb += bg_screen[bi + 2] as f32;
                cnt += 1.0;
            }
            br /= cnt;
            bg /= cnt;
            bb /= cnt;
            let bg_luma = (0.299 * br + 0.587 * bg + 0.114 * bb) / 255.0;
            // 仅中高亮度背景产生明显逆光渗透
            let luma_gate = ((bg_luma - 0.30) / 0.55).clamp(0.0, 1.0);
            let wrap_w = (edge * luma_gate * s * 0.85).clamp(0.0, 0.78);
            if wrap_w < 0.01 {
                continue;
            }
            // Screen-like blend toward warm/bright background light
            for (c, bc) in [(0usize, br), (1, bg), (2, bb)] {
                let fc = fg_screen[idx + c] as f32 / 255.0;
                let bcn = (bc / 255.0).clamp(0.0, 1.0);
                let screened = 1.0 - (1.0 - fc) * (1.0 - bcn * 0.92);
                let out_c = fc * (1.0 - wrap_w) + screened * wrap_w;
                fg_screen[idx + c] = (out_c * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_glyphs_use_fallback_fonts() {
        let latin = latin_fallback_font().unwrap();
        assert_ne!(latin.glyph_id('A').0, 0);
        let Ok(bytes) = std::fs::read("/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf") else {
            return;
        };
        let droid = Arc::new(FontVec::try_from_vec(bytes).unwrap());
        let glyphs = GlyphFonts { primary: &droid, scale: PxScale::from(32.0) };
        let (font, gid) = glyphs.glyph('A');
        assert_ne!(gid.0, 0);
        assert!(Arc::ptr_eq(font, latin));
        assert!(font.outline_glyph(gid.with_scale(glyphs.scale_for(font, glyphs.scale))).is_some());
        assert!(glyphs.advance((font, gid)) > 0.0);
        let (cjk_font, cjk_gid) = glyphs.glyph('中');
        assert!(Arc::ptr_eq(cjk_font, &droid));
        assert_eq!(cjk_gid, droid.glyph_id('中'));

        let mixed = GlyphFonts { primary: latin, scale: PxScale::from(32.0) };
        assert_ne!((mixed.glyph('中').1).0, 0);
    }


    #[test]
    fn text_rasterizer_renders_cjk_horizontal_and_vertical() {
        let mut buf_h = vec![0u8; 240 * 80 * 4];
        rasterize_text_rgba(
            &mut buf_h,
            240,
            80,
            &TextRenderParams {
                text: "小蝌蚪找妈妈",
                x: 120.0,
                y: 20.0,
                font_size: 28.0,
                font_family: Some("serif"),
                font_path: None,
                color: [20, 20, 20, 255],
                stroke_color: Some([255, 255, 255, 220]),
                stroke_width: 1.5,
                fill_gradient: None,
                gradient_angle_deg: 90.0,
                outer_stroke_color: None,
                outer_stroke_width: 0.0,
                skew_x_deg: 0.0,
                align: TextAlign::Center,
                vertical: false,
                letter_spacing: 2.0,
                line_height: 1.25,
                typewriter: false,
                typewriter_start_frame: 0,
                typewriter_chars_per_sec: 12.0,
                frame: 0.0,
                fps: 24,
                max_width: None,
                stagger_mode: TextStaggerMode::None,
                stagger_start_frame: 0,
                stagger_delay_frames: 1.5,
                path_points: None,
            },
        );
        let painted_h = buf_h.chunks_exact(4).filter(|p| p[3] > 20).count();
        assert!(
            painted_h > 300,
            "horizontal CJK text should paint pixels: {painted_h}"
        );

        let mut buf_v = vec![0u8; 100 * 240 * 4];
        rasterize_text_rgba(
            &mut buf_v,
            100,
            240,
            &TextRenderParams {
                text: "水墨长卷",
                x: 60.0,
                y: 16.0,
                font_size: 26.0,
                font_family: Some("serif"),
                font_path: None,
                color: [18, 18, 22, 255],
                stroke_color: None,
                stroke_width: 0.0,
                fill_gradient: None,
                gradient_angle_deg: 90.0,
                outer_stroke_color: None,
                outer_stroke_width: 0.0,
                skew_x_deg: 0.0,
                align: TextAlign::Left,
                vertical: true,
                letter_spacing: 4.0,
                line_height: 1.3,
                typewriter: true,
                typewriter_start_frame: 0,
                typewriter_chars_per_sec: 12.0,
                frame: 12.0,
                fps: 24,
                max_width: None,
                stagger_mode: TextStaggerMode::None,
                stagger_start_frame: 0,
                stagger_delay_frames: 1.5,
                path_points: None,
            },
        );
        let painted_v = buf_v.chunks_exact(4).filter(|p| p[3] > 20).count();
        assert!(
            painted_v > 200,
            "vertical CJK text should paint pixels: {painted_v}"
        );
    }

    #[test]
    fn chroma_key_border_flood_preserves_inner_white_pixels() {
        let mut buf = vec![255u8; 16 * 16 * 4];
        // Draw dark outline box (4..12) enclosing an interior white square (6..10)
        for y in 4..12 {
            for x in 4..12 {
                if x == 4 || x == 11 || y == 4 || y == 11 {
                    let idx = (y * 16 + x) * 4;
                    buf[idx] = 20;
                    buf[idx + 1] = 20;
                    buf[idx + 2] = 20;
                    buf[idx + 3] = 255;
                }
            }
        }
        apply_chroma_key_in_place(
            &mut buf,
            16,
            16,
            ChromaKey {
                key_color: [255, 255, 255],
                tolerance: 0.12,
                softness: 0.04,
                despill: 0.0,
                border_flood_only: true,
            },
        );
        // Outer corner must be transparent
        assert_eq!(buf[3], 0);
        // Inner white center (8, 8) must remain opaque!
        assert_eq!(buf[(8 * 16 + 8) * 4 + 3], 255);
    }

    #[test]
    fn particles_and_layer_effects_render_cleanly() {
        let mut buf = vec![0u8; 160 * 90 * 4];
        rasterize_particles_rgba(
            &mut buf,
            160,
            90,
            &ParticleRenderParams {
                kind: ParticleKind::WaterRipple,
                seed: 42,
                count: 10,
                color: [60, 72, 82, 160],
                secondary_color: None,
                min_size: 8.0,
                max_size: 20.0,
                speed_px_per_sec: 10.0,
                drift_x: 0.0,
                drift_y: 0.0,
                gravity_y: 0.0,
                turbulence_amp: 0.0,
                turbulence_freq: 0.0,
                region: None,
                frame: 10.0,
                fps: 24,
            },
        );
        let before = buf.chunks_exact(4).filter(|p| p[3] > 10).count();
        assert!(before > 50);

        apply_layer_effects_in_place(
            &mut buf,
            160,
            90,
            &LayerEffects {
                drop_shadow: Some(DropShadow {
                    dx: 4.0,
                    dy: 4.0,
                    blur_px: 3.0,
                    color: [0, 0, 0, 120],
                }),
                glow: Some(OuterGlow {
                    radius_px: 3.0,
                    color: [255, 220, 120, 140],
                    intensity: 0.8,
                }),
                blur_px: 0.0,
                light_sweep: None,
                reflection: None,
                boil_px: 0.0,
                boil_fps: 8.0,
                ..Default::default()
            },
        );
        let after = buf.chunks_exact(4).filter(|p| p[3] > 10).count();
        assert!(after >= before);
    }

    #[test]
    fn test_grounding_contact_ao_and_edge_defringe() {
        let mut edge = vec![248u8, 248, 248, 90, 40, 30, 20, 255];
        apply_edge_defringe_in_place(&mut edge, 0.85);
        assert!(edge[0] < 160, "white fringe should be darkened, got {}", edge[0]);
        assert!(edge[3] < 80, "thin white halo alpha should tighten, got {}", edge[3]);
        assert_eq!(&edge[4..8], &[40, 30, 20, 255], "opaque core must stay intact");

        let (w, h) = (64u32, 64u32);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        for y in 16..36 {
            for x in 24..40 {
                let off = ((y * w + x) * 4) as usize;
                buf[off] = 180;
                buf[off + 1] = 150;
                buf[off + 2] = 120;
                buf[off + 3] = 255;
            }
        }
        let fx = LayerEffects {
            cast_shadow: Some(CastShadow {
                skew_x: 0.4,
                scale_y: 0.25,
                offset_y: 0.0,
                opacity: 0.38,
                blur_px: 3.0,
                color: [42, 24, 10, 255],
            }),
            reflection: Some(Reflection {
                gap_px: 0.0,
                height_ratio: 0.25,
                opacity: 0.15,
                blur_px: 2.0,
            }),
            ..Default::default()
        };
        apply_layer_effects_in_place(&mut buf, w, h, &fx);
        let foot_off = ((36 * w + 32) * 4) as usize;
        assert!(buf[foot_off + 3] > 60, "expected strong contact shadow/AO at feet, got alpha={}", buf[foot_off + 3]);
        let core_off = ((26 * w + 32) * 4) as usize;
        assert_eq!(buf[core_off + 3], 255);
    }

    #[test]
    fn layer_effects_pixelate_and_rgb_split_modify_pixels() {
        let mut buf = vec![0u8; 32 * 32 * 4];
        for y in 8..24 {
            for x in 8..24 {
                let o = (y * 32 + x) * 4;
                buf[o..o + 4].copy_from_slice(&[240, 200, 180, 255]);
            }
        }
        let mut split_buf = buf.clone();
        apply_rgb_split_in_place(&mut split_buf, 32, 32, 4.0, 0.0);
        let o_right = (16 * 32 + 25) * 4;
        assert!(split_buf[o_right] > 200 && split_buf[o_right + 2] == 0);
        let o_left = (16 * 32 + 6) * 4;
        assert!(split_buf[o_left + 2] > 150 && split_buf[o_left] == 0);

        let mut pix_buf = vec![0u8; 16 * 16 * 4];
        for y in 0..16 {
            for x in 0..16 {
                let o = (y * 16 + x) * 4;
                let v = if (x + y) % 2 == 0 { 200 } else { 40 };
                pix_buf[o..o + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        apply_pixelate_in_place(&mut pix_buf, 16, 16, 4.0);
        assert_eq!(pix_buf[0..4], pix_buf[4..8]);
        assert_eq!(pix_buf[0..4], pix_buf[(3 * 16 + 3) * 4..(3 * 16 + 3) * 4 + 4]);
    }

    #[test]
    fn running_sum_blur_matches_naive_reference_and_neutral_defringe() {
        // 1. 验证行主序 running_sum_blur_f32 与朴素 2D 分离盒式模糊逐像素一致
        let (w, h, r) = (13usize, 11usize, 3usize);
        let mut fast = vec![0.0f32; w * h * 2];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 2;
                fast[i] = ((x * 7 + y * 13) % 29) as f32 / 29.0;
                fast[i + 1] = ((x * 11 + y * 5) % 19) as f32 / 19.0;
            }
        }
        let mut naive = fast.clone();
        running_sum_blur_f32::<2>(&mut fast, w, h, r, 2);

        let win = (2 * r + 1) as f32;
        for _ in 0..2 {
            let mut tmp = vec![0.0f32; w * h * 2];
            for y in 0..h {
                for x in 0..w {
                    for c in 0..2 {
                        let mut s = 0.0f32;
                        for dx in -(r as isize)..=(r as isize) {
                            let sx = (x as isize + dx).clamp(0, w as isize - 1) as usize;
                            s += naive[(y * w + sx) * 2 + c];
                        }
                        tmp[(y * w + x) * 2 + c] = s / win;
                    }
                }
            }
            for y in 0..h {
                for x in 0..w {
                    for c in 0..2 {
                        let mut s = 0.0f32;
                        for dy in -(r as isize)..=(r as isize) {
                            let sy = (y as isize + dy).clamp(0, h as isize - 1) as usize;
                            s += tmp[(sy * w + x) * 2 + c];
                        }
                        naive[(y * w + x) * 2 + c] = s / win;
                    }
                }
            }
        }
        for (a, b) in fast.iter().zip(naive.iter()) {
            assert!((a - b).abs() < 1e-4, "blur mismatch: fast={a} vs naive={b}");
        }

        // 2. 验证中性去白边对中性灰白像素不引入暖黄/冷蓝色偏
        let mut neutral_edge = vec![240u8, 240, 240, 100];
        apply_edge_defringe_in_place(&mut neutral_edge, 0.8);
        assert_eq!(neutral_edge[0], neutral_edge[1]);
        assert_eq!(neutral_edge[1], neutral_edge[2]);

        // 3. 验证红幕边缘溢色抑制生效
        let mut red_edge = vec![230u8, 90, 90, 255];
        apply_chroma_key_in_place(
            &mut red_edge,
            1,
            1,
            ChromaKey {
                key_color: [255, 0, 0],
                tolerance: 0.20,
                softness: 0.45,
                despill: 0.8,
                border_flood_only: false,
            },
        );
        assert!(red_edge[0] < 230 && red_edge[3] > 0 && red_edge[3] < 255);
    }
}
