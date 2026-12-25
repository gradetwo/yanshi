//! 时间轴、曝光表（Exposure Sheet）、图层轨道与洋葱皮配置。

use serde::{Deserialize, Serialize};

use crate::camera::Camera2D;
use crate::keyframe::{AnimTrack, Transform2D};
use crate::rig::Rig2D;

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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TrackKind {
    /// 元素组容器（本身不绘制像素，其平移/旋转/缩放/不透明度会递归继承给所有子元素与子组）。
    Group,
    /// 位图贴图图层（可直接承接偃师画布/图层渲染结果，支持任意平移、旋转、缩放与元素组继承）。
    BitmapRgba {
        width: u32,
        height: u32,
        /// 原始 RGBA8 像素数据的标准 Base64 编码（长度 = width * height * 4）。
        rgba_b64: String,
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

/// 动画轨道定义。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub name: String,
    /// 父元素组 ID（`Some(group_id)` 时自动继承父组及其祖先的平移/旋转/缩放与不透明度）。
    #[serde(default)]
    pub parent_id: Option<String>,
    /// 图层排序（数值越大越靠前）。
    pub z_index: i32,
    /// 深度值（供景深模糊计算：负=远景，0=中景主平面，正=近景）。
    #[serde(default)]
    pub depth: f32,
    /// 多平面视差系数（0=锁屏，0.3=远景，1.0=主平面，1.4=前景）。
    #[serde(default = "default_parallax")]
    pub parallax_factor: f32,
    #[serde(default)]
    pub blend_mode: BlendMode,
    #[serde(default)]
    pub exposure: ExposureMode,
    /// 轨道整体 2D 变换与不透明度关键帧。
    pub transform: AnimTrack<Transform2D>,
    #[serde(default = "default_true")]
    pub visible: bool,
    pub content: TrackKind,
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
}

fn default_paper_grain() -> f32 {
    0.18
}

impl AnimationProject {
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

    /// 向指定 `InkPhysics` 轨道追加一条水墨笔触片段。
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
}
