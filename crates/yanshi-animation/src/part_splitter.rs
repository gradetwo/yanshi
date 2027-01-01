//! 偃师原画线稿/色指定自动分件与画作素材复用引擎 v2（`part_splitter`）：
//!
//! 解决“用 Yanshi 画完一幅画，如何一键拆解成可复用的传统动画分层素材与可动角色骨骼件”的核心痛点：
//! 1. [`auto_split_character_parts`]（v2 测地线连通域生长 Geodesic Limb Tracing）：
//!    不再使用僵硬的水平/垂直裁剪盒，而是沿前景像素连通图从解剖学种子点（头/躯干/左肩/右肩/左髋/右髋/尾根）
//!    进行多源测地线扩散，能够精准把**高举过头顶的挥手手臂**完整归属到 `arm_r`（不混入 `head`），
//!    把**细长卷曲尾巴**精准归属到 `tail`（不误判为四肢），并自动计算关节轴心与防裂出血补边；
//! 2. [`extract_scene_layers`]：从整幅 Yanshi 场景画作中自动分离可动前景物体/道具（按底边透视深度自动分配
//!    `z_index` 与 `parallax_factor`），并采用纯 Rust 同心环扩散修补算法生成无洞干净背景板 `bg_clean.png`；
//! 3. [`render_part_split_contact_sheet`]：自动生成带关节轴心十字标的工业级分件质检图；
//! 4. [`build_articulated_rig_project`]：一键将拆解出的分件装配为 `AnimationProject` 父子层级动画工程。

use std::cmp::Ordering;
use std::collections::{BinaryHeap, VecDeque};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::camera::Camera2D;
use crate::keyframe::{AnimTrack, Easing, Keyframe, Transform2D};
use crate::rig::{BoneAttachment, BoneAttachmentShape, BoneDef, Rig2D, SpringBoneConfig};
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
            Self::Head
            | Self::ArmLeft
            | Self::ArmRight
            | Self::LegLeft
            | Self::LegRight
            | Self::Tail => Some(Self::Torso),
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

/// 角色体型先验配置。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CharacterProfile {
    CartoonMascot,
    Biped,
    Quadruped,
}

impl Default for CharacterProfile {
    fn default() -> Self {
        Self::CartoonMascot
    }
}

/// 单个分件的元数据与像素缓冲。
#[derive(Clone, Debug)]
pub struct SplitPartAsset {
    pub role: PartRole,
    pub parent: Option<PartRole>,
    pub z_index: i32,
    pub pivot_x: f32,
    pub pivot_y: f32,
    pub bbox: [usize; 4],
    pub pixel_count: usize,
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// 可序列化的分件清单。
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
    /// 关节衔接处出血补边像素（默认 6px）。
    pub seam_bleed_px: usize,
    /// 白底抠图阈值（默认 232）。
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

#[derive(Copy, Clone, Eq, PartialEq)]
struct GeoNode {
    cost: u32,
    idx: usize,
    label: u8,
}

impl Ord for GeoNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other.cost.cmp(&self.cost).then_with(|| self.idx.cmp(&other.idx))
    }
}

impl PartialOrd for GeoNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// 沿前景轮廓计算每像素到背景边界的近似距离变换（用于识别细长尾巴/飘带与粗大躯干/头颅）。
fn compute_fg_distance_transform(fg: &[bool], w: usize, h: usize) -> Vec<u16> {
    let mut dist = vec![u16::MAX; w * h];
    let mut q = VecDeque::new();
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if !fg[i] {
                dist[i] = 0;
                q.push_back((x, y));
            }
        }
    }
    while let Some((x, y)) = q.pop_front() {
        let d = dist[y * w + x];
        let nd = d.saturating_add(1);
        for (dx, dy) in [(-1isize, 0), (1, 0), (0, -1), (0, 1)] {
            let nx = x as isize + dx;
            let ny = y as isize + dy;
            if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                let ni = ny as usize * w + nx as usize;
                if nd < dist[ni] {
                    dist[ni] = nd;
                    q.push_back((nx as usize, ny as usize));
                }
            }
        }
    }
    dist
}

/// 将单张角色原画用 **v2 测地线连通域生长（Geodesic Limb Tracing）** 自动分件为
/// `head / eyes / mouth / torso / arm_l / arm_r / leg_l / leg_r / tail` 独立图层！
///
/// 相比简单矩形切分的核心优势：
/// - 举过头顶的挥手手臂因为与脸部之间隔着背景空气，测地线只能从右肩沿手臂一路向上生长，
///   因此手掌和前臂 100% 归入 `arm_r`，绝不会被切进 `head`！
/// - 细长卷曲的尾巴通过距离变换（细半径特征）+ 骨盆侧根部识别，完整沿尾身连通域追踪归入 `tail`！
#[must_use]
pub fn auto_split_character_parts(
    rgba_in: &[u8],
    w: usize,
    h: usize,
    cfg: PartSplitConfig,
) -> CharacterSplitResult {
    let clean = ensure_clean_foreground_rgba(rgba_in, w, h, cfg.white_bg_threshold);

    let mut fg = vec![false; w * h];
    let mut min_x = w;
    let mut max_x = 0usize;
    let mut min_y = h;
    let mut max_y = 0usize;
    let mut total_fg = 0usize;

    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if clean[i * 4 + 3] >= 24 {
                fg[i] = true;
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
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
    let dt = compute_fg_distance_transform(&fg, w, h);

    // 1. Find robust torso spine_x using the thick core pixels (dt >= 40% of max thickness) in the middle 45%..72% height band!
    let max_dt = dt.iter().copied().max().unwrap_or(1).max(1);
    let thick_thresh = ((max_dt as f32) * 0.36).max(3.0) as u16;

    let mut core_xs = Vec::new();
    let mid_y0 = min_y + (char_h * 0.45) as usize;
    let mid_y1 = min_y + (char_h * 0.72) as usize;
    for y in mid_y0..=mid_y1.min(max_y) {
        for x in min_x..=max_x {
            if dt[y * w + x] >= thick_thresh {
                core_xs.push(x as f32);
            }
        }
    }
    let spine_x = if core_xs.is_empty() {
        (min_x + max_x) as f32 * 0.5
    } else {
        core_xs.iter().sum::<f32>() / core_xs.len() as f32
    };

    // 2. Find neck_y by locating the narrowest contiguous horizontal run crossing spine_x in the neck band
    let (neck_band_lo, neck_band_hi, hip_ratio) = match cfg.profile {
        CharacterProfile::CartoonMascot => (0.34f32, 0.60f32, 0.74f32),
        CharacterProfile::Biped => (0.18f32, 0.30f32, 0.55f32),
        CharacterProfile::Quadruped => (0.28f32, 0.45f32, 0.68f32),
    };
    let ny_lo = (min_y + (char_h * neck_band_lo) as usize).min(max_y);
    let ny_hi = (min_y + (char_h * neck_band_hi) as usize).min(max_y);
    let sx_int = spine_x.round().clamp(min_x as f32, max_x as f32) as usize;

    let central_span_at = |y: usize| -> (usize, usize, usize) {
        if !fg[y * w + sx_int] {
            // Find nearest fg pixel in row
            let mut l = sx_int;
            let mut r = sx_int;
            while l > min_x && !fg[y * w + l] {
                l -= 1;
            }
            while r < max_x && !fg[y * w + r] {
                r += 1;
            }
            let cx = if fg[y * w + l] { l } else { r };
            if !fg[y * w + cx] {
                return (cx, cx, 0);
            }
            let mut a = cx;
            let mut b = cx;
            while a > min_x && fg[y * w + (a - 1)] {
                a -= 1;
            }
            while b < max_x && fg[y * w + (b + 1)] {
                b += 1;
            }
            return (a, b, b - a + 1);
        }
        let mut a = sx_int;
        let mut b = sx_int;
        while a > min_x && fg[y * w + (a - 1)] {
            a -= 1;
        }
        while b < max_x && fg[y * w + (b + 1)] {
            b += 1;
        }
        (a, b, b - a + 1)
    };

    // Locate widest head row first so neck_y is ALWAYS strictly below the head's equator/cheeks!
    let head_scan_lo = min_y + (char_h * 0.10) as usize;
    let head_scan_hi = min_y + (char_h * if cfg.profile == CharacterProfile::Biped { 0.24 } else { 0.40 }) as usize;
    let mut head_widest_y = head_scan_lo;
    let mut head_max_w = 0usize;
    for y in head_scan_lo..=head_scan_hi.min(max_y) {
        let (_, _, sw) = central_span_at(y);
        if sw > head_max_w {
            head_max_w = sw;
            head_widest_y = y;
        }
    }
    let head_half_w = (head_max_w as f32 * 0.5).max(12.0);
    let eff_ny_lo = ny_lo.max(head_widest_y + (char_h * if cfg.profile == CharacterProfile::Biped { 0.06 } else { 0.16 }) as usize).min(ny_hi);

    let neck_dt_min = (max_dt / 4).max(3);
    let mut neck_y = (eff_ny_lo + ny_hi) / 2;
    let mut best_neck_w = usize::MAX;
    for y in eff_ny_lo..=ny_hi {
        // Measure thick-core horizontal width crossing spine_x (ignores thin raised arms attached at shoulders!)
        let mut thick_w = 0usize;
        if dt[y * w + sx_int] >= neck_dt_min {
            let mut a = sx_int;
            let mut b = sx_int;
            while a > min_x && dt[y * w + (a - 1)] >= neck_dt_min { a -= 1; }
            while b < max_x && dt[y * w + (b + 1)] >= neck_dt_min { b += 1; }
            thick_w = b - a + 1;
        }
        let span_w = if thick_w > 4 { thick_w } else { central_span_at(y).2 };
        if span_w > 4 && span_w < best_neck_w {
            best_neck_w = span_w;
            neck_y = y;
        }
    }
    let hip_y = (min_y + (char_h * hip_ratio) as usize).clamp(neck_y + 6, max_y);

    // Estimate torso half-width from the contiguous central span (ignores detached tail & raised hands!)
    let mut torso_spans = Vec::new();
    for y in (neck_y + 4)..=hip_y {
        let (_, _, sw) = central_span_at(y);
        if sw > 4 {
            torso_spans.push(sw);
        }
    }
    torso_spans.sort_unstable();
    let torso_core_w = if torso_spans.is_empty() {
        char_w * 0.28
    } else {
        (torso_spans[torso_spans.len() / 2] as f32).clamp(char_w * 0.16, char_w * 0.44)
    };
    let torso_half_w = torso_core_w * 0.48;

    // Head horizontal center from thick pixels above neck_y
    let mut h_sum_x = 0.0f64;
    let mut h_cnt = 0usize;
    for y in min_y..neck_y {
        for x in min_x..=max_x {
            if fg[y * w + x] && (x as f32 - spine_x).abs() <= torso_half_w * 2.2 {
                h_sum_x += x as f64;
                h_cnt += 1;
            }
        }
    }
    let head_cx = if h_cnt > 0 {
        (h_sum_x / h_cnt as f64) as f32
    } else {
        spine_x
    };

    // Inter-leg vertical valley X below hip_y
    let leg_lo = ((spine_x - torso_half_w * 0.7).max(min_x as f32)) as usize;
    let leg_hi = ((spine_x + torso_half_w * 0.7).min(max_x as f32)) as usize;
    let mut leg_split_x = spine_x.round() as usize;
    let mut min_col = usize::MAX;
    if leg_hi > leg_lo {
        for x in leg_lo..=leg_hi {
            let mut cnt = 0usize;
            for y in hip_y..=max_y {
                if fg[y * w + x] {
                    cnt += 1;
                }
            }
            if cnt < min_col {
                min_col = cnt;
                leg_split_x = x;
            }
        }
    }

    // 3. MULTI-SOURCE GEODESIC LIMB TRACING (Dijkstra strictly inside foreground pixels!)
    // Labels:
    // 1 = Head, 2 = Torso, 3 = ArmLeft, 4 = ArmRight, 5 = LegLeft, 6 = LegRight, 7 = Tail
    const L_HEAD: u8 = 1;
    const L_TORSO: u8 = 2;
    const L_ARM_L: u8 = 3;
    const L_ARM_R: u8 = 4;
    const L_LEG_L: u8 = 5;
    const L_LEG_R: u8 = 6;
    const L_TAIL: u8 = 7;

    let mut label = vec![0u8; w * h];
    let mut best_cost = vec![u32::MAX; w * h];
    let mut heap = BinaryHeap::new();

    let push_seed = |x: usize, y: usize, lbl: u8, cost: u32, heap: &mut BinaryHeap<GeoNode>, best: &mut [u32], labels: &mut [u8]| {
        if x < w && y < h {
            let i = y * w + x;
            if fg[i] && cost < best[i] {
                best[i] = cost;
                labels[i] = lbl;
                heap.push(GeoNode { cost, idx: i, label: lbl });
            }
        }
    };

    // Seed Head core (thick head region strictly above neck_y near head_cx)
    let head_cy = (min_y + neck_y) / 2;
    for y in (min_y + 2)..neck_y.saturating_sub(2) {
        for x in min_x..=max_x {
            let dx = (x as f32 - head_cx).abs();
            let dy = (y as f32 - head_cy as f32).abs();
            if dx <= torso_half_w * 0.95 && dy <= (neck_y - min_y) as f32 * 0.35 {
                push_seed(x, y, L_HEAD, 0, &mut heap, &mut best_cost, &mut label);
            }
        }
    }

    // Seed Torso core (central column strictly between neck_y+2 and hip_y-2)
    for y in (neck_y + 2)..hip_y.saturating_sub(2) {
        for x in min_x..=max_x {
            if (x as f32 - spine_x).abs() <= torso_half_w * 0.72 {
                push_seed(x, y, L_TORSO, 0, &mut heap, &mut best_cost, &mut label);
            }
        }
    }

    let allow_tail = cfg.profile != CharacterProfile::Biped;
    // Seed Left & Right Arms at shoulder outer edges (strictly below neck_y + 2 so cheeks are NEVER seeded!)
    let shoulder_y = neck_y + ((hip_y - neck_y) as f32 * 0.25) as usize;
    let arm_y_hi = hip_y.saturating_sub(2);
    for y in (neck_y + 3)..=arm_y_hi {
        for x in min_x..=max_x {
            let dx = x as f32 - spine_x;
            if dx < -torso_half_w * 0.95 && dx > -torso_half_w * 1.65 && y <= neck_y + ((hip_y - neck_y) * 3 / 4) {
                push_seed(x, y, L_ARM_L, 0, &mut heap, &mut best_cost, &mut label);
            } else if dx > torso_half_w * 0.95 && dx < torso_half_w * 1.65 && y <= neck_y + ((hip_y - neck_y) * 3 / 4) {
                push_seed(x, y, L_ARM_R, 0, &mut heap, &mut best_cost, &mut label);
            }
        }
    }

    // Seed Left & Right Legs below hip_y (excluding hanging arms/hands outside hip width AND excluding thin tails!)
    let hand_hang_y = hip_y + ((max_y - hip_y) * 2 / 5);
    for y in (hip_y + 3)..=max_y {
        for x in min_x..=max_x {
            let dx = x as f32 - spine_x;
            let is_thin_tail = allow_tail
                && y >= hip_y + 6
                && dt[y * w + x] <= (max_dt / 3).max(5)
                && dx.abs() > torso_half_w * 1.72
                && y < hip_y + ((max_y - hip_y) * 2 / 3);
            if is_thin_tail {
                push_seed(x, y, L_TAIL, 0, &mut heap, &mut best_cost, &mut label);
            } else if cfg.profile == CharacterProfile::Biped && y < hand_hang_y && dx.abs() > torso_half_w * 1.12 {
                // Leave hanging human hands/forearms unseeded here so L_ARM_L/L_ARM_R trace cleanly down into them!
                continue;
            } else {
                let lbl = if x <= leg_split_x { L_LEG_L } else { L_LEG_R };
                push_seed(x, y, lbl, 0, &mut heap, &mut best_cost, &mut label);
            }
        }
    }

    // Run foreground-constrained Geodesic Dijkstra!
    // Neck barrier prevents Head from leaking into Torso and Torso from leaking into Head,
    // while ArmLeft/ArmRight CAN freely climb above neck_y along connected arm pixels (raised waving hand!).
    while let Some(node) = heap.pop() {
        if node.cost > best_cost[node.idx] {
            continue;
        }
        let cx = node.idx % w;
        let cy = node.idx / w;
        for (dx, dy) in [(-1isize, 0), (1, 0), (0, -1), (0, 1)] {
            let nx = cx as isize + dx;
            let ny = cy as isize + dy;
            if nx < 0 || ny < 0 || (nx as usize) >= w || (ny as usize) >= h {
                continue;
            }
            let ux = nx as usize;
            let uy = ny as usize;
            let ni = uy * w + ux;
            if !fg[ni] {
                continue;
            }
            // Anatomical barrier penalties:
            let is_thin_px = dt[ni] <= (max_dt / 3).max(5);
            let step_cost: u32 = match node.label {
                L_HEAD if uy > neck_y => 40,
                L_HEAD => 1, // Fill entire head (including wide mascot cheeks) fast above neck_y!
                L_TORSO if uy < neck_y || uy > hip_y => 40,
                L_LEG_L | L_LEG_R if uy < hip_y => 35,
                L_LEG_L | L_LEG_R if is_thin_px && (ux as f32 - spine_x).abs() > torso_half_w * 1.15 => 18,
                L_TAIL if (ux as f32 - spine_x).abs() < torso_half_w * 0.90 => 50,
                L_TAIL if uy < neck_y + ((hip_y - neck_y) / 2) && (ux as f32 - spine_x).abs() < torso_half_w * 1.85 => 35,
                L_TAIL if is_thin_px => 1, // Tail traces continuously through thin filament from tip to hip root!
                L_TAIL => 25, // Don't bleed from tail into thick leg/torso!
                L_ARM_L | L_ARM_R if uy <= neck_y && ((ux as f32 - head_cx).abs() < head_half_w * 1.02 || !is_thin_px) => 48, // Protect entire head/cheeks; only thin raised hands outside head climb freely!
                L_ARM_L | L_ARM_R => 1,
                _ => 2,
            };
            let nc = node.cost.saturating_add(step_cost);
            if nc < best_cost[ni] {
                best_cost[ni] = nc;
                label[ni] = node.label;
                heap.push(GeoNode { cost: nc, idx: ni, label: node.label });
            }
        }
    }

    // 3b. Universal Orphan-Speck Absorption across all 7 body-part labels:
    // Reassign tiny disconnected islands (< 45px & < 15% of that part's main component) to their
    // most frequent adjacent part label so zero stray specks detach during limb rotation (100% pixel conservation!).
    {
        let mut comp_vis = vec![false; w * h];
        let mut per_label_comps: [Vec<Vec<usize>>; 8] = Default::default();
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let st = y * w + x;
                let lbl = label[st];
                if !fg[st] || lbl == 0 || lbl as usize >= 8 || comp_vis[st] {
                    continue;
                }
                let mut q = VecDeque::new();
                let mut comp = Vec::new();
                comp_vis[st] = true;
                q.push_back(st);
                while let Some(cur) = q.pop_front() {
                    comp.push(cur);
                    let cx = cur % w;
                    let cy = cur / w;
                    for (dx, dy) in [(-1isize, 0), (1, 0), (0, -1), (0, 1)] {
                        let nx = cx as isize + dx;
                        let ny = cy as isize + dy;
                        if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                            let ni = ny as usize * w + nx as usize;
                            if fg[ni] && label[ni] == lbl && !comp_vis[ni] {
                                comp_vis[ni] = true;
                                q.push_back(ni);
                            }
                        }
                    }
                }
                per_label_comps[lbl as usize].push(comp);
            }
        }
        for lbl in 1usize..8 {
            let comps = &per_label_comps[lbl];
            if comps.len() <= 1 {
                continue;
            }
            let max_sz = comps.iter().map(|c| c.len()).max().unwrap_or(0);
            for comp in comps {
                if comp.len() < 45 && comp.len() * 100 < max_sz * 15 {
                    let mut neighbor_votes = [0usize; 8];
                    for &pi in comp {
                        let cx = pi % w;
                        let cy = pi / w;
                        for (dx, dy) in [(-1isize, 0), (1, 0), (0, -1), (0, 1)] {
                            let nx = cx as isize + dx;
                            let ny = cy as isize + dy;
                            if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                                let nlbl = label[ny as usize * w + nx as usize] as usize;
                                if nlbl > 0 && nlbl < 8 && nlbl != lbl {
                                    neighbor_votes[nlbl] += 1;
                                }
                            }
                        }
                    }
                    if let Some((best_lbl, &votes)) = neighbor_votes
                        .iter()
                        .enumerate()
                        .skip(1)
                        .max_by_key(|&(_, v)| v)
                    {
                        if votes > 0 {
                            for &pi in comp {
                                label[pi] = best_lbl as u8;
                            }
                        }
                    }
                }
            }
        }
    }

    // 4. Populate per-part RGBA buffers with seam-bleed overlap along inter-part boundaries!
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
    let bleed = cfg.seam_bleed_px as isize;

    let head_h = (neck_y.saturating_sub(min_y)).max(8) as f32;
    let eye_y0 = min_y + (head_h * 0.30) as usize;
    let eye_y1 = min_y + (head_h * 0.64) as usize;
    let mouth_y0 = min_y + (head_h * 0.66) as usize;
    let mouth_y1 = (min_y + (head_h * 0.94) as usize).min(neck_y + 2);
    let head_face_rx = (torso_half_w * 1.15).max(14.0);

    let role_to_slot = |lbl: u8| -> Option<usize> {
        match lbl {
            L_HEAD => Some(0),
            L_TORSO => Some(3),
            L_ARM_L => Some(4),
            L_ARM_R => Some(5),
            L_LEG_L => Some(6),
            L_LEG_R => Some(7),
            L_TAIL => Some(8),
            _ => None,
        }
    };

    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let pi = y * w + x;
            if !fg[pi] {
                continue;
            }
            let idx = pi * 4;
            let lbl = label[pi];
            if let Some(slot) = role_to_slot(lbl) {
                bufs[slot][idx..idx + 4].copy_from_slice(&clean[idx..idx + 4]);
            }

            // Soft interior-only seam-bleed: only interior pixels (dt >= 2, never exterior silhouette ink!)
            // bleed softly into adjacent joint parts with tapered alpha so joints stay crack-free without
            // sprouting protruding opaque tabs along outer silhouettes during extreme arm/leg rotations!
            if bleed > 0 && dt[pi] >= 2 && lbl != L_TAIL {
                let mut seen_mask = 1u16 << (lbl as u16);
                let hb = (bleed / 2).max(1);
                let rings: [(&[(isize, isize)], u16); 2] = [
                    (&[(-hb, 0), (hb, 0), (0, -hb), (0, hb)], 255),
                    (&[(-bleed, 0), (bleed, 0), (0, -bleed), (0, bleed)], 235),
                ];
                for &(offsets, alpha_scale) in &rings {
                    for &(ox, oy) in offsets {
                        let nx = x as isize + ox;
                        let ny = y as isize + oy;
                        if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                            let nlbl = label[ny as usize * w + nx as usize];
                            if nlbl != 0 && nlbl != L_TAIL && (seen_mask & (1u16 << (nlbl as u16))) == 0 {
                                seen_mask |= 1u16 << (nlbl as u16);
                                if let Some(nslot) = role_to_slot(nlbl) {
                                    // Keep Torso & Leg/Arm interior joint caps solid opaque so limbs bend without tearing!
                                    let eff_scale = if nlbl == L_TORSO || lbl == L_TORSO { 255 } else { alpha_scale };
                                    let a = ((clean[idx + 3] as u16 * eff_scale) >> 8) as u8;
                                    if a > bufs[nslot][idx + 3] {
                                        bufs[nslot][idx] = clean[idx];
                                        bufs[nslot][idx + 1] = clean[idx + 1];
                                        bufs[nslot][idx + 2] = clean[idx + 2];
                                        bufs[nslot][idx + 3] = a;
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Extract Eyes & Mouth sub-layers strictly inside Head label!
            if lbl == L_HEAD {
                let r = clean[idx];
                let g = clean[idx + 1];
                let b = clean[idx + 2];
                let xf = x as f32;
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
                if y >= mouth_y0 && y <= mouth_y1 && (xf - head_cx).abs() <= head_face_rx * 0.85 {
                    let is_mouth_red = r >= 120 && g <= 95 && b <= 105 && r > g + 35;
                    let is_mouth_ink = r.max(g).max(b) <= 65;
                    if is_mouth_red || is_mouth_ink {
                        bufs[2][idx..idx + 4].copy_from_slice(&clean[idx..idx + 4]);
                    }
                }
            }
        }
    }

    // 5. Compute anatomical joint pivots & assemble non-empty SplitPartAssets
    let pivot_for = |role: PartRole| -> (f32, f32) {
        match role {
            PartRole::Torso => (spine_x, (neck_y + hip_y) as f32 * 0.5),
            PartRole::Head => (head_cx, neck_y as f32),
            PartRole::Eyes => (head_cx, (eye_y0 + eye_y1) as f32 * 0.5),
            PartRole::Mouth => (head_cx, (mouth_y0 + mouth_y1) as f32 * 0.5),
            PartRole::ArmLeft => (spine_x - torso_half_w * 0.90, shoulder_y as f32),
            PartRole::ArmRight => (spine_x + torso_half_w * 0.90, shoulder_y as f32),
            PartRole::LegLeft => (spine_x - torso_half_w * 0.42, hip_y as f32),
            PartRole::LegRight => (spine_x + torso_half_w * 0.42, hip_y as f32),
            PartRole::Tail => (spine_x - torso_half_w * 0.95, hip_y as f32 - 4.0),
        }
    };

    // Optimization: keep only the primary connected component for Tail so stray opposite-side specks never pollute tail
    {
        let tbuf = &mut bufs[8];
        let mut vis = vec![false; w * h];
        let mut best_comp: Vec<usize> = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let st = y * w + x;
                if vis[st] || tbuf[st * 4 + 3] < 20 { continue; }
                let mut comp = Vec::new();
                let mut q = VecDeque::new();
                vis[st] = true;
                q.push_back((x, y));
                while let Some((cx, cy)) = q.pop_front() {
                    let ci = cy * w + cx;
                    comp.push(ci);
                    for (dx, dy) in [(-1isize, 0), (1, 0), (0, -1), (0, 1)] {
                        let nx = cx as isize + dx;
                        let ny = cy as isize + dy;
                        if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                            let ni = ny as usize * w + nx as usize;
                            if !vis[ni] && tbuf[ni * 4 + 3] >= 20 {
                                vis[ni] = true;
                                q.push_back((nx as usize, ny as usize));
                            }
                        }
                    }
                }
                if comp.len() > best_comp.len() {
                    best_comp = comp;
                }
            }
        }
        let mut keep = vec![false; w * h];
        for idx in best_comp { keep[idx] = true; }
        let mut reassigned = Vec::new();
        for i in 0..(w * h) {
            if !keep[i] && tbuf[i * 4 + 3] >= 20 {
                reassigned.push((i, [tbuf[i * 4], tbuf[i * 4 + 1], tbuf[i * 4 + 2], tbuf[i * 4 + 3]]));
                tbuf[i * 4 + 3] = 0;
            }
        }
        // 100% pixel conservation: restore any non-tail pixels into nearest anatomical leg/torso slot!
        for (i, px) in reassigned {
            let x = i % w;
            let y = i / w;
            let dst_slot = if y >= hip_y {
                if x <= leg_split_x { 6 } else { 7 }
            } else {
                3
            };
            bufs[dst_slot][i * 4..i * 4 + 4].copy_from_slice(&px);
        }
    }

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
        if cnt < 16 {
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

// ============================================================================
// 2. 整幅 Yanshi 场景画作多物体自动拆解 + 纯 Rust 干净背景板自动修补
// ============================================================================

/// 从整幅场景画作中提取出的单个可复用前景物体/道具。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExtractedSceneObject {
    pub id: String,
    pub bbox: [usize; 4],
    pub world_x: f32,
    pub world_y: f32,
    pub width: usize,
    pub height: usize,
    pub z_index: i32,
    pub parallax_factor: f32,
    pub pixel_count: usize,
    pub file_path: String,
}

/// 场景拆解结果清单。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SceneExtractionManifest {
    pub canvas_width: usize,
    pub canvas_height: usize,
    pub bg_clean_path: String,
    pub objects: Vec<ExtractedSceneObject>,
}

/// 纯 Rust 同心环扩散修补（Inpainting）：将 mask 标记的前景空洞由外向内逐层平滑填补，生成无洞背景板。
#[must_use]
pub fn inpaint_concentric_rgba(src: &[u8], mask: &[bool], w: usize, h: usize) -> Vec<u8> {
    let mut out = src.to_vec();
    let mut filled = vec![false; w * h];
    let mut remaining = 0usize;
    for i in 0..(w * h) {
        filled[i] = !mask[i];
        if mask[i] {
            remaining += 1;
        }
    }

    let mut frontier = Vec::new();
    let mut passes = 0usize;
    while remaining > 0 && passes < 512 {
        frontier.clear();
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if filled[i] {
                    continue;
                }
                let mut sum = [0u32; 3];
                let mut cnt = 0u32;
                for dy in -1isize..=1 {
                    for dx in -1isize..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = x as isize + dx;
                        let ny = y as isize + dy;
                        if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                            let ni = ny as usize * w + nx as usize;
                            if filled[ni] {
                                sum[0] += u32::from(out[ni * 4]);
                                sum[1] += u32::from(out[ni * 4 + 1]);
                                sum[2] += u32::from(out[ni * 4 + 2]);
                                cnt += 1;
                            }
                        }
                    }
                }
                if cnt > 0 {
                    frontier.push((i, [
                        (sum[0] / cnt) as u8,
                        (sum[1] / cnt) as u8,
                        (sum[2] / cnt) as u8,
                    ]));
                }
            }
        }
        if frontier.is_empty() {
            break;
        }
        for &(i, rgb) in &frontier {
            out[i * 4] = rgb[0];
            out[i * 4 + 1] = rgb[1];
            out[i * 4 + 2] = rgb[2];
            out[i * 4 + 3] = 255;
            filled[i] = true;
            remaining = remaining.saturating_sub(1);
        }
        passes += 1;
    }
    out
}

/// 从整幅场景画作（支持带显式透明通道或浅色/纯色底图）自动分离出所有独立可动前景物体，
/// 按画面底边高度自动分配透视深度（`z_index` & `parallax_factor`），并修补生成干净背景板 `bg_clean.png`。
pub fn extract_scene_layers(
    scene_rgba: &[u8],
    w: usize,
    h: usize,
    out_dir: &Path,
    bg_color_tol: f32,
    min_obj_pixels: usize,
) -> Result<SceneExtractionManifest, String> {
    if w < 16 || h < 16 || scene_rgba.len() < w * h * 4 {
        return Err("场景图像尺寸非法".into());
    }
    std::fs::create_dir_all(out_dir).map_err(|e| format!("创建场景输出目录失败: {e}"))?;

    // Estimate dominant border background color (median of 4 corners + edge samples)
    let mut br = Vec::new();
    let mut bg = Vec::new();
    let mut bb = Vec::new();
    for x in (0..w).step_by((w / 32).max(1)) {
        for y in [0, h - 1] {
            let o = (y * w + x) * 4;
            br.push(scene_rgba[o]);
            bg.push(scene_rgba[o + 1]);
            bb.push(scene_rgba[o + 2]);
        }
    }
    br.sort_unstable();
    bg.sort_unstable();
    bb.sort_unstable();
    let ref_rgb = [
        f32::from(br[br.len() / 2]),
        f32::from(bg[bg.len() / 2]),
        f32::from(bb[bb.len() / 2]),
    ];

    let mut fg_mask = vec![false; w * h];
    for i in 0..(w * h) {
        let o = i * 4;
        if scene_rgba[o + 3] < 24 {
            continue;
        }
        let dr = f32::from(scene_rgba[o]) - ref_rgb[0];
        let dg = f32::from(scene_rgba[o + 1]) - ref_rgb[1];
        let db = f32::from(scene_rgba[o + 2]) - ref_rgb[2];
        let dist = (dr * dr + dg * dg + db * db).sqrt();
        if dist > bg_color_tol {
            fg_mask[i] = true;
        }
    }

    // Connected components extraction
    let mut visited = vec![false; w * h];
    let mut raw_objs: Vec<(usize, usize, usize, usize, Vec<usize>)> = Vec::new();
    let min_px = min_obj_pixels.max(64);
    for y in 0..h {
        for x in 0..w {
            let start = y * w + x;
            if !fg_mask[start] || visited[start] {
                continue;
            }
            let mut comp = Vec::new();
            let mut q = VecDeque::new();
            visited[start] = true;
            q.push_back((x, y));
            let (mut x0, mut y0, mut x1, mut y1) = (x, y, x, y);
            while let Some((cx, cy)) = q.pop_front() {
                let ci = cy * w + cx;
                comp.push(ci);
                x0 = x0.min(cx);
                y0 = y0.min(cy);
                x1 = x1.max(cx);
                y1 = y1.max(cy);
                for (dx, dy) in [(-1isize, 0), (1, 0), (0, -1), (0, 1)] {
                    let nx = cx as isize + dx;
                    let ny = cy as isize + dy;
                    if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                        let ni = ny as usize * w + nx as usize;
                        if fg_mask[ni] && !visited[ni] {
                            visited[ni] = true;
                            q.push_back((nx as usize, ny as usize));
                        }
                    }
                }
            }
            // Ignore giant background blobs (> 75% of canvas) or tiny dust specs
            if comp.len() >= min_px && comp.len() < (w * h * 3 / 4) {
                raw_objs.push((x0, y0, x1, y1, comp));
            }
        }
    }

    // Sort by bottom edge y1 (painter's depth order: lower on screen = closer to camera!)
    raw_objs.sort_by_key(|o| o.3);

    let mut inpaint_mask = vec![false; w * h];
    let mut objects = Vec::with_capacity(raw_objs.len());
    for (idx, (x0, y0, x1, y1, comp)) in raw_objs.into_iter().enumerate() {
        let ow = x1 - x0 + 1;
        let oh = y1 - y0 + 1;
        let mut buf = vec![0u8; ow * oh * 4];
        for &pi in &comp {
            inpaint_mask[pi] = true;
            let px = pi % w;
            let py = pi / w;
            let di = ((py - y0) * ow + (px - x0)) * 4;
            buf[di..di + 4].copy_from_slice(&scene_rgba[pi * 4..pi * 4 + 4]);
        }
        let id = format!("object_{:02}", idx + 1);
        let fpath = out_dir.join(format!("{id}.png"));
        let png = yanshi_render::png::encode_png(ow as u32, oh as u32, &buf)
            .ok_or_else(|| format!("编码场景物体 PNG 失败: {id}"))?;
        std::fs::write(&fpath, png).map_err(|e| format!("写入场景物体失败: {e}"))?;

        let depth_t = (y1 as f32 / h.max(1) as f32).clamp(0.0, 1.0);
        objects.push(ExtractedSceneObject {
            id,
            bbox: [x0, y0, x1, y1],
            world_x: x0 as f32,
            world_y: y0 as f32,
            width: ow,
            height: oh,
            z_index: 10 + (idx as i32) * 5,
            parallax_factor: 0.75 + depth_t * 0.40,
            pixel_count: comp.len(),
            file_path: fpath.to_string_lossy().into_owned(),
        });
    }

    // Dilate inpaint mask by 2px to avoid dark fringes around removed objects
    let mut dil_mask = inpaint_mask.clone();
    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            if inpaint_mask[y * w + x] {
                for dy in -1isize..=1 {
                    for dx in -1isize..=1 {
                        dil_mask[(y as isize + dy) as usize * w + (x as isize + dx) as usize] = true;
                    }
                }
            }
        }
    }

    let bg_clean = inpaint_concentric_rgba(scene_rgba, &dil_mask, w, h);
    let bg_path = out_dir.join("bg_clean.png");
    let bg_png = yanshi_render::png::encode_png(w as u32, h as u32, &bg_clean)
        .ok_or_else(|| "编码干净背景板失败".to_string())?;
    std::fs::write(&bg_path, bg_png).map_err(|e| format!("写入干净背景板失败: {e}"))?;

    let manifest = SceneExtractionManifest {
        canvas_width: w,
        canvas_height: h,
        bg_clean_path: bg_path.to_string_lossy().into_owned(),
        objects,
    };
    let manifest_json = serde_json::to_string_pretty(&manifest)
        .map_err(|e| format!("序列化场景清单失败: {e}"))?;
    std::fs::write(out_dir.join("scene_assets_manifest.json"), manifest_json)
        .map_err(|e| format!("写入场景清单失败: {e}"))?;

    Ok(manifest)
}

/// 渲染带关节轴心十字标（红十字）的 2x5 自动分件质检总览图。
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

    blit_tile(&mut out, 0, original_rgba, split.width, split.height, None);
    for (idx, part) in split.parts.iter().take(9).enumerate() {
        blit_tile(&mut out, idx + 1, &part.rgba, part.width, part.height, Some((part.pivot_x, part.pivot_y)));
    }
    (out_w, out_h, out)
}

/// 将自动分件结果落盘为独立 PNG 文件 + `rig_blueprint.json` + 质检图。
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

/// 一键将已落盘的自动分件装配为可直接渲染的 `AnimationProject`。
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

    let half = (total_frames / 2).max(1) as f32;
    let root_kfs = vec![
        Keyframe {
            frame: 0.0,
            value: Transform2D { tx: character_x, ty: character_y, sx: character_scale, sy: character_scale, ..Default::default() },
            easing: Easing::EaseInOutQuad,
        },
        Keyframe {
            frame: half,
            value: Transform2D { tx: character_x, ty: character_y - 5.0, sx: character_scale * 0.985, sy: character_scale * 1.02, ..Default::default() },
            easing: Easing::EaseInOutQuad,
        },
        Keyframe {
            frame: total_frames as f32,
            value: Transform2D { tx: character_x, ty: character_y, sx: character_scale, sy: character_scale, ..Default::default() },
            easing: Easing::EaseInOutQuad,
        },
    ];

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
        let Some(ref path) = m.file_path else { continue };
        let parent_id = match m.parent.as_deref() {
            Some(p) => Some(format!("part_{p}")),
            None => Some("hero_root".to_string()),
        };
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
        for s in 0..=8 {
            let f = (s as f32 / 8.0) * total_frames as f32;
            let phase = (s as f32 / 8.0) * std::f32::consts::TAU * period_div;
            let sy = if m.role == PartRole::Eyes && s == 4 { 0.15 } else { 1.0 };
            kfs.push(Keyframe {
                frame: f,
                value: Transform2D { rot_deg: rot_amp * phase.sin(), sy, pivot_x: m.pivot_x, pivot_y: m.pivot_y, ..Default::default() },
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


/// 骨骼动作库预设（单张静态原画自动分件后可一键驱动 6 套经典传统动画表演）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RigActionPreset {
    /// 呼吸待机 + 点头 + 肘部弯曲挥手 + 弹簧甩尾。
    IdleWave,
    /// 双节大腿/小腿交替迈步行走 + 反向摆臂 + 骨盆上下起伏 + 步幅锁地前进。
    WalkCycle,
    /// 经典卡通高抬腿鬼祟潜行（大幅屈膝 + 前倾 + 慢节奏）。
    SneakTiptoe,
    /// 高速前倾冲刺跑（大步幅屈膝 + 强力摆臂 + 挤压拉伸弹跳）。
    RunSprint,
    /// 经典三段式起跳（预备下蹲蓄力 → 拉伸腾空滞空 → 屈膝落地缓冲回弹）。
    JumpAnticipate,
    /// 表演说话（节奏点头 + 双臂手势强调 + 自然呼吸）。
    TalkExpressive,
}

impl Default for RigActionPreset {
    fn default() -> Self {
        Self::IdleWave
    }
}

impl RigActionPreset {
    #[must_use]
    pub fn from_name(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "walk" | "walk_cycle" => Self::WalkCycle,
            "sneak" | "sneak_tiptoe" | "tiptoe" => Self::SneakTiptoe,
            "run" | "run_sprint" | "sprint" => Self::RunSprint,
            "jump" | "jump_anticipate" => Self::JumpAnticipate,
            "talk" | "talk_expressive" | "speak" => Self::TalkExpressive,
            _ => Self::IdleWave,
        }
    }
}

/// 兼容默认待机挥手的快捷入口。
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn build_skinned_rig_project(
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
    build_skinned_rig_project_with_action(
        title, canvas_w, canvas_h, fps, total_frames, bg_image_path, metas,
        character_x, character_y, character_scale, RigActionPreset::IdleWave,
    )
}

/// 一键将自动分件升级为 **DQS 体积保持软蒙皮骨骼工程（`Rig2D` + `TexturedMesh` + 双节四肢 + `SpringBoneConfig` + 6 套骨骼动作库）**。
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn build_skinned_rig_project_with_action(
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
    action: RigActionPreset,
) -> AnimationProject {
    let find_meta = |role: PartRole| metas.iter().find(|m| m.role == role);
    let (tx0, ty0) = find_meta(PartRole::Torso)
        .map(|m| (m.pivot_x, m.pivot_y))
        .unwrap_or((128.0, 145.0));

    let make_wave = |base: f32, amp: f32, cycles: f32, phase: f32| -> AnimTrack<f32> {
        let mut kfs = Vec::new();
        for f in (0..=total_frames).step_by(2) {
            let u = f as f32 / total_frames.max(1) as f32;
            let v = base + amp * (u * std::f32::consts::TAU * cycles + phase).sin();
            kfs.push(Keyframe { frame: f as f32, value: v, easing: Easing::Linear });
        }
        AnimTrack::from_keyframes(base, kfs)
    };

    let (
        torso_lean, torso_sway, gait_cycles, bob_amp, head_amp,
        arm_r_amp1, arm_r_amp2, arm_l_amp1, arm_l_amp2,
        thigh_amp, knee_bend_amp, travel_px,
    ) = match action {
        RigActionPreset::IdleWave => (0.0f32, 2.5f32, 2.0f32, 4.0f32, 6.5f32, 14.0f32, 22.0f32, -8.0f32, -10.0f32, 4.0f32, 4.0f32, 0.0f32),
        RigActionPreset::WalkCycle => (6.0, 3.5, 3.0, 9.0, 5.0, 22.0, 16.0, 22.0, 16.0, 28.0, 34.0, 260.0),
        RigActionPreset::SneakTiptoe => (14.0, 5.0, 2.0, 13.0, 7.5, 18.0, 20.0, 18.0, 20.0, 36.0, 46.0, 175.0),
        RigActionPreset::RunSprint => (18.0, 5.5, 4.5, 16.0, 6.0, 38.0, 28.0, 38.0, 28.0, 42.0, 52.0, 440.0),
        RigActionPreset::JumpAnticipate => (0.0, 3.0, 1.0, 0.0, 9.0, 26.0, 20.0, -26.0, -20.0, 22.0, 38.0, 70.0),
        RigActionPreset::TalkExpressive => (1.5, 3.0, 3.0, 4.5, 9.5, 20.0, 26.0, -14.0, -18.0, 3.0, 3.0, 0.0),
    };

    let mut oy_kfs = Vec::new();
    let mut sx_kfs = Vec::new();
    let mut sy_kfs = Vec::new();
    for f in (0..=total_frames).step_by(2) {
        let u = f as f32 / total_frames.max(1) as f32;
        let (oy, sx, sy) = if action == RigActionPreset::JumpAnticipate {
            if u < 0.24 {
                let s = ((u / 0.24).clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2).sin();
                (16.0 * s, 1.0 + 0.14 * s, 1.0 - 0.18 * s)
            } else if u < 0.72 {
                let arc = (((u - 0.24) / 0.48).clamp(0.0, 1.0) * std::f32::consts::PI).sin();
                (-10.0 * arc, 1.0 - 0.09 * arc, 1.0 + 0.13 * arc)
            } else {
                let t = ((u - 0.72) / 0.28).clamp(0.0, 1.0);
                let damp = (1.0 - t) * (t * std::f32::consts::PI).sin();
                (14.0 * damp, 1.0 + 0.12 * damp, 1.0 - 0.14 * damp)
            }
        } else if matches!(action, RigActionPreset::WalkCycle | RigActionPreset::SneakTiptoe | RigActionPreset::RunSprint) {
            let p2 = (u * std::f32::consts::TAU * gait_cycles * 2.0).sin();
            (-bob_amp * p2.abs(), 1.0 - 0.025 * p2, 1.0 + 0.030 * p2)
        } else {
            let s = (u * std::f32::consts::TAU * gait_cycles).sin();
            (-bob_amp * s, 1.0 - 0.018 * s, 1.0 + 0.022 * s)
        };
        oy_kfs.push(Keyframe { frame: f as f32, value: oy, easing: Easing::Linear });
        sx_kfs.push(Keyframe { frame: f as f32, value: sx, easing: Easing::Linear });
        sy_kfs.push(Keyframe { frame: f as f32, value: sy, easing: Easing::Linear });
    }

    let mut bones = vec![BoneDef {
        id: "torso".into(),
        parent: None,
        local_x: tx0,
        local_y: ty0,
        length: 36.0,
        angle_deg: make_wave(torso_lean, torso_sway, gait_cycles, 0.0),
        rest_angle_deg: Some(0.0),
        offset_y: Some(AnimTrack::from_keyframes(0.0, oy_kfs)),
        scale_x: Some(AnimTrack::from_keyframes(1.0, sx_kfs)),
        scale_y: Some(AnimTrack::from_keyframes(1.0, sy_kfs)),
        ..Default::default()
    }];

    if let Some(hm) = find_meta(PartRole::Head) {
        bones.push(BoneDef {
            id: "head".into(),
            parent: Some("torso".into()),
            local_x: hm.pivot_x - tx0,
            local_y: hm.pivot_y - ty0,
            length: ((hm.bbox[3].saturating_sub(hm.bbox[1])) as f32 * 0.65).max(24.0),
            angle_deg: make_wave(-90.0 - torso_lean * 0.55, head_amp, gait_cycles, 0.35),
            rest_angle_deg: Some(-90.0),
            ..Default::default()
        });
    }

    let mut add_two_bone_limb = |prefix: &str, m: &SplitPartMeta, amp1: f32, amp2: f32, phase: f32, use_spring: bool| {
        let cx = (m.bbox[0] + m.bbox[2]) as f32 * 0.5;
        let cy = (m.bbox[1] + m.bbox[3]) as f32 * 0.5;
        let dx = cx - m.pivot_x;
        let dy = cy - m.pivot_y;
        let full_len = (dx * dx + dy * dy).sqrt().max(18.0) * 1.35;
        let seg1 = (full_len * 0.52).max(10.0);
        let seg2 = (full_len * 0.48).max(10.0);
        let ang = dy.atan2(dx).to_degrees();

        bones.push(BoneDef {
            id: format!("{prefix}_0"),
            parent: Some("torso".into()),
            local_x: m.pivot_x - tx0,
            local_y: m.pivot_y - ty0,
            length: seg1,
            angle_deg: make_wave(ang, amp1, gait_cycles, phase),
            rest_angle_deg: Some(ang),
            spring: if use_spring {
                Some(SpringBoneConfig {
                    stiffness: 32.0, damping: 4.0, gravity_y: 3.0,
                    wind_x: if action == RigActionPreset::RunSprint { 34.0 } else { 18.0 },
                    wind_hz: 2.2, max_angle_deg: 38.0, seed: 17,
                })
            } else { None },
            ..Default::default()
        });
        bones.push(BoneDef {
            id: format!("{prefix}_1"),
            parent: Some(format!("{prefix}_0")),
            local_x: seg1,
            local_y: 0.0,
            length: seg2,
            angle_deg: make_wave(0.0, amp2, gait_cycles, phase - 0.85),
            rest_angle_deg: Some(0.0),
            spring: if use_spring {
                Some(SpringBoneConfig {
                    stiffness: 24.0, damping: 3.2, gravity_y: 4.0,
                    wind_x: if action == RigActionPreset::RunSprint { 44.0 } else { 26.0 },
                    wind_hz: 2.5, max_angle_deg: 50.0, seed: 31,
                })
            } else { None },
            ..Default::default()
        });
    };

    if let Some(m) = find_meta(PartRole::ArmRight) {
        add_two_bone_limb("arm_r", m, arm_r_amp1, arm_r_amp2, std::f32::consts::PI, false);
    }
    if let Some(m) = find_meta(PartRole::ArmLeft) {
        add_two_bone_limb("arm_l", m, arm_l_amp1, arm_l_amp2, 0.0, false);
    }
    if let Some(m) = find_meta(PartRole::Tail) {
        add_two_bone_limb("tail", m, 14.0, 22.0, 0.4, true);
    }

    let mut add_two_bone_leg = |prefix: &str, m: &SplitPartMeta, phase: f32| {
        let leg_h = ((m.bbox[3].saturating_sub(m.bbox[1])) as f32).max(24.0);
        let thigh_len = (leg_h * 0.52).max(12.0);
        let shin_len = (leg_h * 0.48).max(12.0);
        let mut thigh_kfs = Vec::new();
        let mut knee_kfs = Vec::new();
        for f in (0..=total_frames).step_by(2) {
            let u = f as f32 / total_frames.max(1) as f32;
            let (th_ang, kn_ang) = if action == RigActionPreset::JumpAnticipate {
                if u < 0.24 {
                    let s = ((u / 0.24) * std::f32::consts::FRAC_PI_2).sin();
                    (90.0 - 24.0 * s, 42.0 * s)
                } else if u < 0.72 {
                    let arc = (((u - 0.24) / 0.48) * std::f32::consts::PI).sin();
                    (90.0 + 18.0 * arc, 12.0 * arc)
                } else {
                    let t = (u - 0.72) / 0.28;
                    let d = (1.0 - t) * (t * std::f32::consts::PI).sin();
                    (90.0 - 20.0 * d, 36.0 * d)
                }
            } else {
                let ph = u * std::f32::consts::TAU * gait_cycles + phase;
                let th = 90.0 - torso_lean * 0.4 - thigh_amp * ph.sin();
                let lift = (ph + 0.65).cos().max(0.0);
                (th, knee_bend_amp * lift)
            };
            thigh_kfs.push(Keyframe { frame: f as f32, value: th_ang, easing: Easing::Linear });
            knee_kfs.push(Keyframe { frame: f as f32, value: kn_ang, easing: Easing::Linear });
        }
        bones.push(BoneDef {
            id: format!("{prefix}_thigh"),
            parent: Some("torso".into()),
            local_x: m.pivot_x - tx0,
            local_y: m.pivot_y - ty0,
            length: thigh_len,
            angle_deg: AnimTrack::from_keyframes(90.0, thigh_kfs),
            rest_angle_deg: Some(90.0),
            ..Default::default()
        });
        bones.push(BoneDef {
            id: format!("{prefix}_shin"),
            parent: Some(format!("{prefix}_thigh")),
            local_x: thigh_len,
            local_y: 0.0,
            length: shin_len,
            angle_deg: AnimTrack::from_keyframes(0.0, knee_kfs),
            rest_angle_deg: Some(0.0),
            ..Default::default()
        });
    };

    if let Some(m) = find_meta(PartRole::LegLeft) {
        add_two_bone_leg("leg_l", m, 0.0);
    }
    if let Some(m) = find_meta(PartRole::LegRight) {
        add_two_bone_leg("leg_r", m, std::f32::consts::PI);
    }

    let mut sorted_metas: Vec<&SplitPartMeta> = metas.iter().collect();
    sorted_metas.sort_by_key(|m| m.z_index);

    let mut attachments = Vec::new();
    for m in sorted_metas {
        let Some(ref path) = m.file_path else { continue };
        let (owner_bone, bone_ids): (&str, Vec<String>) = match m.role {
            PartRole::Torso => ("torso", vec!["torso".into()]),
            PartRole::Head | PartRole::Eyes | PartRole::Mouth => ("head", vec!["head".into()]),
            PartRole::ArmRight => ("arm_r_0", vec!["torso".into(), "arm_r_0".into(), "arm_r_1".into()]),
            PartRole::ArmLeft => ("arm_l_0", vec!["torso".into(), "arm_l_0".into(), "arm_l_1".into()]),
            PartRole::Tail => ("tail_0", vec!["torso".into(), "tail_0".into(), "tail_1".into()]),
            PartRole::LegLeft => ("leg_l_thigh", vec!["torso".into(), "leg_l_thigh".into(), "leg_l_shin".into()]),
            PartRole::LegRight => ("leg_r_thigh", vec!["torso".into(), "leg_r_thigh".into(), "leg_r_shin".into()]),
        };
        if !bones.iter().any(|b| b.id == owner_bone) { continue; }
        attachments.push(BoneAttachment {
            bone_id: owner_bone.into(),
            z_order: m.z_index,
            z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(path.clone()), rgba_b64: None, width: 0, height: 0,
                bone_ids, x: 0.0, y: 0.0, scale_x: 1.0, scale_y: 1.0,
                grid_cols: 28, grid_rows: 28, weight_falloff: 2.8, max_influences: 3,
                custom_mesh: None, preserve_volume: true, frame_texture_paths: Vec::new(),
            },
        });
    }

    let rig = Rig2D {
        bones, attachments,
        ik_constraints: Vec::new(), fabrik_constraints: Vec::new(),
        foot_locks: Vec::new(), pose_layers: Vec::new(), pose_library: Default::default(),
    };

    let mut tracks = Vec::new();
    if let Some(bg_p) = bg_image_path {
        tracks.push(Track {
            id: "bg_scene".into(), name: "背景画作".into(), parent_id: None,
            z_index: 0, depth: 0.0, parallax_factor: 0.85, screen_space: false,
            blend_mode: BlendMode::SrcOver, exposure: ExposureMode::OnOnes,
            transform: AnimTrack::constant(Transform2D::default()), visible: true,
            in_frame: None, out_frame: None, motion_path: None, reveal_mask: None,
            effects: LayerEffects::default(), oscillate: None, matte_track_id: None,
            matte_inverted: false, matte_feather_px: 0.0, matte_mode: Default::default(),
            time_remap: None, wind_warp: None,
            content: TrackKind::BitmapRgba {
                width: canvas_w, height: canvas_h, rgba_b64: String::new(),
                file_path: Some(bg_p.to_string()), source_layer_id: None,
            },
        });
    }

    let start_tx = character_x - travel_px * 0.5;
    let end_tx = character_x + travel_px * 0.5;
    let rig_tf = if action == RigActionPreset::JumpAnticipate {
        let mut kfs = Vec::new();
        for f in (0..=total_frames).step_by(2) {
            let u = f as f32 / total_frames.max(1) as f32;
            let jump_y = if (0.24..0.72).contains(&u) {
                let arc = (((u - 0.24) / 0.48) * std::f32::consts::PI).sin();
                -105.0 * arc
            } else {
                0.0
            };
            let tx = start_tx + (end_tx - start_tx) * u;
            kfs.push(Keyframe {
                frame: f as f32,
                value: Transform2D { tx, ty: character_y + jump_y, sx: character_scale, sy: character_scale, ..Default::default() },
                easing: Easing::Linear,
            });
        }
        AnimTrack::from_keyframes(
            Transform2D { tx: start_tx, ty: character_y, sx: character_scale, sy: character_scale, ..Default::default() },
            kfs,
        )
    } else if travel_px.abs() > 1.0 {
        AnimTrack::from_keyframes(
            Transform2D { tx: start_tx, ty: character_y, sx: character_scale, sy: character_scale, ..Default::default() },
            vec![
                Keyframe {
                    frame: 0.0,
                    value: Transform2D { tx: start_tx, ty: character_y, sx: character_scale, sy: character_scale, ..Default::default() },
                    easing: Easing::Linear,
                },
                Keyframe {
                    frame: total_frames as f32,
                    value: Transform2D { tx: end_tx, ty: character_y, sx: character_scale, sy: character_scale, ..Default::default() },
                    easing: Easing::Linear,
                },
            ],
        )
    } else {
        AnimTrack::constant(Transform2D {
            tx: character_x, ty: character_y, sx: character_scale, sy: character_scale, ..Default::default()
        })
    };

    tracks.push(Track {
        id: "hero_skinned_rig".into(), name: "软蒙皮骨骼角色".into(), parent_id: None,
        z_index: 20, depth: 0.0, parallax_factor: 1.0, screen_space: false,
        blend_mode: BlendMode::SrcOver, exposure: ExposureMode::OnTwos,
        transform: rig_tf, visible: true, in_frame: None, out_frame: None,
        motion_path: None, reveal_mask: None, effects: LayerEffects::default(),
        oscillate: None, matte_track_id: None, matte_inverted: false,
        matte_feather_px: 0.0, matte_mode: Default::default(),
        time_remap: None, wind_warp: None,
        content: TrackKind::Rigged { canvas_w: 360, canvas_h: 360, rig },
    });

    AnimationProject {
        title: title.into(), width: canvas_w, height: canvas_h, fps, total_frames,
        background_rgba: [248, 244, 236, 255], paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0, camera: Camera2D::centered(canvas_w, canvas_h),
        tracks, transitions: Vec::new(), markers: Vec::new(),
        post_process: Default::default(), post_process_keyframes: Vec::new(),
        variables: Default::default(),
    }
}

/// 动作状态机单个动作段落（支持多动作无缝混合编排，如 `sneak -> jump -> run`）。
/// 独立表情与口型替换帧库（像素锁定挂载到 `head` DQS 软蒙皮网格，实现自然眨眼与说话对口型）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FacialSwapLibrary {
    pub neutral_path: String,
    pub blink_path: String,
    pub talk_ah_path: String,
    pub talk_oh_path: String,
    pub talk_eh_path: String,
}

/// 基于已拆出的 `head`、`eyes`、`mouth` 分件，纯 Rust 自动生成像素锁定的眨眼帧与张口说话帧：
/// - 眨眼帧：采样眼周角色自身肤/毛色柔和覆盖眼白区域，并绘制自然闭合弧形眼睑线；
/// - 说话帧（`Ah` / `Oh`）：在嘴部包围盒内绘制经典赛璐珞张口口腔与舌色，保证与原画画风统一。
pub fn generate_facial_swap_frames(
    metas: &[SplitPartMeta],
    out_dir: &Path,
) -> Result<Option<FacialSwapLibrary>, String> {
    let Some(head_m) = metas.iter().find(|m| m.role == PartRole::Head) else {
        return Ok(None);
    };
    let Some(ref head_path) = head_m.file_path else {
        return Ok(None);
    };
    let loaded = crate::media::load_image_rgba(head_path)
        .map_err(|e| format!("读取 head 分件失败: {e}"))?;
    let w = loaded.width as usize;
    let h = loaded.height as usize;
    let base = &loaded.pixels;

    let hx0 = head_m.bbox[0];
    let hy0 = head_m.bbox[1];
    let hx1 = head_m.bbox[2].min(w.saturating_sub(1));
    let hy1 = head_m.bbox[3].min(h.saturating_sub(1));
    let hw = (hx1.saturating_sub(hx0)).max(8) as f32;
    let hh = (hy1.saturating_sub(hy0)).max(8) as f32;

    // Sample median face fur/skin color in central face
    let mut sr = Vec::new();
    let mut sg = Vec::new();
    let mut sb = Vec::new();
    for y in (hy0 + (hh * 0.25) as usize)..=(hy0 + (hh * 0.65) as usize).min(hy1) {
        for x in (hx0 + (hw * 0.30) as usize)..=(hx0 + (hw * 0.72) as usize).min(hx1) {
            let i = (y * w + x) * 4;
            if base[i + 3] < 200 { continue; }
            let (r, g, b) = (base[i], base[i + 1], base[i + 2]);
            if r.max(g).max(b) > 75 && r.min(g).min(b) < 200 {
                sr.push(r);
                sg.push(g);
                sb.push(b);
            }
        }
    }
    sr.sort_unstable();
    sg.sort_unstable();
    sb.sort_unstable();
    let skin_rgb = if !sr.is_empty() {
        [sr[sr.len() / 2], sg[sg.len() / 2], sb[sb.len() / 2]]
    } else {
        [192, 128, 72]
    };
    let ink_rgb = [38u8, 24, 18];

    // 1) Detect ACTUAL open eye sclera connected components inside central eye band (NO ear/whisker noise!)
    let face_x0 = hx0 + (hw * 0.28) as usize;
    let face_x1 = (hx0 + (hw * 0.80) as usize).min(hx1);
    let eye_y0 = hy0 + (hh * 0.14) as usize;
    let eye_y1 = (hy0 + (hh * 0.56) as usize).min(hy1);

    // Separate yellow sclera (cats/animals) from white sclera so yellow eyes NEVER merge with adjacent white muzzles!
    let mut is_yellow_sclera = vec![false; w * h];
    let mut is_white_sclera = vec![false; w * h];
    for y in eye_y0..=eye_y1 {
        for x in face_x0..=face_x1 {
            let i = (y * w + x) * 4;
            if base[i + 3] < 200 { continue; }
            let (r, g, b) = (base[i], base[i + 1], base[i + 2]);
            let min_c = r.min(g).min(b);
            let max_c = r.max(g).max(b);
            if r >= 165 && g >= 155 && b <= 135 && (r as i32 - b as i32) >= 45 {
                is_yellow_sclera[y * w + x] = true;
            } else if min_c >= 210 && (max_c - min_c) <= 30 {
                is_white_sclera[y * w + x] = true;
            }
        }
    }

    let collect_boxes = |mask: &[bool], min_cnt: usize, check_muzzle_bleed: bool| -> Vec<[usize; 4]> {
        let mut vis = vec![false; w * h];
        let mut boxes = Vec::new();
        for y in eye_y0..=eye_y1 {
            for x in face_x0..=face_x1 {
                let st = y * w + x;
                if !mask[st] || vis[st] { continue; }
                let mut q = VecDeque::new();
                let mut cnt = 0usize;
                let (mut bx0, mut by0, mut bx1, mut by1) = (x, y, x, y);
                vis[st] = true;
                q.push_back((x, y));
                while let Some((cx, cy)) = q.pop_front() {
                    cnt += 1;
                    bx0 = bx0.min(cx); by0 = by0.min(cy);
                    bx1 = bx1.max(cx); by1 = by1.max(cy);
                    for (dx, dy) in [(-1isize, 0), (1, 0), (0, -1), (0, 1)] {
                        let nx = cx as isize + dx;
                        let ny = cy as isize + dy;
                        if nx >= face_x0 as isize && nx <= face_x1 as isize && ny >= eye_y0 as isize && ny <= eye_y1 as isize {
                            let ni = ny as usize * w + nx as usize;
                            if mask[ni] && !vis[ni] {
                                vis[ni] = true;
                                q.push_back((nx as usize, ny as usize));
                            }
                        }
                    }
                }
                let ew = bx1 - bx0 + 1;
                let eh = by1 - by0 + 1;
                let touches_muzzle_bottom = check_muzzle_bleed && by1 >= eye_y1.saturating_sub(1);
                if !touches_muzzle_bottom && cnt >= min_cnt && ew <= (hw * 0.28) as usize && eh <= (hh * 0.34) as usize && ew * 10 <= eh * 20 {
                    boxes.push([bx0, by0, bx1, by1]);
                }
            }
        }
        boxes
    };

    let mut eye_boxes = collect_boxes(&is_yellow_sclera, 6, false);
    if eye_boxes.is_empty() {
        eye_boxes = collect_boxes(&is_white_sclera, 10, true);
    }

    // Keep at most the 2 highest eye clusters so white muzzles/beards are never painted over during blink!
    eye_boxes.sort_by_key(|b| b[1]);
    eye_boxes.truncate(2);

    // 2) Synthesize clean blink frame: paint ONLY over each detected tight open-eye box using LOCAL surrounding eyelid color!
    let mut blink_buf = base.clone();
    for &[ex0, ey0, ex1, ey1] in &eye_boxes {
        // Sample local brow/forehead pixels 3..9px above this eye (excluding dark ink & white sclera)
        let mut lr = 0u64;
        let mut lg = 0u64;
        let mut lb = 0u64;
        let mut lcnt = 0u64;
        for sy in ey0.saturating_sub(9)..ey0.saturating_sub(2) {
            for sx in ex0..=ex1 {
                let si = (sy * w + sx) * 4;
                if base[si + 3] < 200 { continue; }
                let (r, g, b) = (base[si], base[si + 1], base[si + 2]);
                let min_c = r.min(g).min(b);
                let max_c = r.max(g).max(b);
                let is_dark_ink = max_c < 95;
                let is_white_scl = min_c >= 215 && (max_c - min_c) <= 25;
                if !is_dark_ink && !is_white_scl {
                    lr += r as u64; lg += g as u64; lb += b as u64; lcnt += 1;
                }
            }
        }
        let lid_rgb = if lcnt >= 4 {
            [(lr / lcnt) as u8, (lg / lcnt) as u8, (lb / lcnt) as u8]
        } else {
            skin_rgb
        };
        let px0 = ex0.saturating_sub(1);
        let py0 = ey0.saturating_sub(1);
        let px1 = (ex1 + 1).min(w - 1);
        let py1 = ey1.min(h - 1);
        let ecx = (ex0 + ex1) as f32 * 0.5;
        let ecy = (ey0 + ey1) as f32 * 0.5;
        let rx = ((px1 - px0) as f32 * 0.52).max(3.0);
        let ry = ((py1 - py0) as f32 * 0.52).max(3.0);
        for y in py0..=py1 {
            for x in px0..=px1 {
                let i = (y * w + x) * 4;
                if blink_buf[i + 3] < 40 { continue; }
                let nx = (x as f32 - ecx) / rx;
                let ny = (y as f32 - ecy) / ry;
                if nx * nx + ny * ny <= 1.05 {
                    let (r, g, b) = (blink_buf[i], blink_buf[i + 1], blink_buf[i + 2]);
                    // NEVER overwrite saturated red/pink nose pixels!
                    let is_red_nose = r >= 160 && r > g.saturating_add(40) && r > b.saturating_add(40);
                    let is_yellow = r >= 155 && g >= 145 && b <= 135 && (r as i32 - b as i32) >= 40;
                    if !is_red_nose && (r.min(g).min(b) >= 175 || r.max(g).max(b) <= 90 || is_yellow) {
                        blink_buf[i] = lid_rgb[0];
                        blink_buf[i + 1] = lid_rgb[1];
                        blink_buf[i + 2] = lid_rgb[2];
                    }
                }
                // Crisp short closed-eyelid arc strictly across this eye's width!
                let arc_y = ecy + 1.5 + (nx * nx) * 2.2;
                if (y as f32 - arc_y).abs() <= 1.2 && nx.abs() <= 0.92 {
                    blink_buf[i] = ink_rgb[0];
                    blink_buf[i + 1] = ink_rgb[1];
                    blink_buf[i + 2] = ink_rgb[2];
                }
            }
        }
    }
    let blink_path = out_dir.join("head_blink.png");
    let blink_png = yanshi_render::png::encode_png(w as u32, h as u32, &blink_buf)
        .ok_or_else(|| "编码 head_blink.png 失败".to_string())?;
    std::fs::write(&blink_path, blink_png).map_err(|e| format!("写入 head_blink.png 失败: {e}"))?;

    // 3) First scan lower face for an existing open red/coral mouth centroid (prevents cheek-stamping on big smiling mouths!)
    let mut red_sum_x = 0.0f64;
    let mut red_sum_y = 0.0f64;
    let mut red_cnt = 0usize;
    let m_scan_y0 = hy0 + (hh * 0.52) as usize;
    let m_scan_y1 = hy1.saturating_sub(2);
    for y in m_scan_y0..=m_scan_y1 {
        for x in face_x0..=face_x1 {
            let i = (y * w + x) * 4;
            if base[i + 3] < 200 { continue; }
            let (r, g, b) = (base[i], base[i + 1], base[i + 2]);
            if r >= 165 && r > g.saturating_add(45) && r > b.saturating_add(45) {
                red_sum_x += x as f64;
                red_sum_y += y as f64;
                red_cnt += 1;
            }
        }
    }
    let has_large_open_mouth = red_cnt >= 40;
    // Locate actual mouth center cleanly below eyes/nose inside inner muzzle!
    let (mcx, mcy) = if has_large_open_mouth {
        ((red_sum_x / red_cnt as f64) as f32, (red_sum_y / red_cnt as f64) as f32)
    } else if !eye_boxes.is_empty() {
        let ex_avg = eye_boxes.iter().map(|b| (b[0] + b[2]) as f32 * 0.5).sum::<f32>() / eye_boxes.len() as f32;
        let ey_bot = eye_boxes.iter().map(|b| b[3] as f32).fold(0.0f32, f32::max);
        // If only 1 eye is open (e.g. winking right eye), shift slightly toward head center
        let cx = if eye_boxes.len() == 1 {
            ex_avg * 0.55 + (hx0 as f32 + hw * 0.55) * 0.45
        } else {
            ex_avg
        };
        (cx, (ey_bot + hh * 0.17).min(hy1 as f32 - 6.0))
    } else {
        (hx0 as f32 + hw * 0.55, hy0 as f32 + hh * 0.78)
    };

    // Sample local muzzle color right at (mcx, mcy - 4) to cleanly cover original closed smile line
    let mut muzzle_rgb = [235u8, 198, 148];
    let sy_m = (mcy as usize).saturating_sub(4).min(h - 1);
    let sx_m = (mcx as usize).min(w - 1);
    let mi = (sy_m * w + sx_m) * 4;
    if base[mi + 3] > 200 && base[mi].max(base[mi + 1]).max(base[mi + 2]) > 90 {
        muzzle_rgb = [base[mi], base[mi + 1], base[mi + 2]];
    }

    let make_mouth_variant = |rx: f32, ry: f32, fname: &str| -> Result<String, String> {
        let mut mbuf = base.clone();
        let x0 = ((mcx - rx - 4.0).floor() as isize).max(0) as usize;
        let x1 = ((mcx + rx + 4.0).ceil() as isize).min(w as isize - 1) as usize;
        let y0 = ((mcy - ry - 4.0).floor() as isize).max(0) as usize;
        let y1 = ((mcy + ry + 4.0).ceil() as isize).min(h as isize - 1) as usize;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let i = (y * w + x) * 4;
                if mbuf[i + 3] < 40 { continue; }
                let nx = (x as f32 - mcx) / rx;
                let ny = (y as f32 - mcy) / ry;
                let r2 = nx * nx + ny * ny;
                if r2 <= 0.76 {
                    let is_tongue = ny > 0.25 && nx.abs() < 0.65;
                    let col = if is_tongue { [232u8, 118, 122] } else { [122u8, 30, 38] };
                    mbuf[i] = col[0];
                    mbuf[i + 1] = col[1];
                    mbuf[i + 2] = col[2];
                } else if r2 <= 1.18 {
                    mbuf[i] = ink_rgb[0];
                    mbuf[i + 1] = ink_rgb[1];
                    mbuf[i + 2] = ink_rgb[2];
                } else if r2 <= 1.8 && mbuf[i].max(mbuf[i + 1]).max(mbuf[i + 2]) < 75 {
                    // Gently clean original closed mouth ink right around the new open mouth
                    mbuf[i] = muzzle_rgb[0];
                    mbuf[i + 1] = muzzle_rgb[1];
                    mbuf[i + 2] = muzzle_rgb[2];
                }
            }
        }
        let fp = out_dir.join(fname);
        let png = yanshi_render::png::encode_png(w as u32, h as u32, &mbuf)
            .ok_or_else(|| format!("编码 {fname} 失败"))?;
        std::fs::write(&fp, png).map_err(|e| format!("写入 {fname} 失败: {e}"))?;
        Ok(fp.to_string_lossy().into_owned())
    };

    let talk_ah_path = make_mouth_variant((hw * 0.085).clamp(6.0, 11.0), (hh * 0.068).clamp(4.5, 8.5), "head_talk_ah.png")?;
    let talk_oh_path = make_mouth_variant((hw * 0.055).clamp(4.5, 7.5), (hh * 0.065).clamp(4.5, 8.0), "head_talk_oh.png")?;
    let talk_eh_path = make_mouth_variant((hw * 0.095).clamp(6.5, 11.5), (hh * 0.036).clamp(3.2, 5.2), "head_talk_eh.png")?;

    Ok(Some(FacialSwapLibrary {
        neutral_path: head_path.clone(),
        blink_path: blink_path.to_string_lossy().into_owned(),
        talk_ah_path,
        talk_oh_path,
        talk_eh_path,
    }))
}

/// 动作状态机单个动作段落（支持多动作无缝混合编排，如 `sneak -> jump -> run`）。

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionSegment {
    pub action: RigActionPreset,
    /// 本段持续帧数（24fps 下 48 帧 = 2 秒）。
    pub duration_frames: u32,
    /// 与上一段的平滑过渡帧数（默认 6 帧，三次平滑插值，消除切动作瞬移）。
    #[serde(default = "default_blend_frames")]
    pub blend_frames: u32,
}

fn default_blend_frames() -> u32 {
    6
}

/// 解析 CLI 简写动作序列字符串，例如 `"sneak:42,jump:36,run:42"`。
#[must_use]
pub fn parse_action_sequence_spec(spec: &str) -> Vec<ActionSegment> {
    let mut out = Vec::new();
    for token in spec.split(',') {
        let tok = token.trim();
        if tok.is_empty() {
            continue;
        }
        let mut it = tok.split(':');
        let name = it.next().unwrap_or("idle_wave").trim();
        let dur = it
            .next()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(48)
            .clamp(8, 2400);
        let blend = it
            .next()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .unwrap_or(6)
            .min(dur / 2);
        out.push(ActionSegment {
            action: RigActionPreset::from_name(name),
            duration_frames: dur,
            blend_frames: blend,
        });
    }
    out
}

#[derive(Clone, Copy, Debug)]
struct ActionPoseSample {
    torso_ang: f32,
    torso_oy: f32,
    torso_sx: f32,
    torso_sy: f32,
    head_ang: f32,
    arm_r_0: f32,
    arm_r_1: f32,
    arm_l_0: f32,
    arm_l_1: f32,
    leg_l_th: f32,
    leg_l_sh: f32,
    leg_r_th: f32,
    leg_r_sh: f32,
    tail_0: f32,
    tail_1: f32,
    vx_per_frame: f32,
    world_jump_y: f32,
}

impl ActionPoseSample {
    fn lerp(self, other: Self, w: f32) -> Self {
        let t = w.clamp(0.0, 1.0);
        let m = |a: f32, b: f32| a + (b - a) * t;
        Self {
            torso_ang: m(self.torso_ang, other.torso_ang),
            torso_oy: m(self.torso_oy, other.torso_oy),
            torso_sx: m(self.torso_sx, other.torso_sx),
            torso_sy: m(self.torso_sy, other.torso_sy),
            head_ang: m(self.head_ang, other.head_ang),
            arm_r_0: m(self.arm_r_0, other.arm_r_0),
            arm_r_1: m(self.arm_r_1, other.arm_r_1),
            arm_l_0: m(self.arm_l_0, other.arm_l_0),
            arm_l_1: m(self.arm_l_1, other.arm_l_1),
            leg_l_th: m(self.leg_l_th, other.leg_l_th),
            leg_l_sh: m(self.leg_l_sh, other.leg_l_sh),
            leg_r_th: m(self.leg_r_th, other.leg_r_th),
            leg_r_sh: m(self.leg_r_sh, other.leg_r_sh),
            tail_0: m(self.tail_0, other.tail_0),
            tail_1: m(self.tail_1, other.tail_1),
            vx_per_frame: m(self.vx_per_frame, other.vx_per_frame),
            world_jump_y: m(self.world_jump_y, other.world_jump_y),
        }
    }
}

/// 周期性平滑插值器（用于 Richard Williams 经典四拍步态：Contact → Down → Passing → Push-off → High-Knee Swing）。
fn sample_cyclic_keys(keys: &[(f32, f32)], phase_01: f32) -> f32 {
    let p = phase_01.rem_euclid(1.0);
    for w in keys.windows(2) {
        let (t0, v0) = w[0];
        let (t1, v1) = w[1];
        if p >= t0 && p <= t1 {
            let u = ((p - t0) / (t1 - t0).max(1e-5)).clamp(0.0, 1.0);
            let s = u * u * (3.0 - 2.0 * u);
            return v0 + (v1 - v0) * s;
        }
    }
    keys[0].1
}

/// 生物力学单腿四拍步态求值器：返回 `(世界系大腿绝对角 deg, 膝盖后屈相对角 deg)`。
/// 面向右侧（+X）坐标系：`< 90°` 为向前迈腿，`> 90°` 为向后蹬地，`knee > 0` 为小腿向后自然屈膝。
fn eval_biomechanical_gait_leg(action: RigActionPreset, phase_01: f32) -> (f32, f32) {
    match action {
        RigActionPreset::WalkCycle => {
            // Contact(0.00) -> Down(0.14) -> Passing(0.32) -> Push-off(0.50) -> Back-Lift(0.68) -> High-Swing(0.86) -> Contact(1.00)
            const TH: [(f32, f32); 7] = [
                (0.00, 62.0), (0.14, 74.0), (0.32, 92.0), (0.50, 118.0),
                (0.68, 102.0), (0.86, 56.0), (1.00, 62.0),
            ];
            const KN: [(f32, f32); 7] = [
                (0.00, 6.0), (0.14, 22.0), (0.32, 8.0), (0.50, 14.0),
                (0.68, 62.0), (0.86, 40.0), (1.00, 6.0),
            ];
            (sample_cyclic_keys(&TH, phase_01), sample_cyclic_keys(&KN, phase_01))
        }
        RigActionPreset::SneakTiptoe => {
            // 经典卡通踮脚高抬腿潜行：自然高抬膝(54°/+58°) → 试探轻落脚尖 → 屈膝缓移重心（DQS 零撕裂安全域）
            const TH: [(f32, f32); 7] = [
                (0.00, 62.0), (0.18, 76.0), (0.36, 94.0), (0.52, 114.0),
                (0.68, 98.0), (0.84, 54.0), (1.00, 62.0),
            ];
            const KN: [(f32, f32); 7] = [
                (0.00, 14.0), (0.18, 26.0), (0.36, 16.0), (0.52, 20.0),
                (0.68, 56.0), (0.84, 58.0), (1.00, 14.0),
            ];
            (sample_cyclic_keys(&TH, phase_01), sample_cyclic_keys(&KN, phase_01))
        }
        RigActionPreset::RunSprint => {
            // 电视动画高速冲刺跑：大幅前跨(56°) → 强力后蹬(124°) → 后脚跟高折踢臀(+64°) → 提膝前甩（DQS 零撕裂安全域）
            const TH: [(f32, f32); 7] = [
                (0.00, 58.0), (0.15, 76.0), (0.32, 100.0), (0.48, 124.0),
                (0.66, 108.0), (0.84, 56.0), (1.00, 58.0),
            ];
            const KN: [(f32, f32); 7] = [
                (0.00, 10.0), (0.15, 28.0), (0.32, 16.0), (0.48, 14.0),
                (0.66, 64.0), (0.84, 46.0), (1.00, 10.0),
            ];
            (sample_cyclic_keys(&TH, phase_01), sample_cyclic_keys(&KN, phase_01))
        }
        _ => (90.0, 0.0),
    }
}

fn eval_action_pose(
    action: RigActionPreset,
    local_f: f32,
    seg_dur: f32,
    arm_r_base: f32,
    arm_l_base: f32,
    tail_base: f32,
) -> ActionPoseSample {
    let u = (local_f / seg_dur.max(1.0)).clamp(0.0, 1.0);
    let (
        torso_lean, torso_sway, freq_hz, bob_amp, head_amp,
        ar1, ar2, al1, al2, vx,
    ) = match action {
        RigActionPreset::IdleWave => (0.0f32, 2.5f32, 0.7f32, 4.0f32, 6.5f32, 14.0f32, 22.0f32, -8.0f32, -10.0f32, 0.0f32),
        RigActionPreset::WalkCycle => (7.0, 3.0, 1.05, 8.5, 4.0, 32.0, 26.0, 32.0, 26.0, 4.2),
        RigActionPreset::SneakTiptoe => (12.0, 4.5, 0.75, 7.0, 5.5, 22.0, 24.0, 22.0, 24.0, 2.4),
        RigActionPreset::RunSprint => (16.0, 5.0, 1.65, 11.0, 5.0, 46.0, 34.0, 46.0, 34.0, 7.6),
        RigActionPreset::JumpAnticipate => (0.0, 3.0, 0.6, 0.0, 9.0, 26.0, 20.0, -26.0, -20.0, 2.2),
        RigActionPreset::TalkExpressive => (1.5, 3.0, 1.1, 4.5, 9.5, 20.0, 26.0, -14.0, -18.0, 0.0),
    };

    let phase_01 = ((local_f / 24.0) * freq_hz).rem_euclid(1.0);
    let ph = phase_01 * std::f32::consts::TAU;
    let is_loco = matches!(
        action,
        RigActionPreset::WalkCycle | RigActionPreset::SneakTiptoe | RigActionPreset::RunSprint
    );

    // 2x-frequency stride bob: lowest at Down(0.14, 0.64), highest at Passing/Up(0.36, 0.86)
    let stride_wave = ((phase_01 - 0.14) * 2.0 * std::f32::consts::TAU).cos();
    let (torso_oy, torso_sx, torso_sy, world_jump_y) = if action == RigActionPreset::JumpAnticipate {
        if u < 0.24 {
            let s = ((u / 0.24) * std::f32::consts::FRAC_PI_2).sin();
            (16.0 * s, 1.0 + 0.14 * s, 1.0 - 0.18 * s, 0.0)
        } else if u < 0.72 {
            let arc = (((u - 0.24) / 0.48) * std::f32::consts::PI).sin();
            (-10.0 * arc, 1.0 - 0.09 * arc, 1.0 + 0.13 * arc, -108.0 * arc)
        } else {
            let t = (u - 0.72) / 0.28;
            let d = (1.0 - t) * (t * std::f32::consts::PI).sin();
            (14.0 * d, 1.0 + 0.12 * d, 1.0 - 0.14 * d, 0.0)
        }
    } else if is_loco {
        // Positive stride_wave = Down pose (slight squash); negative = Passing/Up (slight stretch)
        (bob_amp * stride_wave, 1.0 + 0.032 * stride_wave, 1.0 - 0.036 * stride_wave, 0.0)
    } else {
        let s = ph.sin();
        (-bob_amp * s, 1.0 - 0.018 * s, 1.0 + 0.022 * s, 0.0)
    };

    let torso_ang = if is_loco {
        // Torso pitches slightly forward on push-off and lifts slightly on passing
        torso_lean + torso_sway * ((phase_01 * 2.0 * std::f32::consts::TAU).sin())
    } else {
        torso_lean + torso_sway * ph.sin()
    };

    let (leg_l_th, leg_l_sh, leg_r_th, leg_r_sh) = if action == RigActionPreset::JumpAnticipate {
        if u < 0.24 {
            let s = ((u / 0.24) * std::f32::consts::FRAC_PI_2).sin();
            (90.0 - 24.0 * s, 42.0 * s, 90.0 - 24.0 * s, 42.0 * s)
        } else if u < 0.72 {
            let arc = (((u - 0.24) / 0.48) * std::f32::consts::PI).sin();
            (90.0 + 18.0 * arc, 12.0 * arc, 90.0 + 18.0 * arc, 12.0 * arc)
        } else {
            let t = (u - 0.72) / 0.28;
            let d = (1.0 - t) * (t * std::f32::consts::PI).sin();
            (90.0 - 20.0 * d, 36.0 * d, 90.0 - 20.0 * d, 36.0 * d)
        }
    } else if is_loco {
        let (l_th, l_sh) = eval_biomechanical_gait_leg(action, phase_01);
        let (r_th, r_sh) = eval_biomechanical_gait_leg(action, (phase_01 + 0.5).rem_euclid(1.0));
        // 100% compensate parent torso_ang so leaning forward NEVER drags legs backward!
        (l_th - torso_ang, l_sh, r_th - torso_ang, r_sh)
    } else {
        let s = ph.sin();
        (90.0 - 3.0 * s, 3.0 * s.max(0.0), 90.0 + 3.0 * s, 3.0 * (-s).max(0.0))
    };

    // Counter-swing arms cleanly opposite to legs with delayed elbow follow-through!
    let arm_swing_l = (ph + std::f32::consts::FRAC_PI_2).cos(); // +1 when right leg forward, -1 when left leg forward
    let arm_swing_r = -arm_swing_l;
    let arm_comp = if is_loco { -torso_ang * 0.55 } else { 0.0 };

    ActionPoseSample {
        torso_ang,
        torso_oy,
        torso_sx,
        torso_sy,
        // Horizon-stabilized head with natural 2x step nod lag
        head_ang: -90.0 - torso_ang * 0.85 + head_amp * ((phase_01 * 2.0 - 0.22) * std::f32::consts::TAU).sin(),
        arm_r_0: arm_r_base + arm_comp + ar1 * arm_swing_r,
        arm_r_1: ar2 * ((ph - 0.65).sin()).max(-0.35),
        arm_l_0: arm_l_base + arm_comp + al1 * arm_swing_l,
        arm_l_1: al2 * ((ph + std::f32::consts::PI - 0.65).sin()).max(-0.35),
        leg_l_th,
        leg_l_sh,
        leg_r_th,
        leg_r_sh,
        tail_0: tail_base + 16.0 * (ph + 0.4).sin(),
        tail_1: 26.0 * (ph - 0.45).sin(),
        vx_per_frame: vx,
        world_jump_y,
    }
}

/// 导演级**多动作平滑混合状态机骨骼工程（Action Blend Sequencer）**：
/// 将任意多个 `ActionSegment`（如 `sneak:42 -> jump:36 -> run:42`）在段落交界处以三次 Smoothstep
/// 交叉混合全部 12 根 DQS 软蒙皮骨骼角度与挤压拉伸，同时连续积分世界水平位移 `tx`（零回跳、零瞬移）。
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn build_sequenced_skinned_rig_project(
    title: &str,
    canvas_w: u32,
    canvas_h: u32,
    fps: u32,
    bg_image_path: Option<&str>,
    metas: &[SplitPartMeta],
    start_x: f32,
    character_y: f32,
    character_scale: f32,
    segments: &[ActionSegment],
) -> AnimationProject {
    build_sequenced_skinned_rig_project_ex(
        title, canvas_w, canvas_h, fps, bg_image_path, metas,
        start_x, character_y, character_scale, segments, None,
    )
}

/// 扩展版多动作状态机骨骼工程：额外支持 `FacialSwapLibrary`（自动眨眼 + 说话对口型逐帧替换挂载到 `head` DQS 网格）
/// 以及自动地影分离的接地阴影轨（起跳时影子留在地面自然缩小淡出）。
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn build_sequenced_skinned_rig_project_ex(
    title: &str,
    canvas_w: u32,
    canvas_h: u32,
    fps: u32,
    bg_image_path: Option<&str>,
    metas: &[SplitPartMeta],
    start_x: f32,
    character_y: f32,
    character_scale: f32,
    segments: &[ActionSegment],
    facial: Option<&FacialSwapLibrary>,
) -> AnimationProject {
    let segs: Vec<ActionSegment> = if segments.is_empty() {
        vec![ActionSegment { action: RigActionPreset::IdleWave, duration_frames: 72, blend_frames: 6 }]
    } else {
        segments.to_vec()
    };
    let total_frames: u32 = segs.iter().map(|s| s.duration_frames.max(4)).sum();

    let find_meta = |role: PartRole| metas.iter().find(|m| m.role == role);
    let (tx0, ty0) = find_meta(PartRole::Torso).map(|m| (m.pivot_x, m.pivot_y)).unwrap_or((128.0, 145.0));

    let limb_geom = |role: PartRole| -> (f32, f32, f32, f32, f32) {
        if let Some(m) = find_meta(role) {
            let cx = (m.bbox[0] + m.bbox[2]) as f32 * 0.5;
            let cy = (m.bbox[1] + m.bbox[3]) as f32 * 0.5;
            let dx = cx - m.pivot_x;
            let dy = cy - m.pivot_y;
            let full = (dx * dx + dy * dy).sqrt().max(18.0) * 1.35;
            (m.pivot_x - tx0, m.pivot_y - ty0, (full * 0.52).max(10.0), (full * 0.48).max(10.0), dy.atan2(dx).to_degrees())
        } else {
            (0.0, 0.0, 16.0, 14.0, 0.0)
        }
    };
    let (ar_lx, ar_ly, ar_s1, ar_s2, ar_base) = limb_geom(PartRole::ArmRight);
    let (al_lx, al_ly, al_s1, al_s2, al_base) = limb_geom(PartRole::ArmLeft);
    let (tl_lx, tl_ly, tl_s1, tl_s2, tl_base) = limb_geom(PartRole::Tail);

    // Precompute segment start frames
    let mut seg_starts = Vec::with_capacity(segs.len());
    let mut acc_f = 0u32;
    for s in &segs {
        seg_starts.push(acc_f);
        acc_f += s.duration_frames.max(4);
    }

    // Sample & smooth-blend every bone channel + continuous world (tx, ty) every 2 frames
    let mut k_torso_ang = Vec::new();
    let mut k_torso_oy = Vec::new();
    let mut k_torso_sx = Vec::new();
    let mut k_torso_sy = Vec::new();
    let mut k_head_ang = Vec::new();
    let mut k_ar0 = Vec::new();
    let mut k_ar1 = Vec::new();
    let mut k_al0 = Vec::new();
    let mut k_al1 = Vec::new();
    let mut k_ll_th = Vec::new();
    let mut k_ll_sh = Vec::new();
    let mut k_lr_th = Vec::new();
    let mut k_lr_sh = Vec::new();
    let mut k_tl0 = Vec::new();
    let mut k_tl1 = Vec::new();
    let mut k_root_tf = Vec::new();

    // Measure actual anatomical leg lengths & rest angles from split leg parts for ZERO foot-floating!
    let leg_geom = |role: PartRole| -> (f32, f32, f32, f32, f32) {
        if let Some(m) = find_meta(role) {
            let foot_x = (m.bbox[0] + m.bbox[2]) as f32 * 0.5;
            let foot_y = m.bbox[3] as f32;
            let dx = foot_x - m.pivot_x;
            let dy = (foot_y - m.pivot_y).max(16.0);
            let full = (dx * dx + dy * dy).sqrt().max(24.0);
            let rest_ang = dy.atan2(dx).to_degrees().clamp(62.0, 118.0);
            (m.pivot_x - tx0, m.pivot_y - ty0, (full * 0.52).max(12.0), (full * 0.48).max(12.0), rest_ang)
        } else {
            (0.0, 26.0, 16.0, 16.0, 90.0)
        }
    };
    let (ll_lx, ll_ly, ll_s1, ll_s2, ll_rest) = leg_geom(PartRole::LegLeft);
    let (lr_lx, lr_ly, lr_s1, lr_s2, lr_rest) = leg_geom(PartRole::LegRight);
    let rest_foot_y_l = ll_ly + (ll_s1 + ll_s2) * ll_rest.to_radians().sin();
    let rest_foot_y_r = lr_ly + (lr_s1 + lr_s2) * lr_rest.to_radians().sin();
    let rest_floor_y = rest_foot_y_l.max(rest_foot_y_r);

    let mut cur_world_x = start_x;
    let mut prev_stance_foot_x: Option<(bool, f32)> = None;

    for f in (0..=total_frames).step_by(2) {
        let mut si = segs.len() - 1;
        for (idx, &st) in seg_starts.iter().enumerate() {
            if f >= st && f < st + segs[idx].duration_frames.max(4) {
                si = idx;
                break;
            }
        }
        let seg = segs[si];
        let local_f = (f.saturating_sub(seg_starts[si])) as f32;
        let seg_dur = seg.duration_frames.max(4) as f32;
        let mut pose = eval_action_pose(seg.action, local_f, seg_dur, ar_base, al_base, tl_base);

        if si > 0 && seg.blend_frames > 0 && local_f < seg.blend_frames as f32 {
            let prev = segs[si - 1];
            let prev_end = eval_action_pose(
                prev.action,
                prev.duration_frames.max(4) as f32,
                prev.duration_frames.max(4) as f32,
                ar_base, al_base, tl_base,
            );
            let t = (local_f / seg.blend_frames as f32).clamp(0.0, 1.0);
            let smooth = t * t * (3.0 - 2.0 * t);
            pose = prev_end.lerp(pose, smooth);
        }

        let is_loco = matches!(
            seg.action,
            RigActionPreset::WalkCycle | RigActionPreset::SneakTiptoe | RigActionPreset::RunSprint
        );
        // For stationary actions (Idle/Talk/Jump), offset gently around painted rest angles;
        // For locomotion (Walk/Sneak/Run), drive BOTH thighs symmetrically in true anatomical world space
        // so front & back legs genuinely CROSS and PASS each other instead of shuffling in a frozen split!
        if !is_loco {
            pose.leg_l_th = ll_rest + (pose.leg_l_th - 90.0);
            pose.leg_r_th = lr_rest + (pose.leg_r_th - 90.0);
        }

        // TRUE GROUND-PLANE FOOT-LOCK KINEMATICS (accounting for parent torso_ang!):
        // Compute exact world-space (foot_x, foot_y) of BOTH legs and pin the lowest (stance) foot strictly to rest_floor_y!
        let th_l = (pose.torso_ang + pose.leg_l_th).to_radians();
        let sh_l = (pose.torso_ang + pose.leg_l_th + pose.leg_l_sh).to_radians();
        let fl_x = ll_lx + ll_s1 * th_l.cos() + ll_s2 * sh_l.cos();
        let fl_y = ll_ly + ll_s1 * th_l.sin() + ll_s2 * sh_l.sin();

        let th_r = (pose.torso_ang + pose.leg_r_th).to_radians();
        let sh_r = (pose.torso_ang + pose.leg_r_th + pose.leg_r_sh).to_radians();
        let fr_x = lr_lx + lr_s1 * th_r.cos() + lr_s2 * sh_r.cos();
        let fr_y = lr_ly + lr_s1 * th_r.sin() + lr_s2 * sh_r.sin();
        if is_loco {
            // Pin lowest foot strictly to floorboard (hip naturally drops when legs spread -> ZERO floating!)
            let lowest_foot_y = fl_y.max(fr_y);
            pose.torso_oy = (rest_floor_y - lowest_foot_y).clamp(-6.0, 22.0);

            // Stride-locked floor traction: advance world_x by exact backward sweep of the planted stance foot!
            let left_is_stance = fl_y >= fr_y;
            let cur_stance_x = if left_is_stance { fl_x } else { fr_x };
            if f > 0 {
                let foot_push = match prev_stance_foot_x {
                    Some((was_left, prev_x)) if was_left == left_is_stance => {
                        ((prev_x - cur_stance_x) * character_scale).clamp(0.0, 26.0)
                    }
                    _ => pose.vx_per_frame * 2.0 * character_scale,
                };
                // Blend 75% exact stance-foot push + 25% smooth momentum so transitions never stall
                cur_world_x += foot_push * 0.75 + (pose.vx_per_frame * 2.0 * character_scale) * 0.25;
            }
            prev_stance_foot_x = Some((left_is_stance, cur_stance_x));
        } else {
            prev_stance_foot_x = None;
            if f > 0 {
                cur_world_x += pose.vx_per_frame * 2.0 * character_scale;
            }
        }
        let ff = f as f32;
        k_torso_ang.push(Keyframe { frame: ff, value: pose.torso_ang, easing: Easing::Linear });
        k_torso_oy.push(Keyframe { frame: ff, value: pose.torso_oy, easing: Easing::Linear });
        k_torso_sx.push(Keyframe { frame: ff, value: pose.torso_sx, easing: Easing::Linear });
        k_torso_sy.push(Keyframe { frame: ff, value: pose.torso_sy, easing: Easing::Linear });
        k_head_ang.push(Keyframe { frame: ff, value: pose.head_ang, easing: Easing::Linear });
        k_ar0.push(Keyframe { frame: ff, value: pose.arm_r_0, easing: Easing::Linear });
        k_ar1.push(Keyframe { frame: ff, value: pose.arm_r_1, easing: Easing::Linear });
        k_al0.push(Keyframe { frame: ff, value: pose.arm_l_0, easing: Easing::Linear });
        k_al1.push(Keyframe { frame: ff, value: pose.arm_l_1, easing: Easing::Linear });
        k_ll_th.push(Keyframe { frame: ff, value: pose.leg_l_th, easing: Easing::Linear });
        k_ll_sh.push(Keyframe { frame: ff, value: pose.leg_l_sh, easing: Easing::Linear });
        k_lr_th.push(Keyframe { frame: ff, value: pose.leg_r_th, easing: Easing::Linear });
        k_lr_sh.push(Keyframe { frame: ff, value: pose.leg_r_sh, easing: Easing::Linear });
        k_tl0.push(Keyframe { frame: ff, value: pose.tail_0, easing: Easing::Linear });
        k_tl1.push(Keyframe { frame: ff, value: pose.tail_1, easing: Easing::Linear });
        k_root_tf.push(Keyframe {
            frame: ff,
            value: Transform2D {
                tx: cur_world_x,
                ty: character_y + pose.world_jump_y,
                sx: character_scale,
                sy: character_scale,
                ..Default::default()
            },
            easing: Easing::Linear,
        });
    }

    let mut bones = vec![BoneDef {
        id: "torso".into(), parent: None, local_x: tx0, local_y: ty0, length: 36.0,
        angle_deg: AnimTrack::from_keyframes(0.0, k_torso_ang), rest_angle_deg: Some(0.0),
        offset_y: Some(AnimTrack::from_keyframes(0.0, k_torso_oy)),
        scale_x: Some(AnimTrack::from_keyframes(1.0, k_torso_sx)),
        scale_y: Some(AnimTrack::from_keyframes(1.0, k_torso_sy)),
        ..Default::default()
    }];

    if let Some(hm) = find_meta(PartRole::Head) {
        bones.push(BoneDef {
            id: "head".into(), parent: Some("torso".into()),
            local_x: hm.pivot_x - tx0, local_y: hm.pivot_y - ty0,
            length: ((hm.bbox[3].saturating_sub(hm.bbox[1])) as f32 * 0.65).max(24.0),
            angle_deg: AnimTrack::from_keyframes(-90.0, k_head_ang), rest_angle_deg: Some(-90.0),
            ..Default::default()
        });
    }
    if find_meta(PartRole::ArmRight).is_some() {
        bones.push(BoneDef { id: "arm_r_0".into(), parent: Some("torso".into()), local_x: ar_lx, local_y: ar_ly, length: ar_s1, angle_deg: AnimTrack::from_keyframes(ar_base, k_ar0), rest_angle_deg: Some(ar_base), ..Default::default() });
        bones.push(BoneDef { id: "arm_r_1".into(), parent: Some("arm_r_0".into()), local_x: ar_s1, local_y: 0.0, length: ar_s2, angle_deg: AnimTrack::from_keyframes(0.0, k_ar1), rest_angle_deg: Some(0.0), ..Default::default() });
    }
    if find_meta(PartRole::ArmLeft).is_some() {
        bones.push(BoneDef { id: "arm_l_0".into(), parent: Some("torso".into()), local_x: al_lx, local_y: al_ly, length: al_s1, angle_deg: AnimTrack::from_keyframes(al_base, k_al0), rest_angle_deg: Some(al_base), ..Default::default() });
        bones.push(BoneDef { id: "arm_l_1".into(), parent: Some("arm_l_0".into()), local_x: al_s1, local_y: 0.0, length: al_s2, angle_deg: AnimTrack::from_keyframes(0.0, k_al1), rest_angle_deg: Some(0.0), ..Default::default() });
    }
    if find_meta(PartRole::Tail).is_some() {
        bones.push(BoneDef {
            id: "tail_0".into(), parent: Some("torso".into()), local_x: tl_lx, local_y: tl_ly, length: tl_s1,
            angle_deg: AnimTrack::from_keyframes(tl_base, k_tl0), rest_angle_deg: Some(tl_base),
            spring: Some(SpringBoneConfig { stiffness: 32.0, damping: 4.0, gravity_y: 3.0, wind_x: 24.0, wind_hz: 2.2, max_angle_deg: 40.0, seed: 17 }),
            ..Default::default()
        });
        bones.push(BoneDef {
            id: "tail_1".into(), parent: Some("tail_0".into()), local_x: tl_s1, local_y: 0.0, length: tl_s2,
            angle_deg: AnimTrack::from_keyframes(0.0, k_tl1), rest_angle_deg: Some(0.0),
            spring: Some(SpringBoneConfig { stiffness: 24.0, damping: 3.2, gravity_y: 4.0, wind_x: 34.0, wind_hz: 2.5, max_angle_deg: 52.0, seed: 31 }),
            ..Default::default()
        });
    }
    if find_meta(PartRole::LegLeft).is_some() {
        bones.push(BoneDef { id: "leg_l_thigh".into(), parent: Some("torso".into()), local_x: ll_lx, local_y: ll_ly, length: ll_s1, angle_deg: AnimTrack::from_keyframes(ll_rest, k_ll_th), rest_angle_deg: Some(ll_rest), ..Default::default() });
        bones.push(BoneDef { id: "leg_l_shin".into(), parent: Some("leg_l_thigh".into()), local_x: ll_s1, local_y: 0.0, length: ll_s2, angle_deg: AnimTrack::from_keyframes(0.0, k_ll_sh), rest_angle_deg: Some(0.0), ..Default::default() });
    }
    if find_meta(PartRole::LegRight).is_some() {
        bones.push(BoneDef { id: "leg_r_thigh".into(), parent: Some("torso".into()), local_x: lr_lx, local_y: lr_ly, length: lr_s1, angle_deg: AnimTrack::from_keyframes(lr_rest, k_lr_th), rest_angle_deg: Some(lr_rest), ..Default::default() });
        bones.push(BoneDef { id: "leg_r_shin".into(), parent: Some("leg_r_thigh".into()), local_x: lr_s1, local_y: 0.0, length: lr_s2, angle_deg: AnimTrack::from_keyframes(0.0, k_lr_sh), rest_angle_deg: Some(0.0), ..Default::default() });
    }

    let mut sorted_metas: Vec<&SplitPartMeta> = metas.iter().collect();
    sorted_metas.sort_by_key(|m| m.z_index);
    let mut attachments = Vec::new();
    for m in sorted_metas {
        if facial.is_some() && matches!(m.role, PartRole::Eyes | PartRole::Mouth) {
            continue;
        }
        let Some(ref path) = m.file_path else { continue };
        let (owner_bone, bone_ids): (&str, Vec<String>) = match m.role {
            PartRole::Torso => ("torso", vec!["torso".into()]),
            PartRole::Head | PartRole::Eyes | PartRole::Mouth => ("head", vec!["head".into()]),
            PartRole::ArmRight => ("arm_r_0", vec!["torso".into(), "arm_r_0".into(), "arm_r_1".into()]),
            PartRole::ArmLeft => ("arm_l_0", vec!["torso".into(), "arm_l_0".into(), "arm_l_1".into()]),
            PartRole::Tail => ("tail_0", vec!["torso".into(), "tail_0".into(), "tail_1".into()]),
            PartRole::LegLeft => ("leg_l_thigh", vec!["torso".into(), "leg_l_thigh".into(), "leg_l_shin".into()]),
            PartRole::LegRight => ("leg_r_thigh", vec!["torso".into(), "leg_r_thigh".into(), "leg_r_shin".into()]),
        };
        if !bones.iter().any(|b| b.id == owner_bone) { continue; }
        attachments.push(BoneAttachment {
            bone_id: owner_bone.into(), z_order: m.z_index, z_order_track: None,
            visual: BoneAttachmentShape::TexturedMesh {
                file_path: Some(path.clone()), rgba_b64: None, width: 0, height: 0,
                bone_ids, x: 0.0, y: 0.0, scale_x: 1.0, scale_y: 1.0,
                grid_cols: 28, grid_rows: 28, weight_falloff: 2.8, max_influences: 3,
                custom_mesh: None, preserve_volume: true,
                frame_texture_paths: if m.role == PartRole::Head {
                    if let Some(fac) = facial {
                        let mut paths = Vec::with_capacity(total_frames as usize + 1);
                        for f in 0..=total_frames {
                            let mut active_act = segs[segs.len() - 1].action;
                            for (idx, &st) in seg_starts.iter().enumerate() {
                                if f >= st && f < st + segs[idx].duration_frames.max(4) {
                                    active_act = segs[idx].action;
                                    break;
                                }
                            }
                            // Natural periodic blink every ~56 frames (3 frames closed)
                            let is_blink = (f % 56) >= 24 && (f % 56) <= 26;
                            let p_str = if is_blink {
                                &fac.blink_path
                            } else if active_act == RigActionPreset::TalkExpressive {
                                match (f / 4) % 4 {
                                    1 => &fac.talk_ah_path,
                                    2 => &fac.talk_oh_path,
                                    3 => &fac.talk_ah_path,
                                    _ => &fac.neutral_path,
                                }
                            } else {
                                &fac.neutral_path
                            };
                            paths.push(p_str.clone());
                        }
                        paths
                    } else {
                        Vec::new()
                    }
                } else {
                    Vec::new()
                },
            },
        });
    }

    let rig = Rig2D {
        bones, attachments,
        ik_constraints: Vec::new(), fabrik_constraints: Vec::new(),
        foot_locks: Vec::new(), pose_layers: Vec::new(), pose_library: Default::default(),
    };

    let mut tracks = Vec::new();
    if let Some(bg_p) = bg_image_path {
        tracks.push(Track {
            id: "bg_scene".into(), name: "背景画作".into(), parent_id: None,
            z_index: 0, depth: 0.0, parallax_factor: 0.85, screen_space: false,
            blend_mode: BlendMode::SrcOver, exposure: ExposureMode::OnOnes,
            transform: AnimTrack::constant(Transform2D::default()), visible: true,
            in_frame: None, out_frame: None, motion_path: None, reveal_mask: None,
            effects: LayerEffects::default(), oscillate: None, matte_track_id: None,
            matte_inverted: false, matte_feather_px: 0.0, matte_mode: Default::default(),
            time_remap: None, wind_warp: None,
            content: TrackKind::BitmapRgba {
                width: canvas_w, height: canvas_h, rgba_b64: String::new(),
                file_path: Some(bg_p.to_string()), source_layer_id: None,
            },
        });
    }

    // Auto grounded shadow track pinned strictly to floor (shrinks & fades when jumping!)
    let actual_foot_y = metas
        .iter()
        .filter(|m| matches!(m.role, PartRole::LegLeft | PartRole::LegRight))
        .map(|m| m.bbox[3] as f32)
        .fold(228.0f32, f32::max);
    let foot_ground_y = character_y + actual_foot_y * character_scale;
    let mut shadow_kfs = Vec::with_capacity(k_root_tf.len());
    for kf in &k_root_tf {
        let jump_h = (character_y - kf.value.ty).max(0.0);
        let hf = (1.0 - jump_h / 240.0).clamp(0.32, 1.0);
        shadow_kfs.push(Keyframe {
            frame: kf.frame,
            value: Transform2D {
                tx: kf.value.tx + tx0 * character_scale - 80.0,
                ty: foot_ground_y - 30.0,
                sx: hf * character_scale,
                sy: hf * character_scale,
                pivot_x: 80.0,
                pivot_y: 30.0,
                opacity: 0.44 * hf,
                ..Default::default()
            },
            easing: Easing::Linear,
        });
    }
    tracks.push(Track {
        id: "hero_ground_shadow".into(),
        name: "角色接地阴影".into(),
        parent_id: None,
        z_index: 12,
        depth: 0.0,
        parallax_factor: 1.0,
        screen_space: false,
        blend_mode: BlendMode::SrcOver,
        exposure: ExposureMode::OnTwos,
        transform: AnimTrack::from_keyframes(Transform2D::default(), shadow_kfs),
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
        content: TrackKind::StaticShapes {
            canvas_w: 160,
            canvas_h: 60,
            shapes: vec![
                // Outer wide soft ambient shadow
                crate::timeline::VectorShape::Ellipse {
                    cx: 80.0, cy: 30.0, rx: 74.0, ry: 18.0, rot_deg: 0.0,
                    fill: [42, 26, 14, 48], stroke: None, stroke_width: 0.0,
                },
                // Mid penumbra shadow
                crate::timeline::VectorShape::Ellipse {
                    cx: 80.0, cy: 30.0, rx: 56.0, ry: 12.5, rot_deg: 0.0,
                    fill: [36, 22, 12, 85], stroke: None, stroke_width: 0.0,
                },
                // Tight dark floor contact AO directly under planted paws
                crate::timeline::VectorShape::Ellipse {
                    cx: 80.0, cy: 30.0, rx: 38.0, ry: 7.0, rot_deg: 0.0,
                    fill: [28, 16, 8, 130], stroke: None, stroke_width: 0.0,
                },
            ],
        },
    });

    tracks.push(Track {
        id: "hero_sequenced_rig".into(), name: "动作状态机软蒙皮角色".into(), parent_id: None,
        z_index: 20, depth: 0.0, parallax_factor: 1.0, screen_space: false,
        blend_mode: BlendMode::SrcOver, exposure: ExposureMode::OnTwos,
        transform: AnimTrack::from_keyframes(Transform2D { tx: start_x, ty: character_y, sx: character_scale, sy: character_scale, ..Default::default() }, k_root_tf),
        visible: true, in_frame: None, out_frame: None, motion_path: None, reveal_mask: None,
        effects: LayerEffects::default(), oscillate: None, matte_track_id: None,
        matte_inverted: false, matte_feather_px: 0.0, matte_mode: Default::default(),
        time_remap: None, wind_warp: None,
        content: TrackKind::Rigged { canvas_w: 360, canvas_h: 360, rig },
    });

    AnimationProject {
        title: title.into(), width: canvas_w, height: canvas_h, fps, total_frames,
        background_rgba: [248, 244, 236, 255], paper_lock: PaperLockMode::None,
        paper_grain_strength: 0.0, camera: Camera2D::centered(canvas_w, canvas_h),
        tracks, transitions: Vec::new(), markers: Vec::new(),
        post_process: Default::default(), post_process_keyframes: Vec::new(),
        variables: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geodesic_splitter_assigns_raised_waving_hand_to_arm_right_not_head() {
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
        fill_rect(66, 40, 76, 54, [252, 252, 250, 255]);
        fill_rect(72, 62, 88, 72, [175, 42, 48, 255]);
        // Neck & Torso
        fill_rect(72, 80, 88, 88, [188, 120, 62, 255]);
        fill_rect(60, 88, 100, 140, [188, 120, 62, 255]);
        // Right arm extending out AND RAISED HIGH ABOVE NECK (x=122..138, y=42..108) with air gap from head!
        fill_rect(100, 94, 138, 108, [188, 120, 62, 255]);
        fill_rect(122, 42, 138, 108, [188, 120, 62, 255]);
        // Thin curling tail on left lower side (x=22..60, y=126..134)
        fill_rect(22, 126, 60, 134, [215, 150, 135, 255]);
        // Two legs
        fill_rect(60, 140, 74, 185, [188, 120, 62, 255]);
        fill_rect(86, 140, 100, 185, [188, 120, 62, 255]);

        let res = auto_split_character_parts(&img, w, h, PartSplitConfig::default());
        let arm_r = res.parts.iter().find(|p| p.role == PartRole::ArmRight).expect("arm_r");
        let head = res.parts.iter().find(|p| p.role == PartRole::Head).expect("head");
        // Raised hand pixel (130, 50) MUST belong to arm_r and NOT head!
        assert!(arm_r.rgba[(50 * w + 130) * 4 + 3] > 200, "raised hand must be in arm_r");
        assert_eq!(head.rgba[(50 * w + 130) * 4 + 3], 0, "raised hand must NOT leak into head");
    }

    #[test]
    fn scene_extractor_separates_objects_and_inpaints_clean_bg() {
        let (w, h) = (120usize, 80usize);
        let mut scene = vec![0u8; w * h * 4];
        for p in scene.chunks_exact_mut(4) {
            p.copy_from_slice(&[240, 232, 210, 255]); // warm paper bg
        }
        // Paint two distinct objects: a red lantern & a blue boat
        for y in 15..35 {
            for x in 20..40 {
                let i = (y * w + x) * 4;
                scene[i..i + 4].copy_from_slice(&[210, 45, 38, 255]);
            }
        }
        for y in 48..68 {
            for x in 65..100 {
                let i = (y * w + x) * 4;
                scene[i..i + 4].copy_from_slice(&[42, 78, 165, 255]);
            }
        }
        let tmp = std::env::temp_dir().join("yanshi_scene_extract_test");
        let manifest = extract_scene_layers(&scene, w, h, &tmp, 32.0, 100).expect("extract scene");
        assert_eq!(manifest.objects.len(), 2);
        // Boat is lower (y=68) than lantern (y=35), so boat gets higher z_index & parallax!
        assert!(manifest.objects[1].z_index > manifest.objects[0].z_index);
        assert!(manifest.objects[1].parallax_factor > manifest.objects[0].parallax_factor);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn action_blend_sequencer_accumulates_continuous_world_x_across_segments() {
        let segs = parse_action_sequence_spec("sneak:40,jump:32,run:40");
        assert_eq!(segs.len(), 3);
        let proj = build_sequenced_skinned_rig_project("SeqTest", 1280, 720, 24, None, &[], 200.0, 420.0, 1.0, &segs);
        assert_eq!(proj.total_frames, 112);
        let t0 = proj.tracks[0].transform.sample(0.0);
        let t1 = proj.tracks[0].transform.sample(40.0);
        let t2 = proj.tracks[0].transform.sample(112.0);
        assert!(t1.tx > t0.tx + 50.0, "sneak should move forward smoothly");
        assert!(t2.tx > t1.tx + 200.0, "jump+run should continue monotonically without reset");
    }

    #[test]
    fn part_splitter_conserves_foreground_pixels_without_ankle_holes() {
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
        fill_rect(60, 20, 104, 76, [112, 126, 142, 255]); // head
        fill_rect(64, 76, 100, 136, [112, 126, 142, 255]); // torso
        // Thin curling tail high on left
        fill_rect(18, 118, 64, 126, [112, 126, 142, 255]);
        // Slender angled back leg + ankle on left
        fill_rect(42, 136, 56, 186, [112, 126, 142, 255]);
        // Front leg on right
        fill_rect(88, 136, 102, 186, [112, 126, 142, 255]);

        let res = auto_split_character_parts(&img, w, h, PartSplitConfig::default());
        // Verify slender back ankle pixel (48, 170) is 100% conserved in leg_l (not sliced off!)
        let leg_l = res.parts.iter().find(|p| p.role == PartRole::LegLeft).expect("leg_l");
        assert!(leg_l.rgba[(170 * w + 48) * 4 + 3] > 200, "slender back ankle must NOT be sliced off");
    }

    #[test]
    fn biomechanical_gait_legs_genuinely_pass_each_other_with_knee_flexion() {
        for preset in [RigActionPreset::WalkCycle, RigActionPreset::SneakTiptoe, RigActionPreset::RunSprint] {
            let mut min_th = f32::MAX;
            let mut max_th = f32::MIN;
            let mut max_kn = 0.0f32;
            for step in 0..48 {
                let (th, kn) = eval_biomechanical_gait_leg(preset, step as f32 / 48.0);
                min_th = min_th.min(th);
                max_th = max_th.max(th);
                max_kn = max_kn.max(kn);
            }
            assert!(min_th < 65.0 && max_th > 112.0, "{preset:?} legs must genuinely pass each other: {min_th}..{max_th}");
            assert!(max_kn >= 55.0, "{preset:?} swing knee must fold >=55 deg: {max_kn}");
        }
    }
}
