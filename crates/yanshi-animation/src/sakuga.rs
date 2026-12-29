//! Sakuga 作画技法与律表（Timesheet）引擎（源自 Sakugabooru 高频作画体系）。
//!
//! 覆盖三大核心能力：
//! 1. **律表节奏分析器（`analyze_timing_from_frames` / `analyze_timing_from_video`）**：
//!    对任意参考视频或 RGBA 帧序列计算逐帧运动能量，自动识别日式作画的**定格（Hold）/ 一拍三（On-Threes）/ 一拍二（On-Twos）/ 一拍一（On-Ones）**分布与峰值冲击帧，并可导出为可直接驱动 `AnimTrack<f32>` 的律表曲线。
//! 2. **冲击帧（`ImpactFrameParams` / `rasterize_impact_frame`）**：
//!    在打击/爆发/重音瞬间生成 1–3 帧高反差黑白剪影、反色闪白或放射线冲击帧（对应 Sakugabooru `impact_frames`）。
//! 3. **赛璐璐二阶硬边特效（`CelFxParams` / `rasterize_cel_fx`）** 与 **速度残影拉扯（`SmearConfig` / `apply_smear_frame`）**：
//!    - 硬边描边二阶色块烟雾（`CelSmoke`）、锐角分支闪电（`CelLightning`）、针状方向火花（`CelSparks`）、中村丰风格方块碎石（`YutaponCubes`）；
//!    - 沿运动切线自动生成多重虚影与拉伸笔触的 `SmearFrame`（对应 Sakugabooru `smears`）。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::keyframe::{AnimTrack, Easing};
use crate::media::{extract_video_frames_cached, load_image_rgba};

// ============================================================================
// 1. Sakuga 律表节奏分析器（Timing & Exposure Sheet Extractor）
// ============================================================================

/// 单帧在日式律表（Timesheet）中的拍数分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExposureCadence {
    /// 画面静止/定格（连续 >= 4 帧无变化）
    Hold,
    /// 一拍三（每 3 帧换 1 张原画，常用于缓慢演技/对话）
    OnThrees,
    /// 一拍二（每 2 帧换 1 张原画，TV 动画主力拍数）
    OnTwos,
    /// 一拍一（每帧变化，常用于高速打斗/镜头运动/特效爆发）
    OnOnes,
}

/// 单段连续同图（Cel Hold）记录。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CelSpan {
    pub start_frame: u32,
    pub hold_frames: u32,
    pub cadence: ExposureCadence,
    /// 该新画格切入时的运动能量（`0.0..1.0` 归一化像素变化率）。
    pub motion_energy: f32,
}

/// 从真实作画片段自动提取的律表节奏表。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SakugaTimingSheet {
    pub source_label: String,
    pub fps: f32,
    pub total_frames: u32,
    /// 逐帧运动能量（`0.0..1.0`）。
    pub frame_energies: Vec<f32>,
    /// 切分出的画格停留区段（律表）。
    pub spans: Vec<CelSpan>,
    /// 自动识别出的高能冲击/峰值帧索引。
    pub impact_frames: Vec<u32>,
    /// 各类拍数占比统计（`on_ones_ratio`, `on_twos_ratio`, `on_threes_ratio`, `hold_ratio`）。
    pub on_ones_ratio: f32,
    pub on_twos_ratio: f32,
    pub on_threes_ratio: f32,
    pub hold_ratio: f32,
}

impl SakugaTimingSheet {
    /// 将真实律表的“画格换帧点与运动累积进度”转为可直接驱动任意轨道/参数的 `AnimTrack<f32>`（0.0 → 1.0）。
    ///
    /// 保留真实的停顿（Hold）与突发加速（On-Ones），彻底告别死板的匀速插值。
    pub fn to_stepped_progress_track(&self) -> AnimTrack<f32> {
        let mut track = AnimTrack::constant(0.0);
        if self.spans.is_empty() {
            return track;
        }
        let total_energy: f32 = self
            .spans
            .iter()
            .map(|s| s.motion_energy.max(0.02))
            .sum::<f32>()
            .max(1e-5);
        let mut acc = 0.0f32;
        for (idx, span) in self.spans.iter().enumerate() {
            let val = if idx == 0 {
                0.0
            } else {
                acc += span.motion_energy.max(0.02);
                (acc / total_energy).clamp(0.0, 1.0)
            };
            // 用 Step 缓动精确复现日式“一拍二/一拍三”的真实阶梯拍数！
            track.set_keyframe(span.start_frame as f32, val, Easing::Step);
        }
        if self.total_frames > 0 {
            track.set_keyframe((self.total_frames - 1) as f32, 1.0, Easing::Step);
        }
        track
    }
}

/// 从内存 RGBA8 帧序列分析 Sakuga 律表拍数与冲击峰值帧。
///
/// `change_threshold` 控制判定“换画格”的像素平均差分阈值（推荐 `0.006..0.025`，视频压缩片源推荐 `0.014`）。
pub fn analyze_timing_from_frames(
    source_label: impl Into<String>,
    frames: &[Vec<u8>],
    fps: f32,
    change_threshold: f32,
) -> SakugaTimingSheet {
    let total_frames = frames.len() as u32;
    let mut energies = vec![0.0f32; frames.len()];

    for i in 1..frames.len() {
        energies[i] = frame_mad_energy(&frames[i - 1], &frames[i]);
    }

    // 识别换画格起点
    let mut change_points = Vec::new();
    if !frames.is_empty() {
        change_points.push(0u32);
    }
    let thresh = change_threshold.max(1e-4);
    for (i, &e) in energies.iter().enumerate().skip(1) {
        if e >= thresh {
            change_points.push(i as u32);
        }
    }

    let mut spans = Vec::with_capacity(change_points.len());
    for idx in 0..change_points.len() {
        let start = change_points[idx];
        let next = change_points.get(idx + 1).copied().unwrap_or(total_frames);
        let hold = next.saturating_sub(start).max(1);
        let cadence = match hold {
            1 => ExposureCadence::OnOnes,
            2 => ExposureCadence::OnTwos,
            3 => ExposureCadence::OnThrees,
            _ => ExposureCadence::Hold,
        };
        spans.push(CelSpan {
            start_frame: start,
            hold_frames: hold,
            cadence,
            motion_energy: energies[start as usize],
        });
    }

    // 统计各拍数帧占比
    let mut c1 = 0u32;
    let mut c2 = 0u32;
    let mut c3 = 0u32;
    let mut ch = 0u32;
    for s in &spans {
        match s.cadence {
            ExposureCadence::OnOnes => c1 += s.hold_frames,
            ExposureCadence::OnTwos => c2 += s.hold_frames,
            ExposureCadence::OnThrees => c3 += s.hold_frames,
            ExposureCadence::Hold => ch += s.hold_frames,
        }
    }
    let denom = total_frames.max(1) as f32;

    // 识别局部峰值冲击帧（能量 > 全局均值 * 2.1 且为局部极大值）
    let mean_e = if energies.len() > 1 {
        energies[1..].iter().sum::<f32>() / (energies.len() - 1) as f32
    } else {
        0.0
    };
    let peak_thresh = (mean_e * 2.1).max(thresh * 2.5);
    let mut impact_frames = Vec::new();
    for i in 1..energies.len() {
        let e = energies[i];
        let prev = energies[i - 1];
        let next = energies.get(i + 1).copied().unwrap_or(0.0);
        if e >= peak_thresh && e >= prev && e >= next {
            impact_frames.push(i as u32);
        }
    }

    SakugaTimingSheet {
        source_label: source_label.into(),
        fps,
        total_frames,
        frame_energies: energies,
        spans,
        impact_frames,
        on_ones_ratio: c1 as f32 / denom,
        on_twos_ratio: c2 as f32 / denom,
        on_threes_ratio: c3 as f32 / denom,
        hold_ratio: ch as f32 / denom,
    }
}

/// 直接从本地 MP4/WebM 参考视频抽取一段帧并提取 Sakuga 律表节奏。
pub fn analyze_timing_from_video(
    video_path: impl AsRef<Path>,
    fps: u32,
    start_sec: f32,
    max_frames: usize,
    change_threshold: f32,
) -> Result<SakugaTimingSheet, String> {
    let path_str = video_path.as_ref().to_string_lossy().to_string();
    let frame_paths = extract_video_frames_cached(&path_str, fps.max(1), start_sec.max(0.0), max_frames.max(2) as u32)?;
    if frame_paths.is_empty() {
        return Err(format!("视频未抽取出任何帧: {path_str}"));
    }
    let take_n = frame_paths.len().min(max_frames.max(2));
    let mut frames = Vec::with_capacity(take_n);
    for fp in frame_paths.iter().take(take_n) {
        let img = load_image_rgba(fp)?;
        frames.push(img.pixels.clone());
    }
    Ok(analyze_timing_from_frames(
        path_str,
        &frames,
        fps.max(1) as f32,
        change_threshold,
    ))
}

fn frame_mad_energy(a: &[u8], b: &[u8]) -> f32 {
    let n = a.len().min(b.len());
    if n < 4 {
        return 0.0;
    }
    // 隔 4 像素采样兼顾速度与精度
    let step = 16usize;
    let mut sum = 0u64;
    let mut samples = 0u64;
    let mut i = 0usize;
    while i + 2 < n {
        let dr = (a[i] as i32 - b[i] as i32).unsigned_abs() as u64;
        let dg = (a[i + 1] as i32 - b[i + 1] as i32).unsigned_abs() as u64;
        let db = (a[i + 2] as i32 - b[i + 2] as i32).unsigned_abs() as u64;
        sum += dr + dg + db;
        samples += 3;
        i += step;
    }
    if samples == 0 {
        0.0
    } else {
        (sum as f32) / (samples as f32 * 255.0)
    }
}

// ============================================================================
// 2. 冲击帧（ImpactFrame，对应 Sakugabooru `impact_frames`）
// ============================================================================

/// 冲击帧视觉风格。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ImpactFrameStyle {
    /// 经典极简黑白高反差 + 放射速度线（最常见于日系打斗爆发）
    #[default]
    BlackWhiteRadial,
    /// 反色黑白闪帧（白底黑爆裂或黑底白爆裂交替）
    InvertedFlash,
    /// 红黑/金黑强对比冲击帧（适合高潮重音）
    CrimsonBurst,
}

/// 冲击帧轨道参数（仅在指定 `trigger_frames` 及其后 `duration_frames` 拍内激活，其余帧完全透明）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImpactFrameParams {
    pub canvas_w: u32,
    pub canvas_h: u32,
    /// 触发冲击帧的起始帧号列表（例如 `[24, 72]`）。
    #[serde(default)]
    pub trigger_frames: Vec<u32>,
    /// 每次冲击持续帧数（典型 `1..=3` 帧，奇数帧黑底白线、偶数帧白底黑线自动交替！）。
    #[serde(default = "default_impact_dur")]
    pub duration_frames: u32,
    /// 冲击中心归一化坐标（`0.0..=1.0`，默认 `[0.5, 0.5]`）。
    #[serde(default = "default_center")]
    pub center_uv: [f32; 2],
    #[serde(default)]
    pub style: ImpactFrameStyle,
    /// 放射线条数量（默认 `48`）。
    #[serde(default = "default_ray_count")]
    pub ray_count: u32,
    /// 叠加不透明度（`0.0..=1.0`，默认 `0.95`）。
    #[serde(default = "default_impact_opacity")]
    pub opacity: f32,
    #[serde(default = "default_seed")]
    pub seed: u64,
}

fn default_impact_dur() -> u32 {
    2
}
fn default_center() -> [f32; 2] {
    [0.5, 0.5]
}
fn default_ray_count() -> u32 {
    48
}
fn default_impact_opacity() -> f32 {
    0.95
}
fn default_seed() -> u64 {
    2026
}

/// 光栅化单帧冲击帧（若当前帧不在任何触发窗口内，返回全透明缓冲并标注 `false`）。
pub fn rasterize_impact_frame(buf: &mut [u8], params: &ImpactFrameParams, frame: u32) -> bool {
    let w = params.canvas_w;
    let h = params.canvas_h;
    let wi = w as usize;
    let hi = h as usize;
    if wi == 0 || hi == 0 || buf.len() < wi * hi * 4 {
        return false;
    }
    let dur = params.duration_frames.max(1);
    let active_offset = params
        .trigger_frames
        .iter()
        .find_map(|&t| if frame >= t && frame < t + dur { Some(frame - t) } else { None });
    let Some(local_idx) = active_offset else {
        buf.fill(0);
        return false;
    };

    let cx = params.center_uv[0] * w as f32;
    let cy = params.center_uv[1] * h as f32;
    let max_r = ((w as f32 * w as f32 + h as f32 * h as f32).sqrt() * 0.65).max(1.0);
    let inv_max_r = 1.0 / max_r;
    let ray_cnt = params.ray_count.max(12) as usize;
    let rays = ray_cnt as f32;
    let invert = (local_idx % 2) == 1;
    let alpha_u8 = (params.opacity.clamp(0.0, 1.0) * 255.0) as u8;

    let (bg_col, fg_col, accent_col) = match (params.style, invert) {
        (ImpactFrameStyle::BlackWhiteRadial, false) => ([10u8, 10, 14], [252u8, 252, 255], [255u8, 255, 255]),
        (ImpactFrameStyle::BlackWhiteRadial, true) => ([250u8, 250, 255], [12u8, 12, 16], [16u8, 16, 20]),
        (ImpactFrameStyle::InvertedFlash, false) => ([255u8, 255, 255], [8u8, 8, 12], [8u8, 8, 12]),
        (ImpactFrameStyle::InvertedFlash, true) => ([8u8, 8, 12], [255u8, 255, 255], [255u8, 255, 255]),
        (ImpactFrameStyle::CrimsonBurst, false) => ([14u8, 6, 10], [255u8, 246, 232], [232u8, 36, 48]),
        (ImpactFrameStyle::CrimsonBurst, true) => ([232u8, 36, 48], [14u8, 6, 10], [255u8, 246, 232]),
    };

    // 预计算每个扇区的线宽与内切半径，避免全画布逐像素重复哈希
    let phase_off = local_idx as f32 * 0.37;
    let max_s_id = ray_cnt + (phase_off.ceil() as usize) + 2;
    let mut sector_table = Vec::with_capacity(max_s_id);
    for s_id in 0..max_s_id {
        let h1 = hash_u32((s_id as u32).wrapping_add(params.seed as u32).wrapping_mul(2654435761));
        let h2 = hash_u32((s_id as u32).wrapping_mul(1597334677).wrapping_add(local_idx * 97));
        sector_table.push((0.14 + h1 * 0.34, 0.08 + h2 * 0.24));
    }

    let angle_to_sector = rays / std::f32::consts::TAU;
    let ring_r = 0.28 + local_idx as f32 * 0.11;
    let local_f = local_idx as f32;

    for y in 0..h {
        let dy = y as f32 - cy;
        let dy2 = dy * dy;
        let dst_row = (y as usize) * wi * 4;
        for x in 0..w {
            let dx = x as f32 - cx;
            let norm_r = (dx * dx + dy2).sqrt() * inv_max_r;
            let in_ring = (norm_r - ring_r).abs() < 0.022;

            let col = if in_ring {
                accent_col
            } else {
                let angle = dy.atan2(dx);
                // 仅在中心星芒外接圆内计算 sin()，跳过 95%+ 外围像素
                let in_core = norm_r < 0.17
                    && norm_r < (0.11 + 0.06 * (angle * 9.0 + local_f).sin().abs());
                if in_core {
                    accent_col
                } else {
                    let sector = (angle + std::f32::consts::PI) * angle_to_sector + phase_off;
                    let s_floor = sector.floor();
                    let s_id = (s_floor as usize).min(max_s_id - 1);
                    let s_frac = sector - s_floor;
                    let (line_width, inner_cut) = sector_table[s_id];
                    if norm_r > inner_cut && (s_frac - 0.5).abs() < line_width * (0.35 + norm_r * 0.85) {
                        fg_col
                    } else {
                        bg_col
                    }
                }
            };

            let idx = dst_row + (x as usize) * 4;
            buf[idx] = col[0];
            buf[idx + 1] = col[1];
            buf[idx + 2] = col[2];
            buf[idx + 3] = alpha_u8;
        }
    }
    true
}

// ============================================================================
// 3. 赛璐璐二阶硬边特效轨（CelSmoke / CelLightning / CelSparks / YutaponCubes）
// ============================================================================

/// 日式赛璐璐硬边特效类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CelFxKind {
    /// 二阶色块 + 手绘墨线描边滚滚烟尘（对应 Sakugabooru `smoke`）
    #[default]
    CelSmoke,
    /// 锐角折线分支闪电 + 核心高亮 + 描边（对应 Sakugabooru `lightning`）
    CelLightning,
    /// 高速方向性菱形/针状火花飞溅（对应 Sakugabooru `sparks`）
    CelSparks,
    /// 中村丰标志性 3D 翻滚方块碎石 + 二阶赛璐璐明暗 + 墨线描边（对应 Sakugabooru `debris`）
    YutaponCubes,
    /// 日漫/水墨剑戟弧形斩击刀光（带笔锋收尖、高亮核心、墨线外缘与速度拖尾）
    SlashArc,
}

/// 赛璐璐特效轨参数（嵌入 `TrackKind::CelFx`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CelFxParams {
    pub canvas_w: u32,
    pub canvas_h: u32,
    #[serde(default)]
    pub kind: CelFxKind,
    /// 特效爆发起始帧（此前保持透明）。
    #[serde(default)]
    pub start_frame: u32,
    /// 特效生命周期（帧数）。
    #[serde(default = "default_fx_dur")]
    pub duration_frames: u32,
    /// 发射中心归一化坐标 `[0..1, 0..1]`。
    #[serde(default = "default_center")]
    pub origin_uv: [f32; 2],
    /// 主色（受光亮面 RGBA）。
    #[serde(default = "default_lit")]
    pub lit_color: [u8; 4],
    /// 暗面二阶阴影色（RGBA）。
    #[serde(default = "default_shade")]
    pub shade_color: [u8; 4],
    /// 墨线描边色（RGBA）。
    #[serde(default = "default_outline")]
    pub outline_color: [u8; 4],
    /// 元素数量（烟团/碎石/火花/闪电分支数）。
    #[serde(default = "default_count")]
    pub count: u32,
    /// 整体扩散尺度倍率（默认 `1.0`）。
    #[serde(default = "default_scale")]
    pub scale: f32,
    #[serde(default = "default_seed")]
    pub seed: u64,
}

fn default_fx_dur() -> u32 {
    36
}
fn default_lit() -> [u8; 4] {
    [252, 248, 240, 255]
}
fn default_shade() -> [u8; 4] {
    [164, 152, 178, 255]
}
fn default_outline() -> [u8; 4] {
    [34, 24, 38, 255]
}
fn default_count() -> u32 {
    18
}
fn default_scale() -> f32 {
    1.0
}

/// 光栅化单帧赛璐璐二阶硬边特效。
pub fn rasterize_cel_fx(buf: &mut [u8], params: &CelFxParams, frame: u32) {
    buf.fill(0);
    if frame < params.start_frame || frame >= params.start_frame + params.duration_frames.max(1) {
        return;
    }
    let u = (frame - params.start_frame) as f32 / params.duration_frames.max(1) as f32;
    let w = params.canvas_w;
    let h = params.canvas_h;
    let ox = params.origin_uv[0] * w as f32;
    let oy = params.origin_uv[1] * h as f32;
    let sc = params.scale.max(0.1);

    match params.kind {
        CelFxKind::CelSmoke => {
            // 有机整体剪影赛璐璐云烟（Metaball 融合场）：
            // 彻底消除“一堆孤立圆形贴纸”，只在外轮廓勾勒一条干净的墨线，内部形成翻涌的新月明暗二阶赛璐璐体积！
            let n = params.count.clamp(5, 36);
            let mut puffs = Vec::with_capacity(n as usize);
            let mut min_x = w as f32;
            let mut max_x = 0.0f32;
            let mut min_y = h as f32;
            let mut max_y = 0.0f32;
            for i in 0..n {
                let r1 = hash_u32(i.wrapping_mul(747796405).wrapping_add(params.seed as u32));
                let r2 = hash_u32(i.wrapping_mul(2891336453).wrapping_add(params.seed as u32 + 13));
                let r3 = hash_u32(i.wrapping_mul(1103515245).wrapping_add(params.seed as u32 + 29));
                // 偏向连贯翻滚的烟团簇而非四处乱散的圆点
                let ang = -std::f32::consts::PI * (0.10 + r1 * 0.80) + (r2 - 0.5) * 0.45;
                let ease = 1.0 - (1.0 - u).powi(3);
                let dist = (8.0 + r2 * 96.0) * ease * sc;
                let px = ox + ang.cos() * dist;
                let py = oy + ang.sin() * dist * 0.62 - u * 28.0 * sc;
                let grow = (u * 4.5).min(1.0);
                let shrink = (1.0 - ((u - 0.65).max(0.0) / 0.35)).clamp(0.0, 1.0);
                let rad = (18.0 + r3 * 26.0) * grow * shrink.powf(0.6) * sc;
                if rad > 2.0 {
                    // 紧支集 Wyvill 势函数半径 = rad * 1.45，绝不截断成方框且外轮廓饱满如手绘云团
                    let supp = rad * 1.45;
                    min_x = min_x.min(px - supp - 10.0 * sc);
                    max_x = max_x.max(px + supp + 10.0 * sc);
                    min_y = min_y.min(py - supp - 10.0 * sc);
                    max_y = max_y.max(py + supp + 10.0 * sc);
                    puffs.push((px, py, supp * supp));
                }
            }
            if !puffs.is_empty() {
                let x0 = min_x.floor().max(0.0) as u32;
                let x1 = max_x.ceil().min(w.saturating_sub(1) as f32) as u32;
                let y0 = min_y.floor().max(0.0) as u32;
                let y1 = max_y.ceil().min(h.saturating_sub(1) as f32) as u32;
                let light_shift_x = -8.0 * sc;
                let light_shift_y = -9.0 * sc;
                for py in y0..=y1 {
                    let yf = py as f32 + 0.5;
                    for px in x0..=x1 {
                        let xf = px as f32 + 0.5;
                        let mut f_main = 0.0f32;
                        let mut f_lit = 0.0f32;
                        for &(cx, cy, s2) in &puffs {
                            let dx = xf - cx;
                            let dy = yf - cy;
                            let d2 = dx * dx + dy * dy;
                            if d2 < s2 {
                                let t = 1.0 - d2 / s2;
                                f_main += t * t * t;
                            }
                            let lx = xf - (cx + light_shift_x);
                            let ly = yf - (cy + light_shift_y);
                            let ld2 = lx * lx + ly * ly;
                            if ld2 < s2 {
                                let lt = 1.0 - ld2 / s2;
                                f_lit += lt * lt * lt;
                            }
                        }
                        if f_main < 0.24 {
                            continue;
                        }
                        let col = if f_main < 0.34 {
                            params.outline_color
                        } else if f_lit >= 0.42 {
                            params.lit_color
                        } else {
                            params.shade_color
                        };
                        blend_px(buf, w, px, py, col);
                    }
                }
            }
        }
        CelFxKind::CelLightning => {
            // 锐角锯齿分支闪电（每 2 帧跳变新形态，典型一拍二电弧！）
            let snap_step = (frame / 2) as u32;
            let bolts = params.count.clamp(2, 16);
            let fade = (1.0 - u).powf(0.5);
            for b in 0..bolts {
                let s0 = b.wrapping_mul(374761393).wrapping_add(snap_step.wrapping_mul(668265263)).wrapping_add(params.seed as u32);
                let base_ang = hash_u32(s0) * std::f32::consts::TAU;
                let max_len = (110.0 + hash_u32(s0 + 7) * 180.0) * sc * (0.4 + 0.6 * fade);
                let segs = 6u32;
                let mut prev = [ox, oy];
                for k in 1..=segs {
                    let frac = k as f32 / segs as f32;
                    let jitter = (hash_u32(s0 + k * 31) - 0.5) * 58.0 * sc;
                    let perp = [-base_ang.sin(), base_ang.cos()];
                    let cur = [
                        ox + base_ang.cos() * max_len * frac + perp[0] * jitter,
                        oy + base_ang.sin() * max_len * frac + perp[1] * jitter,
                    ];
                    let thick = (6.5 * (1.0 - frac * 0.72) * sc * fade).max(1.2);
                    draw_hard_capsule(buf, w, h, prev, cur, thick + 2.4, params.outline_color);
                    draw_hard_capsule(buf, w, h, prev, cur, thick + 0.8, params.shade_color);
                    draw_hard_capsule(buf, w, h, prev, cur, thick * 0.55, params.lit_color);
                    prev = cur;
                }
            }
        }
        CelFxKind::CelSparks => {
            // 锐利渐细针状火花（头亮尾尖，沿速度抛物线自然拉细，彻底告别僵硬等宽火柴棍）
            let n = params.count.clamp(6, 64);
            let fade = (1.0 - u).powf(0.55);
            for i in 0..n {
                let s0 = i.wrapping_mul(2246822519).wrapping_add(params.seed as u32);
                let ang = hash_u32(s0) * std::f32::consts::TAU;
                let spd = (110.0 + hash_u32(s0 + 5) * 260.0) * sc;
                let ease = 1.0 - (1.0 - u).powi(2);
                let vx = ang.cos() * spd * (1.0 - u).max(0.15);
                let vy = ang.sin() * spd * (1.0 - u).max(0.15) + 110.0 * sc * u;
                let vlen = (vx * vx + vy * vy).sqrt().max(1.0);
                let dx = vx / vlen;
                let dy = vy / vlen;
                let head = [ox + ang.cos() * spd * ease, oy + ang.sin() * spd * ease + u * u * 55.0 * sc];
                let streak_len = (16.0 + hash_u32(s0 + 11) * 34.0) * (1.0 - u * 0.82) * sc;
                let tail = [head[0] - dx * streak_len, head[1] - dy * streak_len];
                let head_r = (1.8 + hash_u32(s0 + 19) * 2.2) * sc * fade;
                if streak_len > 2.5 && head_r > 0.4 {
                    draw_tapered_spark(buf, w, h, tail, head, head_r, params.shade_color, params.lit_color);
                }
            }
        }
        CelFxKind::SlashArc => {
            // 弧形剑气刀光：沿大半径椭圆弧高速扫过，头部饱满高亮、尾部如枯笔收尖消散
            let sweep_head = (u * 1.45).min(1.0);
            let sweep_tail = ((u - 0.18).max(0.0) / 0.82).powf(1.35);
            if sweep_head <= sweep_tail + 0.01 {
                return;
            }
            let rx = 250.0 * sc;
            let ry = 108.0 * sc;
            let ang0 = -2.35f32;
            let ang1 = 0.58f32;
            let tilt = -0.18f32;
            let ct = tilt.cos();
            let st = tilt.sin();
            let steps = (params.count.clamp(24, 96) * 2) as usize;
            let fade = (1.0 - ((u - 0.55).max(0.0) / 0.45)).clamp(0.0, 1.0);
            // 先采样整条弧线点与笔锋宽度（头尖、中前段最宽、尾端如毛笔飞白收尖）
            let mut pts: Vec<(f32, f32, f32)> = Vec::with_capacity(steps + 1);
            for i in 0..=steps {
                let f = i as f32 / steps as f32;
                let t = sweep_tail + (sweep_head - sweep_tail) * f;
                let ang = ang0 + (ang1 - ang0) * t;
                let lx = ang.cos() * rx;
                let ly = ang.sin() * ry;
                let px = ox + lx * ct - ly * st;
                let py = oy + lx * st + ly * ct;
                let profile = (f.powf(0.75) * (1.0 - f).powf(0.32) * 1.95).clamp(0.0, 1.0);
                let half_w = (19.0 * sc * profile * fade).max(0.8);
                pts.push((px, py, half_w));
            }
            let mut out_c = params.outline_color;
            out_c[3] = ((out_c[3] as f32) * fade).round() as u8;
            let mut sh_c = params.shade_color;
            sh_c[3] = ((sh_c[3] as f32) * fade).round() as u8;
            let mut lit_c = params.lit_color;
            lit_c[3] = ((lit_c[3] as f32) * fade).round() as u8;

            // 严格三遍画家算法：Pass 1 外墨线 -> Pass 2 剑气主色 -> Pass 3 炽白高亮刀锋核心（绝不互相覆盖！）
            for seg in pts.windows(2) {
                let hw = 0.5 * (seg[0].2 + seg[1].2);
                draw_hard_capsule(buf, w, h, [seg[0].0, seg[0].1], [seg[1].0, seg[1].1], hw + 3.2 * sc, out_c);
            }
            for seg in pts.windows(2) {
                let hw = 0.5 * (seg[0].2 + seg[1].2);
                draw_hard_capsule(buf, w, h, [seg[0].0, seg[0].1], [seg[1].0, seg[1].1], hw, sh_c);
            }
            for seg in pts.windows(2) {
                let hw = 0.5 * (seg[0].2 + seg[1].2);
                draw_hard_capsule(buf, w, h, [seg[0].0, seg[0].1], [seg[1].0, seg[1].1], (hw * 0.48).max(0.8), lit_c);
            }
        }
        CelFxKind::YutaponCubes => {
            // 中村丰风格旋转方块碎石：每块含受光顶面 + 暗面侧面 + 墨线轮廓，抛物线飞溅！
            let n = params.count.clamp(4, 36);
            for i in 0..n {
                let s0 = i.wrapping_mul(3266489917).wrapping_add(params.seed as u32);
                let ang = -std::f32::consts::PI * (0.12 + hash_u32(s0) * 0.76);
                let spd = (130.0 + hash_u32(s0 + 3) * 240.0) * sc;
                let vx = ang.cos() * spd;
                let vy = ang.sin() * spd;
                let px = ox + vx * u;
                let py = oy + vy * u + 260.0 * sc * u * u;
                let size = (9.0 + hash_u32(s0 + 9) * 18.0) * (1.0 - (u - 0.7).max(0.0) * 2.5).clamp(0.0, 1.0) * sc;
                if size < 2.0 {
                    continue;
                }
                let rot = hash_u32(s0 + 17) * std::f32::consts::TAU + u * (4.0 + hash_u32(s0 + 23) * 6.0);
                draw_yutapon_cube(buf, w, h, px, py, size, rot, params.lit_color, params.shade_color, params.outline_color);
            }
        }
    }
}

// ============================================================================
// 4. 速度残影拉扯变形（SmearFrame，对应 Sakugabooru `smears`）
// ============================================================================

/// 轨道速度残影配置（挂在 `LayerEffects::smear` 上，自动根据位移/速度矢量生成赛璐璐多重拉扯残影）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SmearConfig {
    /// 触发残影的最小单帧位移阈值（像素，默认 `6.0`）。
    #[serde(default = "default_smear_thresh")]
    pub velocity_threshold_px: f32,
    /// 残影拖尾拉扯倍率（典型 `0.8..2.5`，默认 `1.35`）。
    #[serde(default = "default_smear_stretch")]
    pub stretch_factor: f32,
    /// 残影多重虚影份数（典型 `3..7`，默认 `5`）。
    #[serde(default = "default_smear_echoes")]
    pub echo_count: u8,
    /// 可选残影笔触染色（如冷青/暖金刀光残影；为 `None` 时保留角色原色）。
    #[serde(default)]
    pub tint_rgba: Option<[u8; 4]>,
    /// 残影起始不透明度（默认 `0.62`）。
    #[serde(default = "default_smear_op")]
    pub opacity: f32,
}

fn default_smear_thresh() -> f32 {
    6.0
}
fn default_smear_stretch() -> f32 {
    1.35
}
fn default_smear_echoes() -> u8 {
    5
}
fn default_smear_op() -> f32 {
    0.62
}

impl Default for SmearConfig {
    fn default() -> Self {
        Self {
            velocity_threshold_px: 6.0,
            stretch_factor: 1.35,
            echo_count: 5,
            tint_rgba: None,
            opacity: 0.62,
        }
    }
}

/// 对已渲染的部件/角色图块沿运动速度矢量 `(vx, vy)` 生成赛璐璐多重拉扯残影（`SmearFrame`）。
pub fn apply_smear_frame(
    src: &[u8],
    w: u32,
    h: u32,
    vx: f32,
    vy: f32,
    cfg: &SmearConfig,
) -> Vec<u8> {
    let wi = w as usize;
    let hi = h as usize;
    let speed = (vx * vx + vy * vy).sqrt();
    if speed < cfg.velocity_threshold_px.max(0.5)
        || cfg.echo_count == 0
        || wi == 0
        || hi == 0
        || src.len() < wi * hi * 4
    {
        return src.to_vec();
    }

    // 先求源图非透明像素紧包围盒，避免 10 层残影全屏扫描空白区域
    let mut min_x = wi;
    let mut min_y = hi;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut found = false;
    for y in 0..hi {
        let row = y * wi * 4;
        for x in 0..wi {
            if src[row + x * 4 + 3] > 0 {
                found = true;
                if x < min_x { min_x = x; }
                if x + 1 > max_x { max_x = x + 1; }
                if y < min_y { min_y = y; }
                if y + 1 > max_y { max_y = y + 1; }
            }
        }
    }
    if !found {
        return src.to_vec();
    }

    let echoes = cfg.echo_count.clamp(1, 10) as usize;
    let max_trail_x = (-vx * cfg.stretch_factor).clamp(-160.0, 160.0);
    let max_trail_y = (-vy * cfg.stretch_factor).clamp(-160.0, 160.0);
    const INV_255: f32 = 1.0 / 255.0;

    let mut out = vec![0u8; src.len()];
    let w_i = w as i32;
    let h_i = h as i32;

    // 1. 先绘制从远到近的多重拉扯残影（按包围盒平移交集裁剪）
    for e in (1..=echoes).rev() {
        let t = e as f32 / echoes as f32;
        let ox = (max_trail_x * t).round() as i32;
        let oy = (max_trail_y * t).round() as i32;
        let echo_alpha = cfg.opacity.clamp(0.0, 1.0) * (1.0 - t * 0.72);
        if echo_alpha <= 0.02 {
            continue;
        }
        let dy0 = (min_y as i32 + oy).clamp(0, h_i);
        let dy1 = (max_y as i32 + oy).clamp(0, h_i);
        let dx0 = (min_x as i32 + ox).clamp(0, w_i);
        let dx1 = (max_x as i32 + ox).clamp(0, w_i);
        if dx0 >= dx1 || dy0 >= dy1 {
            continue;
        }
        let tint_params = cfg.tint_rgba.map(|tint| {
            let mix = (t * 0.65).clamp(0.0, 0.85);
            (1.0 - mix, tint[0] as f32 * mix, tint[1] as f32 * mix, tint[2] as f32 * mix)
        });
        for y in dy0..dy1 {
            let sy = (y - oy) as usize;
            let src_row = sy * wi * 4;
            let dst_row = (y as usize) * wi * 4;
            // 轻微沿法线方向的作画笔触条纹调制（让残影呈现手绘扫笔感）
            let streak = if ((y + e as i32 * 3) % 5) == 0 { 0.55 } else { 1.0 };
            let alpha_scale = INV_255 * echo_alpha * streak;
            for x in dx0..dx1 {
                let sx = (x - ox) as usize;
                let si = src_row + sx * 4;
                let sa_raw = src[si + 3];
                if sa_raw < 8 {
                    continue;
                }
                let sa = sa_raw as f32 * alpha_scale;
                let (sr, sg, sb) = if let Some((inv_m, tr, tg, tb)) = tint_params {
                    (
                        src[si] as f32 * inv_m + tr,
                        src[si + 1] as f32 * inv_m + tg,
                        src[si + 2] as f32 * inv_m + tb,
                    )
                } else {
                    (src[si] as f32, src[si + 1] as f32, src[si + 2] as f32)
                };
                let di = dst_row + (x as usize) * 4;
                blend_over_pixel(&mut out[di..di + 4], sr, sg, sb, sa);
            }
        }
    }

    // 2. 最后将清晰主体原画叠在最前方（仅遍历源紧包围盒）
    for y in min_y..max_y {
        let row = y * wi * 4;
        for x in min_x..max_x {
            let i = row + x * 4;
            let a = src[i + 3];
            if a == 0 {
                continue;
            }
            if a == 255 {
                out[i..i + 4].copy_from_slice(&src[i..i + 4]);
            } else {
                blend_over_pixel(
                    &mut out[i..i + 4],
                    src[i] as f32,
                    src[i + 1] as f32,
                    src[i + 2] as f32,
                    a as f32 * INV_255,
                );
            }
        }
    }
    out
}

// ============================================================================
// 内部光栅化辅助函数
// ============================================================================

#[inline]
fn hash_u32(mut x: u32) -> f32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846ca68b);
    x ^= x >> 16;
    (x as f32) / (u32::MAX as f32)
}

#[inline]
fn blend_over_pixel(dst: &mut [u8], sr: f32, sg: f32, sb: f32, sa: f32) {
    let da = dst[3] as f32 / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 1e-5 {
        return;
    }
    let inv = 1.0 / out_a;
    dst[0] = ((sr * sa + dst[0] as f32 * da * (1.0 - sa)) * inv).clamp(0.0, 255.0) as u8;
    dst[1] = ((sg * sa + dst[1] as f32 * da * (1.0 - sa)) * inv).clamp(0.0, 255.0) as u8;
    dst[2] = ((sb * sa + dst[2] as f32 * da * (1.0 - sa)) * inv).clamp(0.0, 255.0) as u8;
    dst[3] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
}

#[allow(dead_code)]
fn draw_hard_disc(buf: &mut [u8], w: u32, h: u32, cx: f32, cy: f32, r: f32, col: [u8; 4]) {
    let min_x = (cx - r - 1.0).floor().max(0.0) as i32;
    let max_x = (cx + r + 1.0).ceil().min(w.saturating_sub(1) as f32) as i32;
    let min_y = (cy - r - 1.0).floor().max(0.0) as i32;
    let max_y = (cy + r + 1.0).ceil().min(h.saturating_sub(1) as f32) as i32;
    for y in min_y..=max_y {
        let dy = y as f32 + 0.5 - cy;
        for x in min_x..=max_x {
            let dx = x as f32 + 0.5 - cx;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= r + 0.8 {
                let aa = ((r + 0.8 - dist) / 1.2).clamp(0.0, 1.0);
                let idx = ((y as u32 * w + x as u32) * 4) as usize;
                blend_over_pixel(&mut buf[idx..idx + 4], col[0] as f32, col[1] as f32, col[2] as f32, (col[3] as f32 / 255.0) * aa);
            }
        }
    }
}

fn draw_hard_capsule(buf: &mut [u8], w: u32, h: u32, a: [f32; 2], b: [f32; 2], r: f32, col: [u8; 4]) {
    let min_x = (a[0].min(b[0]) - r - 1.0).floor().max(0.0) as i32;
    let max_x = (a[0].max(b[0]) + r + 1.0).ceil().min(w.saturating_sub(1) as f32) as i32;
    let min_y = (a[1].min(b[1]) - r - 1.0).floor().max(0.0) as i32;
    let max_y = (a[1].max(b[1]) + r + 1.0).ceil().min(h.saturating_sub(1) as f32) as i32;
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let len2 = (abx * abx + aby * aby).max(1e-5);
    for y in min_y..=max_y {
        let py = y as f32 + 0.5;
        for x in min_x..=max_x {
            let px = x as f32 + 0.5;
            let t = (((px - a[0]) * abx + (py - a[1]) * aby) / len2).clamp(0.0, 1.0);
            let dx = px - (a[0] + abx * t);
            let dy = py - (a[1] + aby * t);
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= r + 0.7 {
                let aa = ((r + 0.7 - dist) / 1.1).clamp(0.0, 1.0);
                let idx = ((y as u32 * w + x as u32) * 4) as usize;
                blend_over_pixel(&mut buf[idx..idx + 4], col[0] as f32, col[1] as f32, col[2] as f32, (col[3] as f32 / 255.0) * aa);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn blend_px(buf: &mut [u8], w: u32, x: u32, y: u32, col: [u8; 4]) {
    let a = col[3] as f32 / 255.0;
    if a <= 0.0 {
        return;
    }
    let idx = ((y * w + x) * 4) as usize;
    if idx + 3 >= buf.len() {
        return;
    }
    let da = buf[idx + 3] as f32 / 255.0;
    let out_a = a + da * (1.0 - a);
    if out_a <= 1e-5 {
        return;
    }
    for k in 0..3 {
        let sc = col[k] as f32;
        let dc = buf[idx + k] as f32;
        buf[idx + k] = ((sc * a + dc * da * (1.0 - a)) / out_a).clamp(0.0, 255.0) as u8;
    }
    buf[idx + 3] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
}

fn draw_tapered_spark(
    buf: &mut [u8],
    w: u32,
    h: u32,
    tail: [f32; 2],
    head: [f32; 2],
    head_r: f32,
    halo_col: [u8; 4],
    core_col: [u8; 4],
) {
    let abx = head[0] - tail[0];
    let aby = head[1] - tail[1];
    let ab_len2 = (abx * abx + aby * aby).max(1e-4);
    let pad = head_r * 2.2 + 2.0;
    let x0 = tail[0].min(head[0]).sub_pad(pad).max(0.0) as u32;
    let x1 = (tail[0].max(head[0]) + pad).ceil().min(w.saturating_sub(1) as f32) as u32;
    let y0 = tail[1].min(head[1]).sub_pad(pad).max(0.0) as u32;
    let y1 = (tail[1].max(head[1]) + pad).ceil().min(h.saturating_sub(1) as f32) as u32;
    for py in y0..=y1 {
        let yf = py as f32 + 0.5;
        for px in x0..=x1 {
            let xf = px as f32 + 0.5;
            let t = (((xf - tail[0]) * abx + (yf - tail[1]) * aby) / ab_len2).clamp(0.0, 1.0);
            let cx = tail[0] + abx * t;
            let cy = tail[1] + aby * t;
            let dist = ((xf - cx) * (xf - cx) + (yf - cy) * (yf - cy)).sqrt();
            // 尾尖头圆的菱形/水滴包络：t=0 时宽度为 0，t=0.85 最宽，t=1.0 圆润收头
            let profile = if t < 0.85 { (t / 0.85).powf(0.75) } else { ((1.0 - t) / 0.15).sqrt() };
            let r_local = head_r * profile;
            if dist <= r_local {
                blend_px(buf, w, px, py, core_col);
            } else if dist <= r_local * 1.9 + 0.8 {
                let fall = (1.0 - (dist - r_local) / (r_local * 0.9 + 0.8)).clamp(0.0, 1.0);
                let a = (halo_col[3] as f32 * fall * fall * 0.72) as u8;
                if a > 2 {
                    blend_px(buf, w, px, py, [halo_col[0], halo_col[1], halo_col[2], a]);
                }
            }
        }
    }
}

trait SubPad {
    fn sub_pad(self, pad: f32) -> f32;
}
impl SubPad for f32 {
    fn sub_pad(self, pad: f32) -> f32 {
        (self - pad).floor()
    }
}

fn draw_yutapon_cube(
    buf: &mut [u8],
    w: u32,
    h: u32,
    cx: f32,
    cy: f32,
    size: f32,
    rot: f32,
    lit: [u8; 4],
    shade: [u8; 4],
    outline: [u8; 4],
) {
    let (s, c) = rot.sin_cos();
    let pad = size * 1.45 + 2.5;
    let min_x = (cx - pad).floor().max(0.0) as i32;
    let max_x = (cx + pad).ceil().min(w.saturating_sub(1) as f32) as i32;
    let min_y = (cy - pad).floor().max(0.0) as i32;
    let max_y = (cy + pad).ceil().min(h.saturating_sub(1) as f32) as i32;
    let half = size * 0.78;
    for y in min_y..=max_y {
        let dy = y as f32 + 0.5 - cy;
        for x in min_x..=max_x {
            let dx = x as f32 + 0.5 - cx;
            // 旋转到方块局部坐标系
            let lx = dx * c + dy * s;
            let ly = -dx * s + dy * c;
            let d = lx.abs().max(ly.abs());
            if d <= half + 2.2 {
                let col = if d > half {
                    outline
                } else if lx + ly < -half * 0.12 {
                    lit
                } else {
                    shade
                };
                let idx = ((y as u32 * w + x as u32) * 4) as usize;
                blend_over_pixel(&mut buf[idx..idx + 4], col[0] as f32, col[1] as f32, col[2] as f32, col[3] as f32 / 255.0);
            }
        }
    }
}


/// 一键帧锁定「Sakuga 爆发打击点」（Impact Beat）：
/// 在同一个 `impact_frame` 自动同步装配：
/// 1. `ImpactFrame` 高反差黑白/绯红闪帧（持续 2 帧）；
/// 2. `CelFxKind::CelSparks` 高速火花/墨点飞溅；
/// 3. `PostProcessKeyframe` 爆发相机震动衰减曲线（impact_frame-1 静止 -> impact_frame 峰值 -> +6 帧平息）。
/// 彻底消除 AI Agent 手动对齐多条轨道关键帧时差 1–2 帧导致“打击感发飘”的问题。
pub fn add_sakuga_impact_beat(
    project: &mut crate::timeline::AnimationProject,
    id_prefix: &str,
    impact_frame: u32,
    origin_uv: [f32; 2],
    style: ImpactFrameStyle,
    shake_amplitude: f32,
    z_base: i32,
) {
    let w = project.width;
    let h = project.height;

    project.upsert_track(crate::timeline::Track {
        id: format!("{id_prefix}_impact"),
        name: format!("{id_prefix} Impact Frame"),
        z_index: z_base + 2,
        content: crate::timeline::TrackKind::ImpactFrame {
            params: ImpactFrameParams {
                canvas_w: w,
                canvas_h: h,
                trigger_frames: vec![impact_frame],
                duration_frames: 2,
                style,
                center_uv: origin_uv,
                ray_count: 34,
                opacity: 0.96,
                seed: 707 + impact_frame as u64,
            },
        },
        ..crate::timeline::Track::default()
    });

    project.upsert_track(crate::timeline::Track {
        id: format!("{id_prefix}_sparks"),
        name: format!("{id_prefix} Impact Sparks"),
        z_index: z_base + 1,
        content: crate::timeline::TrackKind::CelFx {
            params: CelFxParams {
                canvas_w: w,
                canvas_h: h,
                kind: CelFxKind::CelSparks,
                start_frame: impact_frame,
                duration_frames: 14,
                origin_uv,
                lit_color: [255, 244, 212, 255],
                shade_color: [224, 62, 52, 255],
                outline_color: [24, 18, 22, 255],
                count: 22,
                scale: 1.15,
                seed: 909 + impact_frame as u64,
            },
        },
        ..crate::timeline::Track::default()
    });

    let base_pp = project.post_process.clone();
    let mut hit_pp = base_pp.clone();
    hit_pp.shake_amplitude = shake_amplitude.clamp(2.0, 36.0);
    hit_pp.shake_frequency = 22.0;
    hit_pp.chromatic_aberration = hit_pp.chromatic_aberration.max(3.2);

    let f_pre = impact_frame.saturating_sub(1) as f32;
    let f_hit = impact_frame as f32;
    let f_end = (impact_frame + 7).min(project.total_frames.saturating_sub(1)) as f32;

    project.post_process_keyframes.push(crate::timeline::PostProcessKeyframe {
        frame: f_pre,
        value: base_pp.clone(),
        easing: crate::keyframe::Easing::Linear,
    });
    project.post_process_keyframes.push(crate::timeline::PostProcessKeyframe {
        frame: f_hit,
        value: hit_pp,
        easing: crate::keyframe::Easing::EaseOutQuad,
    });
    project.post_process_keyframes.push(crate::timeline::PostProcessKeyframe {
        frame: f_end,
        value: base_pp,
        easing: crate::keyframe::Easing::EaseOutCubic,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_extractor_detects_on_twos_and_impact_peak() {
        // 构造 8 帧：0-1 同帧(一拍二), 2-3 同帧(一拍二), 4 突变动能极大(冲击帧), 5-7 定格(一拍三)
        let f_a = vec![40u8; 64 * 64 * 4];
        let f_b = vec![80u8; 64 * 64 * 4];
        let f_impact = vec![240u8; 64 * 64 * 4];
        let frames = vec![
            f_a.clone(), f_a.clone(),
            f_b.clone(), f_b.clone(),
            f_impact.clone(),
            f_b.clone(), f_b.clone(), f_b.clone(),
        ];
        let sheet = analyze_timing_from_frames("unit_test", &frames, 24.0, 0.02);
        assert_eq!(sheet.total_frames, 8);
        assert_eq!(sheet.spans.len(), 4);
        assert_eq!(sheet.spans[0].cadence, ExposureCadence::OnTwos);
        assert_eq!(sheet.spans[2].cadence, ExposureCadence::OnOnes);
        assert_eq!(sheet.spans[3].cadence, ExposureCadence::OnThrees);
        assert!(sheet.impact_frames.contains(&4), "Frame 4 must be detected as impact peak: {:?}", sheet.impact_frames);
        let track = sheet.to_stepped_progress_track();
        assert!((track.sample(0.0) - 0.0).abs() < 1e-4);
        assert!((track.sample(7.0) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn impact_frame_and_cel_fx_and_smear_render_visibly() {
        let mut buf = vec![0u8; 160 * 90 * 4];
        let imp = ImpactFrameParams {
            canvas_w: 160,
            canvas_h: 90,
            trigger_frames: vec![10],
            duration_frames: 2,
            center_uv: [0.5, 0.5],
            style: ImpactFrameStyle::BlackWhiteRadial,
            ray_count: 36,
            opacity: 1.0,
            seed: 42,
        };
        assert!(!rasterize_impact_frame(&mut buf, &imp, 9));
        assert!(rasterize_impact_frame(&mut buf, &imp, 10));
        let f10 = buf.clone();
        assert!(rasterize_impact_frame(&mut buf, &imp, 11));
        assert_ne!(f10, buf, "Consecutive impact frames should invert contrast");

        let fx = CelFxParams {
            canvas_w: 160,
            canvas_h: 90,
            kind: CelFxKind::YutaponCubes,
            start_frame: 0,
            duration_frames: 24,
            origin_uv: [0.5, 0.5],
            lit_color: [240, 232, 220, 255],
            shade_color: [120, 110, 130, 255],
            outline_color: [20, 16, 24, 255],
            count: 14,
            scale: 1.0,
            seed: 7,
        };
        rasterize_cel_fx(&mut buf, &fx, 8);
        let non_empty = buf.chunks_exact(4).filter(|p| p[3] > 200).count();
        assert!(non_empty > 400);

        // SmearFrame 应当把单色方块沿 (-30, 0) 拉出额外可见残影像素
        let mut box_buf = vec![0u8; 100 * 60 * 4];
        draw_hard_disc(&mut box_buf, 100, 60, 70.0, 30.0, 10.0, [255, 100, 80, 255]);
        let orig_px = box_buf.chunks_exact(4).filter(|p| p[3] > 10).count();
        let smeared = apply_smear_frame(&box_buf, 100, 60, 28.0, 0.0, &SmearConfig::default());
        let smear_px = smeared.chunks_exact(4).filter(|p| p[3] > 10).count();
        assert!(smear_px > orig_px * 2, "Smear must stretch silhouette: orig={orig_px}, smear={smear_px}");
    }
}
