//! `callig-ir/2.0` 规范化字形逆向拟合中间表示、扩展几何损失/残差热点、
//! Agent 约束映射与确定性物理回放模块。
//!
//! 对应《yanshi-fit 真迹逆向拟合系统开发设计文档（v2.0）》第 5–7 节。

use serde::{Deserialize, Serialize};

use crate::bristle3d::{CornerStyle, EdgeMode, EntryStyle, ExitStyle, StrokeSamplePoint, TipSide};
use crate::callig_fit::{
    FitPlateResult, FittedCharResult, FittedMaterialParams, SourceToWorkAffine,
};
use crate::hanzi_skeleton::{ConnectionStyle, PlannedStroke, StrokeKind};
use crate::tile_field::PixelRect;
use crate::xuan_substrate::XuanPaperKind;
use crate::{InkPhysicsWorld, InkStrokeRequest};

pub const CALLIG_IR_VERSION: &str = "2.0";
pub const AGENT_CONSTRAINTS_VERSION: &str = "agent-constraints/1.0";

/// 顶层 `callig-ir/2.0` 整帖导出结构。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlateIr {
    pub ir_version: String,
    pub kind: String,
    pub producer: IrProducer,
    pub source: IrSource,
    pub material: MaterialIr,
    pub plate_stats: PlateStatsIr,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    pub glyphs: Vec<GlyphIr>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IrProducer {
    pub system: String,
    pub version: String,
    pub commit: String,
    pub run_id: String,
    pub seed: u64,
    pub config_hash: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IrSource {
    pub plate_id: String,
    pub image_path: String,
    pub image_sha256: String,
    pub width: u32,
    pub height: u32,
    pub script: String,
    pub script_variant: String,
    pub layout_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_id: Option<String>,
    pub provenance_grade: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop_manifest_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MaterialIr {
    pub fitted_material: FittedMaterialParams,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fitted_nib_angle_deg: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fitted_nib_ar: Option<f32>,
    pub side_brush_ratio: f32,
    pub confidence: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlateStatsIr {
    pub mean_final_loss: f32,
    pub mean_final_iou: f32,
    pub mean_final_l1: f32,
    pub outer_evaluations: usize,
    pub total_inner_iterations: usize,
    pub elapsed_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GlyphIr {
    pub glyph_id: String,
    #[serde(rename = "char")]
    pub ch: String,
    pub variant: String,
    pub script: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_id: Option<String>,
    pub provenance_grade: String,
    pub source_crop: SourceCropIr,
    pub geometry: GlyphGeometryIr,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structure: Option<GlyphStructureIr>,
    pub strokes: Vec<StrokeIr>,
    pub quality: GlyphQualityIr,
    pub provenance: GlyphProvenanceIr,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceCropIr {
    pub plate_id: String,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub pad: CropPadIr,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct CropPadIr {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GlyphGeometryIr {
    pub em_size: u32,
    pub source_to_em: SourceToEmAffine,
    pub em_bbox: [f32; 4],
    pub ink_bbox_em: [f32; 4],
    pub optical_centroid_em: [f32; 2],
    pub aspect_ratio: f32,
    pub zhonggong_ratio: f32,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct SourceToEmAffine {
    pub scale_x: f32,
    pub scale_y: f32,
    pub rotation_deg: f32,
    pub shear_x: f32,
    pub shear_y: f32,
    pub tx: f32,
    pub ty: f32,
}

impl SourceToEmAffine {
    #[inline]
    pub fn apply(&self, sx: f32, sy: f32) -> (f32, f32) {
        (sx * self.scale_x + self.tx, sy * self.scale_y + self.ty)
    }

    #[inline]
    pub fn invert(&self, ex: f32, ey: f32) -> (f32, f32) {
        let inv_x = 1.0 / self.scale_x.max(1e-6);
        let inv_y = 1.0 / self.scale_y.max(1e-6);
        ((ex - self.tx) * inv_x, (ey - self.ty) * inv_y)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GlyphStructureIr {
    pub ids: String,
    pub structure_kind: String,
    pub component_slots: Vec<ComponentSlotIr>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ComponentSlotIr {
    pub slot: u8,
    pub component: String,
    pub bbox_em: [f32; 4],
    pub width_ratio: f32,
    pub height_ratio: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StrokeIr {
    pub stroke_index: usize,
    pub kind: String,
    pub is_primary: bool,
    pub component_slot: u8,
    pub entry_style: String,
    pub exit_style: String,
    pub edge_mode: String,
    pub corner_style: String,
    pub connection: StrokeConnectionIr,
    pub centerline: StrokeCenterlineIr,
    pub width_profile: WidthProfileIr,
    pub tips: StrokeTipsIr,
    pub confidence: StrokeConfidenceIr,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StrokeConnectionIr {
    pub from_prev: String,
    pub to_next: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub qiansi_bridge_from_prev: Vec<[f32; 2]>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StrokeCenterlineIr {
    pub parameterization: String,
    pub degree: u8,
    pub length_em: f32,
    pub chord_angle_deg: f32,
    pub arc_chord_ratio: f32,
    pub max_curvature: f32,
    pub knots: Vec<StrokeKnotIr>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct StrokeKnotIr {
    pub x_em: f32,
    pub y_em: f32,
    pub width_left_em: f32,
    pub width_right_em: f32,
    pub pressure: f32,
    pub z: f32,
    pub tilt_x: f32,
    pub tilt_y: f32,
    pub roll_deg: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nib_angle_deg: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nib_ar: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tilt_angle_deg: Option<f32>,
    pub speed_em_s: f32,
    pub dwell_ms: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WidthProfileIr {
    pub samples_s: Vec<f32>,
    pub width_left_em: Vec<f32>,
    pub width_right_em: Vec<f32>,
    pub mean_width_em: f32,
    pub thick_thin_ratio: f32,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct StrokeTipsIr {
    pub entry: TipAnchorIr,
    pub exit: TipAnchorIr,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct TipAnchorIr {
    pub x_em: f32,
    pub y_em: f32,
    pub tangent_deg: f32,
    pub width_em: f32,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct StrokeConfidenceIr {
    pub geometry: f32,
    pub width: f32,
    pub kinematics: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GlyphQualityIr {
    pub metrics: QualityMetricsIr,
    pub confidence: f32,
    pub fit_round: u32,
    pub accepted: Option<bool>,
    pub agent_review: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub identified: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ambiguous: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct QualityMetricsIr {
    pub total_loss: f32,
    pub l1_fine: f32,
    pub l1_coarse: f32,
    pub soft_iou: f32,
    pub soft_dice: f32,
    pub halo_diff: f32,
    pub feibai_diff: f32,
    pub edge_chamfer_em: f32,
    pub skeleton_dist_em: f32,
    pub width_rel_err: f32,
    pub endpoint_err_em: f32,
    pub topology_ok: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GlyphProvenanceIr {
    pub fit_run_id: String,
    pub fit_config_hash: String,
    pub topology_source: String,
    pub warm_start_loss: f32,
    pub final_loss: f32,
    pub iterations: usize,
    pub render_replay_sha256: String,
}

/// 供视觉 Agent 定位缺陷的残差热点报告（`residual.json`）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResidualReport {
    pub glyph_id: String,
    pub soft_iou: f32,
    pub soft_dice: f32,
    pub edge_chamfer_em: f32,
    pub skeleton_dist_em: f32,
    pub width_rel_err: f32,
    pub endpoint_err_em: f32,
    pub hotspots: Vec<ResidualHotspot>,
    pub stroke_errors: Vec<StrokeErrorEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResidualHotspot {
    pub id: String,
    pub bbox_em: [f32; 4],
    pub score: f32,
    #[serde(rename = "type")]
    pub kind: String,
    pub stroke_ids: Vec<usize>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct StrokeErrorEntry {
    pub stroke_id: usize,
    pub centerline_dist_em: f32,
    pub width_rel_err: f32,
    pub endpoint_err_em: f32,
}

/// 视觉 Agent 约束输入（`agent_constraints.json`）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AgentConstraints {
    #[serde(default)]
    pub schema_version: String,
    #[serde(default)]
    pub glyph_id: String,
    #[serde(default)]
    pub round: u32,
    #[serde(default)]
    pub from_verdict_id: Option<String>,
    #[serde(default)]
    pub weight_map: Option<String>,
    #[serde(default)]
    pub stroke_hints: Vec<StrokeHint>,
    #[serde(default)]
    pub topology_actions: Vec<TopologyAction>,
    #[serde(default)]
    pub global_hints: Vec<GlobalHint>,
    #[serde(default)]
    pub hard_veto: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StrokeHint {
    pub stroke_id: usize,
    pub action: String,
    #[serde(default)]
    pub delta_em: Option<[f32; 2]>,
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub ratio: Option<f32>,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub nib_angle_deg: Option<f32>,
    #[serde(default)]
    pub nib_ar: Option<f32>,
    #[serde(default)]
    pub max_steps: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TopologyAction {
    pub action: String,
    #[serde(default)]
    pub stroke_id: Option<usize>,
    #[serde(default)]
    pub other_stroke_id: Option<usize>,
    #[serde(default)]
    pub at_s: Option<f32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GlobalHint {
    pub action: String,
    #[serde(default)]
    pub delta_em: Option<[f32; 2]>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConstraintConflict {
    pub stroke_id: Option<usize>,
    pub action: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ApplyConstraintsReport {
    pub applied_count: usize,
    pub frozen_strokes: Vec<usize>,
    pub constraint_conflicts: Vec<ConstraintConflict>,
}

/// 导出元数据选项。
#[derive(Clone, Debug)]
pub struct IrExportMeta {
    pub plate_id: String,
    pub image_path: String,
    pub image_sha256: String,
    pub image_width: u32,
    pub image_height: u32,
    pub layout_mode: String,
    pub script_variant: String,
    pub master_id: Option<String>,
    pub work_id: Option<String>,
    pub provenance_grade: String,
    pub seed: u64,
    pub run_id: String,
    pub commit: String,
    pub created_at: String,
}

impl Default for IrExportMeta {
    fn default() -> Self {
        Self {
            plate_id: "plate_0".into(),
            image_path: String::new(),
            image_sha256: String::new(),
            image_width: 0,
            image_height: 0,
            layout_mode: "vertical_rtl".into(),
            script_variant: "auto".into(),
            master_id: None,
            work_id: None,
            provenance_grade: "authentic".into(),
            seed: 2026,
            run_id: "run_0".into(),
            commit: "next".into(),
            created_at: "2026-12-21T00:00:00Z".into(),
        }
    }
}

/// 确定性 128-bit 双路 FNV-1a 内容摘要（十六进制 `sha256:` 兼容短指纹格式，无额外加密依赖）。
fn deterministic_content_digest(bytes: &[u8]) -> String {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    for (i, &b) in bytes.iter().enumerate() {
        h1 ^= b as u64;
        h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
        h2 ^= (b as u64).wrapping_add((i as u64).wrapping_mul(31));
        h2 = h2.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("fnv128:{h1:016x}{h2:016x}")
}

fn stroke_kind_str(kind: StrokeKind) -> &'static str {
    match kind {
        StrokeKind::Heng => "heng",
        StrokeKind::Shu => "shu",
        StrokeKind::Pie => "pie",
        StrokeKind::Na => "na",
        StrokeKind::Dian => "dian",
        StrokeKind::Ti => "ti",
        StrokeKind::Zhe => "zhe",
        StrokeKind::Gou => "gou",
        StrokeKind::Wan => "wan",
    }
}

fn connection_str(c: ConnectionStyle) -> &'static str {
    match c {
        ConnectionStyle::Independent => "independent",
        ConnectionStyle::Flowing => "flowing",
        ConnectionStyle::SilkThread => "silk_thread",
        ConnectionStyle::Airborne => "airborne",
    }
}

/// 快速 2-pass Chamfer 距离变换（到非零像素集的欧氏近似距离）。
fn chamfer_distance_to_set(binary: &[u8], size: usize) -> Vec<f32> {
    const INF: f32 = 1e6;
    let n = size * size;
    let mut dist = vec![INF; n];
    for i in 0..n {
        if binary[i] != 0 {
            dist[i] = 0.0;
        }
    }
    const D1: f32 = 1.0;
    const D2: f32 = core::f32::consts::SQRT_2;
    for y in 0..size {
        let row = y * size;
        for x in 0..size {
            let idx = row + x;
            let mut d = dist[idx];
            if d == 0.0 {
                continue;
            }
            if x > 0 {
                d = d.min(dist[idx - 1] + D1);
            }
            if y > 0 {
                let up = idx - size;
                d = d.min(dist[up] + D1);
                if x > 0 {
                    d = d.min(dist[up - 1] + D2);
                }
                if x + 1 < size {
                    d = d.min(dist[up + 1] + D2);
                }
            }
            dist[idx] = d;
        }
    }
    for y in (0..size).rev() {
        let row = y * size;
        for x in (0..size).rev() {
            let idx = row + x;
            let mut d = dist[idx];
            if d == 0.0 {
                continue;
            }
            if x + 1 < size {
                d = d.min(dist[idx + 1] + D1);
            }
            if y + 1 < size {
                let dn = idx + size;
                d = d.min(dist[dn] + D1);
                if x > 0 {
                    d = d.min(dist[dn - 1] + D2);
                }
                if x + 1 < size {
                    d = d.min(dist[dn + 1] + D2);
                }
            }
            dist[idx] = d;
        }
    }
    dist
}

fn extract_binary_mask_and_edges(
    ink: &[f32],
    size: usize,
    thresh: f32,
) -> (Vec<u8>, Vec<u8>, usize) {
    let n = size * size;
    let mut mask = vec![0u8; n];
    for i in 0..n {
        if ink[i] >= thresh {
            mask[i] = 1;
        }
    }
    let mut edge = vec![0u8; n];
    let mut cnt = 0usize;
    for y in 0..size {
        let row = y * size;
        for x in 0..size {
            let idx = row + x;
            if mask[idx] == 0 {
                continue;
            }
            let is_boundary = x == 0
                || y == 0
                || x + 1 == size
                || y + 1 == size
                || mask[idx - 1] == 0
                || mask[idx + 1] == 0
                || mask[idx - size] == 0
                || mask[idx + size] == 0;
            if is_boundary {
                edge[idx] = 1;
                cnt += 1;
            }
        }
    }
    (mask, edge, cnt)
}

/// 计算扩展几何指标（`edge_chamfer_em`, `soft_dice`, `skeleton_dist_em`, `width_rel_err`,
/// `endpoint_err_em`, `hotspots`, `stroke_errors`）。
pub fn compute_extended_metrics(
    target_ink: &[f32],
    pred_ink: &[f32],
    strokes: &[PlannedStroke],
    work_size: usize,
    em_per_work_px: f32,
) -> (
    QualityMetricsIr,
    Vec<ResidualHotspot>,
    Vec<StrokeErrorEntry>,
) {
    let n = work_size * work_size;
    if work_size == 0 || target_ink.len() < n || pred_ink.len() < n {
        return (QualityMetricsIr::default(), Vec::new(), Vec::new());
    }

    // 1. Soft Dice & Soft IoU & L1
    let mut inter = 0.0f32;
    let mut sum_t = 0.0f32;
    let mut sum_p = 0.0f32;
    let mut union = 0.0f32;
    let mut l1_sum = 0.0f32;
    for i in 0..n {
        let t = target_ink[i].clamp(0.0, 1.0);
        let p = pred_ink[i].clamp(0.0, 1.0);
        inter += t.min(p);
        union += t.max(p);
        sum_t += t;
        sum_p += p;
        l1_sum += (t - p).abs();
    }
    let soft_dice = ((2.0 * inter) / (sum_t + sum_p + 1e-6)).clamp(0.0, 1.0);
    let soft_iou = (inter / (union + 1e-6)).clamp(0.0, 1.0);
    let l1_fine = l1_sum / n as f32;

    // 2. Edge Chamfer (em units) — 复用 target_mask 避免重复分配与整图遍历
    let (target_mask, edge_t, cnt_t) = extract_binary_mask_and_edges(target_ink, work_size, 0.22);
    let (_pred_mask, edge_p, cnt_p) = extract_binary_mask_and_edges(pred_ink, work_size, 0.22);
    let edge_chamfer_px = if cnt_t > 0 && cnt_p > 0 {
        let dt_t = chamfer_distance_to_set(&edge_t, work_size);
        let dt_p = chamfer_distance_to_set(&edge_p, work_size);
        let mut s_pt = 0.0f32;
        let mut s_tp = 0.0f32;
        for i in 0..n {
            if edge_p[i] != 0 {
                s_pt += dt_t[i].min(work_size as f32);
            }
            if edge_t[i] != 0 {
                s_tp += dt_p[i].min(work_size as f32);
            }
        }
        0.5 * (s_pt / cnt_p as f32 + s_tp / cnt_t as f32)
    } else {
        0.0
    };
    let edge_chamfer_em = edge_chamfer_px * em_per_work_px;

    // 3. Target ink mask EDT (distance to target ink) & stroke-level errors
    let dist_to_target = chamfer_distance_to_set(&target_mask, work_size);

    let mut stroke_errors = Vec::with_capacity(strokes.len());
    let mut skel_dist_sum = 0.0f32;
    let mut width_err_sum = 0.0f32;
    let mut end_err_sum = 0.0f32;
    let mut valid_strokes = 0usize;

    for st in strokes {
        if st.points.len() < 2 {
            continue;
        }
        valid_strokes += 1;
        let mut d_sum = 0.0f32;
        let mut w_err = 0.0f32;
        let m = st.points.len();
        for (pi, pt) in st.points.iter().enumerate() {
            let ix = (pt.x.round() as isize).clamp(0, work_size as isize - 1) as usize;
            let iy = (pt.y.round() as isize).clamp(0, work_size as isize - 1) as usize;
            d_sum += dist_to_target[iy * work_size + ix];

            // 沿法向测目标局部墨宽并与预测宽度比较
            let p_prev = &st.points[pi.saturating_sub(1)];
            let p_next = &st.points[(pi + 1).min(m - 1)];
            let tx = p_next.x - p_prev.x;
            let ty = p_next.y - p_prev.y;
            let tl = (tx * tx + ty * ty).sqrt().max(1e-4);
            let nx = -ty / tl;
            let ny = tx / tl;
            let pred_w = match (pt.width_left, pt.width_right) {
                (Some(wl), Some(wr)) => (wl + wr).max(1.0),
                _ => (st.brush_size_px * pt.pressure.clamp(0.15, 1.0)).max(1.0),
            };
            let max_scan = (pred_w * 1.5).ceil().clamp(2.0, 48.0) as usize;
            let mut target_w = 0.0f32;
            for sign in [-1.0f32, 1.0f32] {
                for step in 1..=max_scan {
                    let sx = (pt.x + nx * sign * step as f32).round() as isize;
                    let sy = (pt.y + ny * sign * step as f32).round() as isize;
                    if sx < 0 || sy < 0 || sx >= work_size as isize || sy >= work_size as isize {
                        break;
                    }
                    if target_ink[sy as usize * work_size + sx as usize] < 0.25 {
                        break;
                    }
                    target_w += 1.0;
                }
            }
            target_w = (target_w + 1.0).max(1.0);
            w_err += ((pred_w - target_w).abs() / target_w.max(1.0)).min(2.0);
        }
        let first = &st.points[0];
        let last = &st.points[m - 1];
        let d_first = dist_to_target[((first.y.round() as isize).clamp(0, work_size as isize - 1)
            as usize)
            * work_size
            + ((first.x.round() as isize).clamp(0, work_size as isize - 1) as usize)];
        let d_last = dist_to_target[((last.y.round() as isize).clamp(0, work_size as isize - 1)
            as usize)
            * work_size
            + ((last.x.round() as isize).clamp(0, work_size as isize - 1) as usize)];
        let mean_d_em = (d_sum / m as f32) * em_per_work_px;
        let mean_w_err = w_err / m as f32;
        let end_em = 0.5 * (d_first + d_last) * em_per_work_px;
        skel_dist_sum += mean_d_em;
        width_err_sum += mean_w_err;
        end_err_sum += end_em;
        stroke_errors.push(StrokeErrorEntry {
            stroke_id: st.stroke_index,
            centerline_dist_em: mean_d_em,
            width_rel_err: mean_w_err,
            endpoint_err_em: end_em,
        });
    }
    let inv_vs = 1.0 / valid_strokes.max(1) as f32;
    let skeleton_dist_em = skel_dist_sum * inv_vs;
    let width_rel_err = width_err_sum * inv_vs;
    let endpoint_err_em = end_err_sum * inv_vs;

    // 4. Residual hotspots (8×8 网格扫描 top-6 高残差块)
    let grid = 8usize;
    let cell = (work_size / grid).max(1);
    let mut cell_scores: Vec<(f32, usize, usize, bool)> = Vec::with_capacity(grid * grid);
    for gy in 0..grid {
        let y0 = gy * cell;
        let y1 = if gy + 1 == grid {
            work_size
        } else {
            (y0 + cell).min(work_size)
        };
        for gx in 0..grid {
            let x0 = gx * cell;
            let x1 = if gx + 1 == grid {
                work_size
            } else {
                (x0 + cell).min(work_size)
            };
            let mut pos_diff = 0.0f32;
            let mut neg_diff = 0.0f32;
            let mut area = 0usize;
            for y in y0..y1 {
                let row = y * work_size;
                for x in x0..x1 {
                    let d = target_ink[row + x] - pred_ink[row + x];
                    if d > 0.0 {
                        pos_diff += d;
                    } else {
                        neg_diff += -d;
                    }
                    area += 1;
                }
            }
            let inv_a = 1.0 / area.max(1) as f32;
            let sp = pos_diff * inv_a;
            let sn = neg_diff * inv_a;
            let (sc, is_missing_ink) = if sp >= sn { (sp, true) } else { (sn, false) };
            if sc > 0.06 {
                cell_scores.push((sc, gx, gy, is_missing_ink));
            }
        }
    }
    cell_scores.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut hotspots = Vec::new();
    for (hi, &(score, gx, gy, is_missing_ink)) in cell_scores.iter().take(6).enumerate() {
        let x0 = (gx * cell) as f32;
        let y0 = (gy * cell) as f32;
        let x1 = ((gx + 1) * cell).min(work_size) as f32;
        let y1 = ((gy + 1) * cell).min(work_size) as f32;
        let mut sids = Vec::new();
        for st in strokes {
            if st
                .points
                .iter()
                .any(|p| p.x >= x0 - 4.0 && p.x <= x1 + 4.0 && p.y >= y0 - 4.0 && p.y <= y1 + 4.0)
            {
                sids.push(st.stroke_index);
            }
        }
        hotspots.push(ResidualHotspot {
            id: format!("hs_{}", hi + 1),
            bbox_em: [
                x0 * em_per_work_px,
                y0 * em_per_work_px,
                x1 * em_per_work_px,
                y1 * em_per_work_px,
            ],
            score,
            kind: if is_missing_ink {
                "target_ink_pred_blank".into()
            } else {
                "pred_ink_target_blank".into()
            },
            stroke_ids: sids,
        });
    }

    let metrics = QualityMetricsIr {
        total_loss: l1_fine + 0.4 * (1.0 - soft_iou) + 0.1 * (1.0 - soft_dice),
        l1_fine,
        l1_coarse: l1_fine,
        soft_iou,
        soft_dice,
        halo_diff: 0.0,
        feibai_diff: 0.0,
        edge_chamfer_em,
        skeleton_dist_em,
        width_rel_err,
        endpoint_err_em,
        topology_ok: !strokes.is_empty(),
    };
    (metrics, hotspots, stroke_errors)
}

/// 将单字拟合结果转换为 `callig-ir/2.0` 的 `GlyphIr` + `ResidualReport`。
pub fn export_glyph_ir_and_residual(
    fc: &FittedCharResult,
    char_idx: usize,
    script: &str,
    work_size: u32,
    meta: &IrExportMeta,
) -> (GlyphIr, ResidualReport) {
    let em_size = 1000u32;
    let ws = work_size.max(1) as f32;
    let em_per_work = em_size as f32 / ws;
    let stw = if fc.source_to_work.work_size > 0 {
        fc.source_to_work
    } else {
        SourceToWorkAffine::from_crop(fc.crop_box, work_size.max(1))
    };
    let s_em = stw.scale * em_per_work;
    let source_to_em = SourceToEmAffine {
        scale_x: s_em,
        scale_y: s_em,
        rotation_deg: 0.0,
        shear_x: 0.0,
        shear_y: 0.0,
        tx: (stw.pad_x - stw.crop_x * stw.scale) * em_per_work,
        ty: (stw.pad_y - stw.crop_y * stw.scale) * em_per_work,
    };

    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut cx_sum = 0.0f32;
    let mut cy_sum = 0.0f32;
    let mut pt_cnt = 0usize;

    let mut strokes_ir = Vec::with_capacity(fc.strokes.len());
    for (si, st) in fc.strokes.iter().enumerate() {
        let mut knots: Vec<StrokeKnotIr> = Vec::with_capacity(st.points.len());
        let mut length_em = 0.0f32;
        let mut max_curv = 0.0f32;
        for (pi, pt) in st.points.iter().enumerate() {
            let x_em = (pt.x * em_per_work).clamp(-500.0, 1500.0);
            let y_em = (pt.y * em_per_work).clamp(-500.0, 1500.0);
            let base_half_em =
                (st.brush_size_px * 0.5 * pt.pressure.clamp(0.12, 1.0) * em_per_work).max(0.5);
            let wl_em = pt
                .width_left
                .map(|v| (v * em_per_work).max(0.0))
                .unwrap_or(base_half_em);
            let wr_em = pt
                .width_right
                .map(|v| (v * em_per_work).max(0.0))
                .unwrap_or(base_half_em);
            min_x = min_x.min(x_em - wl_em);
            min_y = min_y.min(y_em - wl_em);
            max_x = max_x.max(x_em + wr_em);
            max_y = max_y.max(y_em + wr_em);
            cx_sum += x_em;
            cy_sum += y_em;
            pt_cnt += 1;

            if pi > 0 {
                let prev = &knots[pi - 1];
                let dx = x_em - prev.x_em;
                let dy = y_em - prev.y_em;
                length_em += (dx * dx + dy * dy).sqrt();
            }
            knots.push(StrokeKnotIr {
                x_em,
                y_em,
                width_left_em: wl_em,
                width_right_em: wr_em,
                pressure: pt.pressure.clamp(0.0, 1.0),
                z: pt.z.clamp(0.0, 1.0),
                tilt_x: pt.tilt_x.clamp(-1.0, 1.0),
                tilt_y: pt.tilt_y.clamp(-1.0, 1.0),
                roll_deg: pt.roll_deg,
                nib_angle_deg: pt.nib_angle_deg,
                nib_ar: pt.nib_ar,
                tilt_angle_deg: pt.tilt_angle_deg,
                speed_em_s: (pt.speed_px_s * em_per_work).max(0.0),
                dwell_ms: pt.dwell_ms.max(0.0),
            });
        }
        for w in knots.windows(3) {
            let v1x = w[1].x_em - w[0].x_em;
            let v1y = w[1].y_em - w[0].y_em;
            let v2x = w[2].x_em - w[1].x_em;
            let v2y = w[2].y_em - w[1].y_em;
            let l1 = (v1x * v1x + v1y * v1y).sqrt();
            let l2 = (v2x * v2x + v2y * v2y).sqrt();
            if l1 > 1e-3 && l2 > 1e-3 {
                let cross = (v1x * v2y - v1y * v2x).abs();
                let curv = cross / (l1 * l2 * (0.5f32 * (l1 + l2)).max(1e-3));
                max_curv = max_curv.max(curv);
            }
        }

        let (chord_angle_deg, arc_chord_ratio, entry_tip, exit_tip) = if knots.len() >= 2 {
            let first = knots[0];
            let second = knots[1];
            let penult = knots[knots.len() - 2];
            let last = knots[knots.len() - 1];
            let cdx = last.x_em - first.x_em;
            let cdy = last.y_em - first.y_em;
            let chord = (cdx * cdx + cdy * cdy).sqrt().max(1e-3);
            let chord_deg = libm::atan2f(cdy, cdx).to_degrees();
            let e_deg =
                libm::atan2f(second.y_em - first.y_em, second.x_em - first.x_em).to_degrees();
            let x_deg = libm::atan2f(last.y_em - penult.y_em, last.x_em - penult.x_em).to_degrees();
            (
                chord_deg,
                (length_em / chord).max(1.0),
                TipAnchorIr {
                    x_em: first.x_em,
                    y_em: first.y_em,
                    tangent_deg: e_deg,
                    width_em: first.width_left_em + first.width_right_em,
                },
                TipAnchorIr {
                    x_em: last.x_em,
                    y_em: last.y_em,
                    tangent_deg: x_deg,
                    width_em: last.width_left_em + last.width_right_em,
                },
            )
        } else {
            let k0 = knots.first().copied().unwrap_or(StrokeKnotIr {
                x_em: 500.0,
                y_em: 500.0,
                width_left_em: 10.0,
                width_right_em: 10.0,
                pressure: 0.5,
                z: 0.3,
                tilt_x: 0.0,
                tilt_y: 0.0,
                roll_deg: 0.0,
                nib_angle_deg: None,
                nib_ar: None,
                tilt_angle_deg: None,
                speed_em_s: 0.0,
                dwell_ms: 0.0,
            });
            let tip = TipAnchorIr {
                x_em: k0.x_em,
                y_em: k0.y_em,
                tangent_deg: 0.0,
                width_em: k0.width_left_em + k0.width_right_em,
            };
            (0.0, 1.0, tip, tip)
        };

        // 5 点宽度采样剖面
        let samples_s = vec![0.0f32, 0.25, 0.5, 0.75, 1.0];
        let mut wl_prof = Vec::with_capacity(5);
        let mut wr_prof = Vec::with_capacity(5);
        let mut w_min = f32::INFINITY;
        let mut w_max = 0.0f32;
        let mut w_sum = 0.0f32;
        for &s in &samples_s {
            let idx = if knots.len() <= 1 {
                0
            } else {
                ((s * (knots.len() - 1) as f32).round() as usize).min(knots.len() - 1)
            };
            let k = knots.get(idx).copied();
            let wl = k.map_or(0.0, |v| v.width_left_em);
            let wr = k.map_or(0.0, |v| v.width_right_em);
            let tot = wl + wr;
            wl_prof.push(wl);
            wr_prof.push(wr);
            w_min = w_min.min(tot);
            w_max = w_max.max(tot);
            w_sum += tot;
        }
        let mean_width_em = w_sum * 0.2;
        let thick_thin_ratio = if w_max > 1e-4 {
            (w_min / w_max).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let qiansi_bridge: Vec<[f32; 2]> = st
            .qiansi_bridge_from_prev
            .iter()
            .map(|p| [p.x * em_per_work, p.y * em_per_work])
            .collect();

        let base_conf = fc.final_metrics.soft_iou.clamp(0.0, 1.0);
        strokes_ir.push(StrokeIr {
            stroke_index: si,
            kind: stroke_kind_str(st.kind).into(),
            is_primary: st.is_primary,
            component_slot: st.component_slot,
            entry_style: st.entry_style.clone(),
            exit_style: st.exit_style.clone(),
            edge_mode: st.edge_mode.clone(),
            corner_style: st.corner_style.clone(),
            connection: StrokeConnectionIr {
                from_prev: connection_str(st.connection_style).into(),
                to_next: if si + 1 < fc.strokes.len() {
                    connection_str(fc.strokes[si + 1].connection_style).into()
                } else {
                    "independent".into()
                },
                qiansi_bridge_from_prev: qiansi_bridge,
            },
            centerline: StrokeCenterlineIr {
                parameterization: "polyline_6dof".into(),
                degree: 3,
                length_em,
                chord_angle_deg,
                arc_chord_ratio,
                max_curvature: max_curv,
                knots,
            },
            width_profile: WidthProfileIr {
                samples_s,
                width_left_em: wl_prof,
                width_right_em: wr_prof,
                mean_width_em,
                thick_thin_ratio,
            },
            tips: StrokeTipsIr {
                entry: entry_tip,
                exit: exit_tip,
            },
            confidence: StrokeConfidenceIr {
                geometry: base_conf,
                width: (base_conf * 0.92).clamp(0.0, 1.0),
                kinematics: (base_conf * 0.65).clamp(0.0, 1.0),
            },
        });
    }

    let (ext_metrics, hotspots, stroke_errors) = compute_extended_metrics(
        &fc.target_work_ink,
        &fc.final_work_ink,
        &fc.strokes,
        work_size as usize,
        em_per_work,
    );
    let metrics = QualityMetricsIr {
        total_loss: fc.final_metrics.total_loss,
        l1_fine: fc.final_metrics.l1_fine,
        l1_coarse: fc.final_metrics.l1_coarse,
        soft_iou: fc.final_metrics.soft_iou,
        soft_dice: ext_metrics.soft_dice,
        halo_diff: fc.final_metrics.halo_diff,
        feibai_diff: 0.0,
        edge_chamfer_em: ext_metrics.edge_chamfer_em,
        skeleton_dist_em: ext_metrics.skeleton_dist_em,
        width_rel_err: ext_metrics.width_rel_err,
        endpoint_err_em: ext_metrics.endpoint_err_em,
        topology_ok: !strokes_ir.is_empty(),
    };

    let em_bbox = if min_x.is_finite() && max_x.is_finite() {
        [
            min_x.clamp(0.0, 1000.0),
            min_y.clamp(0.0, 1000.0),
            (max_x - min_x).max(1.0),
            (max_y - min_y).max(1.0),
        ]
    } else {
        [100.0, 100.0, 800.0, 800.0]
    };
    let optical_centroid_em = if pt_cnt > 0 {
        [cx_sum / pt_cnt as f32, cy_sum / pt_cnt as f32]
    } else {
        [500.0, 500.0]
    };
    let aspect_em = em_bbox[2] / em_bbox[3].max(1.0);
    let mut warnings = Vec::new();
    if stw.aspect_source > 0.0 && ((stw.aspect_source - aspect_em).abs() / stw.aspect_source) > 0.25
    {
        warnings.push("aspect_mismatch".into());
    }

    let glyph_id = format!(
        "{}/{}/{}/{}",
        meta.master_id.as_deref().unwrap_or("unknown"),
        meta.work_id.as_deref().unwrap_or(&meta.plate_id),
        fc.ch,
        char_idx
    );
    let replay_digest_src = format!(
        "{}|{}|{}|{:.3}|{:.3}",
        glyph_id,
        strokes_ir.len(),
        work_size,
        metrics.soft_iou,
        metrics.l1_fine
    );
    let config_hash =
        deterministic_content_digest(format!("{}:{}:{}", script, work_size, meta.seed).as_bytes());
    let confidence = (0.55 * metrics.soft_iou
        + 0.25 * (1.0 - (metrics.edge_chamfer_em / 120.0).clamp(0.0, 1.0))
        + 0.20 * (1.0 - metrics.width_rel_err.clamp(0.0, 1.0)))
    .clamp(0.0, 1.0);

    let glyph = GlyphIr {
        glyph_id: glyph_id.clone(),
        ch: fc.ch.clone(),
        variant: "canonical".into(),
        script: script.into(),
        master_id: meta.master_id.clone(),
        work_id: meta.work_id.clone(),
        provenance_grade: meta.provenance_grade.clone(),
        source_crop: SourceCropIr {
            plate_id: meta.plate_id.clone(),
            x: fc.crop_box.x,
            y: fc.crop_box.y,
            w: fc.crop_box.w,
            h: fc.crop_box.h,
            pad: CropPadIr {
                left: stw.pad_x,
                top: stw.pad_y,
                right: stw.pad_x,
                bottom: stw.pad_y,
            },
        },
        geometry: GlyphGeometryIr {
            em_size,
            source_to_em,
            em_bbox,
            ink_bbox_em: em_bbox,
            optical_centroid_em,
            aspect_ratio: aspect_em,
            zhonggong_ratio: (em_bbox[2].min(em_bbox[3]) / 1000.0).clamp(0.0, 1.0),
        },
        structure: None,
        strokes: strokes_ir,
        quality: GlyphQualityIr {
            metrics,
            confidence,
            fit_round: 0,
            accepted: None,
            agent_review: None,
            identified: vec!["x".into(), "y".into(), "width".into(), "entry_style".into()],
            ambiguous: vec!["z".into(), "roll_deg".into()],
        },
        provenance: GlyphProvenanceIr {
            fit_run_id: meta.run_id.clone(),
            fit_config_hash: config_hash,
            topology_source: fc.topology_source.clone(),
            warm_start_loss: fc.warm_start_metrics.total_loss,
            final_loss: fc.final_metrics.total_loss,
            iterations: fc.iterations,
            render_replay_sha256: deterministic_content_digest(replay_digest_src.as_bytes()),
        },
        warnings,
    };
    let residual = ResidualReport {
        glyph_id,
        soft_iou: metrics.soft_iou,
        soft_dice: metrics.soft_dice,
        edge_chamfer_em: metrics.edge_chamfer_em,
        skeleton_dist_em: metrics.skeleton_dist_em,
        width_rel_err: metrics.width_rel_err,
        endpoint_err_em: metrics.endpoint_err_em,
        hotspots,
        stroke_errors,
    };
    (glyph, residual)
}

/// 将整帖 `FitPlateResult` 导出为 `callig-ir/2.0` 的 `PlateIr` 与逐字 `ResidualReport`。
pub fn export_plate_ir(
    res: &FitPlateResult,
    meta: &IrExportMeta,
) -> (PlateIr, Vec<ResidualReport>) {
    let mut glyphs = Vec::with_capacity(res.characters.len());
    let mut residuals = Vec::with_capacity(res.characters.len());
    for (ci, fc) in res.characters.iter().enumerate() {
        let (g, r) = export_glyph_ir_and_residual(fc, ci, &res.script, res.work_size_px, meta);
        glyphs.push(g);
        residuals.push(r);
    }
    let config_hash = deterministic_content_digest(
        format!(
            "{}:{}:{}:{}",
            res.script, res.work_size_px, meta.layout_mode, meta.seed
        )
        .as_bytes(),
    );
    let plate = PlateIr {
        ir_version: CALLIG_IR_VERSION.into(),
        kind: "plate_fit".into(),
        producer: IrProducer {
            system: "yanshi-fit".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            commit: meta.commit.clone(),
            run_id: meta.run_id.clone(),
            seed: meta.seed,
            config_hash,
            created_at: meta.created_at.clone(),
        },
        source: IrSource {
            plate_id: meta.plate_id.clone(),
            image_path: meta.image_path.clone(),
            image_sha256: meta.image_sha256.clone(),
            width: meta.image_width,
            height: meta.image_height,
            script: res.script.clone(),
            script_variant: meta.script_variant.clone(),
            layout_mode: meta.layout_mode.clone(),
            master_id: meta.master_id.clone(),
            work_id: meta.work_id.clone(),
            provenance_grade: meta.provenance_grade.clone(),
            crop_manifest_id: None,
        },
        material: MaterialIr {
            fitted_material: res.fitted_material.clone(),
            fitted_nib_angle_deg: res.fitted_nib_angle_deg,
            fitted_nib_ar: res.fitted_nib_ar,
            side_brush_ratio: res.side_brush_ratio,
            confidence: res.mean_final_iou.clamp(0.0, 1.0),
        },
        plate_stats: PlateStatsIr {
            mean_final_loss: res.mean_final_loss,
            mean_final_iou: res.mean_final_iou,
            mean_final_l1: res.mean_final_l1,
            outer_evaluations: res.outer_evaluations,
            total_inner_iterations: res.total_inner_iterations,
            elapsed_ms: res.elapsed_ms,
        },
        warnings: Vec::new(),
        glyphs,
    };
    (plate, residuals)
}

/// 最小自检校验 `PlateIr`（对应设计文档 6.7 / 7.3 节）：
/// 版本、必填、数值有限、坐标范围、strokes 非空、width >= 0、`stroke_index` 连续唯一、samples_s 单调。
pub fn validate_plate_ir(ir: &PlateIr) -> Result<(), Vec<String>> {
    let mut errs = Vec::new();
    if ir.ir_version != CALLIG_IR_VERSION {
        errs.push(format!(
            "unsupported ir_version '{}', expected '{}'",
            ir.ir_version, CALLIG_IR_VERSION
        ));
    }
    if ir.producer.system.is_empty() {
        errs.push("producer.system must be non-empty".into());
    }
    if !ir.plate_stats.mean_final_loss.is_finite() || !ir.plate_stats.mean_final_iou.is_finite() {
        errs.push("plate_stats contains non-finite values".into());
    }
    for (gi, g) in ir.glyphs.iter().enumerate() {
        if g.glyph_id.is_empty() || g.ch.is_empty() {
            errs.push(format!("glyph[{gi}]: empty glyph_id or char"));
        }
        if g.geometry.em_size == 0 {
            errs.push(format!("glyph[{gi}]: em_size must be > 0"));
        }
        if !g.geometry.source_to_em.scale_x.is_finite()
            || !g.geometry.source_to_em.scale_y.is_finite()
            || g.geometry.source_to_em.scale_x <= 0.0
            || g.geometry.source_to_em.scale_y <= 0.0
        {
            errs.push(format!("glyph[{gi}]: invalid source_to_em scale"));
        }
        if g.strokes.is_empty() {
            errs.push(format!("glyph[{gi}]: strokes must be non-empty"));
        }
        for (si, st) in g.strokes.iter().enumerate() {
            if st.stroke_index != si {
                errs.push(format!(
                    "glyph[{gi}].strokes[{si}]: stroke_index={} is not consecutive",
                    st.stroke_index
                ));
            }
            if st.centerline.knots.is_empty() {
                errs.push(format!("glyph[{gi}].strokes[{si}]: empty knots"));
            }
            for (ki, k) in st.centerline.knots.iter().enumerate() {
                if !k.x_em.is_finite()
                    || !k.y_em.is_finite()
                    || !k.width_left_em.is_finite()
                    || !k.width_right_em.is_finite()
                    || !k.pressure.is_finite()
                {
                    errs.push(format!(
                        "glyph[{gi}].strokes[{si}].knots[{ki}]: non-finite numeric field"
                    ));
                }
                if k.width_left_em < 0.0 || k.width_right_em < 0.0 {
                    errs.push(format!(
                        "glyph[{gi}].strokes[{si}].knots[{ki}]: negative width"
                    ));
                }
                if k.x_em < -1000.0 || k.x_em > 2000.0 || k.y_em < -1000.0 || k.y_em > 2000.0 {
                    errs.push(format!(
                        "glyph[{gi}].strokes[{si}].knots[{ki}]: em coordinate out of bounds"
                    ));
                }
            }
            for w in st.width_profile.samples_s.windows(2) {
                if !w[0].is_finite() || !w[1].is_finite() || w[1] < w[0] {
                    errs.push(format!(
                        "glyph[{gi}].strokes[{si}]: width_profile.samples_s not monotonic"
                    ));
                    break;
                }
            }
        }
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(errs)
    }
}

/// 将 `AgentConstraints`（`agent_constraints.json`）确定性映射并施加到笔画序列，
/// 按优先级（拓扑 > 位置 > 宽度 > 姿态）处理并记录 `constraint_conflicts`。
pub fn apply_agent_constraints(
    strokes: &mut [PlannedStroke],
    constraints: &AgentConstraints,
    work_per_em: f32,
) -> ApplyConstraintsReport {
    let mut report = ApplyConstraintsReport::default();
    let scale = work_per_em.max(1e-4);

    // 1. 先收集 fix_stroke 冻结集合
    for h in &constraints.stroke_hints {
        if h.action == "fix_stroke" {
            if h.stroke_id < strokes.len() {
                if !report.frozen_strokes.contains(&h.stroke_id) {
                    report.frozen_strokes.push(h.stroke_id);
                    report.applied_count += 1;
                }
            } else {
                report.constraint_conflicts.push(ConstraintConflict {
                    stroke_id: Some(h.stroke_id),
                    action: h.action.clone(),
                    reason: "stroke_id out of range".into(),
                });
            }
        }
    }

    // 2. 全局平移提示
    for gh in &constraints.global_hints {
        if gh.action == "shift" {
            if let Some([dx_em, dy_em]) = gh.delta_em {
                let dx = dx_em * scale;
                let dy = dy_em * scale;
                for (si, st) in strokes.iter_mut().enumerate() {
                    if report.frozen_strokes.contains(&si) {
                        continue;
                    }
                    for pt in &mut st.points {
                        pt.x += dx;
                        pt.y += dy;
                    }
                }
                report.applied_count += 1;
            }
        }
    }

    // 3. 逐笔提示（检测与 fix_stroke 或越界的冲突）
    for h in &constraints.stroke_hints {
        if h.action == "fix_stroke" {
            continue;
        }
        if h.stroke_id >= strokes.len() {
            report.constraint_conflicts.push(ConstraintConflict {
                stroke_id: Some(h.stroke_id),
                action: h.action.clone(),
                reason: "stroke_id out of range".into(),
            });
            continue;
        }
        if report.frozen_strokes.contains(&h.stroke_id) {
            report.constraint_conflicts.push(ConstraintConflict {
                stroke_id: Some(h.stroke_id),
                action: h.action.clone(),
                reason: "conflicts with fix_stroke freeze".into(),
            });
            continue;
        }
        let st = &mut strokes[h.stroke_id];
        let n = st.points.len();
        if n < 2 {
            report.constraint_conflicts.push(ConstraintConflict {
                stroke_id: Some(h.stroke_id),
                action: h.action.clone(),
                reason: "stroke has fewer than 2 points".into(),
            });
            continue;
        }
        match h.action.as_str() {
            "extend_exit" | "shorten" => {
                let sign = if h.action == "shorten" {
                    -1.0f32
                } else {
                    1.0f32
                };
                let (dx, dy) = if let Some([ex, ey]) = h.delta_em {
                    (ex * scale * sign, ey * scale * sign)
                } else {
                    let tx = st.points[n - 1].x - st.points[n - 2].x;
                    let ty = st.points[n - 1].y - st.points[n - 2].y;
                    let tl = (tx * tx + ty * ty).sqrt().max(1e-4);
                    let mag = 24.0 * scale * sign;
                    (tx / tl * mag, ty / tl * mag)
                };
                st.points[n - 1].x += dx;
                st.points[n - 1].y += dy;
                if n >= 3 {
                    st.points[n - 2].x += dx * 0.45;
                    st.points[n - 2].y += dy * 0.45;
                }
                report.applied_count += 1;
            }
            "extend_entry" => {
                let (dx, dy) = if let Some([ex, ey]) = h.delta_em {
                    (ex * scale, ey * scale)
                } else {
                    let tx = st.points[0].x - st.points[1].x;
                    let ty = st.points[0].y - st.points[1].y;
                    let tl = (tx * tx + ty * ty).sqrt().max(1e-4);
                    let mag = 24.0 * scale;
                    (tx / tl * mag, ty / tl * mag)
                };
                st.points[0].x += dx;
                st.points[0].y += dy;
                if n >= 3 {
                    st.points[1].x += dx * 0.45;
                    st.points[1].y += dy * 0.45;
                }
                report.applied_count += 1;
            }
            "nudge" | "shift" => {
                if let Some([dx_em, dy_em]) = h.delta_em {
                    let dx = dx_em * scale;
                    let dy = dy_em * scale;
                    for pt in &mut st.points {
                        pt.x += dx;
                        pt.y += dy;
                    }
                    report.applied_count += 1;
                }
            }
            "widen" | "thin" => {
                let raw_ratio = h
                    .ratio
                    .unwrap_or(if h.action == "widen" { 1.2 } else { 0.8 });
                let ratio = raw_ratio.clamp(0.35, 2.5);
                if (raw_ratio - ratio).abs() > 1e-3 {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: Some(h.stroke_id),
                        action: h.action.clone(),
                        reason: format!("ratio {raw_ratio:.2} clamped to safe range [0.35, 2.50]"),
                    });
                }
                let (i0, i1) = match h.region.as_deref() {
                    Some("head") => (0, (n / 3).max(1)),
                    Some("tail") => ((n * 2 / 3).min(n - 1), n),
                    Some("body") => (n / 4, (n * 3 / 4).max(1)),
                    _ => (0, n),
                };
                for pt in &mut st.points[i0..i1] {
                    if let Some(wl) = pt.width_left.as_mut() {
                        *wl = (*wl * ratio).max(0.5);
                    }
                    if let Some(wr) = pt.width_right.as_mut() {
                        *wr = (*wr * ratio).max(0.5);
                    }
                    pt.pressure = (pt.pressure * (0.5 + 0.5 * ratio)).clamp(0.10, 1.0);
                }
                if h.region.is_none() {
                    st.brush_size_px = (st.brush_size_px * ratio).clamp(1.5, 240.0);
                }
                report.applied_count += 1;
            }
            "curve" => {
                if let Some([dx_em, dy_em]) = h.delta_em {
                    let dx = dx_em * scale;
                    let dy = dy_em * scale;
                    for (i, pt) in st.points.iter_mut().enumerate() {
                        let u = i as f32 / (n - 1) as f32;
                        let env = 4.0 * u * (1.0 - u);
                        pt.x += dx * env;
                        pt.y += dy * env;
                    }
                    report.applied_count += 1;
                }
            }
            "set_entry_style" => {
                if let Some(ref v) = h.value {
                    st.entry_style = v.clone();
                    report.applied_count += 1;
                }
            }
            "set_exit_style" => {
                if let Some(ref v) = h.value {
                    st.exit_style = v.clone();
                    report.applied_count += 1;
                }
            }
            "set_corner_style" => {
                if let Some(ref v) = h.value {
                    st.corner_style = v.clone();
                    report.applied_count += 1;
                }
            }
            "set_edge_mode" => {
                if let Some(ref v) = h.value {
                    st.edge_mode = v.clone();
                    report.applied_count += 1;
                }
            }
            "set_nib" => {
                for pt in &mut st.points {
                    if let Some(ang) = h.nib_angle_deg {
                        pt.nib_angle_deg = Some(ang.rem_euclid(180.0));
                    }
                    if let Some(ar) = h.nib_ar {
                        pt.nib_ar = Some(ar.clamp(0.25, 1.0));
                    }
                }
                report.applied_count += 1;
            }
            "reverse_stroke" => {
                st.points.reverse();
                core::mem::swap(&mut st.entry_style, &mut st.exit_style);
                report.applied_count += 1;
            }
            other => {
                report.constraint_conflicts.push(ConstraintConflict {
                    stroke_id: Some(h.stroke_id),
                    action: other.to_string(),
                    reason: "unsupported stroke hint action".into(),
                });
            }
        }
    }
    report
}

/// 确定性物理回放 `GlyphIr` -> `RGBA8`（对应设计文档 6.7 / 7.2 节）。
pub fn replay_glyph_ir(
    glyph: &GlyphIr,
    material: &MaterialIr,
    render_size: u32,
) -> Result<Vec<u8>, String> {
    if render_size == 0 || render_size > 4096 {
        return Err(format!("invalid render_size {render_size}"));
    }
    if glyph.strokes.is_empty() {
        return Err("glyph has no strokes to replay".into());
    }
    let em_size = glyph.geometry.em_size.max(1) as f32;
    let px_per_em = render_size as f32 / em_size;
    let mat = &material.fitted_material;
    let paper_kind = XuanPaperKind::parse(&mat.paper_kind);
    let mut world = InkPhysicsWorld::new(0xC411_1612, render_size, render_size);
    let evolve_steps = if mat.water_load < 0.25 {
        0
    } else if mat.water_load < 0.55 {
        2
    } else {
        4
    };

    let mut atom_seq = 1u64;
    for st in &glyph.strokes {
        if st.centerline.knots.len() < 2 {
            continue;
        }
        let mut pts = Vec::with_capacity(st.centerline.knots.len());
        let mut max_w_px = 2.0f32;
        for k in &st.centerline.knots {
            let wl_px = (k.width_left_em * px_per_em * mat.size_scale).clamp(0.5, 160.0);
            let wr_px = (k.width_right_em * px_per_em * mat.size_scale).clamp(0.5, 160.0);
            max_w_px = max_w_px.max(wl_px + wr_px);
            pts.push(StrokeSamplePoint {
                x: k.x_em * px_per_em,
                y: k.y_em * px_per_em,
                pressure: k.pressure.clamp(0.08, 1.0),
                tilt_x: k.tilt_x.clamp(-1.0, 1.0),
                tilt_y: k.tilt_y.clamp(-1.0, 1.0),
                width: None,
                width_left: Some(wl_px),
                width_right: Some(wr_px),
                nib_angle_deg: k.nib_angle_deg.or(material.fitted_nib_angle_deg),
                dwell: (k.dwell_ms / 180.0).clamp(0.0, 1.0),
                time_ms: None,
                dwell_ms: Some(k.dwell_ms),
                z: Some(k.z.clamp(0.0, 1.0)),
                roll_deg: Some(k.roll_deg),
                nib_ar: k.nib_ar.or(material.fitted_nib_ar),
                tilt_angle_deg: k.tilt_angle_deg,
            });
        }
        let req = InkStrokeRequest {
            layer_id: "replay",
            atom_seq,
            brush_name: &mat.brush_name,
            size_px: max_w_px.clamp(2.0, 240.0),
            points: &pts,
            use_reservoir: false,
            fallback_tip_rgb: [14, 12, 10],
            fallback_belly_rgb: [24, 22, 20],
            fallback_tip_ink: mat.tip_ink.clamp(0.2, 1.0),
            fallback_belly_ink: mat.belly_ink.clamp(0.1, 1.0),
            fallback_water: mat.water_load.clamp(0.05, 0.95),
            paper_kind,
            evolve_steps,
            entry_style: EntryStyle::parse(Some(&st.entry_style)),
            exit_style: ExitStyle::parse(Some(&st.exit_style)),
            edge_mode: EdgeMode::parse(Some(&st.edge_mode)),
            corner_style: CornerStyle::parse(Some(&st.corner_style)),
            tip_side: TipSide::Auto,
            dry_edge_crispness: mat.dry_edge_crispness.clamp(0.0, 1.0),
            ink_floor_luma: mat.ink_floor_luma.clamp(0.0, 0.5),
            ..InkStrokeRequest::default()
        };
        world.apply_stroke(&req);
        atom_seq += 1;
    }

    let rect = PixelRect {
        x0: 0,
        y0: 0,
        x1: render_size as i32,
        y1: render_size as i32,
    };
    let base = vec![244u8; (render_size * render_size * 4) as usize];
    let mut out = base.clone();
    if let Some(layer) = world.layer("replay") {
        layer.composite_rect_over_base(rect, render_size, render_size, &base, &mut out);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::callig_fit::{
        crop_and_resample_ink_aspect_preserving, CharCropBox, FitLossMetrics, InkImageStats,
        PreprocessedPlate,
    };
    use crate::hanzi_skeleton::{resolve_master_style_dna, MaterialRig, PlannedStrokePoint};

    fn make_sample_stroke(idx: usize) -> PlannedStroke {
        let mut pts = Vec::new();
        for i in 0..7 {
            let u = i as f32 / 6.0;
            pts.push(PlannedStrokePoint {
                x: 24.0 + u * 80.0,
                y: 48.0 + (idx as f32) * 24.0,
                z: 0.25,
                pressure: 0.72,
                tilt_x: 0.05,
                tilt_y: -0.02,
                roll_deg: 0.0,
                speed_px_s: 120.0,
                dwell_ms: 15.0,
                time_ms: u * 300.0,
                width_scale: None,
                width_left: Some(6.0),
                width_right: Some(6.0),
                nib_angle_deg: Some(45.0),
                nib_ar: Some(0.55),
                tilt_angle_deg: Some(0.0),
            });
        }
        PlannedStroke {
            stroke_index: idx,
            kind: StrokeKind::Heng,
            is_primary: idx == 0,
            component_slot: 0,
            entry_style: "fangbi".into(),
            exit_style: "huifeng".into(),
            edge_mode: "zhongfeng".into(),
            corner_style: "default".into(),
            brush_size_px: 12.0,
            qiansi_from_prev: false,
            duration_ms: 300.0,
            recommended_pressure_curve: "default".into(),
            recommended_speed_curve: "default".into(),
            points: pts,
            airborne_to_next: Vec::new(),
            qiansi_bridge_from_prev: Vec::new(),
            connection_style: ConnectionStyle::Independent,
            key_actions: Vec::new(),
        }
    }

    #[test]
    fn test_aspect_preserving_crop_affine_roundtrip() {
        for (cw, ch) in [(100u32, 200u32), (160, 160), (240, 120)] {
            let crop = CharCropBox {
                x: 15,
                y: 25,
                w: cw,
                h: ch,
                col: 0,
                row: 0,
            };
            let aff = SourceToWorkAffine::from_crop(crop, 256);
            assert!((aff.aspect_source - (cw as f32 / ch as f32)).abs() < 1e-4);
            for (sx, sy) in [
                (15.0, 25.0),
                (15.0 + cw as f32 * 0.5, 25.0 + ch as f32 * 0.5),
                (15.0 + cw as f32, 25.0 + ch as f32),
            ] {
                let (wx, wy) = aff.source_to_work(sx, sy);
                let (rx, ry) = aff.work_to_source(wx, wy);
                assert!(
                    (rx - sx).abs() < 0.01 && (ry - sy).abs() < 0.01,
                    "roundtrip mismatch: ({sx},{sy}) -> ({wx},{wy}) -> ({rx},{ry})"
                );
            }
        }

        // Verify local-paper-white padding preserves non-square geometry
        let pw = 120usize;
        let ph = 80usize;
        let mut ink_map = vec![0.02f32; pw * ph];
        for y in 20..60 {
            for x in 40..80 {
                ink_map[y * pw + x] = 0.85;
            }
        }
        let plate = PreprocessedPlate {
            width: pw as u32,
            height: ph as u32,
            paper_rgb: [242, 238, 228],
            is_rubbing_inverted: false,
            ink_map,
            clean_rgba: vec![244u8; pw * ph * 4],
            seal_pixels_removed: 0,
        };
        let crop = CharCropBox {
            x: 20,
            y: 10,
            w: 80,
            h: 40,
            col: 0,
            row: 0,
        };
        let (work_ink, _rgba, aff) = crop_and_resample_ink_aspect_preserving(&plate, crop, 128);
        assert!((aff.scaled_w - 128.0).abs() < 0.5);
        assert!((aff.scaled_h - 64.0).abs() < 0.5);
        assert!((aff.pad_y - 32.0).abs() < 0.5);
        // Top padding band should stay near paper white
        assert!(work_ink[4 * 128 + 64] < 0.08);
    }

    #[test]
    fn test_extended_metrics_chamfer_dice_and_hotspots() {
        let ws = 64usize;
        let mut target = vec![0.0f32; ws * ws];
        let mut shifted = vec![0.0f32; ws * ws];
        for y in 24..36 {
            for x in 12..52 {
                target[y * ws + x] = 0.9;
                shifted[(y + 6) * ws + x] = 0.9;
            }
        }
        let strokes = vec![make_sample_stroke(0)];
        let (m_same, hs_same, _) =
            compute_extended_metrics(&target, &target, &strokes, ws, 1000.0 / ws as f32);
        assert!((m_same.soft_dice - 1.0).abs() < 1e-4);
        assert!(m_same.edge_chamfer_em < 1e-3);
        assert!(hs_same.is_empty());

        let (m_diff, hs_diff, se_diff) =
            compute_extended_metrics(&target, &shifted, &strokes, ws, 1000.0 / ws as f32);
        assert!(m_diff.soft_dice < 0.75);
        assert!(m_diff.edge_chamfer_em > 20.0);
        assert!(!hs_diff.is_empty());
        assert_eq!(se_diff.len(), 1);
    }

    #[test]
    fn test_agent_constraints_mapping_and_conflicts() {
        let mut strokes = vec![make_sample_stroke(0), make_sample_stroke(1)];
        let orig_s0_x = strokes[0].points[0].x;
        let orig_s1_end_x = strokes[1].points.last().unwrap().x;

        let constraints = AgentConstraints {
            schema_version: AGENT_CONSTRAINTS_VERSION.into(),
            glyph_id: "test/永/0".into(),
            round: 1,
            stroke_hints: vec![
                StrokeHint {
                    stroke_id: 0,
                    action: "fix_stroke".into(),
                    delta_em: None,
                    region: None,
                    ratio: None,
                    value: None,
                    nib_angle_deg: None,
                    nib_ar: None,
                    max_steps: None,
                },
                // Should conflict with fix_stroke
                StrokeHint {
                    stroke_id: 0,
                    action: "nudge".into(),
                    delta_em: Some([20.0, 0.0]),
                    region: None,
                    ratio: None,
                    value: None,
                    nib_angle_deg: None,
                    nib_ar: None,
                    max_steps: None,
                },
                StrokeHint {
                    stroke_id: 1,
                    action: "extend_exit".into(),
                    delta_em: Some([40.0, 0.0]),
                    region: None,
                    ratio: None,
                    value: None,
                    nib_angle_deg: None,
                    nib_ar: None,
                    max_steps: None,
                },
                StrokeHint {
                    stroke_id: 1,
                    action: "widen".into(),
                    delta_em: None,
                    region: Some("head".into()),
                    ratio: Some(1.5),
                    value: None,
                    nib_angle_deg: None,
                    nib_ar: None,
                    max_steps: None,
                },
                StrokeHint {
                    stroke_id: 1,
                    action: "set_entry_style".into(),
                    delta_em: None,
                    region: None,
                    ratio: None,
                    value: Some("cangfeng".into()),
                    nib_angle_deg: None,
                    nib_ar: None,
                    max_steps: None,
                },
                StrokeHint {
                    stroke_id: 1,
                    action: "set_nib".into(),
                    delta_em: None,
                    region: None,
                    ratio: None,
                    value: None,
                    nib_angle_deg: Some(52.0),
                    nib_ar: Some(0.45),
                    max_steps: None,
                },
                StrokeHint {
                    stroke_id: 9,
                    action: "reverse_stroke".into(),
                    delta_em: None,
                    region: None,
                    ratio: None,
                    value: None,
                    nib_angle_deg: None,
                    nib_ar: None,
                    max_steps: None,
                },
            ],
            ..AgentConstraints::default()
        };

        let rep = apply_agent_constraints(&mut strokes, &constraints, 0.128);
        assert_eq!(rep.frozen_strokes, vec![0]);
        assert_eq!(rep.constraint_conflicts.len(), 2);
        assert!((strokes[0].points[0].x - orig_s0_x).abs() < 1e-4);
        assert!(strokes[1].points.last().unwrap().x > orig_s1_end_x + 4.0);
        assert_eq!(strokes[1].entry_style, "cangfeng");
        assert_eq!(strokes[1].points[0].nib_angle_deg, Some(52.0));
        assert!(strokes[1].points[0].width_left.unwrap() > 8.5);
    }

    #[test]
    fn test_plate_ir_export_validate_and_deterministic_replay() {
        let ws = 128usize;
        let mut ink = vec![0.0f32; ws * ws];
        for y in 44..54 {
            for x in 24..104 {
                ink[y * ws + x] = 0.85;
            }
        }
        let crop = CharCropBox {
            x: 10,
            y: 12,
            w: 120,
            h: 128,
            col: 0,
            row: 0,
        };
        let fc = FittedCharResult {
            ch: "一".into(),
            topology_source: "skeleton_prior".into(),
            crop_box: crop,
            source_to_work: SourceToWorkAffine::from_crop(crop, ws as u32),
            target_stats: InkImageStats {
                coverage_ratio: 0.12,
                mean_ink: 0.80,
                halo_to_core_ratio: 0.10,
                feibai_ratio: 0.02,
            },
            warm_start_metrics: FitLossMetrics {
                total_loss: 0.12,
                l1_fine: 0.08,
                l1_coarse: 0.06,
                soft_iou: 0.82,
                halo_diff: 0.02,
                smooth_reg: 0.01,
            },
            post_material_metrics: FitLossMetrics::default(),
            final_metrics: FitLossMetrics {
                total_loss: 0.05,
                l1_fine: 0.03,
                l1_coarse: 0.02,
                soft_iou: 0.93,
                halo_diff: 0.01,
                smooth_reg: 0.01,
            },
            iterations: 40,
            strokes: vec![make_sample_stroke(0)],
            target_work_ink: ink.clone(),
            warm_work_ink: ink.clone(),
            final_work_ink: ink,
        };
        let plate_res = FitPlateResult {
            text: "一".into(),
            script: "kaishu".into(),
            work_size_px: ws as u32,
            seal_pixels_removed: 0,
            paper_rgb: [244, 240, 232],
            is_rubbing_inverted: false,
            fitted_material: FittedMaterialParams::default(),
            extracted_material_rig: MaterialRig {
                brush_name: "maobi-jianhao".into(),
                paper_kind: "xuan_raw".into(),
                ink_glue: "songyan".into(),
                water_load: 0.44,
                tip_ink: 0.90,
                belly_ink: 0.72,
            },
            extracted_dna: resolve_master_style_dna("kaishu", Some("ouyangxun")),
            mean_initial_loss: 0.12,
            mean_final_loss: 0.05,
            mean_final_iou: 0.93,
            mean_final_l1: 0.03,
            outer_evaluations: 12,
            total_inner_iterations: 40,
            elapsed_ms: 120,
            fitted_nib_angle_deg: Some(45.0),
            fitted_nib_ar: Some(0.55),
            side_brush_ratio: 0.20,
            harvested_radicals: Vec::new(),
            characters: vec![fc],
        };
        let meta = IrExportMeta {
            plate_id: "test_plate".into(),
            image_width: 256,
            image_height: 256,
            ..IrExportMeta::default()
        };
        let (mut ir, residuals) = export_plate_ir(&plate_res, &meta);
        assert_eq!(residuals.len(), 1);
        assert!(validate_plate_ir(&ir).is_ok());

        // Deterministic physical replay must be bit-identical across two invocations
        let r1 = replay_glyph_ir(&ir.glyphs[0], &ir.material, 128).unwrap();
        let r2 = replay_glyph_ir(&ir.glyphs[0], &ir.material, 128).unwrap();
        assert_eq!(r1.len(), 128 * 128 * 4);
        assert_eq!(r1, r2, "replay_glyph_ir must be deterministic");
        assert!(
            r1.iter().step_by(4).any(|&v| v < 180),
            "replay must deposit visible ink"
        );

        // Invalid IR version must fail validation
        ir.ir_version = "1.0".into();
        assert!(validate_plate_ir(&ir).is_err());
    }
}
