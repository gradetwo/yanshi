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
}

impl LayerEffects {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.drop_shadow.is_none()
            && self.glow.is_none()
            && self.blur_px < 0.5
            && self.light_sweep.is_none()
    }

    #[must_use]
    pub fn has_static_effects(&self) -> bool {
        self.drop_shadow.is_some() || self.glow.is_some() || self.blur_px >= 0.5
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
        // 标准横排（支持 Left / Center / Right 对齐与多行）
        let lines: Vec<&str> = params.text.split('\n').collect();
        for (line_idx, line) in lines.iter().enumerate() {
            // 先按整行宽度算对齐基准（打字机模式下保持稳固不抖动）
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

            for ch in line.chars() {
                if emitted >= visible_chars {
                    break;
                }
                emitted += 1;
                let gid = font.glyph_id(ch);
                if let Some(pg) = prev_gid {
                    pen_x += scaled.kern(pg, gid);
                }
                let glyph = gid.with_scale_and_position(scale, ab_glyph::point(pen_x, baseline_y));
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
                pen_x += scaled.h_advance(gid) + params.letter_spacing;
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
        }
    }
}

/// 对图层缓冲原地应用 `LayerEffects`（模糊、投影、外发光）。
pub fn apply_layer_effects_in_place(buf: &mut [u8], w: u32, h: u32, fx: &LayerEffects) {
    if fx.is_empty() {
        return;
    }

    // 1. 独立高斯近似模糊
    if fx.blur_px >= 0.75 {
        box_blur_premul(buf, w, h, fx.blur_px.round() as usize);
    }

    // 2. 投影与外发光（基于当前图层 Alpha 通道生成并垫在原图层下方）
    if fx.drop_shadow.is_none() && fx.glow.is_none() {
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

    // 将原始图层盖在投影/发光之上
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

fn blur_alpha_channel(alpha: &mut [f32], w: u32, h: u32, radius: usize) {
    let r = radius.clamp(1, 24);
    let wu = w as usize;
    let hu = h as usize;
    let mut tmp = vec![0.0f32; wu * hu];
    for _pass in 0..2 {
        for y in 0..hu {
            let row = y * wu;
            for x in 0..wu {
                let x0 = x.saturating_sub(r);
                let x1 = (x + r).min(wu - 1);
                let mut s = 0.0f32;
                for xx in x0..=x1 {
                    s += alpha[row + xx];
                }
                tmp[row + x] = s / (x1 - x0 + 1) as f32;
            }
        }
        for y in 0..hu {
            let y0 = y.saturating_sub(r);
            let y1 = (y + r).min(hu - 1);
            let cnt = (y1 - y0 + 1) as f32;
            for x in 0..wu {
                let mut s = 0.0f32;
                for yy in y0..=y1 {
                    s += tmp[yy * wu + x];
                }
                alpha[y * wu + x] = s / cnt;
            }
        }
    }
}

fn box_blur_premul(buf: &mut [u8], w: u32, h: u32, radius: usize) {
    let r = radius.clamp(1, 20);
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
    let mut tmp = vec![0.0f32; premul.len()];
    for y in 0..hu {
        for x in 0..wu {
            let x0 = x.saturating_sub(r);
            let x1 = (x + r).min(wu - 1);
            let inv = 1.0 / (x1 - x0 + 1) as f32;
            let mut acc = [0.0f32; 4];
            for xx in x0..=x1 {
                let o = (y * wu + xx) * 4;
                for c in 0..4 {
                    acc[c] += premul[o + c];
                }
            }
            let o = (y * wu + x) * 4;
            for c in 0..4 {
                tmp[o + c] = acc[c] * inv;
            }
        }
    }
    for y in 0..hu {
        let y0 = y.saturating_sub(r);
        let y1 = (y + r).min(hu - 1);
        let inv = 1.0 / (y1 - y0 + 1) as f32;
        for x in 0..wu {
            let mut acc = [0.0f32; 4];
            for yy in y0..=y1 {
                let o = (yy * wu + x) * 4;
                for c in 0..4 {
                    acc[c] += tmp[o + c];
                }
            }
            let o = (y * wu + x) * 4;
            let a_u8 = (acc[3] * inv).round().clamp(0.0, 255.0);
            let a = a_u8 / 255.0;
            if a > 1e-4 {
                buf[o] = ((acc[0] * inv) / a).round().clamp(0.0, 255.0) as u8;
                buf[o + 1] = ((acc[1] * inv) / a).round().clamp(0.0, 255.0) as u8;
                buf[o + 2] = ((acc[2] * inv) / a).round().clamp(0.0, 255.0) as u8;
                buf[o + 3] = a_u8 as u8;
            } else {
                buf[o..o + 4].fill(0);
            }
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
            },
        );
        let after = buf.chunks_exact(4).filter(|p| p[3] > 10).count();
        assert!(after >= before);
    }
}
