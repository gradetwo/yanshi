//! 真字体中英文动态排版（支持横排/传统竖排题跋/逐字打字机/描边）、
//! 确定性程序化粒子系统（水波/墨雾/花瓣/星芒/光斑/气泡）与图层视觉特效（投影/外发光/模糊）。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use serde::{Deserialize, Serialize};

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
    /// 柔和散景光斑（适合高级产品展示背景）。
    Bokeh,
    /// 上浮水下气泡（适合水下/卡通场景）。
    Bubble,
    /// 日漫/蜘蛛侠平行宇宙放射状动感速度线。
    SpeedLines,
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

/// 轨道级视觉特效组合（在仿射变换之前作用于图层缓冲）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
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
}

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
    let src = buf.to_vec();
    let phase_x = (hash_u64(step.wrapping_mul(0x9E37_79B9) ^ 0x1234_5678) & 0xFFFF) as f32 * 0.001;
    let phase_y = (hash_u64(step.wrapping_mul(0xBF58_476D) ^ 0x8765_4321) & 0xFFFF) as f32 * 0.001;

    for y in 0..hi {
        let fy = y as f32;
        let row = y * wi * 4;
        for x in 0..wi {
            let off = row + x * 4;
            if src[off + 3] == 0
                && src[(y * wi + (x + 2).min(wi - 1)) * 4 + 3] == 0
                && src[(y * wi + x.saturating_sub(2)) * 4 + 3] == 0
            {
                continue;
            }
            let fx = x as f32;
            let dx = ((fx * 0.09 + phase_x).sin() * (fy * 0.11 + phase_y).cos()) * amp;
            let dy = ((fx * 0.12 - phase_y).cos() * (fy * 0.08 + phase_x).sin()) * amp;
            let sx = (fx + dx).clamp(0.0, (wi - 1) as f32);
            let sy = (fy + dy).clamp(0.0, (hi - 1) as f32);
            let x0 = sx.floor() as usize;
            let y0 = sy.floor() as usize;
            let x1 = (x0 + 1).min(wi - 1);
            let y1 = (y0 + 1).min(hi - 1);
            let wx = sx - x0 as f32;
            let wy = sy - y0 as f32;
            let i00 = (y0 * wi + x0) * 4;
            let i10 = (y0 * wi + x1) * 4;
            let i01 = (y1 * wi + x0) * 4;
            let i11 = (y1 * wi + x1) * 4;
            let w00 = (1.0 - wx) * (1.0 - wy);
            let w10 = wx * (1.0 - wy);
            let w01 = (1.0 - wx) * wy;
            let w11 = wx * wy;
            let a = src[i00 + 3] as f32 * w00
                + src[i10 + 3] as f32 * w10
                + src[i01 + 3] as f32 * w01
                + src[i11 + 3] as f32 * w11;
            if a <= 0.5 {
                buf[off..off + 4].fill(0);
            } else {
                let inv_a = 1.0 / a;
                for c in 0..3 {
                    let pm = src[i00 + c] as f32 * src[i00 + 3] as f32 * w00
                        + src[i10 + c] as f32 * src[i10 + 3] as f32 * w10
                        + src[i01 + c] as f32 * src[i01 + 3] as f32 * w01
                        + src[i11 + c] as f32 * src[i11 + 3] as f32 * w11;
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
    let col_a = sweep.color[3] as f32 / 255.0;
    let sr = sweep.color[0] as f32;
    let sg = sweep.color[1] as f32;
    let sb = sweep.color[2] as f32;

    for y in min_y..max_y {
        let row = (y * w) as usize * 4;
        let fy = y as f32 + 0.5;
        for x in min_x..max_x {
            let off = row + (x as usize) * 4;
            let a = buf[off + 3];
            if a < 4 {
                continue;
            }
            let fx = x as f32 + 0.5;
            let dist = ((fx * nx + fy * ny) - band_center).abs();
            if dist >= half_w {
                continue;
            }
            let u = dist / half_w;
            // 余弦平滑核心 + 尖锐高光脊
            // 仅照亮不透明主体核心，避免扫光溢出到图层外围柔和投影/外发光的半透明区
            let alpha_core = ((a as f32 / 255.0 - 0.58) / 0.42).clamp(0.0, 1.0);
            if alpha_core <= 0.002 {
                continue;
            }
            let smooth = 0.5 * (1.0 + (std::f32::consts::PI * u).cos());
            let spec = (smooth * smooth * 0.68 + smooth.powi(6) * 0.32)
                * intensity
                * col_a
                * alpha_core;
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

fn resolve_font_bytes(
    font_family: Option<&str>,
    font_path: Option<&str>,
) -> Option<(Vec<u8>, u32)> {
    // 1. 显式字体路径优先
    if let Some(p) = font_path {
        if let Ok(bytes) = std::fs::read(p) {
            return Some((bytes, 0));
        }
    }

    let fam = font_family.unwrap_or("sans").to_ascii_lowercase();
    let want_serif =
        fam.contains("serif") || fam.contains("song") || fam.contains("kai") || fam.contains("ink");
    let want_mono = fam.contains("mono") || fam.contains("code");

    // 2. 常见中文字体与系统字体快速路径（优先 Noto Serif/Sans CJK，确保中文零豆腐块）
    let mut candidates: Vec<&str> = Vec::new();
    if want_serif {
        candidates.extend([
            "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc",
            "/usr/share/fonts/opentype/noto/NotoSerifCJK-Bold.ttc",
            "/usr/share/fonts/noto-cjk/NotoSerifCJK-Regular.ttc",
            "/System/Library/Fonts/STHeiti Medium.ttc",
            "/System/Library/Fonts/Songti.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
        ]);
    } else if want_mono {
        candidates.extend([
            "assets/fonts/JetBrainsMono.ttf",
            "../../assets/fonts/JetBrainsMono.ttf",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        ]);
    } else {
        candidates.extend([
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc",
            "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc",
            "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
            "assets/fonts/Inter.ttf",
            "../../assets/fonts/Inter.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ]);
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
                let gid = font.glyph_id(ch);
                let adv = scaled.h_advance(gid);
                let gx = cx - adv * 0.5;
                let glyph = gid.with_scale_and_position(scale, ab_glyph::point(gx, cy));
                if let Some(outlined) = font.outline_glyph(glyph) {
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
                    let gid = font.glyph_id(ch);
                    let kern = prev_gid.map(|pg| scaled.kern(pg, gid)).unwrap_or(0.0);
                    let adv = scaled.h_advance(gid) + params.letter_spacing;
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
                let gid = font.glyph_id(ch);
                if let Some(pg) = prev_gid {
                    line_w += scaled.kern(pg, gid);
                }
                line_w += scaled.h_advance(gid) + params.letter_spacing;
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
                let gid = font.glyph_id(ch);
                if let Some(pg) = prev_gid {
                    let k = scaled.kern(pg, gid);
                    pen_x += k;
                    path_dist += k;
                }
                let adv = scaled.h_advance(gid) + params.letter_spacing;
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
                            TextStaggerMode::None => (0.0, 0.0, 1.0, 1.0),
                        }
                    } else {
                        (0.0, 0.0, 1.0, 1.0)
                    };
                let g_scale = PxScale::from((params.font_size * char_scale).clamp(6.0, 512.0));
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
                    let glyph = gid.with_scale_and_position(g_scale, ab_glyph::point(0.0, 0.0));
                    if let Some(outlined) = font.outline_glyph(glyph) {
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
                    let glyph = gid.with_scale_and_position(
                        g_scale,
                        ab_glyph::point(pen_x + dx_off, baseline_y + dy_off),
                    );
                    if let Some(outlined) = font.outline_glyph(glyph) {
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

    // 若配置描边，先绘制圆盘膨胀后的外描边，再叠加正文填充
    if let Some(sc) = params.stroke_color {
        if sc[3] > 0 && params.stroke_width >= 0.5 {
            let r = params.stroke_width.ceil().clamp(1.0, 12.0) as i32;
            let r2 = (params.stroke_width + 0.5) * (params.stroke_width + 0.5);
            let mut dilated = vec![0.0f32; mask.len()];
            for y in 0..h as i32 {
                for x in 0..w as i32 {
                    let mut m = 0.0f32;
                    for dy in -r..=r {
                        let yy = y + dy;
                        if yy < 0 || yy >= h as i32 {
                            continue;
                        }
                        for dx in -r..=r {
                            if (dx * dx + dy * dy) as f32 > r2 {
                                continue;
                            }
                            let xx = x + dx;
                            if xx < 0 || xx >= w as i32 {
                                continue;
                            }
                            let v = mask[(yy as u32 * w + xx as u32) as usize];
                            if v > m {
                                m = v;
                            }
                        }
                    }
                    dilated[(y as u32 * w + x as u32) as usize] = m;
                }
            }
            for (idx, &cov) in dilated.iter().enumerate() {
                if cov > 0.002 {
                    blend_pixel_over(buf, idx * 4, sc, cov);
                }
            }
        }
    }

    for (idx, &cov) in mask.iter().enumerate() {
        if cov > 0.002 {
            blend_pixel_over(buf, idx * 4, params.color, cov);
        }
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
                    + ((r0 * rw + (p.drift_x + (r3 - 0.5) * p.speed_px_per_sec) * t_sec)
                        .rem_euclid(rw));
                let py = ry
                    + ((r1 * rh + (p.drift_y + (r4 - 0.5) * p.speed_px_per_sec * 0.5) * t_sec)
                        .rem_euclid(rh));
                draw_soft_disc(buf, w, h, px, py, size * 1.4, col, fade * 0.45, true);
            }
            ParticleKind::Petal => {
                let px = rx
                    + ((r0 * rw
                        + (p.drift_x + p.speed_px_per_sec * 0.7) * t_sec
                        + libm::sinf(t_sec * 2.2 + r1 * std::f32::consts::TAU) * 14.0)
                        .rem_euclid(rw));
                let py = ry
                    + ((r1 * rh + (p.drift_y + p.speed_px_per_sec * 0.55) * t_sec).rem_euclid(rh));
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
        }
    }
}

/// 对图层缓冲原地应用 `LayerEffects`（模糊、投影、外发光）。
pub fn apply_layer_effects_in_place(buf: &mut [u8], w: u32, h: u32, fx: &LayerEffects) {
    if !fx.has_static_effects() || w == 0 || h == 0 {
        return;
    }

    // 1. 独立高斯近似模糊
    if fx.blur_px >= 0.75 {
        box_blur_premul(buf, w, h, fx.blur_px.round() as usize);
    }

    // 2. 投影、外发光与镜面倒影（均垫在原图层下方）
    if fx.drop_shadow.is_none() && fx.glow.is_none() && fx.reflection.is_none() {
        return;
    }

    let orig = buf.to_vec();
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
                let mut rbuf = vec![0u8; orig.len()];
                for dy in 0..refl_h {
                    let dst_y = max_y + gap + 1 + dy;
                    if dst_y >= hi {
                        break;
                    }
                    let src_y = max_y.saturating_sub(dy);
                    let t = 1.0 - (dy as f32 / refl_h as f32);
                    let fade = opacity * t * t;
                    let srow = src_y * wi * 4;
                    let drow = dst_y * wi * 4;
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
                if refl.blur_px >= 0.5 {
                    box_blur_premul(&mut rbuf, w, h, refl.blur_px.round() as usize);
                }
                for i in 0..len {
                    let off = i * 4;
                    let sa = rbuf[off + 3];
                    if sa > 0 {
                        blend_pixel_over(&mut base, off, [rbuf[off], rbuf[off + 1], rbuf[off + 2], sa], 1.0);
                    }
                }
            }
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

    for _ in 0..passes {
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
        for x in 0..w {
            let mut acc = [0.0f32; C];
            let first = x * C;
            for c in 0..C {
                acc[c] = tmp[first + c] * (r + 1) as f32;
            }
            for y in 1..=r {
                let o = (y.min(h - 1) * w + x) * C;
                for c in 0..C {
                    acc[c] += tmp[o + c];
                }
            }
            for y in 0..h {
                let dst_o = (y * w + x) * C;
                for c in 0..C {
                    data[dst_o + c] = acc[c] * inv_win;
                }
                let add_y = (y + r + 1).min(h - 1);
                let sub_y = y.saturating_sub(r);
                let add_o = (add_y * w + x) * C;
                let sub_o = (sub_y * w + x) * C;
                for c in 0..C {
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
    let r = radius.clamp(1, 32);
    let wu = w as usize;
    let hu = h as usize;
    let mut premul = vec![0.0f32; wu * hu * 4];
    for i in 0..wu * hu {
        let o = i * 4;
        let a = buf[o + 3] as f32 / 255.0;
        premul[o] = buf[o] as f32 * a;
        premul[o + 1] = buf[o + 1] as f32 * a;
        premul[o + 2] = buf[o + 2] as f32 * a;
        premul[o + 3] = buf[o + 3] as f32;
    }
    running_sum_blur_f32::<4>(&mut premul, wu, hu, r, 2);
    for i in 0..wu * hu {
        let o = i * 4;
        let a_u8 = premul[o + 3].round().clamp(0.0, 255.0);
        let a = a_u8 / 255.0;
        if a > 1e-4 {
            buf[o] = (premul[o] / a).round().clamp(0.0, 255.0) as u8;
            buf[o + 1] = (premul[o + 1] / a).round().clamp(0.0, 255.0) as u8;
            buf[o + 2] = (premul[o + 2] / a).round().clamp(0.0, 255.0) as u8;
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
