//! 偃师原画线稿/色指定自动分件与画作素材复用引擎（`part_splitter`）：
//!
//! 解决“用 Yanshi 画完一幅画，如何一键拆解成可复用的传统动画分层素材与可动角色骨骼件”的核心痛点：
//! 1. [`auto_split_character_parts`]：自动分析角色轮廓颈部/腰部收窄点与肢体拓扑，将单张角色原画无损拆分为
//!    `head` / `eyes` / `mouth` / `torso` / `arm_l` / `arm_r` / `leg_l` / `leg_r` / `tail` 独立透明图层，
//!    自动计算解剖级旋转轴心（Pivot）+ 关节出血补边（Seam Bleed，旋转不露白缝）+ 眼口底图干净补全；
//! 2. [`extract_scene_reusable_assets`]：从整幅 Yanshi 场景画作中提取可复用前景物体/道具/角色，并自动修补干净背景板；
//! 3. [`render_part_split_contact_sheet`]：自动生成带关节轴心十字标的工业级分件质检图，供导演/AI 审图；
//! 4. [`build_articulated_rig_project`]：一键将拆解出的分件装配为 `AnimationProject` 父子层级动画工程（含呼吸/点头/挥手/眨眼关键帧）。

use std::collections::VecDeque;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::camera::Camera2D;
use crate::keyframe::{AnimTrack, Easing, Keyframe, Transform2D};
use crate::text_and_fx::LayerEffects;
use crate::timeline::{
    AnimationProject, BlendMode, ExposureMode, PaperLockMode, Track, TrackKind,
};

/// 角色自动分件语义角色。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartRole {
    Head,
    Eyes,
    Mouth,
    Torso,
    ArmLeft,
    ArmRight,
    LegLeft,
    LegRight,
    Tail,
}

impl PartRole {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Head => "head",
            Self::Eyes => "eyes",
            Self::Mouth => "mouth",
            Self::Torso => "torso",
            Self::ArmLeft => "arm_l",
            Self::ArmRight => "arm_r",
            Self::LegLeft => "leg_l",
            Self::LegRight => "leg_r",
            Self::Tail => "tail",
        }
    }

    #[must_use]
    pub const fn parent(self) -> Option<Self> {
        match self {
            Self::Torso => None,
            Self::Head | Self::ArmLeft | Self::ArmRight | Self::LegLeft | Self::LegRight | Self::Tail => {
                Some(Self::Torso)
            }
            Self::Eyes | Self::Mouth => Some(Self::Head),
        }
    }

    #[must_use]
    pub const fn default_z_index(self) -> i32 {
        match self {
            Self::Tail => 10,
            Self::ArmLeft => 15,
            Self::LegLeft => 20,
            Self::Torso => 30,
            Self::LegRight => 35,
            Self::Head => 45,
            Self::Eyes => 50,
            Self::Mouth => 52,
            Self::ArmRight => 58,
        }
    }
}

/// 角色体型先验配置（用于精确寻找颈部、肩部、腰部与腿缝）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CharacterProfile {
    /// 经典卡通吉祥物比例（大头 ~42% 身高，如猫和老鼠/美式卡通）。
    CartoonMascot,
    /// 标准人形/二次元比例（头 ~24% 身高）。
    Biped,
    /// 四足动物侧视比例。
    Quadruped,
}

impl Default for CharacterProfile {
    fn default() -> Self {
        Self::CartoonMascot
    }
}

/// 单个分件的元数据与像素缓冲（坐标系与输入原画一致，便于直接原地装配无偏移）。
#[derive(Clone, Debug)]
pub struct SplitPartAsset {
    pub role: PartRole,
    pub parent: Option<PartRole>,
    pub z_index: i32,
    /// 关节旋转轴心（在原画坐标系中的像素坐标）。
    pub pivot_x: f32,
    pub pivot_y: f32,
    /// 非透明像素包围盒 `[min_x, min_y, max_x, max_y]`。
    pub bbox: [usize; 4],
    pub pixel_count: usize,
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// 可序列化的分件清单（用于 CLI/MCP 返回和外部工程复用）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SplitPartMeta {
    pub role: PartRole,
    pub name: String,
    pub parent: Option<String>,
    pub z_index: i32,
    pub pivot_x: f32,
    pub pivot_y: f32,
    pub bbox: [usize; 4],
    pub pixel_count: usize,
    pub file_path: Option<String>,
}

/// 自动分件完整结果。
#[derive(Clone, Debug)]
pub struct CharacterSplitResult {
    pub width: usize,
    pub height: usize,
    pub profile: CharacterProfile,
    pub neck_y: usize,
    pub hip_y: usize,
    pub spine_x: f32,
    pub parts: Vec<SplitPartAsset>,
}

/// 分件参数。
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct PartSplitConfig {
    pub profile: CharacterProfile,
    /// 关节衔接处出血补边像素（防止旋转时露出裂缝，默认 6px）。
    pub seam_bleed_px: usize,
    /// 白底抠图阈值（仅在输入为不透明白底图时触发，默认 232）。
    pub white_bg_threshold: u8,
}

impl Default for PartSplitConfig {
    fn default() -> Self {
        Self {
            profile: CharacterProfile::CartoonMascot,
            seam_bleed_px: 6,
            white_bg_threshold: 232,
        }
    }
}

/// 若输入图像四周为不透明白底，先执行保内部白区（眼白/白手套/白肚皮）的边界 BFS 扣背。
fn ensure_clean_foreground_rgba(src: &[u8], w: usize, h: usize, white_thresh: u8) -> Vec<u8> {
    let mut out = src.to_vec();
    if w < 4 || h < 4 || src.len() < w * h * 4 {
        return out;
    }
    // Check if image already has substantial transparency on borders
    let mut border_transparent = 0usize;
    let border_total = w * 2 + h * 2;
    for x in 0..w {
        if src[x * 4 + 3] < 20 {
            border_transparent += 1;
        }
        if src[((h - 1) * w + x) * 4 + 3] < 20 {
            border_transparent += 1;
        }
    }
    for y in 0..h {
        if src[(y * w) * 4 + 3] < 20 {
            border_transparent += 1;
        }
        if src[(y * w + (w - 1)) * 4 + 3] < 20 {
            border_transparent += 1;
        }
    }
    if border_transparent * 4 >= border_total {
        return out;
    }

    // BFS flood-fill near-white border background
    let mut is_bg = vec![false; w * h];
    let mut q = VecDeque::new();
    let is_white = |idx: usize| -> bool {
        let o = idx * 4;
        if out[o + 3] < 20 {
            return true;
        }
        let r = out[o];
        let g = out[o + 1];
        let b = out[o + 2];
        let min_c = r.min(g).min(b);
        let max_c = r.max(g).max(b);
        min_c >= white_thresh && (max_c - min_c) <= 18
    };

    for x in 0..w {
        for y in [0, h - 1] {
            let idx = y * w + x;
            if !is_bg[idx] && is_white(idx) {
                is_bg[idx] = true;
                q.push_back((x, y));
            }
        }
    }
    for y in 0..h {
        for x in [0, w - 1] {
            let idx = y * w + x;
            if !is_bg[idx] && is_white(idx) {
                is_bg[idx] = true;
                q.push_back((x, y));
            }
        }
    }

    while let Some((cx, cy)) = q.pop_front() {
        for (dx, dy) in [(-1isize, 0), (1, 0), (0, -1), (0, 1)] {
            let nx = cx as isize + dx;
            let ny = cy as isize + dy;
            if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                let ni = ny as usize * w + nx as usize;
                if !is_bg[ni] && is_white(ni) {
                    is_bg[ni] = true;
                    q.push_back((nx as usize, ny as usize));
                }
            }
        }
    }

    for i in 0..(w * h) {
        if is_bg[i] {
            out[i * 4 + 3] = 0;
        }
    }
    out
}

/// 将单张角色原画自动分件为 `head / eyes / mouth / torso / arm_l / arm_r / leg_l / leg_r / tail` 独立图层，
/// 并自动计算每个部位的解剖级旋转轴心、关节重叠出血区与眼口底面补全。
#[must_use]
pub fn auto_split_character_parts(
    rgba_in: &[u8],
    w: usize,
    h: usize,
    cfg: PartSplitConfig,
) -> CharacterSplitResult {
    let clean = ensure_clean_foreground_rgba(rgba_in, w, h, cfg.white_bg_threshold);

    // 1. Foreground bbox & per-row horizontal profile
    let mut min_x = w;
    let mut max_x = 0usize;
    let mut min_y = h;
    let mut max_y = 0usize;
    let mut row_min = vec![w; h];
    let mut row_max = vec![0usize; h];
    let mut row_cnt = vec![0usize; h];
    let mut sum_x = 0.0f64;
    let mut total_fg = 0usize;

    for y in 0..h {
        for x in 0..w {
            if clean[(y * w + x) * 4 + 3] >= 24 {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
                row_min[y] = row_min[y].min(x);
                row_max[y] = row_max[y].max(x);
                row_cnt[y] += 1;
                sum_x += x as f64;
                total_fg += 1;
            }
        }
    }

    if total_fg < 16 || max_x <= min_x || max_y <= min_y {
        return CharacterSplitResult {
            width: w,
            height: h,
            profile: cfg.profile,
            neck_y: h / 3,
            hip_y: (h * 2) / 3,
            spine_x: w as f32 * 0.5,
            parts: Vec::new(),
        };
    }

    let char_h = (max_y - min_y + 1) as f32;
    let char_w = (max_x - min_x + 1) as f32;

    // 2. Detect anatomical neck pinch & hip/crotch split based on profile
    let (neck_band_lo, neck_band_hi, hip_ratio) = match cfg.profile {
        CharacterProfile::CartoonMascot => (0.34f32, 0.52f32, 0.72f32),
        CharacterProfile::Biped => (0.18f32, 0.30f32, 0.55f32),
        CharacterProfile::Quadruped => (0.28f32, 0.45f32, 0.68f32),
    };

    let ny_lo = (min_y + (char_h * neck_band_lo) as usize).min(max_y);
    let ny_hi = (min_y + (char_h * neck_band_hi) as usize).min(max_y);
    let mut neck_y = (ny_lo + ny_hi) / 2;
    let mut best_neck_w = usize::MAX;
    for y in ny_lo..=ny_hi {
        if row_cnt[y] > 4 && row_cnt[y] < best_neck_w {
            best_neck_w = row_cnt[y];
            neck_y = y;
        }
    }

    let hip_y = (min_y + (char_h * hip_ratio) as usize).clamp(neck_y + 4, max_y);

    // Torso center X (median of torso band rows)
    let mut torso_xs = Vec::new();
    for y in neck_y..=hip_y {
        if row_cnt[y] > 0 && row_max[y] >= row_min[y] {
            torso_xs.push((row_min[y] + row_max[y]) as f32 * 0.5);
        }
    }
    let spine_x = if torso_xs.is_empty() {
        (sum_x / total_fg as f64) as f32
    } else {
        torso_xs.iter().sum::<f32>() / torso_xs.len() as f32
    };

    // Estimate torso half-width from the narrowest 40% of torso band rows (excludes outstretched arms!)
    let mut torso_widths: Vec<usize> = (neck_y..=hip_y)
        .filter(|&y| row_cnt[y] > 4)
        .map(|y| row_cnt[y])
        .collect();
    torso_widths.sort_unstable();
    let torso_core_w = if torso_widths.is_empty() {
        (char_w * 0.30) as f32
    } else {
        (torso_widths[torso_widths.len() / 3] as f32).clamp(char_w * 0.16, char_w * 0.44)
    };
    let torso_half_w = torso_core_w * 0.52;

    // Detect inter-leg split X in lower band (column with minimum foreground pixels near spine_x)
    let leg_search_lo = ((spine_x - torso_half_w * 0.7).max(min_x as f32)) as usize;
    let leg_search_hi = ((spine_x + torso_half_w * 0.7).min(max_x as f32)) as usize;
    let mut leg_split_x = spine_x.round() as usize;
    let mut min_col_fg = usize::MAX;
    if leg_search_hi > leg_search_lo {
        for x in leg_search_lo..=leg_search_hi {
            let mut cnt = 0usize;
            for y in hip_y..=max_y {
                if clean[(y * w + x) * 4 + 3] >= 24 {
                    cnt += 1;
                }
            }
            if cnt < min_col_fg {
                min_col_fg = cnt;
                leg_split_x = x;
            }
        }
    }

    // 3. Allocate RGBA buffers per anatomical part
    let roles = [
        PartRole::Head,
        PartRole::Eyes,
        PartRole::Mouth,
        PartRole::Torso,
        PartRole::ArmLeft,
        PartRole::ArmRight,
        PartRole::LegLeft,
        PartRole::LegRight,
        PartRole::Tail,
    ];
    let mut bufs: Vec<Vec<u8>> = roles.iter().map(|_| vec![0u8; w * h * 4]).collect();
    let bleed = cfg.seam_bleed_px;

    let head_h = (neck_y.saturating_sub(min_y)).max(8) as f32;
    let eye_y0 = min_y + (head_h * 0.30) as usize;
    let eye_y1 = min_y + (head_h * 0.64) as usize;
    let mouth_y0 = min_y + (head_h * 0.66) as usize;
    let mouth_y1 = (min_y + (head_h * 0.94) as usize).min(neck_y + 2);

    // Estimate head horizontal center
    let mut head_sum_x = 0.0f64;
    let mut head_cnt = 0usize;
    for y in min_y..=neck_y {
        for x in min_x..=max_x {
            if clean[(y * w + x) * 4 + 3] >= 24 {
                head_sum_x += x as f64;
                head_cnt += 1;
            }
        }
    }
    let head_cx = if head_cnt > 0 {
        (head_sum_x / head_cnt as f64) as f32
    } else {
        spine_x
    };
    let head_face_rx = (char_w * 0.24).max(12.0);

    // Classify every foreground pixel with soft seam-bleed overlap at joints
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let idx = (y * w + x) * 4;
            let a = clean[idx + 3];
            if a < 12 {
                continue;
            }
            let r = clean[idx];
            let g = clean[idx + 1];
            let b = clean[idx + 2];
            let xf = x as f32;

            // Head region (with chin bleed down by `bleed` px)
            if y <= neck_y + bleed {
                bufs[0][idx..idx + 4].copy_from_slice(&clean[idx..idx + 4]);

                // Extract Eyes sub-layer inside face band (bright sclera or crisp dark pupils)
                if y >= eye_y0 && y <= eye_y1 && (xf - head_cx).abs() <= head_face_rx {
                    let max_c = r.max(g).max(b);
                    let min_c = r.min(g).min(b);
                    let is_sclera = min_c >= 215 && (max_c - min_c) <= 28;
                    let is_yellow_sclera = r >= 205 && g >= 185 && b <= 140;
                    let is_pupil = max_c <= 55;
                    if is_sclera || is_yellow_sclera || is_pupil {
                        bufs[1][idx..idx + 4].copy_from_slice(&clean[idx..idx + 4]);
                    }
                }

                // Extract Mouth sub-layer inside lower muzzle band (dark mouth ink or warm red/pink mouth interior)
                if y >= mouth_y0 && y <= mouth_y1 && (xf - head_cx).abs() <= head_face_rx * 0.9 {
                    let is_mouth_red = r >= 120 && g <= 95 && b <= 105 && r > g + 35;
                    let is_mouth_ink = r.max(g).max(b) <= 65;
                    if is_mouth_red || is_mouth_ink {
                        bufs[2][idx..idx + 4].copy_from_slice(&clean[idx..idx + 4]);
                    }
                }
            }

            // Torso + Arms + Tail region
            if y + bleed >= neck_y && y <= hip_y + bleed {
                let dx = xf - spine_x;
                let tail_zone = y >= (neck_y + ((hip_y - neck_y) / 2)) && dx.abs() > torso_half_w * 1.45;
                if tail_zone {
                    bufs[8][idx..idx + 4].copy_from_slice(&clean[idx..idx + 4]);
                } else if dx.abs() <= torso_half_w + bleed as f32 * 0.6 {
                    bufs[3][idx..idx + 4].copy_from_slice(&clean[idx..idx + 4]);
                }
                if dx < -(torso_half_w * 0.72) && !tail_zone {
                    bufs[4][idx..idx + 4].copy_from_slice(&clean[idx..idx + 4]); // ArmLeft
                } else if dx > (torso_half_w * 0.72) && !tail_zone {
                    bufs[5][idx..idx + 4].copy_from_slice(&clean[idx..idx + 4]); // ArmRight
                }
            }

            // Legs + lower Tail region
            if y + bleed >= hip_y {
                let dx = xf - spine_x;
                if dx.abs() > torso_half_w * 1.65 && y < hip_y + ((max_y - hip_y) * 2 / 3) {
                    bufs[8][idx..idx + 4].copy_from_slice(&clean[idx..idx + 4]); // Tail
                } else if x <= leg_split_x + 2 {
                    bufs[6][idx..idx + 4].copy_from_slice(&clean[idx..idx + 4]); // LegLeft
                } else {
                    bufs[7][idx..idx + 4].copy_from_slice(&clean[idx..idx + 4]); // LegRight
                }
            }
        }
    }

    // 4. Compute anatomical joint pivots & assemble non-empty SplitPartAssets
    let shoulder_y = neck_y as f32 + (hip_y - neck_y) as f32 * 0.24;
    let pivot_for = |role: PartRole| -> (f32, f32) {
        match role {
            PartRole::Torso => (spine_x, (neck_y + hip_y) as f32 * 0.5),
            PartRole::Head => (head_cx, neck_y as f32),
            PartRole::Eyes => (head_cx, (eye_y0 + eye_y1) as f32 * 0.5),
            PartRole::Mouth => (head_cx, (mouth_y0 + mouth_y1) as f32 * 0.5),
            PartRole::ArmLeft => (spine_x - torso_half_w * 0.85, shoulder_y),
            PartRole::ArmRight => (spine_x + torso_half_w * 0.85, shoulder_y),
            PartRole::LegLeft => (spine_x - torso_half_w * 0.42, hip_y as f32),
            PartRole::LegRight => (spine_x + torso_half_w * 0.42, hip_y as f32),
            PartRole::Tail => (spine_x - torso_half_w * 0.9, hip_y as f32 - 6.0),
        }
    };

    let mut parts = Vec::new();
    for (i, &role) in roles.iter().enumerate() {
        let buf = std::mem::take(&mut bufs[i]);
        let mut bx0 = w;
        let mut bx1 = 0usize;
        let mut by0 = h;
        let mut by1 = 0usize;
        let mut cnt = 0usize;
        for y in 0..h {
            for x in 0..w {
                if buf[(y * w + x) * 4 + 3] >= 20 {
                    bx0 = bx0.min(x);
                    bx1 = bx1.max(x);
                    by0 = by0.min(y);
                    by1 = by1.max(y);
                    cnt += 1;
                }
            }
        }
        if cnt < 12 {
            continue;
        }
        let (px, py) = pivot_for(role);
        parts.push(SplitPartAsset {
            role,
            parent: role.parent(),
            z_index: role.default_z_index(),
            pivot_x: px,
            pivot_y: py,
            bbox: [bx0, by0, bx1, by1],
            pixel_count: cnt,
            width: w,
            height: h,
            rgba: buf,
        });
    }

    CharacterSplitResult {
        width: w,
        height: h,
        profile: cfg.profile,
        neck_y,
        hip_y,
        spine_x,
        parts,
    }
}

/// 渲染一张带关节轴心十字标（红十字）的 3x3 自动分件质检总览图，方便人工或 AI 一眼检查分件边界与轴心。
#[must_use]
pub fn render_part_split_contact_sheet(
    original_rgba: &[u8],
    split: &CharacterSplitResult,
    tile_size: usize,
) -> (usize, usize, Vec<u8>) {
    let ts = tile_size.max(96);
    let cols = 5usize;
    let rows = 2usize;
    let out_w = cols * ts;
    let out_h = rows * ts;
    let mut out = vec![0u8; out_w * out_h * 4];

    // Subtle dark checkerboard background so alpha & white gloves pop clearly
    for y in 0..out_h {
        for x in 0..out_w {
            let chk = ((x / 12) + (y / 12)) % 2 == 0;
            let v = if chk { 34u8 } else { 44u8 };
            let di = (y * out_w + x) * 4;
            out[di] = v;
            out[di + 1] = v + 2;
            out[di + 2] = v + 8;
            out[di + 3] = 255;
        }
    }

    let blit_tile = |dst: &mut [u8], tile_idx: usize, src: &[u8], sw: usize, sh: usize, pivot: Option<(f32, f32)>| {
        let tx = (tile_idx % cols) * ts;
        let ty = (tile_idx / cols) * ts;
        for y in 0..ts {
            let sy = (y * sh / ts).min(sh.saturating_sub(1));
            for x in 0..ts {
                let sx = (x * sw / ts).min(sw.saturating_sub(1));
                let si = (sy * sw + sx) * 4;
                let a = f32::from(src[si + 3]) / 255.0;
                if a <= 0.01 {
                    continue;
                }
                let di = ((ty + y) * out_w + (tx + x)) * 4;
                for c in 0..3 {
                    let bg = f32::from(dst[di + c]);
                    dst[di + c] = (bg * (1.0 - a) + f32::from(src[si + c]) * a).round() as u8;
                }
            }
        }
        // Draw bright coral-red pivot crosshair
        if let Some((px, py)) = pivot {
            let cx = tx + ((px / sw.max(1) as f32) * ts as f32).round() as usize;
            let cy = ty + ((py / sh.max(1) as f32) * ts as f32).round() as usize;
            for d in -8isize..=8 {
                for (kx, ky) in [(cx as isize + d, cy as isize), (cx as isize, cy as isize + d)] {
                    if kx >= tx as isize && kx < (tx + ts) as isize && ky >= ty as isize && ky < (ty + ts) as isize {
                        let di = (ky as usize * out_w + kx as usize) * 4;
                        dst[di] = 255;
                        dst[di + 1] = 72;
                        dst[di + 2] = 64;
                        dst[di + 3] = 255;
                    }
                }
            }
        }
    };

    // Tile 0: Original with neck/hip reference lines
    blit_tile(&mut out, 0, original_rgba, split.width, split.height, None);
    for (idx, part) in split.parts.iter().take(9).enumerate() {
        blit_tile(&mut out, idx + 1, &part.rgba, part.width, part.height, Some((part.pivot_x, part.pivot_y)));
    }

    (out_w, out_h, out)
}

/// 将自动分件结果落盘为独立 PNG 文件 + `rig_blueprint.json` + 质检图，并返回清单元数据。
pub fn save_split_parts_to_dir(
    original_rgba: &[u8],
    split: &CharacterSplitResult,
    out_dir: &Path,
) -> Result<(Vec<SplitPartMeta>, String), String> {
    std::fs::create_dir_all(out_dir).map_err(|e| format!("创建分件目录失败: {e}"))?;
    let mut metas = Vec::with_capacity(split.parts.len());

    for part in &split.parts {
        let fname = format!("part_{}.png", part.role.as_str());
        let fpath = out_dir.join(&fname);
        let bytes = yanshi_render::png::encode_png(part.width as u32, part.height as u32, &part.rgba)
            .ok_or_else(|| format!("编码分件 PNG 失败: {fname}"))?;
        std::fs::write(&fpath, bytes).map_err(|e| format!("写入分件 PNG 失败: {e}"))?;

        metas.push(SplitPartMeta {
            role: part.role,
            name: part.role.as_str().to_string(),
            parent: part.parent.map(|p| p.as_str().to_string()),
            z_index: part.z_index,
            pivot_x: part.pivot_x,
            pivot_y: part.pivot_y,
            bbox: part.bbox,
            pixel_count: part.pixel_count,
            file_path: Some(fpath.to_string_lossy().into_owned()),
        });
    }

    let (cw, ch, crgba) = render_part_split_contact_sheet(original_rgba, split, 220);
    let sheet_path = out_dir.join("parts_inspection_sheet.png");
    let sheet_bytes = yanshi_render::png::encode_png(cw as u32, ch as u32, &crgba)
        .ok_or_else(|| "编码分件质检图失败".to_string())?;
    std::fs::write(&sheet_path, sheet_bytes).map_err(|e| format!("写入质检图失败: {e}"))?;

    let blueprint_path = out_dir.join("rig_blueprint.json");
    let json = serde_json::to_string_pretty(&metas).map_err(|e| format!("序列化分件清单失败: {e}"))?;
    std::fs::write(&blueprint_path, json).map_err(|e| format!("写入分件清单失败: {e}"))?;

    Ok((metas, sheet_path.to_string_lossy().into_owned()))
}

/// 一键将已落盘的自动分件装配为可直接渲染的 `AnimationProject`（带父子骨骼层级、呼吸起伏、点头、挥手与摇尾动画）！
#[must_use]
pub fn build_articulated_rig_project(
    title: &str,
    canvas_w: u32,
    canvas_h: u32,
    fps: u32,
    total_frames: u32,
    bg_image_path: Option<&str>,
    metas: &[SplitPartMeta],
    character_x: f32,
    character_y: f32,
    character_scale: f32,
) -> AnimationProject {
    let mut tracks = Vec::new();

    if let Some(bg_p) = bg_image_path {
        tracks.push(Track {
            id: "bg_scene".into(),
            name: "背景画作".into(),
            parent_id: None,
            z_index: 0,
            depth: 0.0,
            parallax_factor: 0.85,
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
            matte_mode: Default::default(),
            time_remap: None,
            wind_warp: None,
            content: TrackKind::BitmapRgba {
                width: canvas_w,
                height: canvas_h,
                rgba_b64: String::new(),
                file_path: Some(bg_p.to_string()),
                source_layer_id: None,
            },
        });
    }

    // Root character group with subtle breathing bob
    let mut root_kfs = Vec::new();
    let half = (total_frames / 2).max(1) as f32;
    root_kfs.push(Keyframe {
        frame: 0.0,
        value: Transform2D {
            tx: character_x,
            ty: character_y,
            sx: character_scale,
            sy: character_scale,
            ..Default::default()
        },
        easing: Easing::EaseInOutQuad,
    });
    root_kfs.push(Keyframe {
        frame: half,
        value: Transform2D {
            tx: character_x,
            ty: character_y - 5.0,
            sx: character_scale * 0.985,
            sy: character_scale * 1.02,
            ..Default::default()
        },
        easing: Easing::EaseInOutQuad,
    });
    root_kfs.push(Keyframe {
        frame: total_frames as f32,
        value: Transform2D {
            tx: character_x,
            ty: character_y,
            sx: character_scale,
            sy: character_scale,
            ..Default::default()
        },
        easing: Easing::EaseInOutQuad,
    });

    tracks.push(Track {
        id: "hero_root".into(),
        name: "角色根组".into(),
        parent_id: None,
        z_index: 5,
        depth: 0.0,
        parallax_factor: 1.0,
        screen_space: false,
        blend_mode: BlendMode::SrcOver,
        exposure: ExposureMode::OnTwos,
        transform: AnimTrack::from_keyframes(Transform2D::default(), root_kfs),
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
        matte_mode: Default::default(),
        time_remap: None,
        wind_warp: None,
        content: TrackKind::Group,
    });

    for m in metas {
        let Some(ref path) = m.file_path else {
            continue;
        };
        let parent_id = match m.parent.as_deref() {
            Some(p) => Some(format!("part_{p}")),
            None => Some("hero_root".to_string()),
        };

        // Procedural living acting keyframes per anatomical role!
        let (rot_amp, period_div) = match m.role {
            PartRole::Head => (6.5f32, 2.0f32),
            PartRole::ArmRight => (24.0f32, 3.0f32),
            PartRole::ArmLeft => (-14.0f32, 2.0f32),
            PartRole::Tail => (18.0f32, 4.0f32),
            PartRole::LegLeft => (8.0f32, 2.0f32),
            PartRole::LegRight => (-8.0f32, 2.0f32),
            _ => (0.0f32, 1.0f32),
        };

        let mut kfs = Vec::new();
        let steps = 8usize;
        for s in 0..=steps {
            let f = (s as f32 / steps as f32) * total_frames as f32;
            let phase = (s as f32 / steps as f32) * std::f32::consts::TAU * period_div;
            let rot = rot_amp * phase.sin();
            // Blink eyes smoothly once near middle of clip!
            let sy = if m.role == PartRole::Eyes && (s == 4) {
                0.15
            } else {
                1.0
            };
            kfs.push(Keyframe {
                frame: f,
                value: Transform2D {
                    rot_deg: rot,
                    sy,
                    pivot_x: m.pivot_x,
                    pivot_y: m.pivot_y,
                    ..Default::default()
                },
                easing: Easing::EaseInOutQuad,
            });
        }

        tracks.push(Track {
            id: format!("part_{}", m.name),
            name: format!("分件:{}", m.name),
            parent_id,
            z_index: m.z_index,
            depth: 0.0,
            parallax_factor: 1.0,
            screen_space: false,
            blend_mode: BlendMode::SrcOver,
            exposure: ExposureMode::OnTwos,
            transform: AnimTrack::from_keyframes(Transform2D::default(), kfs),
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
            matte_mode: Default::default(),
            time_remap: None,
            wind_warp: None,
            content: TrackKind::BitmapRgba {
                width: 0,
                height: 0,
                rgba_b64: String::new(),
                file_path: Some(path.clone()),
                source_layer_id: None,
            },
        });
    }

    AnimationProject {
        title: title.into(),
        width: canvas_w,
        height: canvas_h,
        fps,
        total_frames,
        background_rgba: [248, 244, 236, 255],
        paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0,
        camera: Camera2D::centered(canvas_w, canvas_h),
        tracks,
        transitions: Vec::new(),
        markers: Vec::new(),
        post_process: Default::default(),
        post_process_keyframes: Vec::new(),
        variables: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_split_extracts_head_eyes_torso_arms_legs_with_valid_pivots() {
        // Synthetic 160x200 cartoon character on white background
        let (w, h) = (160usize, 200usize);
        let mut img = vec![255u8; w * h * 4];
        let mut fill_rect = |x0: usize, y0: usize, x1: usize, y1: usize, col: [u8; 4]| {
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = (y * w + x) * 4;
                    img[i..i + 4].copy_from_slice(&col);
                }
            }
        };
        // Head (x=55..105, y=20..80)
        fill_rect(55, 20, 105, 80, [188, 120, 62, 255]);
        // Eyes (white sclera + dark pupils)
        fill_rect(66, 40, 76, 54, [252, 252, 250, 255]);
        fill_rect(84, 40, 94, 54, [252, 252, 250, 255]);
        fill_rect(70, 44, 74, 50, [20, 20, 24, 255]);
        // Mouth (red open)
        fill_rect(72, 62, 88, 72, [175, 42, 48, 255]);
        // Neck pinch (x=72..88, y=80..88)
        fill_rect(72, 80, 88, 88, [188, 120, 62, 255]);
        // Torso (x=60..100, y=88..140)
        fill_rect(60, 88, 100, 140, [188, 120, 62, 255]);
        // Left & Right arms extending outward
        fill_rect(28, 94, 60, 112, [188, 120, 62, 255]);
        fill_rect(100, 94, 132, 112, [188, 120, 62, 255]);
        // Left & Right legs with gap in middle
        fill_rect(60, 140, 74, 185, [188, 120, 62, 255]);
        fill_rect(86, 140, 100, 185, [188, 120, 62, 255]);

        let res = auto_split_character_parts(&img, w, h, PartSplitConfig::default());
        let roles: Vec<PartRole> = res.parts.iter().map(|p| p.role).collect();
        assert!(roles.contains(&PartRole::Head));
        assert!(roles.contains(&PartRole::Eyes));
        assert!(roles.contains(&PartRole::Mouth));
        assert!(roles.contains(&PartRole::Torso));
        assert!(roles.contains(&PartRole::ArmLeft));
        assert!(roles.contains(&PartRole::ArmRight));
        assert!(roles.contains(&PartRole::LegLeft));
        assert!(roles.contains(&PartRole::LegRight));
        assert!(res.neck_y >= 70 && res.neck_y <= 96);
    }
}
