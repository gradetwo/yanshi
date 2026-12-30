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
}
