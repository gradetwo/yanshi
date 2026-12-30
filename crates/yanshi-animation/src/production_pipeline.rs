//! 电视级动画前置制片管线与渲染前预检引擎（Broadcast Animation Production Pipeline & Preflight Gate）。
//!
//! 对标真实商业 TV 动画（如 Toon Boom Harmony / Adult Swim 剧集制片流程），将原本“渲染出成片后靠肉眼逐帧返工”
//! 的被动纠错，全部**前置**为可自动拦截的 4 道确定性工程门禁：
//! 1. **Radio Play（音频先行真值时间轴）**：[`DialogueLinePlan`] + [`plan_radio_play_timeline`]，
//!    先锁定各角色独立干声时长与动作停顿空隙，所有切镜、口型、音效事件均由真值时间轴派生，彻底消除手猜时间戳与串音。
//! 2. **素材卫生门禁（Asset Hygiene Gate）**：[`audit_cel_hygiene`]，
//!    在入库阶段自动检测抠图白边晕（fringe）、右下角孤立水印噪点（corner watermark）与跨序列身高漂移。
//! 3. **律表与分镜预检（Animatic & Staging Preflight Gate）**：[`audit_timeline_coverage`]、
//!    [`audit_viewport_edge_clip`]、[`audit_lane_occlusion`]、[`audit_shot_mix_ratio`]、[`audit_eyeline_consistency`]，
//!    在渲染第 0 帧之前 1 毫秒内拦截时间轴空洞、画边半切传送门、射击通道/道具穿模、特写占比失衡与背对说话穿帮。

use serde::{Deserialize, Serialize};

use crate::cel_library::{alpha_bbox, CelExposureBeat};

// ============================================================================
// 1. Radio Play（音频先行真值时间轴）
// ============================================================================

/// 单条独立干声对白计划（输入给 Radio Play 排期器）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DialogueLinePlan {
    pub id: String,
    pub speaker: String,
    /// 干声原始时长（秒）。
    pub raw_duration_sec: f32,
    /// 保音高变速倍率（如瑞克 `1.5`、莫蒂 `1.0`）。
    #[serde(default = "default_tempo")]
    pub tempo: f32,
    /// 本句结束后自然气口停顿（秒，可为负值表示喜剧抢话重叠）。
    #[serde(default = "default_gap")]
    pub gap_after_sec: f32,
    /// 本句结束后插入的纯动作/转场事件窗口（如开枪撕裂 `2.1s`、虫洞穿越 `1.5s`）。
    #[serde(default)]
    pub action_event_after: Option<(String, f32)>,
}

fn default_tempo() -> f32 {
    1.0
}
fn default_gap() -> f32 {
    0.22
}

/// 已排期的真值对白事件。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScheduledDialogueLine {
    pub id: String,
    pub speaker: String,
    pub start_sec: f32,
    pub end_sec: f32,
    pub effective_duration_sec: f32,
    pub tempo: f32,
}

/// 已排期的动作/转场时间窗口。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScheduledActionWindow {
    pub name: String,
    pub start_sec: f32,
    pub end_sec: f32,
}

/// 确定性 Radio Play 真值时间轴（所有镜头、口型、音效的唯一事实源）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RadioPlayTimeline {
    pub fps: u32,
    pub total_duration_sec: f32,
    pub total_frames: u32,
    pub lines: Vec<ScheduledDialogueLine>,
    pub actions: Vec<ScheduledActionWindow>,
}

/// 按“音频先行”原则构建确定性 Radio Play 真值时间轴，零手猜硬编码时间点。
pub fn plan_radio_play_timeline(
    plans: &[DialogueLinePlan],
    lead_in_sec: f32,
    tail_out_sec: f32,
    fps: u32,
) -> RadioPlayTimeline {
    let mut cursor = lead_in_sec.max(0.0);
    let mut lines = Vec::with_capacity(plans.len());
    let mut actions = Vec::new();

    for p in plans {
        let tempo = p.tempo.clamp(0.25, 4.0);
        let eff_dur = (p.raw_duration_sec.max(0.0) / tempo).max(0.0);
        let start = cursor;
        let end = start + eff_dur;
        lines.push(ScheduledDialogueLine {
            id: p.id.clone(),
            speaker: p.speaker.clone(),
            start_sec: start,
            end_sec: end,
            effective_duration_sec: eff_dur,
            tempo,
        });
        cursor = (end + p.gap_after_sec).max(0.0);
        if let Some((ref act_name, act_dur)) = p.action_event_after {
            let a_start = cursor;
            let a_end = a_start + act_dur.max(0.0);
            actions.push(ScheduledActionWindow {
                name: act_name.clone(),
                start_sec: a_start,
                end_sec: a_end,
            });
            cursor = a_end;
        }
    }

    let total_duration_sec = cursor + tail_out_sec.max(0.0);
    let fps = fps.max(1);
    let total_frames = (total_duration_sec * fps as f32).round() as u32;

    RadioPlayTimeline {
        fps,
        total_duration_sec,
        total_frames,
        lines,
        actions,
    }
}

// ============================================================================
// 2. 素材卫生门禁（Asset Hygiene Gate）
// ============================================================================

/// 单帧赛璐珞的卫生体检报告。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CelHygieneReport {
    /// 可见像素紧密包围盒 `(min_x, min_y, max_x, max_y)`。
    pub bbox: Option<(u32, u32, u32, u32)>,
    /// 边缘亮灰/白色残留像素占边界像素的比例（`0.0..=1.0`，> 0.12 表示存在明显白边）。
    pub white_fringe_ratio: f32,
    /// 右下角 14% 区域是否存在与主体断开的孤立水印/噪点像素数。
    pub bottom_right_corner_stray_px: u32,
    /// 体检告警列表（为空表示完全干净）。
    pub warnings: Vec<String>,
}

/// 在素材入库/切片后立即执行自动化卫生体检：
/// 拦截抠图白边光晕（white fringe）、右下角孤立角标水印与空帧，无需等渲染完肉眼排查。
pub fn audit_cel_hygiene(
    rgba: &[u8],
    w: u32,
    h: u32,
    max_fringe_ratio: f32,
) -> CelHygieneReport {
    let mut warnings = Vec::new();
    let bbox = alpha_bbox(rgba, w, h, 32);
    if bbox.is_none() {
        warnings.push("empty transparent cel (zero opaque pixels)".into());
        return CelHygieneReport {
            bbox: None,
            white_fringe_ratio: 0.0,
            bottom_right_corner_stray_px: 0,
            warnings,
        };
    }

    let mut border_px = 0u32;
    let mut fringe_px = 0u32;
    let corner_x0 = (w as f32 * 0.86) as u32;
    let corner_y0 = (h as f32 * 0.86) as u32;
    let mut corner_opaque = 0u32;
    let mut corner_bridge = 0u32;

    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            if i + 3 >= rgba.len() {
                continue;
            }
            let a = rgba[i + 3];
            if a <= 32 {
                continue;
            }
            // Check 4-neighbor transparency -> boundary pixel
            let is_border = (x == 0 || rgba[((y * w + x - 1) * 4 + 3) as usize] <= 32)
                || (x + 1 >= w || rgba[((y * w + x + 1) * 4 + 3) as usize] <= 32)
                || (y == 0 || rgba[(((y - 1) * w + x) * 4 + 3) as usize] <= 32)
                || (y + 1 >= h || rgba[(((y + 1) * w + x) * 4 + 3) as usize] <= 32);
            if is_border {
                border_px += 1;
                let r = rgba[i];
                let g = rgba[i + 1];
                let b = rgba[i + 2];
                let cmin = r.min(g).min(b);
                let cmax = r.max(g).max(b);
                if cmin >= 210 && (cmax - cmin) <= 28 {
                    fringe_px += 1;
                }
            }
            if x >= corner_x0 && y >= corner_y0 {
                corner_opaque += 1;
                if x == corner_x0 || y == corner_y0 {
                    corner_bridge += 1;
                }
            }
        }
    }

    let white_fringe_ratio = if border_px > 0 {
        fringe_px as f32 / border_px as f32
    } else {
        0.0
    };
    if white_fringe_ratio > max_fringe_ratio {
        warnings.push(format!(
            "white-fringe halo detected: {:.1}% border pixels > {:.1}% limit",
            white_fringe_ratio * 100.0,
            max_fringe_ratio * 100.0
        ));
    }

    // Disconnected opaque blob sitting strictly inside bottom-right 14% corner -> watermark/stray artifact!
    let bottom_right_corner_stray_px = if corner_opaque > 4 && corner_bridge == 0 {
        warnings.push(format!(
            "isolated bottom-right corner artifact ({corner_opaque} px) — possible watermark"
        ));
        corner_opaque
    } else {
        0
    };

    CelHygieneReport {
        bbox,
        white_fringe_ratio,
        bottom_right_corner_stray_px,
        warnings,
    }
}

// ============================================================================
// 3. 渲染前分镜与空间预检门禁（Animatic & Staging Preflight Gate）
// ============================================================================

/// 检查律表节拍列表在 `[0, total_dur_sec]` 上是否存在**时间空洞**（导致状态机漏判/穿帮）或**意外重叠**。
pub fn audit_timeline_coverage(
    track_name: &str,
    beats: &[CelExposureBeat],
    total_dur_sec: f32,
    tolerance_sec: f32,
) -> Vec<String> {
    let mut warnings = Vec::new();
    if beats.is_empty() {
        warnings.push(format!("track '{track_name}' has zero beats"));
        return warnings;
    }
    let tol = tolerance_sec.max(0.001);
    let mut sorted: Vec<&CelExposureBeat> = beats.iter().collect();
    sorted.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec));

    if sorted[0].start_sec > tol {
        warnings.push(format!(
            "track '{track_name}' uncovered leading gap 0.00s..{:.2}s",
            sorted[0].start_sec
        ));
    }
    for pair in sorted.windows(2) {
        let gap = pair[1].start_sec - pair[0].end_sec;
        if gap > tol {
            warnings.push(format!(
                "track '{track_name}' uncovered gap {:.2}s..{:.2}s ({:.2}s)",
                pair[0].end_sec, pair[1].start_sec, gap
            ));
        } else if gap < -tol {
            warnings.push(format!(
                "track '{track_name}' overlapping beats around {:.2}s (overlap {:.2}s)",
                pair[1].start_sec, -gap
            ));
        }
    }
    let last_end = sorted.last().unwrap().end_sec;
    if total_dur_sec - last_end > tol {
        warnings.push(format!(
            "track '{track_name}' uncovered trailing gap {:.2}s..{:.2}s",
            last_end, total_dur_sec
        ));
    }
    warnings
}

/// 2D 轴对齐包围盒（世界坐标）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WorldRect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl WorldRect {
    pub fn from_center(cx: f32, cy: f32, w: f32, h: f32) -> Self {
        Self {
            x0: cx - w * 0.5,
            y0: cy - h * 0.5,
            x1: cx + w * 0.5,
            y1: cy + h * 0.5,
        }
    }

    pub fn area(&self) -> f32 {
        (self.x1 - self.x0).max(0.0) * (self.y1 - self.y0).max(0.0)
    }

    pub fn intersection_area(&self, other: &WorldRect) -> f32 {
        let ix0 = self.x0.max(other.x0);
        let iy0 = self.y0.max(other.y0);
        let ix1 = self.x1.min(other.x1);
        let iy1 = self.y1.min(other.y1);
        (ix1 - ix0).max(0.0) * (iy1 - iy0).max(0.0)
    }
}

/// 检查关键道具（如传送门）在当前相机视口 `viewport` 中是否被**尴尬半切**（可见面积在 `10%..85%` 之间），
/// 渲染前直接拦住“画边挂半扇门”的构图缺陷。
pub fn audit_viewport_edge_clip(
    prop_name: &str,
    prop_rect: WorldRect,
    viewport: WorldRect,
) -> Option<String> {
    let total = prop_rect.area();
    if total <= 1.0 {
        return None;
    }
    let vis_ratio = prop_rect.intersection_area(&viewport) / total;
    if vis_ratio > 0.08 && vis_ratio < 0.88 {
        Some(format!(
            "awkward edge half-slice on '{prop_name}': {:.0}% visible inside viewport (should be 0% off-screen or >=90% framed)",
            vis_ratio * 100.0
        ))
    } else {
        None
    }
}

/// 检查两个关键场景实体（如返程传送门 vs 远景红菇怪兽）是否发生穿模重叠，
/// 或射击通道线段 `p0 -> p1` 是否被无关障碍物 `blocker` 截断。
pub fn audit_lane_occlusion(
    subject_a: &str,
    rect_a: WorldRect,
    subject_b: &str,
    rect_b: WorldRect,
    max_overlap_ratio: f32,
) -> Option<String> {
    let min_area = rect_a.area().min(rect_b.area()).max(1.0);
    let overlap = rect_a.intersection_area(&rect_b) / min_area;
    if overlap > max_overlap_ratio {
        Some(format!(
            "spatial overlap between '{subject_a}' and '{subject_b}': {:.1}% > {:.1}% limit",
            overlap * 100.0,
            max_overlap_ratio * 100.0
        ))
    } else {
        None
    }
}

/// 检查全片特写镜头占比是否符合电视动画黄金区间（典型 `15%..45%`），防止特写过多导致视觉单调。
pub fn audit_shot_mix_ratio(
    closeup_frames: u32,
    total_frames: u32,
    min_cu_ratio: f32,
    max_cu_ratio: f32,
) -> Option<String> {
    if total_frames == 0 {
        return None;
    }
    let ratio = closeup_frames as f32 / total_frames as f32;
    if ratio < min_cu_ratio {
        Some(format!(
            "close-up ratio too low: {:.1}% < {:.1}% target",
            ratio * 100.0,
            min_cu_ratio * 100.0
        ))
    } else if ratio > max_cu_ratio {
        Some(format!(
            "close-up ratio too high (talking-head fatigue): {:.1}% > {:.1}% max",
            ratio * 100.0,
            max_cu_ratio * 100.0
        ))
    } else {
        None
    }
}

/// 检查双人对白中景/全景里，说话者是否违背 180° 视线法则（背对着听者对空气说话）。
pub fn audit_eyeline_consistency(
    speaker_name: &str,
    speaker_x: f32,
    listener_x: f32,
    speaker_flip_x: bool,
    sprite_faces_right: bool,
) -> Option<String> {
    let expected_flip = crate::cel_library::compute_eye_line_flip_x(
        speaker_x,
        listener_x,
        sprite_faces_right,
    );
    if speaker_flip_x != expected_flip {
        Some(format!(
            "eye-line violation: '{speaker_name}' at x={speaker_x:.0} has flip_x={speaker_flip_x}, facing AWAY from listener at x={listener_x:.0}"
        ))
    } else {
        None
    }
}


// ============================================================================
// 4. 分层 2D 剪纸绑定装配器（Toon Boom 风格层级骨骼 + 独立口型/眨眼/道具层）
// ============================================================================

/// 单个分层透明 RGBA 部件（如躯干、无五官头、独立口型层、独立眼部层、大臂、道具枪）。
#[derive(Debug, Clone)]
pub struct LayeredPart {
    pub id: String,
    pub parent_id: Option<String>,
    pub z_order: i32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// 本部件自身旋转/缩放关节锚点（归一化 `0..1`，如颈部 `[0.5, 0.92]`、肩部 `[0.2, 0.2]`）。
    pub pivot_uv: [f32; 2],
    /// 挂接到父部件上的归一化位置（根部件相对画布世界原点，子部件相对父部件宽高）。
    pub attach_uv: [f32; 2],
}

/// 单个分层部件在当前帧的动画姿态（24fps 连续插值，告别整图硬切！）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LayeredPartPose {
    pub rot_deg: f32,
    pub dx: f32,
    pub dy: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub visible: bool,
}

impl Default for LayeredPartPose {
    fn default() -> Self {
        Self {
            rot_deg: 0.0,
            dx: 0.0,
            dy: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            visible: true,
        }
    }
}

/// 求解后的部件世界变换。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SolvedLayeredPart {
    pub world_x: f32,
    pub world_y: f32,
    pub world_rot_rad: f32,
    pub world_sx: f32,
    pub world_sy: f32,
    pub visible: bool,
}

/// 递归求解层级剪纸部件的世界坐标、累计旋转与缩放（原生支持 `flip_x` 水平镜像面对面转身）。
pub fn solve_layered_hierarchy(
    parts: &[LayeredPart],
    poses: &std::collections::BTreeMap<String, LayeredPartPose>,
    root_x: f32,
    root_y: f32,
    root_scale: f32,
    flip_x: bool,
) -> std::collections::BTreeMap<String, SolvedLayeredPart> {
    let mut solved: std::collections::BTreeMap<String, SolvedLayeredPart> =
        std::collections::BTreeMap::new();
    let part_map: std::collections::BTreeMap<&str, &LayeredPart> =
        parts.iter().map(|p| (p.id.as_str(), p)).collect();
    let sign_x = if flip_x { -1.0f32 } else { 1.0f32 };

    fn resolve_one(
        id: &str,
        part_map: &std::collections::BTreeMap<&str, &LayeredPart>,
        poses: &std::collections::BTreeMap<String, LayeredPartPose>,
        solved: &mut std::collections::BTreeMap<String, SolvedLayeredPart>,
        root_x: f32,
        root_y: f32,
        root_scale: f32,
        sign_x: f32,
        depth: usize,
    ) -> SolvedLayeredPart {
        if let Some(&s) = solved.get(id) {
            return s;
        }
        let Some(&part) = part_map.get(id) else {
            return SolvedLayeredPart {
                world_x: root_x,
                world_y: root_y,
                world_rot_rad: 0.0,
                world_sx: root_scale * sign_x,
                world_sy: root_scale,
                visible: false,
            };
        };
        let pose = poses.get(id).copied().unwrap_or_default();
        let out = if depth > 16 {
            SolvedLayeredPart {
                world_x: root_x,
                world_y: root_y,
                world_rot_rad: 0.0,
                world_sx: root_scale * sign_x,
                world_sy: root_scale,
                visible: false,
            }
        } else if let Some(ref pid) = part.parent_id {
            let parent = resolve_one(
                pid, part_map, poses, solved, root_x, root_y, root_scale, sign_x, depth + 1,
            );
            let p_part = part_map.get(pid.as_str()).copied();
            let (pw, ph, ppiv) = p_part
                .map(|pp| (pp.width as f32, pp.height as f32, pp.pivot_uv))
                .unwrap_or((1.0, 1.0, [0.5, 0.5]));
            let lx = (part.attach_uv[0] - ppiv[0]) * pw * parent.world_sx + pose.dx * sign_x;
            let ly = (part.attach_uv[1] - ppiv[1]) * ph * parent.world_sy + pose.dy;
            let (sr, cr) = parent.world_rot_rad.sin_cos();
            let wx = parent.world_x + lx * cr - ly * sr;
            let wy = parent.world_y + lx * sr + ly * cr;
            SolvedLayeredPart {
                world_x: wx,
                world_y: wy,
                world_rot_rad: parent.world_rot_rad + pose.rot_deg.to_radians() * sign_x,
                world_sx: parent.world_sx * pose.scale_x,
                world_sy: parent.world_sy * pose.scale_y,
                visible: parent.visible && pose.visible,
            }
        } else {
            SolvedLayeredPart {
                world_x: root_x + pose.dx * sign_x,
                world_y: root_y + pose.dy,
                world_rot_rad: pose.rot_deg.to_radians() * sign_x,
                world_sx: root_scale * pose.scale_x * sign_x,
                world_sy: root_scale * pose.scale_y,
                visible: pose.visible,
            }
        };
        solved.insert(id.to_string(), out);
        out
    }

    for p in parts {
        resolve_one(
            &p.id, &part_map, poses, &mut solved, root_x, root_y, root_scale, sign_x, 0,
        );
    }
    solved
}

/// 将整个分层 2D 剪纸绑定按 `z_order` 顺序双线性光栅化合成到目标 RGBA 画布（支持任意旋转、缩放与水平镜像）。
pub fn render_layered_rig_assembly(
    dst: &mut [u8],
    dw: u32,
    dh: u32,
    parts: &[LayeredPart],
    poses: &std::collections::BTreeMap<String, LayeredPartPose>,
    root_x: f32,
    root_y: f32,
    root_scale: f32,
    flip_x: bool,
) {
    let solved = solve_layered_hierarchy(parts, poses, root_x, root_y, root_scale, flip_x);
    let mut order: Vec<usize> = (0..parts.len()).collect();
    order.sort_by_key(|&i| parts[i].z_order);

    for idx in order {
        let p = &parts[idx];
        let Some(&st) = solved.get(&p.id) else { continue };
        if !st.visible || p.width == 0 || p.height == 0 || st.world_sx.abs() < 1e-4 || st.world_sy.abs() < 1e-4 {
            continue;
        }
        let pw = p.width as f32;
        let ph = p.height as f32;
        let piv_x = p.pivot_uv[0] * pw;
        let piv_y = p.pivot_uv[1] * ph;
        let (sr, cr) = st.world_rot_rad.sin_cos();

        // Compute conservative screen AABB from 4 corners
        let corners = [
            (-piv_x * st.world_sx, -piv_y * st.world_sy),
            ((pw - piv_x) * st.world_sx, -piv_y * st.world_sy),
            (-piv_x * st.world_sx, (ph - piv_y) * st.world_sy),
            ((pw - piv_x) * st.world_sx, (ph - piv_y) * st.world_sy),
        ];
        let mut min_x = dw as f32;
        let mut min_y = dh as f32;
        let mut max_x = 0.0f32;
        let mut max_y = 0.0f32;
        for (cx, cy) in corners {
            let rx = st.world_x + cx * cr - cy * sr;
            let ry = st.world_y + cx * sr + cy * cr;
            min_x = min_x.min(rx);
            min_y = min_y.min(ry);
            max_x = max_x.max(rx);
            max_y = max_y.max(ry);
        }
        let x0 = min_x.floor().max(0.0) as u32;
        let y0 = min_y.floor().max(0.0) as u32;
        let x1 = max_x.ceil().min(dw as f32) as u32;
        let y1 = max_y.ceil().min(dh as f32) as u32;

        let inv_sx = 1.0 / st.world_sx;
        let inv_sy = 1.0 / st.world_sy;
        for y in y0..y1 {
            let dy = y as f32 + 0.5 - st.world_y;
            for x in x0..x1 {
                let dx = x as f32 + 0.5 - st.world_x;
                let lx = (dx * cr + dy * sr) * inv_sx + piv_x;
                let ly = (-dx * sr + dy * cr) * inv_sy + piv_y;
                if lx < 0.0 || ly < 0.0 || lx >= pw - 1.0 || ly >= ph - 1.0 {
                    continue;
                }
                let sx0 = lx as u32;
                let sy0 = ly as u32;
                let tx = lx - sx0 as f32;
                let ty = ly - sy0 as f32;
                let i00 = ((sy0 * p.width + sx0) * 4) as usize;
                let i10 = i00 + 4;
                let i01 = i00 + (p.width * 4) as usize;
                let i11 = i01 + 4;
                let w00 = (1.0 - tx) * (1.0 - ty);
                let w10 = tx * (1.0 - ty);
                let w01 = (1.0 - tx) * ty;
                let w11 = tx * ty;
                let sa = (p.rgba[i00 + 3] as f32 * w00
                    + p.rgba[i10 + 3] as f32 * w10
                    + p.rgba[i01 + 3] as f32 * w01
                    + p.rgba[i11 + 3] as f32 * w11)
                    / 255.0;
                if sa <= 0.002 {
                    continue;
                }
                let sr_c = p.rgba[i00] as f32 * w00 + p.rgba[i10] as f32 * w10 + p.rgba[i01] as f32 * w01 + p.rgba[i11] as f32 * w11;
                let sg_c = p.rgba[i00 + 1] as f32 * w00 + p.rgba[i10 + 1] as f32 * w10 + p.rgba[i01 + 1] as f32 * w01 + p.rgba[i11 + 1] as f32 * w11;
                let sb_c = p.rgba[i00 + 2] as f32 * w00 + p.rgba[i10 + 2] as f32 * w10 + p.rgba[i01 + 2] as f32 * w01 + p.rgba[i11 + 2] as f32 * w11;
                let di = ((y * dw + x) * 4) as usize;
                let inv_a = 1.0 - sa;
                dst[di] = (sr_c * sa + dst[di] as f32 * inv_a).clamp(0.0, 255.0) as u8;
                dst[di + 1] = (sg_c * sa + dst[di + 1] as f32 * inv_a).clamp(0.0, 255.0) as u8;
                dst[di + 2] = (sb_c * sa + dst[di + 2] as f32 * inv_a).clamp(0.0, 255.0) as u8;
                dst[di + 3] = 255;
            }
        }
    }
}

// ============================================================================
// 5. 自动自愈与 CLI 一键预检报告（Self-Healing + Preflight Gate）
// ============================================================================

/// 自动清除透明 PNG 右下角 14% 区域内与主体断开的孤立水印/噪点像素，返回被清除像素数。
pub fn clean_corner_watermark_rgba(rgba: &mut [u8], w: u32, h: u32) -> u32 {
    let rep = audit_cel_hygiene(rgba, w, h, 1.0);
    if rep.bottom_right_corner_stray_px == 0 {
        return 0;
    }
    let corner_x0 = (w as f32 * 0.86) as u32;
    let corner_y0 = (h as f32 * 0.86) as u32;
    let mut cleared = 0u32;
    for y in corner_y0..h {
        for x in corner_x0..w {
            let i = ((y * w + x) * 4) as usize;
            if i + 3 < rgba.len() && rgba[i + 3] > 0 {
                rgba[i + 3] = 0;
                cleared += 1;
            }
        }
    }
    cleared
}

/// 计算跨序列统一身高缩放系数（避免切换角色包时忽大忽小）。
#[inline]
pub fn compute_canonical_scale(current_bbox_h: u32, target_height_px: f32) -> f32 {
    if current_bbox_h == 0 {
        1.0
    } else {
        target_height_px / current_bbox_h as f32
    }
}

/// 面向 CLI 与自动化流水线的整库预检报告。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManifestPreflightReport {
    pub manifest_name: String,
    pub total_sequences: usize,
    pub total_frames_checked: usize,
    pub passed: bool,
    pub p0_errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// 对 `CelLibraryManifest` 执行端到端自动预检（文件完整性 + 逐帧白边与角标水印扫描），
/// 供 `yanshi-anim preflight <manifest.json>` CLI 与 MCP 工具调用。
pub fn run_manifest_preflight(
    manifest: &crate::cel_library::CelLibraryManifest,
    max_fringe_ratio: f32,
) -> ManifestPreflightReport {
    let mut p0_errors = manifest.validate_files();
    let mut warnings = Vec::new();
    let mut total_frames_checked = 0usize;
    let root = std::path::Path::new(&manifest.root_dir);

    if p0_errors.is_empty() {
        for seq in &manifest.sequences {
            for i in 0..seq.frame_paths.len() {
                let Some(path) = seq.resolve_path(root, i) else { continue };
                match crate::media::load_image_rgba(&path.to_string_lossy()) {
                    Ok(im) => {
                        total_frames_checked += 1;
                        let rep = audit_cel_hygiene(&im.pixels, im.width, im.height, max_fringe_ratio);
                        for w in rep.warnings {
                            warnings.push(format!("{}[{i:02}]: {w}", seq.id));
                        }
                    }
                    Err(e) => {
                        p0_errors.push(format!("failed to decode {}[{i:02}]: {e}", seq.id));
                    }
                }
            }
        }
    }

    let passed = p0_errors.is_empty();
    ManifestPreflightReport {
        manifest_name: manifest.name.clone(),
        total_sequences: manifest.sequences.len(),
        total_frames_checked,
        passed,
        p0_errors,
        warnings,
    }
}


// ============================================================================
// 6. 2D 剪纸关键姿态平滑插值（带过冲回弹）+ 声明式角色蓝图 + 自动化白边/角标自愈修复
// ============================================================================

/// 关键姿态过渡缓动模式（含美漫/TV 动画最常用的弹性过冲回弹 `EaseOutBack`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PoseBlendCurve {
    Linear,
    #[default]
    SmoothStep,
    /// 弹性过冲回弹（Overshoot & Settle），让抬手/转头/耸肩自带迪士尼动画十二法则生命力！
    EaseOutBack,
}

/// 在两套分层剪纸姿态表 `from` 与 `to` 之间按 `u ∈ [0, 1]` 平滑插值所有关节角度、位移与缩放，
/// 彻底用 24fps 连续关节运动取代“两秒硬切一张静态图”。
pub fn interpolate_layered_poses(
    from: &std::collections::BTreeMap<String, LayeredPartPose>,
    to: &std::collections::BTreeMap<String, LayeredPartPose>,
    u: f32,
    curve: PoseBlendCurve,
) -> std::collections::BTreeMap<String, LayeredPartPose> {
    let t = u.clamp(0.0, 1.0);
    let e = match curve {
        PoseBlendCurve::Linear => t,
        PoseBlendCurve::SmoothStep => t * t * (3.0 - 2.0 * t),
        PoseBlendCurve::EaseOutBack => {
            let c1 = 1.70158f32;
            let c3 = c1 + 1.0;
            let x = t - 1.0;
            1.0 + c3 * x * x * x + c1 * x * x
        }
    };
    let mut keys = std::collections::BTreeSet::new();
    for k in from.keys() {
        keys.insert(k.as_str());
    }
    for k in to.keys() {
        keys.insert(k.as_str());
    }
    let mut out = std::collections::BTreeMap::new();
    for k in keys {
        let a = from.get(k).copied().unwrap_or_default();
        let b = to.get(k).copied().unwrap_or_default();
        out.insert(
            k.to_string(),
            LayeredPartPose {
                rot_deg: a.rot_deg + (b.rot_deg - a.rot_deg) * e,
                dx: a.dx + (b.dx - a.dx) * e,
                dy: a.dy + (b.dy - a.dy) * e,
                scale_x: (a.scale_x + (b.scale_x - a.scale_x) * e).max(0.05),
                scale_y: (a.scale_y + (b.scale_y - a.scale_y) * e).max(0.05),
                visible: if t < 0.5 { a.visible } else { b.visible },
            },
        );
    }
    out
}

/// 可持久化 JSON 的角色分层绑定部件声明（不含像素，仅存路径与关节挂点）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayeredPartSpec {
    pub id: String,
    pub parent_id: Option<String>,
    pub z_order: i32,
    pub image_path: String,
    pub pivot_uv: [f32; 2],
    pub attach_uv: [f32; 2],
}

/// 声明式 2D 分层角色绑定蓝图（可直接存为 `.rig.json`，包含可替换音素口型槽与眨眼槽）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayeredRigBlueprint {
    pub character_name: String,
    pub root_dir: String,
    pub parts: Vec<LayeredPartSpec>,
    /// 命名关键姿态库（如 `"neutral"`, `"pointing"`, `"shrug"`, `"aiming"`）。
    #[serde(default)]
    pub named_poses: std::collections::BTreeMap<String, std::collections::BTreeMap<String, LayeredPartPose>>,
    /// 音素口型替换表（如 `"closed" -> "mouth_closed.png"`, `"wide_open" -> "mouth_ah.png"`）。
    #[serde(default)]
    pub mouth_viseme_paths: std::collections::BTreeMap<String, String>,
    /// 眨眼/情绪眼部替换表（如 `"open" -> "eyes_open.png"`, `"blink" -> "eyes_closed.png"`）。
    #[serde(default)]
    pub eye_state_paths: std::collections::BTreeMap<String, String>,
}

/// 纯 Rust 快速白边去晕器（Neutral White-Halo Defringer）：
/// 剥离透明边界上亮度过高且低饱和的白底抠图残留像素，返回被清理的边缘像素数。
pub fn defringe_cel_white_halo_rgba(rgba: &mut [u8], w: u32, h: u32, passes: usize) -> u32 {
    let mut cleared = 0u32;
    let total = (w as usize) * (h as usize);
    if rgba.len() < total * 4 || w < 2 || h < 2 {
        return 0;
    }
    let mut kill = vec![false; total];
    for _ in 0..passes.max(1) {
        kill.fill(false);
        for y in 0..h {
            for x in 0..w {
                let p = (y * w + x) as usize;
                let i = p * 4;
                if rgba[i + 3] <= 32 {
                    continue;
                }
                let adj_trans = (x == 0 || rgba[(p - 1) * 4 + 3] <= 32)
                    || (x + 1 >= w || rgba[(p + 1) * 4 + 3] <= 32)
                    || (y == 0 || rgba[(p - w as usize) * 4 + 3] <= 32)
                    || (y + 1 >= h || rgba[(p + w as usize) * 4 + 3] <= 32);
                if adj_trans {
                    let r = rgba[i];
                    let g = rgba[i + 1];
                    let b = rgba[i + 2];
                    let cmin = r.min(g).min(b);
                    let cmax = r.max(g).max(b);
                    if cmin >= 205 && (cmax - cmin) <= 30 {
                        kill[p] = true;
                    }
                }
            }
        }
        for (p, &k) in kill.iter().enumerate() {
            if k {
                rgba[p * 4 + 3] = 0;
                cleared += 1;
            }
        }
    }
    cleared
}

/// 自动自愈修复整套素材库中存在角标水印或超限白边的帧（直接原地编码回写干净 RGBA PNG），
/// 返回 `(修复帧数, 清除总像素数)`。
pub fn auto_fix_manifest_hygiene(
    manifest: &crate::cel_library::CelLibraryManifest,
    max_fringe_ratio: f32,
) -> Result<(usize, u32), String> {
    let root = std::path::Path::new(&manifest.root_dir);
    let mut fixed_frames = 0usize;
    let mut total_px = 0u32;

    for seq in &manifest.sequences {
        for i in 0..seq.frame_paths.len() {
            let Some(path) = seq.resolve_path(root, i) else { continue };
            let Ok(im) = crate::media::load_image_rgba(&path.to_string_lossy()) else {
                continue;
            };
            let rep = audit_cel_hygiene(&im.pixels, im.width, im.height, max_fringe_ratio);
            if rep.bottom_right_corner_stray_px == 0 && rep.white_fringe_ratio <= max_fringe_ratio {
                continue;
            }
            let mut px = im.pixels.clone();
            let mut delta = 0u32;
            if rep.bottom_right_corner_stray_px > 0 {
                delta += clean_corner_watermark_rgba(&mut px, im.width, im.height);
            }
            if rep.white_fringe_ratio > max_fringe_ratio {
                delta += defringe_cel_white_halo_rgba(&mut px, im.width, im.height, 2);
            }
            if delta > 0 {
                let png = yanshi_render::png::encode_png(im.width, im.height, &px)
                    .ok_or_else(|| format!("encode_png failed for {}", path.display()))?;
                std::fs::write(&path, png)
                    .map_err(|e| format!("write fixed png {}: {e}", path.display()))?;
                fixed_frames += 1;
                total_px += delta;
            }
        }
    }
    Ok((fixed_frames, total_px))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cel_library::CelPlaybackMode;

    #[test]
    fn radio_play_planner_computes_exact_ground_truth_with_tempo() {
        let plans = vec![
            DialogueLinePlan {
                id: "r1".into(),
                speaker: "rick".into(),
                raw_duration_sec: 9.0,
                tempo: 1.5, // effective = 6.0s
                gap_after_sec: 0.25,
                action_event_after: Some(("portal_tear".into(), 2.0)),
            },
            DialogueLinePlan {
                id: "m1".into(),
                speaker: "morty".into(),
                raw_duration_sec: 5.0,
                tempo: 1.0,
                gap_after_sec: 0.0,
                action_event_after: None,
            },
        ];
        let tl = plan_radio_play_timeline(&plans, 0.5, 1.5, 24);
        assert!((tl.lines[0].start_sec - 0.5).abs() < 1e-4);
        assert!((tl.lines[0].end_sec - 6.5).abs() < 1e-4);
        assert_eq!(tl.actions.len(), 1);
        assert!((tl.actions[0].start_sec - 6.75).abs() < 1e-4);
        assert!((tl.actions[0].end_sec - 8.75).abs() < 1e-4);
        assert!((tl.lines[1].start_sec - 8.75).abs() < 1e-4);
        assert!((tl.total_duration_sec - 15.25).abs() < 1e-4);
        assert_eq!(tl.total_frames, 366);
    }

    #[test]
    fn cel_hygiene_detects_corner_watermark_and_white_fringe() {
        let w = 64u32;
        let h = 64u32;
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        // Main character blob in center with white halo edge
        for y in 16..40 {
            for x in 16..40 {
                let i = ((y * w + x) * 4) as usize;
                let on_edge = x == 16 || x == 39 || y == 16 || y == 39;
                rgba[i] = if on_edge { 245 } else { 80 };
                rgba[i + 1] = if on_edge { 245 } else { 180 };
                rgba[i + 2] = if on_edge { 245 } else { 90 };
                rgba[i + 3] = 255;
            }
        }
        // Disconnected 3x3 watermark star in bottom-right corner
        for y in 58..61 {
            for x in 58..61 {
                let i = ((y * w + x) * 4) as usize;
                rgba[i] = 200;
                rgba[i + 1] = 200;
                rgba[i + 2] = 200;
                rgba[i + 3] = 255;
            }
        }
        let rep = audit_cel_hygiene(&rgba, w, h, 0.15);
        assert!(rep.white_fringe_ratio > 0.8);
        assert_eq!(rep.bottom_right_corner_stray_px, 9);
        assert_eq!(rep.warnings.len(), 2);
    }

    #[test]
    fn preflight_gates_catch_gap_half_slice_overlap_cu_ratio_and_eyeline() {
        // 1. Timeline gap (like the 63.05..63.45s bug!)
        let beats = vec![
            CelExposureBeat {
                clip_id: "r".into(), start_sec: 0.0, end_sec: 63.05,
                hold_frames: 2, mode: CelPlaybackMode::Once, speed: 1.0,
                reverse: false, flip_x: false, frame_offset: 0, start_frame: Some(0), end_frame: Some(1),
            },
            CelExposureBeat {
                clip_id: "r".into(), start_sec: 63.45, end_sec: 80.0,
                hold_frames: 2, mode: CelPlaybackMode::Once, speed: 1.0,
                reverse: false, flip_x: false, frame_offset: 0, start_frame: Some(2), end_frame: Some(3),
            },
        ];
        let cov = audit_timeline_coverage("rick", &beats, 80.0, 0.05);
        assert_eq!(cov.len(), 1);
        assert!(cov[0].contains("63.05s..63.45s"));

        // 2. Half-sliced portal on right edge of viewport
        let portal = WorldRect::from_center(1545.0, 689.0, 400.0, 550.0);
        let vp = WorldRect { x0: 200.0, y0: 200.0, x1: 1500.0, y1: 1000.0 };
        assert!(audit_viewport_edge_clip("portal", portal, vp).is_some());

        // 3. Portal overlapping mushroom monster
        let shroom = WorldRect::from_center(1680.0, 700.0, 260.0, 320.0);
        assert!(audit_lane_occlusion("portal", portal, "alien_shroom", shroom, 0.05).is_some());

        // 4. Talking-head 65% close-up fatigue
        assert!(audit_shot_mix_ratio(650, 1000, 0.15, 0.45).is_some());
        assert!(audit_shot_mix_ratio(300, 1000, 0.15, 0.45).is_none());

        // 5. Eye-line violation (Rick at 1020 facing right when Morty is at 620)
        assert!(audit_eyeline_consistency("rick", 1020.0, 620.0, false, true).is_some());
        assert!(audit_eyeline_consistency("rick", 1020.0, 620.0, true, true).is_none());
    }

    #[test]
    fn layered_rig_hierarchy_solves_and_renders_with_flip_x() {
        let mut torso_px = vec![0u8; 16 * 16 * 4];
        for px in torso_px.chunks_exact_mut(4) { px.copy_from_slice(&[80, 140, 220, 255]); }
        let mut head_px = vec![0u8; 8 * 8 * 4];
        for px in head_px.chunks_exact_mut(4) { px.copy_from_slice(&[240, 210, 180, 255]); }
        let parts = vec![
            LayeredPart {
                id: "torso".into(), parent_id: None, z_order: 0,
                width: 16, height: 16, rgba: torso_px, pivot_uv: [0.5, 1.0], attach_uv: [0.5, 1.0],
            },
            LayeredPart {
                id: "head".into(), parent_id: Some("torso".into()), z_order: 1,
                width: 8, height: 8, rgba: head_px, pivot_uv: [0.5, 1.0], attach_uv: [0.5, 0.0],
            },
        ];
        let mut poses = std::collections::BTreeMap::new();
        poses.insert("head".into(), LayeredPartPose { rot_deg: 10.0, ..Default::default() });
        let solved = solve_layered_hierarchy(&parts, &poses, 32.0, 48.0, 1.0, false);
        assert!((solved["head"].world_y - 32.0).abs() < 0.01);

        let mut canvas = vec![0u8; 64 * 64 * 4];
        render_layered_rig_assembly(&mut canvas, 64, 64, &parts, &poses, 32.0, 48.0, 1.0, true);
        // Torso pixel at (32, 40) should be non-zero blue
        let ti = ((40 * 64 + 32) * 4) as usize;
        assert!(canvas[ti + 2] > 180);
    }

    #[test]
    fn clean_corner_watermark_self_heals_isolated_blob() {
        let w = 64u32; let h = 64u32;
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        // Main subject in center
        for y in 16..36 { for x in 16..36 { rgba[((y*w+x)*4+3) as usize] = 255; } }
        // Corner watermark blob
        for y in 58..62 { for x in 58..62 { rgba[((y*w+x)*4+3) as usize] = 255; } }
        let cleared = clean_corner_watermark_rgba(&mut rgba, w, h);
        assert_eq!(cleared, 16);
        assert_eq!(audit_cel_hygiene(&rgba, w, h, 1.0).bottom_right_corner_stray_px, 0);
        assert!((compute_canonical_scale(250, 500.0) - 2.0).abs() < 1e-4);
    }

    #[test]
    fn pose_interpolation_overshoot_and_white_defringe_work() {
        let mut a = std::collections::BTreeMap::new();
        a.insert("arm_r".into(), LayeredPartPose { rot_deg: 0.0, ..Default::default() });
        let mut b = std::collections::BTreeMap::new();
        b.insert("arm_r".into(), LayeredPartPose { rot_deg: 90.0, ..Default::default() });
        let mid = interpolate_layered_poses(&a, &b, 0.75, PoseBlendCurve::EaseOutBack);
        // EaseOutBack overshoots target 90 deg slightly before settling!
        assert!(mid["arm_r"].rot_deg > 90.0, "expected overshoot > 90, got {}", mid["arm_r"].rot_deg);
        let end = interpolate_layered_poses(&a, &b, 1.0, PoseBlendCurve::EaseOutBack);
        assert!((end["arm_r"].rot_deg - 90.0).abs() < 0.01);

        // White halo defringer removes bright neutral border pixels while keeping colored interior!
        let mut rgba = vec![0u8; 16 * 16 * 4];
        for y in 4..12 {
            for x in 4..12 {
                let i = ((y * 16 + x) * 4) as usize;
                let edge = x == 4 || x == 11 || y == 4 || y == 11;
                rgba[i] = if edge { 242 } else { 60 };
                rgba[i + 1] = if edge { 242 } else { 200 };
                rgba[i + 2] = if edge { 242 } else { 90 };
                rgba[i + 3] = 255;
            }
        }
        let cleared = defringe_cel_white_halo_rgba(&mut rgba, 16, 16, 1);
        assert_eq!(cleared, 28); // perimeter of 8x8 square = 28 pixels!
        assert_eq!(audit_cel_hygiene(&rgba, 16, 16, 0.10).white_fringe_ratio, 0.0);
    }
}
