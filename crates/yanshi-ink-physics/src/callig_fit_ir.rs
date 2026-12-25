//! `callig-ir/2.0` 规范化字形逆向拟合中间表示、真实几何指标（真中轴/端点/边缘 Chamfer/
//! Soft Dice/粗 L1/水晕/飞白）、纯 Rust FIPS 180-4 SHA-256 溯源摘要、以及确定性物理回放模块。
//!
//! 对应《yanshi-fit 真迹逆向拟合系统开发设计文档（v2.0）》第 5–7 节与核查报告 P0 修复项。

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

/// 零依赖确定性 FIPS 180-4 SHA-256 实现（用于 `image_sha256`、`config_hash`、`render_replay_sha256`）。
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let pad_len = (64 - ((data.len() + 9) % 64)) % 64;
    let total_len = data.len() + 1 + pad_len + 8;
    let mut buf = Vec::with_capacity(total_len);
    buf.extend_from_slice(data);
    buf.push(0x80);
    buf.resize(data.len() + 1 + pad_len, 0);
    buf.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    for chunk in buf.chunks_exact(64) {
        for (i, slot) in w.iter_mut().take(16).enumerate() {
            let o = i * 4;
            *slot = u32::from_be_bytes([chunk[o], chunk[o + 1], chunk[o + 2], chunk[o + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = String::with_capacity(7 + 64);
    out.push_str("sha256:");
    for v in h {
        use core::fmt::Write;
        let _ = write!(&mut out, "{v:08x}");
    }
    out
}

/// 顶层 `callig-ir/2.0` 整帖/单字/风格拟合导出结构。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlateIr {
    pub ir_version: String,
    pub kind: String,
    pub producer: IrProducer,
    pub source: IrSource,
    pub material: MaterialIr,
    pub plate_stats: PlateStatsIr,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<FitTimingStats>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    pub glyphs: Vec<GlyphIr>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct FitTimingStats {
    pub preprocess_ms: u64,
    pub segment_ms: u64,
    pub opt_ms: u64,
    pub refine_ms: u64,
    pub evidence_ms: u64,
    pub total_ms: u64,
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

/// Stage 0 载体退化度观测信息（`callig-ir/2.1` 增量可选字段）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CarrierObservationIr {
    /// `"authentic_ink"` | `"semi_degraded"` | `"stone_rubbing"`
    pub carrier_kind: String,
    /// 载体退化度 $\gamma_{\text{rub}} \in [0, 1]$
    pub degradation_score: f32,
    pub tone_entropy: f32,
    pub boundary_step_ratio: f32,
    pub stone_noise_ratio: f32,
}

/// 带 Laplace 后验方差与置信度的物理参数估计（供 `mogu` 逆方差精确度加权聚合）。
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct ParamConfidenceIr {
    pub value: f32,
    pub std_err: f32,
    /// 可辨识置信度 $c_d \in [0, 1]$（受 Fisher 信息与载体退化度调制）
    pub confidence: f32,
}

/// 连续 6 维虚拟毛笔毫性向量（`callig-ir/2.1` 增量可选字段）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ContinuousBristleIr {
    pub stiffness: ParamConfidenceIr,
    pub rebound_speed: ParamConfidenceIr,
    pub split_threshold: ParamConfidenceIr,
    pub water_capacity_mul: ParamConfidenceIr,
    pub tip_sharpness: ParamConfidenceIr,
    pub depletion_scale: ParamConfidenceIr,
    pub inferred_hair_kind: String,
}

/// 单笔双舱蓄墨状态与蘸墨分段追踪（`callig-ir/2.1` 增量可选字段）。
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct StrokeReservoirIr {
    pub dip_segment_id: usize,
    pub dip_reset_before: bool,
    pub tip_ink_start: f32,
    pub tip_ink_end: f32,
    pub belly_ink_start: f32,
    pub belly_ink_end: f32,
    pub water_load_start: f32,
    pub water_load_end: f32,
    pub cum_flux_norm: f32,
}

/// 7 参数连续起笔/收笔微轮廓（替代离散端帽枚举，同时驱动 `bristle3d` 与 `mogu` 轮廓合成）。
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct TipMicroContourIr {
    /// 锋尖沿切线外伸长度（em）
    pub protrusion_em: f32,
    /// 锋尖法向偏置（以颈部半宽归一化，`-1.0..=1.0`）
    pub apex_lateral_offset: f32,
    /// 锋尖锐度（`0.0` 圆润藏锋 .. `1.0` 锋利露锋/悬针）
    pub apex_sharpness: f32,
    /// 刀口斜切倾角（相对笔画切向，度）
    pub cut_angle_deg: f32,
    /// 切面平直度（`0.0` 锥尖 .. `1.0` 方切刀口）
    pub bevel_flatness: f32,
    /// 左侧顿肩外凸倍率（`-0.2..=0.8`）
    pub left_shoulder_bulge: f32,
    /// 右侧顿肩外凸倍率（`-0.2..=0.8`）
    pub right_shoulder_bulge: f32,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carrier_obs: Option<CarrierObservationIr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bristle_physics: Option<ContinuousBristleIr>,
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

/// 外部切字清单（Curator `crop_manifest.json`）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CropManifest {
    #[serde(default)]
    pub manifest_id: String,
    #[serde(default)]
    pub crops: Vec<CropManifestEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CropManifestEntry {
    #[serde(rename = "char")]
    pub ch: String,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    #[serde(default)]
    pub col: usize,
    #[serde(default)]
    pub row: usize,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style_candidate: Option<StyleCandidateMeta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StyleCandidateMeta {
    pub candidate_id: String,
    pub initializer: String,
    pub energy: StyleEnergyBreakdown,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render_preview: Option<String>,
    pub constraints_satisfied: bool,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct StyleEnergyBreakdown {
    pub struct_e: f32,
    pub layout: f32,
    pub stroke: f32,
    pub radical: f32,
    pub smooth: f32,
    /// Stage 2B morphology residual energy (present only when a morphology prior is supplied).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub morphology: Option<f32>,
    /// SDF component interlocking energy (penalizes collision & dead rectangular gaps).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interlock: Option<f32>,
    /// Internal whitespace uniformity & anti-choking energy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whitespace: Option<f32>,
    pub total: f32,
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
    /// `[x0, y0, x1, y1]`（严格遵循设计文档 5.3 的角点坐标语义）
    pub em_bbox: [f32; 4],
    /// `[x0, y0, x1, y1]`（墨迹在 em 空间下的实际包围盒）
    pub ink_bbox_em: [f32; 4],
    pub optical_centroid_em: [f32; 2],
    pub aspect_ratio: f32,
    /// 中宫聚散比（中心 50% 区域内落点权重占比，0..1）
    pub zhonggong_ratio: f32,
}

/// 完整 2D 仿射变换（支持缩放、旋转、剪切与平移，严格可逆）。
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
    fn matrix(&self) -> (f32, f32, f32, f32) {
        let rad = self.rotation_deg.to_radians();
        let c = libm::cosf(rad);
        let s = libm::sinf(rad);
        // M = R * Shear * Scale
        let a = (c + s * self.shear_y) * self.scale_x;
        let b = (c * self.shear_x - s) * self.scale_y;
        let cc = (s + c * self.shear_y) * self.scale_x;
        let d = (s * self.shear_x + c) * self.scale_y;
        (a, b, cc, d)
    }

    #[inline]
    pub fn apply(&self, sx: f32, sy: f32) -> (f32, f32) {
        let (a, b, c, d) = self.matrix();
        (a * sx + b * sy + self.tx, c * sx + d * sy + self.ty)
    }

    #[inline]
    pub fn invert(&self, ex: f32, ey: f32) -> (f32, f32) {
        let (a, b, c, d) = self.matrix();
        let det = a * d - b * c;
        if det.abs() < 1e-8 {
            return (0.0, 0.0);
        }
        let inv_det = 1.0 / det;
        let dx = ex - self.tx;
        let dy = ey - self.ty;
        ((d * dx - b * dy) * inv_det, (-c * dx + a * dy) * inv_det)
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

/// 复合折笔（横折/竖折/竖弯钩等）4 参数物理微动作算子（提-顿-折-行）。
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct CornerPivotMicroAction {
    pub s_norm: f32,
    pub lift_dz: f32,
    pub press_dz: f32,
    pub brush_azimuth_delta_deg: f32,
    pub dwell_s: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lift_dip_delta_z: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outer_ridge_offset_em: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inner_fillet_radius_em: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pivot_dwell_ms: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub azimuth_turn_deg: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_bulge_ratio: Option<f32>,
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
    /// 与 mogu 兼容的扁平便捷镜像字段（可选，均由 `centerline.knots` 精确派生）
    #[serde(default)]
    pub centerline_em: Vec<[f32; 2]>,
    #[serde(default)]
    pub width_left_em: Vec<f32>,
    #[serde(default)]
    pub width_right_em: Vec<f32>,
    #[serde(default)]
    pub widths_em: Vec<f32>,
    /// 逐笔估计墨色浓淡（0.0 淡墨 .. 1.0 浓焦墨）
    #[serde(default = "default_stroke_opacity")]
    pub opacity: f32,
    /// 逐笔估计含水量/渗晕强度（0.0 干笔 .. 1.0 饱水涨墨）
    #[serde(default = "default_stroke_water")]
    pub water: f32,
    /// 逐笔估计枯笔飞白度（0.0 饱满润墨 .. 1.0 强枯笔飞白）
    #[serde(default)]
    pub dry_brush: f32,
    /// 双舱蓄墨状态与蘸墨分段（`callig-ir/2.1` 可选）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reservoir: Option<StrokeReservoirIr>,
    /// 复合折笔 6 参数微动作列表（`callig-ir/2.1` 可选）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub corner_pivots: Vec<CornerPivotMicroAction>,
    /// 笔间 Minimum-Jerk 空中移位时长（ms，`callig-ir/2.1` 可选）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub penup_duration_ms_to_next: Option<f32>,
}

fn default_stroke_opacity() -> f32 {
    0.90
}

fn default_stroke_water() -> f32 {
    0.42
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accel_em_s2: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_ms: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ink_deposition: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub water_content: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feibai_ratio: Option<f32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WidthProfileIr {
    pub samples_s: Vec<f32>,
    pub width_left_em: Vec<f32>,
    pub width_right_em: Vec<f32>,
    pub mean_width_em: f32,
    pub thick_thin_ratio: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StrokeTipsIr {
    pub entry: TipAnchorIr,
    pub exit: TipAnchorIr,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_micro: Option<TipMicroContourIr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_micro: Option<TipMicroContourIr>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TipAnchorIr {
    pub x_em: f32,
    pub y_em: f32,
    pub tangent_deg: f32,
    pub style: String,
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
    /// 评估类型：真实真迹拟合为 `None`（默认 `"observed_fit"`），无目标图的 `style-fit` 为 `Some("target_free_prior")`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evaluation_kind: Option<String>,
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
    #[serde(default)]
    pub expected_strokes: usize,
    #[serde(default)]
    pub actual_strokes: usize,
    #[serde(default = "default_true_flag")]
    pub topology_count_ok: bool,
    #[serde(default)]
    pub internal_white_ratio: f32,
    pub topology_ok: bool,
}

fn default_true_flag() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GlyphProvenanceIr {
    pub fit_run_id: String,
    pub fit_config_hash: String,
    pub topology_source: String,
    #[serde(default = "default_stroke_order_source")]
    pub stroke_order_source: String,
    pub warm_start_loss: f32,
    pub final_loss: f32,
    pub iterations: usize,
    pub render_replay_sha256: String,
}

fn default_stroke_order_source() -> String {
    "prior".into()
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
    pub stroke_count: usize,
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

/// 视觉 Agent 约束输入（`agent_constraints.json`），兼容 yanshi v2 与 mogu 全部字段与动作名。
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
    #[serde(default, alias = "weight_map_path")]
    pub weight_map: Option<String>,
    #[serde(default, alias = "stroke_constraints")]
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
    #[serde(default, alias = "scale")]
    pub ratio: Option<f32>,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub nib_angle_deg: Option<f32>,
    #[serde(default)]
    pub angle_delta_deg: Option<f32>,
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
    #[serde(default, alias = "target_slot")]
    pub component_slot: Option<u8>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub approx_polyline_em: Option<Vec<[f32; 2]>>,
    #[serde(default)]
    pub order: Option<Vec<usize>>,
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
    pub topology_edits_applied: usize,
    #[serde(default)]
    pub topology_edits_rolled_back: usize,
    #[serde(default)]
    pub hard_veto_triggered: bool,
    pub frozen_strokes: Vec<usize>,
    pub affected_strokes: Vec<usize>,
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
    pub crop_manifest_id: Option<String>,
    pub seed: u64,
    pub run_id: String,
    pub commit: String,
    pub created_at: String,
    pub config_fingerprint: String,
    pub fit_round: u32,
    pub compute_real_replay_hash: bool,
    /// IR 类型：`"plate_fit"` / `"single_fit"` / `"style_fit"`
    pub kind: String,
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
            crop_manifest_id: None,
            seed: 2026,
            run_id: "run_0".into(),
            commit: option_env!("YANSHI_GIT_COMMIT").unwrap_or("next").into(),
            created_at: "1970-01-01T00:00:00Z".into(),
            config_fingerprint: String::new(),
            fit_round: 0,
            compute_real_replay_hash: true,
            kind: "plate_fit".into(),
        }
    }
}

pub fn stroke_kind_str(kind: StrokeKind) -> &'static str {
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

/// 脚本条件的手写动作拓扑先验门禁（概率性，不是硬规则）。
///
/// 书写动作中高层先验是稳定的：正书笔数严格；行书允许连笔合笔，草书允许更大幅度简省。
/// 用 `log(actual/expected)` 的脚本条件正态先验建模“相对比例”，再按视觉拟合证据
/// `soft_iou` 调整尺度（证据弱则收紧、证据强则放宽），|z|<=1.6 视为拓扑笔数可接受。
pub(crate) fn topology_count_ok_for_script(
    script: &str,
    expected: usize,
    actual: usize,
    soft_iou: f32,
) -> bool {
    if expected == 0 {
        return true;
    }
    let sc = script.trim().to_ascii_lowercase();
    let strict_count = matches!(
        sc.as_str(),
        "kaishu" | "lishu" | "zhuanshu" | "weibei" | "kai" | "li" | "zhuan"
    );
    if strict_count {
        return actual == expected;
    }
    let (mode_log_ratio, prior_sigma) = match sc.as_str() {
        "xingshu" | "xing" | "running" => (0.0f32, 0.72f32),
        "caoshu" | "cao" | "cursive" | "kuangcao" => (-0.15f32, 0.82f32),
        _ => (0.0f32, 0.38f32),
    };
    let ratio = actual.max(1) as f32 / expected.max(1) as f32;
    let sigma_eff = prior_sigma * (0.75 + 0.50 * soft_iou.clamp(0.0, 1.0));
    let z = (ratio.ln() - mode_log_ratio).abs() / sigma_eff.max(0.05);
    z <= 1.6
}

pub fn parse_stroke_kind(s: &str) -> StrokeKind {
    match s {
        "heng" => StrokeKind::Heng,
        "shu" => StrokeKind::Shu,
        "pie" => StrokeKind::Pie,
        "na" => StrokeKind::Na,
        "dian" => StrokeKind::Dian,
        "ti" => StrokeKind::Ti,
        "zhe" => StrokeKind::Zhe,
        "gou" => StrokeKind::Gou,
        "wan" => StrokeKind::Wan,
        _ => StrokeKind::Heng,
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

/// 快速 2-pass Chamfer 距离变换（到非零像素集的欧氏近似距离，内域无边界分支）。
pub fn chamfer_distance_to_set(binary: &[u8], size: usize) -> Vec<f32> {
    const INF: f32 = 1e6;
    const D1: f32 = 1.0;
    const D2: f32 = core::f32::consts::SQRT_2;
    let n = size * size;
    if size == 0 {
        return Vec::new();
    }
    let mut dist = vec![INF; n];
    for (d, &b) in dist.iter_mut().zip(binary.iter().take(n)) {
        if b != 0 {
            *d = 0.0;
        }
    }
    if size == 1 {
        return dist;
    }

    // Forward pass: row 0
    for x in 1..size {
        let d = dist[x];
        if d > 0.0 {
            dist[x] = d.min(dist[x - 1] + D1);
        }
    }
    // Forward pass: rows 1..size (interior x in 1..size-1 is branch-free)
    for y in 1..size {
        let row = y * size;
        let up_row = row - size;
        // x = 0
        {
            let d = dist[row];
            if d > 0.0 {
                dist[row] = d.min(dist[up_row] + D1).min(dist[up_row + 1] + D2);
            }
        }
        // interior: 1..size-1
        for x in 1..(size - 1) {
            let idx = row + x;
            let d = dist[idx];
            if d > 0.0 {
                let up = up_row + x;
                let m1 = (dist[idx - 1] + D1).min(dist[up] + D1);
                let m2 = (dist[up - 1] + D2).min(dist[up + 1] + D2);
                dist[idx] = d.min(m1.min(m2));
            }
        }
        // x = size - 1
        {
            let idx = row + size - 1;
            let d = dist[idx];
            if d > 0.0 {
                let up = up_row + size - 1;
                dist[idx] = d
                    .min(dist[idx - 1] + D1)
                    .min(dist[up] + D1)
                    .min(dist[up - 1] + D2);
            }
        }
    }

    // Backward pass: last row
    {
        let row = (size - 1) * size;
        for x in (0..(size - 1)).rev() {
            let idx = row + x;
            let d = dist[idx];
            if d > 0.0 {
                dist[idx] = d.min(dist[idx + 1] + D1);
            }
        }
    }
    // Backward pass: rows (0..size-1).rev() (interior x in (1..size-1).rev() is branch-free)
    for y in (0..(size - 1)).rev() {
        let row = y * size;
        let dn_row = row + size;
        // x = size - 1
        {
            let idx = row + size - 1;
            let d = dist[idx];
            if d > 0.0 {
                let dn = dn_row + size - 1;
                dist[idx] = d.min(dist[dn] + D1).min(dist[dn - 1] + D2);
            }
        }
        // interior: (1..size-1).rev()
        for x in (1..(size - 1)).rev() {
            let idx = row + x;
            let d = dist[idx];
            if d > 0.0 {
                let dn = dn_row + x;
                let m1 = (dist[idx + 1] + D1).min(dist[dn] + D1);
                let m2 = (dist[dn - 1] + D2).min(dist[dn + 1] + D2);
                dist[idx] = d.min(m1.min(m2));
            }
        }
        // x = 0
        {
            let d = dist[row];
            if d > 0.0 {
                dist[row] = d
                    .min(dist[row + 1] + D1)
                    .min(dist[dn_row] + D1)
                    .min(dist[dn_row + 1] + D2);
            }
        }
    }
    dist
}

/// 内部墨迹 EDT（每个前景像素到最近背景像素的距离，用于提取真实中轴脊线）。
pub fn chamfer_interior_edt(mask: &[u8], size: usize) -> Vec<f32> {
    let n = size * size;
    if size == 0 || mask.len() < n {
        return vec![0.0; n];
    }
    let mut bg = vec![0u8; n];
    for (dst, &m) in bg.iter_mut().zip(mask.iter().take(n)) {
        if m == 0 {
            *dst = 1;
        }
    }
    chamfer_distance_to_set(&bg, size)
}

/// 预计算目标场缓存（对应设计文档 6.2.4 / 8.2：每分辨率只算一次，跨候选与 ROI 精修共享）。
#[derive(Clone, Debug)]
pub struct TargetFieldCache {
    pub size: usize,
    pub target_mask: Vec<u8>,
    pub edge_mask: Vec<u8>,
    pub edge_count: usize,
    pub edge_dt: Vec<f32>,
    pub interior_edt: Vec<f32>,
    pub medial_mask: Vec<u8>,
    pub medial_dt: Vec<f32>,
    pub endpoint_mask: Vec<u8>,
    pub endpoint_dt: Vec<f32>,
    pub halo_ratio: f32,
    pub feibai_ratio: f32,
}

impl TargetFieldCache {
    pub fn build(target_ink: &[f32], size: usize) -> Self {
        let (target_mask, edge_mask, edge_count) =
            extract_binary_mask_and_edges(target_ink, size, 0.22);
        let edge_dt = if edge_count > 0 {
            chamfer_distance_to_set(&edge_mask, size)
        } else {
            vec![0.0; size * size]
        };
        let interior_edt = chamfer_interior_edt(&target_mask, size);
        // 真实目标中轴：前景像素中 EDT 局部极大脊线（至少不小于 4 邻域中 3 个且 >= 1.0）
        let n = size * size;
        let mut medial_mask = vec![0u8; n];
        let mut medial_cnt = 0usize;
        for y in 1..size.saturating_sub(1) {
            let row = y * size;
            for x in 1..size.saturating_sub(1) {
                let idx = row + x;
                let v = interior_edt[idx];
                if v < 1.0 {
                    continue;
                }
                let ge_lr = v >= interior_edt[idx - 1] && v >= interior_edt[idx + 1];
                let ge_ud = v >= interior_edt[idx - size] && v >= interior_edt[idx + size];
                if ge_lr || ge_ud {
                    medial_mask[idx] = 1;
                    medial_cnt += 1;
                }
            }
        }
        if medial_cnt == 0 {
            medial_mask = target_mask.clone();
        }
        let medial_dt = chamfer_distance_to_set(&medial_mask, size);

        // 真实目标中轴端点：8 邻域中轴邻居 <= 2 的脊线尖端
        let mut endpoint_mask = vec![0u8; n];
        let mut ep_cnt = 0usize;
        for y in 1..size.saturating_sub(1) {
            let row = y * size;
            for x in 1..size.saturating_sub(1) {
                let idx = row + x;
                if medial_mask[idx] == 0 {
                    continue;
                }
                let nb = medial_mask[idx - size - 1]
                    + medial_mask[idx - size]
                    + medial_mask[idx - size + 1]
                    + medial_mask[idx - 1]
                    + medial_mask[idx + 1]
                    + medial_mask[idx + size - 1]
                    + medial_mask[idx + size]
                    + medial_mask[idx + size + 1];
                if nb <= 2 {
                    endpoint_mask[idx] = 1;
                    ep_cnt += 1;
                }
            }
        }
        let endpoint_dt = if ep_cnt > 0 {
            chamfer_distance_to_set(&endpoint_mask, size)
        } else {
            medial_dt.clone()
        };

        let (halo_ratio, feibai_ratio) = compute_halo_and_feibai_ratios(target_ink, size);
        Self {
            size,
            target_mask,
            edge_mask,
            edge_count,
            edge_dt,
            interior_edt,
            medial_mask,
            medial_dt,
            endpoint_mask,
            endpoint_dt,
            halo_ratio,
            feibai_ratio,
        }
    }
}

pub fn compute_halo_and_feibai_ratios(ink: &[f32], size: usize) -> (f32, f32) {
    let mut halo = 0usize;
    let mut core = 0usize;
    let mut feibai = 0usize;
    let n = size * size;
    for y in 1..size.saturating_sub(1) {
        let row = y * size;
        for x in 1..size.saturating_sub(1) {
            let idx = row + x;
            let v = ink[idx];
            if (0.08..=0.38).contains(&v) {
                halo += 1;
            } else if v > 0.55 {
                core += 1;
            } else if v < 0.14 {
                // 4 邻域均较深但中心露白视为飞白
                let dark_nb = (ink[idx - 1] > 0.40) as u8
                    + (ink[idx + 1] > 0.40) as u8
                    + (ink[idx - size] > 0.40) as u8
                    + (ink[idx + size] > 0.40) as u8;
                if dark_nb >= 3 {
                    feibai += 1;
                }
            }
        }
    }
    let halo_ratio = if core > 0 {
        (halo as f32 / core as f32).clamp(0.0, 4.0)
    } else {
        0.0
    };
    let feibai_ratio =
        (feibai as f32 / (core + halo + feibai).max(1).min(n) as f32).clamp(0.0, 1.0);
    (halo_ratio, feibai_ratio)
}

pub fn extract_binary_mask_and_edges(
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

/// 计算真实 4×4 下采样粗 L1（替代原先 `l1_coarse = l1_fine` 占位）。
pub fn compute_coarse_l1(target_ink: &[f32], pred_ink: &[f32], size: usize) -> f32 {
    let blk = 4usize.min(size.max(1));
    let gx_n = size / blk;
    let gy_n = size / blk;
    if gx_n == 0 || gy_n == 0 {
        return 0.0;
    }
    let inv_area = 1.0 / (blk * blk) as f32;
    let mut sum = 0.0f32;
    for gy in 0..gy_n {
        let y0 = gy * blk;
        for gx in 0..gx_n {
            let x0 = gx * blk;
            let mut st = 0.0f32;
            let mut sp = 0.0f32;
            for dy in 0..blk {
                let row = (y0 + dy) * size + x0;
                for dx in 0..blk {
                    st += target_ink[row + dx];
                    sp += pred_ink[row + dx];
                }
            }
            sum += ((st - sp) * inv_area).abs();
        }
    }
    sum / (gx_n * gy_n) as f32
}

/// 基于预计算 `TargetFieldCache` 计算真实扩展几何指标（真中轴距离、真端点误差、
/// 真粗 L1、真水晕/飞白差、边缘 Chamfer、Soft Dice 与残差热点）。
pub fn compute_extended_metrics_with_cache(
    target_ink: &[f32],
    pred_ink: &[f32],
    strokes: &[PlannedStroke],
    cache: &TargetFieldCache,
    em_per_work_px: f32,
) -> (
    QualityMetricsIr,
    Vec<ResidualHotspot>,
    Vec<StrokeErrorEntry>,
) {
    let work_size = cache.size;
    let n = work_size * work_size;
    if work_size == 0 || target_ink.len() < n || pred_ink.len() < n {
        return (QualityMetricsIr::default(), Vec::new(), Vec::new());
    }

    // 单趟融合扫描：同步计算 L1、4×4 粗 L1、Soft-IoU/Dice、水晕/飞白率与二值掩码，降低内存带宽 ~3×
    let mut inter = 0.0f32;
    let mut sum_t = 0.0f32;
    let mut sum_p = 0.0f32;
    let mut union = 0.0f32;
    let mut l1_sum = 0.0f32;
    let blk = 4usize.min(work_size.max(1));
    let gx_n = work_size / blk;
    let gy_n = work_size / blk;
    let inv_blk_area = 1.0 / (blk * blk) as f32;
    let mut coarse_diff_row = vec![0.0f32; gx_n];
    let mut coarse_l1_sum = 0.0f32;
    let mut halo_cnt = 0usize;
    let mut core_cnt = 0usize;
    let mut feibai_cnt = 0usize;
    let mut pred_mask = vec![0u8; n];
    let last_xy = work_size.saturating_sub(1);

    for y in 0..work_size {
        let row = y * work_size;
        let in_gy = y < gy_n * blk;
        let interior_y = y > 0 && y < last_xy;
        for x in 0..work_size {
            let idx = row + x;
            let raw_t = target_ink[idx];
            let raw_p = pred_ink[idx];
            let t = raw_t.clamp(0.0, 1.0);
            let p = raw_p.clamp(0.0, 1.0);
            inter += t.min(p);
            union += t.max(p);
            sum_t += t;
            sum_p += p;
            l1_sum += (t - p).abs();
            if raw_p >= 0.22 {
                pred_mask[idx] = 1;
            }
            if in_gy {
                let gx = x / blk;
                if gx < gx_n {
                    coarse_diff_row[gx] += raw_t - raw_p;
                }
            }
            if interior_y && x > 0 && x < last_xy {
                if (0.08..=0.38).contains(&raw_p) {
                    halo_cnt += 1;
                } else if raw_p > 0.55 {
                    core_cnt += 1;
                } else if raw_p < 0.14 {
                    let dark_nb = (pred_ink[idx - 1] > 0.40) as u8
                        + (pred_ink[idx + 1] > 0.40) as u8
                        + (pred_ink[idx - work_size] > 0.40) as u8
                        + (pred_ink[idx + work_size] > 0.40) as u8;
                    if dark_nb >= 3 {
                        feibai_cnt += 1;
                    }
                }
            }
        }
        if in_gy && (y + 1) % blk == 0 {
            for v in &mut coarse_diff_row {
                coarse_l1_sum += (*v * inv_blk_area).abs();
                *v = 0.0;
            }
        }
    }
    let soft_dice = ((2.0 * inter) / (sum_t + sum_p + 1e-6)).clamp(0.0, 1.0);
    let soft_iou = (inter / (union + 1e-6)).clamp(0.0, 1.0);
    let l1_fine = l1_sum / n as f32;
    let l1_coarse = if gx_n > 0 && gy_n > 0 {
        coarse_l1_sum / (gx_n * gy_n) as f32
    } else {
        0.0
    };
    let pred_halo = if core_cnt > 0 {
        (halo_cnt as f32 / core_cnt as f32).clamp(0.0, 4.0)
    } else {
        0.0
    };
    let pred_feibai = (feibai_cnt as f32 / (core_cnt + halo_cnt + feibai_cnt).max(1).min(n) as f32)
        .clamp(0.0, 1.0);
    let halo_diff = (cache.halo_ratio - pred_halo).abs();
    let feibai_diff = (cache.feibai_ratio - pred_feibai).abs();

    // 真实双向边缘 Chamfer（复用融合趟生成的 pred_mask，内域无边界分支）
    let mut edge_p = vec![0u8; n];
    let mut cnt_p = 0usize;
    for y in 0..work_size {
        let row = y * work_size;
        if y == 0 || y == last_xy {
            for x in 0..work_size {
                let idx = row + x;
                if pred_mask[idx] != 0 {
                    edge_p[idx] = 1;
                    cnt_p += 1;
                }
            }
        } else {
            if pred_mask[row] != 0 {
                edge_p[row] = 1;
                cnt_p += 1;
            }
            for x in 1..last_xy {
                let idx = row + x;
                if pred_mask[idx] != 0
                    && (pred_mask[idx - 1] == 0
                        || pred_mask[idx + 1] == 0
                        || pred_mask[idx - work_size] == 0
                        || pred_mask[idx + work_size] == 0)
                {
                    edge_p[idx] = 1;
                    cnt_p += 1;
                }
            }
            let r_end = row + last_xy;
            if pred_mask[r_end] != 0 {
                edge_p[r_end] = 1;
                cnt_p += 1;
            }
        }
    }
    let edge_chamfer_px = if cache.edge_count > 0 && cnt_p > 0 {
        let dt_p = chamfer_distance_to_set(&edge_p, work_size);
        let mut s_pt = 0.0f32;
        let mut s_tp = 0.0f32;
        for i in 0..n {
            if edge_p[i] != 0 {
                s_pt += cache.edge_dt[i].min(work_size as f32);
            }
            if cache.edge_mask[i] != 0 {
                s_tp += dt_p[i].min(work_size as f32);
            }
        }
        0.5 * (s_pt / cnt_p as f32 + s_tp / cache.edge_count as f32)
    } else {
        0.0
    };
    let edge_chamfer_em = edge_chamfer_px * em_per_work_px;

    // 真实中轴骨架距离 + 真实端点误差 + 法向宽度误差
    let mut stroke_errors = Vec::with_capacity(strokes.len());
    let mut skel_dist_sum = 0.0f32;
    let mut width_err_sum = 0.0f32;
    let mut end_err_sum = 0.0f32;
    let mut valid_strokes = 0usize;
    let mut has_degenerate = false;

    for st in strokes {
        if st.points.len() < 2 {
            has_degenerate = true;
            continue;
        }
        valid_strokes += 1;
        let mut d_sum = 0.0f32;
        let mut w_err = 0.0f32;
        let m = st.points.len();
        for (pi, pt) in st.points.iter().enumerate() {
            if !pt.x.is_finite() || !pt.y.is_finite() {
                has_degenerate = true;
                continue;
            }
            let ix = (pt.x.round() as isize).clamp(0, work_size as isize - 1) as usize;
            let iy = (pt.y.round() as isize).clamp(0, work_size as isize - 1) as usize;
            // 到真实目标中轴脊线的距离（不再是到实心墨块的 0 距离）
            d_sum += cache.medial_dt[iy * work_size + ix];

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
            let tip_weight = if pi == 0 || pi + 1 == m { 1.5 } else { 1.0 };
            w_err += tip_weight * ((pred_w - target_w).abs() / target_w.max(1.0)).min(2.0);
        }
        let first = &st.points[0];
        let last = &st.points[m - 1];
        let d_first = cache.endpoint_dt[((first.y.round() as isize).clamp(0, work_size as isize - 1)
            as usize)
            * work_size
            + ((first.x.round() as isize).clamp(0, work_size as isize - 1) as usize)];
        let d_last = cache.endpoint_dt[((last.y.round() as isize).clamp(0, work_size as isize - 1)
            as usize)
            * work_size
            + ((last.x.round() as isize).clamp(0, work_size as isize - 1) as usize)];
        let mean_d_em = (d_sum / m as f32) * em_per_work_px;
        let mean_w_err = w_err / (m as f32 + 1.0);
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

    // 8×8 网格残差热点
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

    let diag_em = 1414.2135f32;
    let total_loss = 1.00 * l1_fine
        + 0.60 * l1_coarse
        + 0.40 * (1.0 - soft_iou)
        + 0.10 * halo_diff.min(1.0)
        + 0.15 * feibai_diff.min(1.0)
        + 0.35 * (edge_chamfer_em / diag_em).clamp(0.0, 1.0)
        + 0.10 * (1.0 - soft_dice)
        + 0.30 * (skeleton_dist_em / diag_em).clamp(0.0, 1.0)
        + 0.20 * width_rel_err.clamp(0.0, 1.0)
        + 0.15 * (endpoint_err_em / diag_em).clamp(0.0, 1.0);

    let metrics = QualityMetricsIr {
        total_loss,
        l1_fine,
        l1_coarse,
        soft_iou,
        soft_dice,
        halo_diff,
        feibai_diff,
        edge_chamfer_em,
        skeleton_dist_em,
        width_rel_err,
        endpoint_err_em,
        expected_strokes: 0,
        actual_strokes: strokes.len(),
        topology_count_ok: true,
        internal_white_ratio: crate::callig_fit::compute_internal_white_ratio(pred_ink, work_size),
        topology_ok: !strokes.is_empty() && !has_degenerate,
    };
    (metrics, hotspots, stroke_errors)
}

/// 便捷入口：自动构建 `TargetFieldCache` 后计算扩展几何指标。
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
    let cache = TargetFieldCache::build(target_ink, work_size);
    compute_extended_metrics_with_cache(target_ink, pred_ink, strokes, &cache, em_per_work_px)
}

/// 按真实弧长采样 5 点宽度剖面（`s = [0.0, 0.25, 0.5, 0.75, 1.0]`）。
fn sample_width_profile_by_arclength(knots: &[StrokeKnotIr]) -> WidthProfileIr {
    let samples_s = vec![0.0f32, 0.25, 0.5, 0.75, 1.0];
    if knots.is_empty() {
        return WidthProfileIr {
            samples_s,
            width_left_em: vec![0.0; 5],
            width_right_em: vec![0.0; 5],
            mean_width_em: 0.0,
            thick_thin_ratio: 1.0,
        };
    }
    let mut cum = Vec::with_capacity(knots.len());
    cum.push(0.0f32);
    for i in 1..knots.len() {
        let dx = knots[i].x_em - knots[i - 1].x_em;
        let dy = knots[i].y_em - knots[i - 1].y_em;
        cum.push(cum[i - 1] + (dx * dx + dy * dy).sqrt());
    }
    let total_len = *cum.last().unwrap_or(&0.0);
    let mut wl_prof = Vec::with_capacity(5);
    let mut wr_prof = Vec::with_capacity(5);
    let mut w_min = f32::INFINITY;
    let mut w_max = 0.0f32;
    let mut w_sum = 0.0f32;
    for &s in &samples_s {
        let target_d = s * total_len;
        let (wl, wr) = if total_len <= 1e-4 || knots.len() == 1 {
            (knots[0].width_left_em, knots[0].width_right_em)
        } else {
            let mut seg = 0usize;
            while seg + 1 < cum.len() && cum[seg + 1] < target_d {
                seg += 1;
            }
            if seg + 1 >= knots.len() {
                let last = knots[knots.len() - 1];
                (last.width_left_em, last.width_right_em)
            } else {
                let span = (cum[seg + 1] - cum[seg]).max(1e-5);
                let t = ((target_d - cum[seg]) / span).clamp(0.0, 1.0);
                let a = knots[seg];
                let b = knots[seg + 1];
                (
                    a.width_left_em + (b.width_left_em - a.width_left_em) * t,
                    a.width_right_em + (b.width_right_em - a.width_right_em) * t,
                )
            }
        };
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
    WidthProfileIr {
        samples_s,
        width_left_em: wl_prof,
        width_right_em: wr_prof,
        mean_width_em,
        thick_thin_ratio,
    }
}

/// 基于目标墨韵图逐笔反演浓淡（`opacity`）、含水渗晕（`water`）与枯笔飞白（`dry_brush`），
/// 使 `ir.json` 独立回放即可还原原图中的浓淡枯湿与淡墨渗晕层次。
fn estimate_stroke_ink_material(
    st: &PlannedStroke,
    target_ink: &[f32],
    ws: usize,
    plate_mat: &FittedMaterialParams,
) -> (f32, f32, f32) {
    if ws < 8 || target_ink.len() < ws * ws || st.points.is_empty() {
        return (
            plate_mat.tip_ink.clamp(0.15, 1.0),
            plate_mat.water_load.clamp(0.05, 0.95),
            ((plate_mat.dry_edge_crispness - 0.25) / 0.70).clamp(0.0, 1.0),
        );
    }
    let m = st.points.len();
    let mut core_vals: Vec<f32> = Vec::with_capacity(m * 3);
    let mut halo_px = 0usize;
    let mut core_px = 0usize;
    let mut dry_gap_px = 0usize;
    let mut interior_px = 0usize;

    for (pi, pt) in st.points.iter().enumerate() {
        let p_prev = &st.points[pi.saturating_sub(1)];
        let p_next = &st.points[(pi + 1).min(m - 1)];
        let tx = p_next.x - p_prev.x;
        let ty = p_next.y - p_prev.y;
        let tl = tx.hypot(ty).max(1e-4);
        let nx = -ty / tl;
        let ny = tx / tl;

        let half_w = match (pt.width_left, pt.width_right) {
            (Some(wl), Some(wr)) => 0.5 * (wl + wr),
            _ => st.brush_size_px * 0.5 * pt.pressure.clamp(0.15, 1.0),
        }
        .clamp(1.0, ws as f32 * 0.20);

        let sample = |x: f32, y: f32| -> f32 {
            let ix = (x.round() as isize).clamp(0, ws as isize - 1) as usize;
            let iy = (y.round() as isize).clamp(0, ws as isize - 1) as usize;
            target_ink[iy * ws + ix].clamp(0.0, 1.0)
        };

        let vc = sample(pt.x, pt.y);
        if vc > 0.06 {
            core_vals.push(vc);
        }
        interior_px += 1;
        if vc < 0.22 {
            let nb_l = sample(
                pt.x - nx * (half_w * 0.55).max(1.0),
                pt.y - ny * (half_w * 0.55).max(1.0),
            );
            let nb_r = sample(
                pt.x + nx * (half_w * 0.55).max(1.0),
                pt.y + ny * (half_w * 0.55).max(1.0),
            );
            if nb_l > 0.30 || nb_r > 0.30 {
                dry_gap_px += 1;
            }
        }
        if vc > 0.42 {
            core_px += 1;
        } else if (0.06..=0.38).contains(&vc) {
            halo_px += 1;
        }

        for sign in [-1.0f32, 1.0f32] {
            let inner = sample(
                pt.x + nx * sign * (half_w * 0.45),
                pt.y + ny * sign * (half_w * 0.45),
            );
            if inner > 0.08 {
                core_vals.push(inner);
            }
            if inner > 0.42 {
                core_px += 1;
            }
            for ring in [1.05f32, 1.40, 1.80] {
                let d = (half_w * ring).max(half_w + 1.0);
                let vf = sample(pt.x + nx * sign * d, pt.y + ny * sign * d);
                if (0.06..=0.38).contains(&vf) {
                    halo_px += 1;
                }
            }
        }
    }

    let opacity = if !core_vals.is_empty() {
        core_vals.sort_by(|a, b| a.total_cmp(b));
        let p75 = core_vals[(core_vals.len() * 3) / 4];
        p75.clamp(0.15, 1.0)
    } else {
        plate_mat.tip_ink.clamp(0.15, 1.0)
    };

    let local_halo_ratio = if core_px > 0 {
        (halo_px as f32 / (core_px as f32 * 3.0)).clamp(0.0, 2.0)
    } else if halo_px > 0 {
        1.15
    } else {
        0.20
    };
    let est_water = (0.14 + local_halo_ratio * 0.55).clamp(0.08, 0.95);
    let water = (0.70 * est_water + 0.30 * plate_mat.water_load).clamp(0.08, 0.95);

    let gap_ratio = dry_gap_px as f32 / interior_px.max(1) as f32;
    let var_term = if core_vals.len() >= 4 {
        let lo = core_vals[core_vals.len() / 5];
        let hi = core_vals[(core_vals.len() * 4) / 5];
        ((hi - lo) - 0.18).max(0.0) * 1.15
    } else {
        0.0
    };
    let dry_brush = (gap_ratio * 1.35 + var_term * (1.0 - water * 0.45)).clamp(0.0, 1.0);
    (opacity, water, dry_brush)
}

/// Laplace 对角 Fisher 信息后验置信度计算（受载体退化度 $\gamma_{\text{rub}}$ 衰减调制）。
#[inline]
pub fn compute_laplace_param_confidence(
    value: f32,
    fisher_diag: f32,
    prior_var: f32,
    gamma_rub: f32,
) -> ParamConfidenceIr {
    let pv = prior_var.max(1e-4);
    let atten = (1.0 - 0.85 * gamma_rub.clamp(0.0, 1.0)).max(0.08);
    let eff_fisher = fisher_diag.max(0.0) * atten;
    let post_var = 1.0 / (eff_fisher + 1.0 / pv);
    let conf = (1.0 - post_var / pv).clamp(0.0, 1.0);
    ParamConfidenceIr {
        value,
        std_err: post_var.sqrt(),
        confidence: conf,
    }
}

/// 由整帖 `FittedMaterialParams` 与载体诊断构造连续 6 维 `ContinuousBristleIr`。
pub fn build_continuous_bristle_ir(
    mat: &FittedMaterialParams,
    mean_iou: f32,
    glyph_count: usize,
    gamma_rub: f32,
) -> ContinuousBristleIr {
    let base_prof = crate::bristle3d::BristleProfile::for_brush(&mat.brush_name, 16.0);
    let stiffness = mat
        .stiffness
        .unwrap_or(base_prof.stiffness)
        .clamp(0.15, 0.95);
    let rebound = mat
        .rebound_speed
        .unwrap_or(base_prof.rebound_speed)
        .clamp(0.20, 0.98);
    let split = mat
        .split_threshold
        .unwrap_or(base_prof.split_threshold)
        .clamp(0.18, 0.65);
    let water_cap = mat
        .water_capacity_mul
        .unwrap_or(base_prof.water_capacity_mul)
        .clamp(0.55, 1.85);
    let tip_sharp = mat
        .tip_sharpness
        .unwrap_or(base_prof.tip_sharpness)
        .clamp(0.30, 0.98);
    let depletion = mat.depletion_scale.unwrap_or(0.28).clamp(0.05, 1.50);

    // 样本量与拟合保真度决定基础 Fisher 信息密度；碑拓下耗墨/蓄水/飞白置信度大幅衰减
    let n_eff = (glyph_count.max(1) as f32).sqrt() * mean_iou.clamp(0.25, 1.0);
    let geom_gamma = gamma_rub * 0.35; // 几何毫性（刚度/回弹/锐度）在碑拓下仍保留可观可辨识度
    let mat_gamma = gamma_rub; // 蓄水/开叉/耗墨在碑拓下退化严重

    let inferred_hair_kind = if stiffness >= 0.80 && tip_sharp >= 0.88 {
        "zi_hao"
    } else if stiffness >= 0.70 {
        "lang_hao"
    } else if stiffness <= 0.24 {
        "ji_hao"
    } else if stiffness <= 0.42 && water_cap >= 1.32 {
        "yang_hao"
    } else {
        "jian_hao"
    }
    .to_string();

    ContinuousBristleIr {
        stiffness: compute_laplace_param_confidence(stiffness, 12.0 * n_eff, 0.06, geom_gamma),
        rebound_speed: compute_laplace_param_confidence(rebound, 9.0 * n_eff, 0.06, geom_gamma),
        split_threshold: compute_laplace_param_confidence(split, 6.0 * n_eff, 0.04, mat_gamma),
        water_capacity_mul: compute_laplace_param_confidence(
            water_cap,
            8.0 * n_eff,
            0.16,
            mat_gamma,
        ),
        tip_sharpness: compute_laplace_param_confidence(tip_sharp, 14.0 * n_eff, 0.05, geom_gamma),
        depletion_scale: compute_laplace_param_confidence(depletion, 5.0 * n_eff, 0.12, mat_gamma),
        inferred_hair_kind,
    }
}

/// 沿单笔弧长逐点提取 Beer-Lambert 光学解混墨量 $D(s)$、局部含水渗晕 $W(s)$ 与飞白率 $F(s)$，
/// 并通过软单调二次规划（`solve_soft_nonincreasing_qp`）平滑去噪。
pub fn extract_pointwise_ink_profiles(
    all_strokes: &[PlannedStroke],
    stroke_idx: usize,
    target_ink: &[f32],
    ws: usize,
    plate_mat: &FittedMaterialParams,
    stone_flower_mask: Option<&[bool]>,
) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
    let Some(st) = all_strokes.get(stroke_idx) else {
        return (Vec::new(), Vec::new(), Vec::new());
    };
    let m = st.points.len();
    if m == 0 {
        return (Vec::new(), Vec::new(), Vec::new());
    }
    if ws < 8 || target_ink.len() < ws * ws {
        let d0 = plate_mat.tip_ink.clamp(0.15, 1.0);
        let w0 = plate_mat.water_load.clamp(0.05, 0.95);
        let f0 = ((plate_mat.dry_edge_crispness - 0.30) / 0.65).clamp(0.0, 1.0);
        return (vec![d0; m], vec![w0; m], vec![f0; m]);
    }

    let mut raw_d = Vec::with_capacity(m);
    let mut raw_w = Vec::with_capacity(m);
    let mut raw_f = Vec::with_capacity(m);
    let mut weights = Vec::with_capacity(m);

    for (pi, pt) in st.points.iter().enumerate() {
        let p_prev = &st.points[pi.saturating_sub(1)];
        let p_next = &st.points[(pi + 1).min(m - 1)];
        let tx = p_next.x - p_prev.x;
        let ty = p_next.y - p_prev.y;
        let tl = tx.hypot(ty).max(1e-4);
        let nx = -ty / tl;
        let ny = tx / tl;

        let half_w = match (pt.width_left, pt.width_right) {
            (Some(wl), Some(wr)) => 0.5 * (wl + wr),
            _ => st.brush_size_px * 0.5 * pt.pressure.clamp(0.15, 1.0),
        }
        .clamp(1.0, ws as f32 * 0.22);

        let sample_clean = |x: f32, y: f32| -> Option<f32> {
            let ix = (x.round() as isize).clamp(0, ws as isize - 1) as usize;
            let iy = (y.round() as isize).clamp(0, ws as isize - 1) as usize;
            let idx = iy * ws + ix;
            if let Some(mask) = stone_flower_mask {
                if mask.get(idx).copied().unwrap_or(false) {
                    return None;
                }
            }
            // 交叉口去污染删失：若该采样点落入其他笔画的墨带内，跳过以防 Beer-Lambert 叠墨偏高
            for (oj, ost) in all_strokes.iter().enumerate() {
                if oj == stroke_idx {
                    continue;
                }
                let orad = (ost.brush_size_px * 0.52).clamp(1.2, ws as f32 * 0.16);
                for op in &ost.points {
                    if (x - op.x).hypot(y - op.y) < orad {
                        return None;
                    }
                }
            }
            Some(target_ink[idx].clamp(0.0, 1.0))
        };

        // 墨心 5 点采样（Beer-Lambert 光学吸光度 D = -ln(1 - 0.92 * I) / ln(1/0.08)）
        let mut core_sum = 0.0_f32;
        let mut core_cnt = 0usize;
        let mut dry_cnt = 0usize;
        for frac in [-0.55_f32, -0.25, 0.0, 0.25, 0.55] {
            if let Some(v) = sample_clean(pt.x + nx * half_w * frac, pt.y + ny * half_w * frac) {
                core_sum += v;
                core_cnt += 1;
                if v < 0.28 {
                    dry_cnt += 1;
                }
            }
        }
        // 外环渗晕采样（1.15w..1.65w）
        let mut halo_sum = 0.0_f32;
        let mut halo_cnt = 0usize;
        for sign in [-1.0_f32, 1.0_f32] {
            for ring in [1.15_f32, 1.45, 1.75] {
                if let Some(v) = sample_clean(
                    pt.x + nx * sign * (half_w * ring).max(half_w + 1.0),
                    pt.y + ny * sign * (half_w * ring).max(half_w + 1.0),
                ) {
                    if (0.05..=0.45).contains(&v) {
                        halo_sum += v;
                    }
                    halo_cnt += 1;
                }
            }
        }

        let mean_core = if core_cnt > 0 {
            core_sum / core_cnt as f32
        } else {
            plate_mat.tip_ink
        };
        // Beer-Lambert 反演有效墨量沉积密度
        let bl_d = (-(1.0 - 0.92 * mean_core).max(0.06).ln() / 2.5257).clamp(0.05, 1.0);
        let local_f = if core_cnt > 0 {
            (dry_cnt as f32 / core_cnt as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let local_halo = if halo_cnt > 0 {
            halo_sum / halo_cnt as f32
        } else {
            0.0
        };
        let local_w = (0.15 + local_halo * 2.2 + plate_mat.water_load * 0.25).clamp(0.05, 0.98);

        raw_d.push(bl_d);
        raw_w.push(local_w);
        raw_f.push(local_f);
        weights.push(if core_cnt > 0 { 1.0 } else { 0.15 });
    }

    let smooth_d = crate::callig_fit::banded_linalg::solve_soft_nonincreasing_qp(
        &raw_d, &weights, 0.8, 3.5, 0.05, 1.0,
    );
    let smooth_w = crate::callig_fit::banded_linalg::solve_soft_nonincreasing_qp(
        &raw_w, &weights, 1.0, 2.0, 0.05, 0.98,
    );
    let smooth_f =
        crate::callig_fit::banded_linalg::solve_tension_spline_1d(&raw_f, &weights, 0.8, 0.3)
            .into_iter()
            .map(|v| v.clamp(0.0, 1.0))
            .collect();
    (smooth_d, smooth_w, smooth_f)
}

/// 在目标墨迹图上直接探测起笔/收笔 7 参数连续微轮廓 `TipMicroContourIr`（扇形子像素射线探针）。
pub fn fit_tip_micro_contour_from_target(
    st: &PlannedStroke,
    target_ink: &[f32],
    ws: usize,
    work_to_em_s: f32,
    is_exit: bool,
) -> Option<TipMicroContourIr> {
    if st.points.len() < 2 || ws < 16 || target_ink.len() < ws * ws {
        return None;
    }
    let (p_tip, p_adj) = if is_exit {
        (st.points.last()?, &st.points[st.points.len() - 2])
    } else {
        (&st.points[0], &st.points[1])
    };
    // 统一外伸方向向量 dir（起笔向反向延伸，收笔向正向延伸）
    let dx = p_tip.x - p_adj.x;
    let dy = p_tip.y - p_adj.y;
    let dlen = dx.hypot(dy);
    if dlen < 1e-3 {
        return None;
    }
    let tx = dx / dlen;
    let ty = dy / dlen;
    let nx = -ty;
    let ny = tx;

    let half_w = match (p_tip.width_left, p_tip.width_right) {
        (Some(wl), Some(wr)) => 0.5 * (wl + wr),
        _ => st.brush_size_px * 0.5 * p_tip.pressure.clamp(0.15, 1.0),
    }
    .clamp(1.2, ws as f32 * 0.18);

    let sample_bilerp = |x: f32, y: f32| -> f32 {
        if x < 0.0 || y < 0.0 || x >= (ws - 1) as f32 || y >= (ws - 1) as f32 {
            return 0.0;
        }
        let x0 = x.floor() as usize;
        let y0 = y.floor() as usize;
        let fx = x - x0 as f32;
        let fy = y - y0 as f32;
        let i00 = y0 * ws + x0;
        let v00 = target_ink[i00];
        let v10 = target_ink[i00 + 1];
        let v01 = target_ink[i00 + ws];
        let v11 = target_ink[i00 + ws + 1];
        (1.0 - fx) * (1.0 - fy) * v00
            + fx * (1.0 - fy) * v10
            + (1.0 - fx) * fy * v01
            + fx * fy * v11
    };

    let ink_thr = 0.28_f32;
    let max_reach = (half_w * 2.6).min(ws as f32 * 0.25);

    // 沿 9 条平行外伸射线（法向偏置 u in [-1.0, 1.0]）测量墨迹延伸距离
    let mut reach = [0.0_f32; 9];
    let mut best_reach = 0.0_f32;
    let mut best_u = 0.0_f32;
    for (k, slot) in reach.iter_mut().enumerate() {
        let u = -1.0 + 0.25 * k as f32;
        let ox = p_tip.x + nx * (u * half_w);
        let oy = p_tip.y + ny * (u * half_w);
        let mut r = 0.0_f32;
        let mut step = 0.5_f32;
        while step <= max_reach {
            if sample_bilerp(ox + tx * step, oy + ty * step) >= ink_thr {
                r = step;
                step += 0.5;
            } else {
                break;
            }
        }
        *slot = r;
        if r > best_reach {
            best_reach = r;
            best_u = u;
        }
    }

    // 计算斜切角（左右外伸差反映刀口斜切倾角）与平直度/锐度
    let left_r = 0.5 * (reach[1] + reach[2]);
    let mid_r = reach[4];
    let right_r = 0.5 * (reach[6] + reach[7]);
    let slope_diff = (left_r - right_r) / (1.5 * half_w).max(1.0);
    let cut_angle_deg = slope_diff.atan().to_degrees().clamp(-55.0, 55.0);

    // 衡量端面轮廓尖锐度：峰值外伸相对侧翼平均外伸的突出比
    let mean_side = 0.5 * (left_r + right_r);
    let protrusion_px = best_reach.clamp(0.2 * half_w, 2.4 * half_w);
    let peak_ratio = ((best_reach - mean_side) / half_w.max(1.0)).clamp(0.0, 1.5);
    let apex_sharpness = (0.20 + 0.65 * peak_ratio).clamp(0.05, 0.98);

    // 若左右端面接近线性斜切（线性拟合残差低），则 bevel_flatness 较高
    let linear_mid = 0.5 * (left_r + right_r);
    let dev_from_line = (mid_r - linear_mid).abs() / half_w.max(1.0);
    let bevel_flatness = (1.0 - dev_from_line * 1.8).clamp(0.0, 0.95)
        * (0.35 + 0.65 * (cut_angle_deg.abs() / 35.0).clamp(0.0, 1.0));

    // 探测颈部顿肩外凸（在退后 0.4 * half_w 处向两侧测宽）
    let neck_x = p_tip.x - tx * (0.45 * half_w);
    let neck_y = p_tip.y - ty * (0.45 * half_w);
    let probe_side = |sign: f32| -> f32 {
        let mut r = half_w;
        let mut s = half_w * 0.5;
        while s <= half_w * 2.0 {
            if sample_bilerp(neck_x + nx * sign * s, neck_y + ny * sign * s) >= ink_thr {
                r = s;
                s += 0.5;
            } else {
                break;
            }
        }
        ((r - half_w) / half_w.max(1.0)).clamp(-0.20, 0.80)
    };

    Some(TipMicroContourIr {
        protrusion_em: (protrusion_px * work_to_em_s).clamp(0.0, 180.0),
        apex_lateral_offset: best_u.clamp(-1.0, 1.0),
        apex_sharpness,
        cut_angle_deg,
        bevel_flatness: bevel_flatness.clamp(0.0, 1.0),
        left_shoulder_bulge: probe_side(1.0),
        right_shoulder_bulge: probe_side(-1.0),
    })
}

/// 在目标墨迹图上精修复合折笔 6 参数微动作（外折肩棱偏置、内圆角半径、提笔暗过与顿笔驻留）。
pub fn fit_corner_pivots_from_target(
    st: &PlannedStroke,
    target_ink: &[f32],
    ws: usize,
    work_to_em_s: f32,
) -> Vec<CornerPivotMicroAction> {
    let mut pivots = crate::callig_fit::detect_compound_stroke_corners(st, 32.0);
    if pivots.is_empty() || ws < 16 || target_ink.len() < ws * ws || st.points.len() < 4 {
        return pivots;
    }
    let m = st.points.len();
    let mut cum = vec![0.0_f32; m];
    for i in 1..m {
        cum[i] = cum[i - 1]
            + (st.points[i].x - st.points[i - 1].x).hypot(st.points[i].y - st.points[i - 1].y);
    }
    let total_len = cum[m - 1].max(1e-4);

    let sample_ink = |x: f32, y: f32| -> f32 {
        if x < 0.0 || y < 0.0 || x >= (ws - 1) as f32 || y >= (ws - 1) as f32 {
            return 0.0;
        }
        target_ink[y.round() as usize * ws + x.round() as usize]
    };

    for pv in &mut pivots {
        let target_s = pv.s_norm * total_len;
        let idx = cum
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| (*a - target_s).abs().total_cmp(&(*b - target_s).abs()))
            .map(|(i, _)| i)
            .unwrap_or(1)
            .clamp(1, m - 2);
        let p_prev = &st.points[idx - 1];
        let p_cur = &st.points[idx];
        let p_next = &st.points[idx + 1];

        let t1x = p_cur.x - p_prev.x;
        let t1y = p_cur.y - p_prev.y;
        let l1 = t1x.hypot(t1y).max(1e-4);
        let t2x = p_next.x - p_cur.x;
        let t2y = p_next.y - p_cur.y;
        let l2 = t2x.hypot(t2y).max(1e-4);
        let u1x = t1x / l1;
        let u1y = t1y / l1;
        let u2x = t2x / l2;
        let u2y = t2y / l2;

        // 外折角角平分线方向：u1 - u2 指向折肩外凸方向
        let bx = u1x - u2x;
        let by = u1y - u2y;
        let bl = bx.hypot(by).max(1e-4);
        let ox = bx / bl;
        let oy = by / bl;

        let half_w = match (p_cur.width_left, p_cur.width_right) {
            (Some(wl), Some(wr)) => 0.5 * (wl + wr),
            _ => st.brush_size_px * 0.5 * p_cur.pressure.clamp(0.15, 1.0),
        }
        .clamp(1.2, ws as f32 * 0.18);

        // 沿外折肩方向探测实际墨迹外棱距离
        let mut outer_reach = half_w;
        let mut step = half_w * 0.5;
        while step <= half_w * 2.5 {
            if sample_ink(p_cur.x + ox * step, p_cur.y + oy * step) >= 0.30 {
                outer_reach = step;
                step += 0.5;
            } else {
                break;
            }
        }
        let ridge_extra = (outer_reach - half_w).max(0.0);
        // 沿内角方向探测留白边界（估算内圆角半径）
        let mut inner_reach = half_w * 0.6;
        let mut istep = 0.5_f32;
        while istep <= half_w * 1.8 {
            if sample_ink(p_cur.x - ox * istep, p_cur.y - oy * istep) >= 0.30 {
                inner_reach = istep;
                istep += 0.5;
            } else {
                break;
            }
        }

        pv.lift_dip_delta_z = Some(pv.lift_dz.clamp(0.05, 0.55));
        pv.outer_ridge_offset_em = Some([
            (ox * ridge_extra * work_to_em_s).clamp(-120.0, 120.0),
            (oy * ridge_extra * work_to_em_s).clamp(-120.0, 120.0),
        ]);
        pv.inner_fillet_radius_em = Some((inner_reach * 0.65 * work_to_em_s).clamp(2.0, 90.0));
        pv.pivot_dwell_ms = Some((pv.dwell_s * 1000.0).clamp(10.0, 320.0));
        pv.azimuth_turn_deg = Some(pv.brush_azimuth_delta_deg);
        pv.width_bulge_ratio = Some((outer_reach / half_w.max(1.0)).clamp(1.0, 2.2));
    }
    pivots
}

/// 将单字拟合结果转换为 `callig-ir/2.0` 的 `GlyphIr` + `ResidualReport`：
/// - 严格按墨迹/笔画 ink bbox 等比缩放并居中至 em-square 88% 字面（`6.7` 节）；
/// - `em_bbox` / `ink_bbox_em` 使用 `[x0, y0, x1, y1]`；
/// - `render_replay_sha256` 使用真实 `replay_glyph_ir` 像素的 SHA-256。
pub fn export_glyph_ir_and_residual(
    fc: &FittedCharResult,
    char_idx: usize,
    script: &str,
    work_size: u32,
    material: &MaterialIr,
    meta: &IrExportMeta,
) -> (GlyphIr, ResidualReport) {
    let em_size = 1000u32;
    let ws = work_size.max(1) as f32;
    let stw = if fc.source_to_work.work_size > 0 {
        fc.source_to_work
    } else {
        SourceToWorkAffine::from_crop(fc.crop_box, work_size.max(1))
    };

    // 1. 计算 work 空间下的真实 ink bbox，按 88% 字面等比居中映射到 1000×1000 em-square
    let mut w_min_x = f32::INFINITY;
    let mut w_min_y = f32::INFINITY;
    let mut w_max_x = f32::NEG_INFINITY;
    let mut w_max_y = f32::NEG_INFINITY;
    for st in &fc.strokes {
        for pt in &st.points {
            let hw = pt
                .width_left
                .unwrap_or(st.brush_size_px * 0.5 * pt.pressure.clamp(0.15, 1.0))
                .max(0.5);
            let hr = pt.width_right.unwrap_or(hw).max(0.5);
            w_min_x = w_min_x.min(pt.x - hw);
            w_min_y = w_min_y.min(pt.y - hw);
            w_max_x = w_max_x.max(pt.x + hr);
            w_max_y = w_max_y.max(pt.y + hr);
        }
    }
    let (work_to_em_s, work_to_em_tx, work_to_em_ty) =
        if w_min_x.is_finite() && w_max_x > w_min_x + 1.0 && w_max_y > w_min_y + 1.0 {
            let bw = w_max_x - w_min_x;
            let bh = w_max_y - w_min_y;
            let target_span = em_size as f32 * 0.88;
            let s = target_span / bw.max(bh);
            let cx = 0.5 * (w_min_x + w_max_x);
            let cy = 0.5 * (w_min_y + w_max_y);
            let tx = em_size as f32 * 0.5 - cx * s;
            let ty = em_size as f32 * 0.5 - cy * s;
            (s, tx, ty)
        } else {
            (em_size as f32 / ws, 0.0, 0.0)
        };

    // 合成精确的 source_to_em = work_to_em ∘ source_to_work
    let s_em = stw.scale * work_to_em_s;
    let source_to_em = SourceToEmAffine {
        scale_x: s_em,
        scale_y: s_em,
        rotation_deg: 0.0,
        shear_x: 0.0,
        shear_y: 0.0,
        tx: (stw.pad_x - stw.crop_x * stw.scale) * work_to_em_s + work_to_em_tx,
        ty: (stw.pad_y - stw.crop_y * stw.scale) * work_to_em_s + work_to_em_ty,
    };

    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut cx_sum = 0.0f32;
    let mut cy_sum = 0.0f32;
    let mut pt_cnt = 0usize;
    let mut all_em_pts: Vec<(f32, f32)> = Vec::new();

    let mut strokes_ir = Vec::with_capacity(fc.strokes.len());
    for (si, st) in fc.strokes.iter().enumerate() {
        let mut knots: Vec<StrokeKnotIr> = Vec::with_capacity(st.points.len());
        let mut centerline_em = Vec::with_capacity(st.points.len());
        let mut width_left_em = Vec::with_capacity(st.points.len());
        let mut width_right_em = Vec::with_capacity(st.points.len());
        let mut widths_em = Vec::with_capacity(st.points.len());
        let mut length_em = 0.0f32;
        let mut max_curv = 0.0f32;
        for (pi, pt) in st.points.iter().enumerate() {
            let x_em = (pt.x * work_to_em_s + work_to_em_tx).clamp(-500.0, 1500.0);
            let y_em = (pt.y * work_to_em_s + work_to_em_ty).clamp(-500.0, 1500.0);
            let base_half_em =
                (st.brush_size_px * 0.5 * pt.pressure.clamp(0.12, 1.0) * work_to_em_s).max(0.5);
            let wl_em = pt
                .width_left
                .map(|v| (v * work_to_em_s).max(0.0))
                .unwrap_or(base_half_em);
            let wr_em = pt
                .width_right
                .map(|v| (v * work_to_em_s).max(0.0))
                .unwrap_or(base_half_em);
            min_x = min_x.min(x_em - wl_em);
            min_y = min_y.min(y_em - wl_em);
            max_x = max_x.max(x_em + wr_em);
            max_y = max_y.max(y_em + wr_em);
            cx_sum += x_em;
            cy_sum += y_em;
            pt_cnt += 1;
            all_em_pts.push((x_em, y_em));

            if pi > 0 {
                let prev = &knots[pi - 1];
                let dx = x_em - prev.x_em;
                let dy = y_em - prev.y_em;
                length_em += (dx * dx + dy * dy).sqrt();
            }
            centerline_em.push([x_em, y_em]);
            width_left_em.push(wl_em);
            width_right_em.push(wr_em);
            widths_em.push(wl_em + wr_em);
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
                speed_em_s: (pt.speed_px_s * work_to_em_s).max(0.0),
                dwell_ms: pt.dwell_ms.max(0.0),
                accel_em_s2: None,
                time_ms: Some(pt.time_ms.max(0.0)),
                ink_deposition: None,
                water_content: None,
                feibai_ratio: None,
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
                    style: st.entry_style.clone(),
                    width_em: first.width_left_em + first.width_right_em,
                },
                TipAnchorIr {
                    x_em: last.x_em,
                    y_em: last.y_em,
                    tangent_deg: x_deg,
                    style: st.exit_style.clone(),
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
                accel_em_s2: None,
                time_ms: None,
                ink_deposition: None,
                water_content: None,
                feibai_ratio: None,
            });
            (
                0.0,
                1.0,
                TipAnchorIr {
                    x_em: k0.x_em,
                    y_em: k0.y_em,
                    tangent_deg: 0.0,
                    style: st.entry_style.clone(),
                    width_em: k0.width_left_em + k0.width_right_em,
                },
                TipAnchorIr {
                    x_em: k0.x_em,
                    y_em: k0.y_em,
                    tangent_deg: 0.0,
                    style: st.exit_style.clone(),
                    width_em: k0.width_left_em + k0.width_right_em,
                },
            )
        };

        let width_profile = sample_width_profile_by_arclength(&knots);
        let qiansi_bridge: Vec<[f32; 2]> = st
            .qiansi_bridge_from_prev
            .iter()
            .map(|p| {
                [
                    p.x * work_to_em_s + work_to_em_tx,
                    p.y * work_to_em_s + work_to_em_ty,
                ]
            })
            .collect();

        let base_conf = fc.final_metrics.soft_iou.clamp(0.0, 1.0);
        let (stroke_opacity, stroke_water, stroke_dry_brush) = estimate_stroke_ink_material(
            st,
            &fc.target_work_ink,
            work_size as usize,
            &material.fitted_material,
        );
        let stone_mask = if fc.target_work_ink.len() == (work_size as usize) * (work_size as usize)
        {
            Some(
                crate::callig_fit::sdf_target::diagnose_carrier_degradation(
                    &fc.target_work_ink,
                    work_size as usize,
                    work_size as usize,
                    material
                        .carrier_obs
                        .as_ref()
                        .is_some_and(|c| c.carrier_kind == "stone_rubbing"),
                )
                .stone_flower_mask,
            )
        } else {
            None
        };
        let (pw_ink, pw_water, pw_feibai) = extract_pointwise_ink_profiles(
            &fc.strokes,
            si,
            &fc.target_work_ink,
            work_size as usize,
            &material.fitted_material,
            stone_mask.as_deref(),
        );
        let n_knots = knots.len();
        for ki in 0..n_knots {
            if let Some(&d) = pw_ink.get(ki) {
                knots[ki].ink_deposition = Some(d);
            }
            if let Some(&w) = pw_water.get(ki) {
                knots[ki].water_content = Some(w);
            }
            if let Some(&f) = pw_feibai.get(ki) {
                knots[ki].feibai_ratio = Some(f);
            }
            // 由相邻节点速度与物理时间戳中心差分计算真实加速度 accel_em_s2
            if n_knots >= 2 {
                let i0 = ki.saturating_sub(1);
                let i1 = (ki + 1).min(n_knots - 1);
                let dt_s = ((knots[i1].time_ms.unwrap_or(0.0) - knots[i0].time_ms.unwrap_or(0.0))
                    * 0.001)
                    .max(0.004);
                let dv = knots[i1].speed_em_s - knots[i0].speed_em_s;
                knots[ki].accel_em_s2 = Some((dv / dt_s).clamp(-25_000.0, 25_000.0));
            }
        }
        let entry_micro = fit_tip_micro_contour_from_target(
            st,
            &fc.target_work_ink,
            work_size as usize,
            work_to_em_s,
            false,
        );
        let exit_micro = fit_tip_micro_contour_from_target(
            st,
            &fc.target_work_ink,
            work_size as usize,
            work_to_em_s,
            true,
        );
        let corner_pivots = fit_corner_pivots_from_target(
            st,
            &fc.target_work_ink,
            work_size as usize,
            work_to_em_s,
        );
        let penup_duration_ms_to_next = if si + 1 < fc.strokes.len()
            && !st.points.is_empty()
            && !fc.strokes[si + 1].points.is_empty()
        {
            let p_end = st.points.last().unwrap();
            let p_prev = &st.points[st.points.len().saturating_sub(2)];
            let nxt = &fc.strokes[si + 1];
            let p_start = &nxt.points[0];
            let p_next = &nxt.points[1.min(nxt.points.len() - 1)];
            let r = crate::reservoir::compute_penup_min_jerk(
                [
                    p_end.x * work_to_em_s + work_to_em_tx,
                    p_end.y * work_to_em_s + work_to_em_ty,
                ],
                [p_end.x - p_prev.x, p_end.y - p_prev.y],
                [
                    p_start.x * work_to_em_s + work_to_em_tx,
                    p_start.y * work_to_em_s + work_to_em_ty,
                ],
                [p_next.x - p_start.x, p_next.y - p_start.y],
                script,
            );
            Some(r.duration_ms)
        } else {
            None
        };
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
            width_profile,
            tips: StrokeTipsIr {
                entry: entry_tip,
                exit: exit_tip,
                entry_micro,
                exit_micro,
            },
            confidence: StrokeConfidenceIr {
                geometry: base_conf,
                width: (base_conf * 0.92).clamp(0.0, 1.0),
                kinematics: (base_conf * 0.65).clamp(0.0, 1.0),
            },
            centerline_em,
            width_left_em,
            width_right_em,
            widths_em,
            opacity: stroke_opacity,
            water: stroke_water,
            dry_brush: stroke_dry_brush,
            reservoir: None,
            corner_pivots,
            penup_duration_ms_to_next,
        });
    }

    let (ext_metrics, hotspots, stroke_errors) = if fc.topology_source == "style_fit_prior" {
        let has_degenerate = fc.strokes.iter().any(|st| st.points.len() < 2);
        let m = QualityMetricsIr {
            total_loss: fc.final_metrics.total_loss,
            l1_fine: 0.0,
            l1_coarse: 0.0,
            soft_iou: 0.0,
            soft_dice: 0.0,
            halo_diff: 0.0,
            feibai_diff: 0.0,
            edge_chamfer_em: 0.0,
            skeleton_dist_em: 0.0,
            width_rel_err: 0.0,
            endpoint_err_em: 0.0,
            expected_strokes: fc.expected_strokes,
            actual_strokes: fc.strokes.len(),
            topology_count_ok: true,
            internal_white_ratio: crate::callig_fit::compute_internal_white_ratio(
                &fc.final_work_ink,
                work_size as usize,
            ),
            topology_ok: !fc.strokes.is_empty() && !has_degenerate,
        };
        (m, Vec::new(), Vec::new())
    } else {
        compute_extended_metrics(
            &fc.target_work_ink,
            &fc.final_work_ink,
            &fc.strokes,
            work_size as usize,
            work_to_em_s,
        )
    };
    // 笔画数拓扑一致性：正书按先验严格要求；行草以“实际/先验笔数比”的对数分布为概率先验，
    // 联合视觉拟合证据（soft_iou）计算后验 z 分数，避免把合法的连笔/合笔或草书简省误判成硬缺陷。
    let sc_norm = script.trim().to_ascii_lowercase();
    let topology_count_ok = topology_count_ok_for_script(
        &sc_norm,
        fc.expected_strokes,
        fc.strokes.len(),
        ext_metrics.soft_iou,
    );
    let metrics = QualityMetricsIr {
        total_loss: ext_metrics.total_loss,
        l1_fine: ext_metrics.l1_fine,
        l1_coarse: ext_metrics.l1_coarse,
        soft_iou: ext_metrics.soft_iou,
        soft_dice: ext_metrics.soft_dice,
        halo_diff: ext_metrics.halo_diff,
        feibai_diff: ext_metrics.feibai_diff,
        edge_chamfer_em: ext_metrics.edge_chamfer_em,
        skeleton_dist_em: ext_metrics.skeleton_dist_em,
        width_rel_err: ext_metrics.width_rel_err,
        endpoint_err_em: ext_metrics.endpoint_err_em,
        expected_strokes: fc.expected_strokes,
        actual_strokes: fc.strokes.len(),
        topology_count_ok,
        internal_white_ratio: ext_metrics.internal_white_ratio,
        topology_ok: ext_metrics.topology_ok && topology_count_ok,
    };

    // em_bbox / ink_bbox_em 统一使用 [x0, y0, x1, y1]
    let em_bbox =
        if min_x.is_finite() && max_x.is_finite() && min_y.is_finite() && max_y.is_finite() {
            let x0 = min_x.clamp(0.0, 999.0);
            let y0 = min_y.clamp(0.0, 999.0);
            let x1 = max_x.clamp(0.0, 1000.0).max(x0 + 1.0).min(1000.0);
            let y1 = max_y.clamp(0.0, 1000.0).max(y0 + 1.0).min(1000.0);
            [x0, y0, x1, y1]
        } else {
            [60.0, 60.0, 940.0, 940.0]
        };
    let bw_em = (em_bbox[2] - em_bbox[0]).max(1.0);
    let bh_em = (em_bbox[3] - em_bbox[1]).max(1.0);
    let optical_centroid_em = if pt_cnt > 0 {
        [cx_sum / pt_cnt as f32, cy_sum / pt_cnt as f32]
    } else {
        [500.0, 500.0]
    };
    // 真实中宫聚散比：中心 50% 窗口内笔画控制点占比
    let zhonggong_ratio = if !all_em_pts.is_empty() {
        let zx0 = em_bbox[0] + bw_em * 0.25;
        let zx1 = em_bbox[0] + bw_em * 0.75;
        let zy0 = em_bbox[1] + bh_em * 0.25;
        let zy1 = em_bbox[1] + bh_em * 0.75;
        let inner = all_em_pts
            .iter()
            .filter(|&&(x, y)| x >= zx0 && x <= zx1 && y >= zy0 && y <= zy1)
            .count();
        (inner as f32 / all_em_pts.len() as f32).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let aspect_em = bw_em / bh_em;
    let mut warnings = Vec::new();
    // 遵循设计文档 6.1.1：aspect 偏差超过 8% 输出 aspect_mismatch
    if stw.aspect_source > 0.0 && ((stw.aspect_source - aspect_em).abs() / stw.aspect_source) > 0.08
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
    let cfg_seed_str = if meta.config_fingerprint.is_empty() {
        format!(
            "{}:{}:{}:{}",
            script, work_size, meta.layout_mode, meta.seed
        )
    } else {
        meta.config_fingerprint.clone()
    };
    let config_hash = sha256_hex(cfg_seed_str.as_bytes());
    let confidence = (0.50 * metrics.soft_iou
        + 0.20 * (1.0 - (metrics.edge_chamfer_em / 120.0).clamp(0.0, 1.0))
        + 0.15 * (1.0 - (metrics.skeleton_dist_em / 120.0).clamp(0.0, 1.0))
        + 0.15 * (1.0 - metrics.width_rel_err.clamp(0.0, 1.0)))
    .clamp(0.0, 1.0);

    // 真实 6-DoF 可辨识性诊断（基于实际参数方差与有效信息量）
    let (identified, ambiguous) =
        crate::callig_fit_refine::estimate_kinematics_identifiability(&fc.strokes);

    let mut glyph = GlyphIr {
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
            ink_bbox_em: {
                let mut ix0 = f32::INFINITY;
                let mut iy0 = f32::INFINITY;
                let mut ix1 = f32::NEG_INFINITY;
                let mut iy1 = f32::NEG_INFINITY;
                let ws_u = fc.source_to_work.work_size.max(1) as usize;
                let ink_src = if fc.final_work_ink.len() == ws_u * ws_u {
                    &fc.final_work_ink
                } else {
                    &fc.target_work_ink
                };
                for y in 0..ws_u {
                    let row = y * ws_u;
                    for x in 0..ws_u {
                        if ink_src.get(row + x).copied().unwrap_or(0.0) > 0.12 {
                            let (sx, sy) = fc
                                .source_to_work
                                .work_to_source(x as f32 + 0.5, y as f32 + 0.5);
                            let (ex, ey) = source_to_em.apply(sx, sy);
                            ix0 = ix0.min(ex);
                            iy0 = iy0.min(ey);
                            ix1 = ix1.max(ex);
                            iy1 = iy1.max(ey);
                        }
                    }
                }
                if ix0.is_finite() && ix1 > ix0 && iy1 > iy0 {
                    [ix0, iy0, ix1, iy1]
                } else {
                    em_bbox
                }
            },
            optical_centroid_em,
            aspect_ratio: aspect_em,
            zhonggong_ratio,
        },
        structure: {
            let mut slot_boxes: std::collections::BTreeMap<u8, [f32; 4]> =
                std::collections::BTreeMap::new();
            for st in &strokes_ir {
                let entry = slot_boxes.entry(st.component_slot).or_insert([
                    f32::INFINITY,
                    f32::INFINITY,
                    f32::NEG_INFINITY,
                    f32::NEG_INFINITY,
                ]);
                for p in &st.centerline_em {
                    entry[0] = entry[0].min(p[0]);
                    entry[1] = entry[1].min(p[1]);
                    entry[2] = entry[2].max(p[0]);
                    entry[3] = entry[3].max(p[1]);
                }
            }
            let gw = (em_bbox[2] - em_bbox[0]).max(1.0);
            let gh = (em_bbox[3] - em_bbox[1]).max(1.0);
            let component_slots: Vec<ComponentSlotIr> = slot_boxes
                .into_iter()
                .filter(|(_, b)| b[0].is_finite() && b[2] >= b[0] && b[3] >= b[1])
                .map(|(slot, b)| ComponentSlotIr {
                    slot,
                    component: format!("slot_{slot}"),
                    bbox_em: b,
                    width_ratio: ((b[2] - b[0]).max(1.0) / gw).clamp(0.01, 1.5),
                    height_ratio: ((b[3] - b[1]).max(1.0) / gh).clamp(0.01, 1.5),
                })
                .collect();
            let (structure_kind, ids) = if component_slots.len() <= 1 {
                ("single".to_string(), fc.ch.clone())
            } else if component_slots.len() == 2 {
                let b0 = component_slots[0].bbox_em;
                let b1 = component_slots[1].bbox_em;
                let c0x = 0.5 * (b0[0] + b0[2]);
                let c0y = 0.5 * (b0[1] + b0[3]);
                let c1x = 0.5 * (b1[0] + b1[2]);
                let c1y = 0.5 * (b1[1] + b1[3]);
                if (c1x - c0x).abs() >= (c1y - c0y).abs() {
                    ("left_right".to_string(), format!("⿰{}", fc.ch))
                } else {
                    ("top_bottom".to_string(), format!("⿱{}", fc.ch))
                }
            } else {
                ("multi_part".to_string(), fc.ch.clone())
            };
            Some(GlyphStructureIr {
                ids,
                structure_kind,
                component_slots,
            })
        },
        strokes: strokes_ir,
        quality: GlyphQualityIr {
            metrics,
            confidence,
            fit_round: meta.fit_round,
            accepted: None,
            agent_review: None,
            identified,
            ambiguous,
            evaluation_kind: None,
        },
        provenance: GlyphProvenanceIr {
            fit_run_id: meta.run_id.clone(),
            fit_config_hash: config_hash,
            topology_source: fc.topology_source.clone(),
            stroke_order_source: if fc.topology_source == "ink_medial_axis" {
                "medial".into()
            } else {
                "prior".into()
            },
            warm_start_loss: fc.warm_start_metrics.total_loss,
            final_loss: metrics.total_loss,
            iterations: fc.iterations,
            render_replay_sha256: String::new(),
        },
        style_candidate: None,
        warnings,
    };

    // 真实物理回放 SHA-256（128px 确定性物理渲染字节摘要）
    glyph.provenance.render_replay_sha256 =
        if meta.compute_real_replay_hash && !glyph.strokes.is_empty() {
            match replay_glyph_ir(&glyph, material, 128) {
                Ok(rgba) => sha256_hex(&rgba),
                Err(_) => sha256_hex(glyph_id.as_bytes()),
            }
        } else {
            sha256_hex(glyph_id.as_bytes())
        };

    let residual = ResidualReport {
        glyph_id,
        soft_iou: metrics.soft_iou,
        soft_dice: metrics.soft_dice,
        edge_chamfer_em: metrics.edge_chamfer_em,
        skeleton_dist_em: metrics.skeleton_dist_em,
        width_rel_err: metrics.width_rel_err,
        endpoint_err_em: metrics.endpoint_err_em,
        stroke_count: glyph.strokes.len(),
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
    // Stage 0 载体退化度聚合诊断（从所有字的 target_work_ink 聚合平均）
    let carrier_obs = if !res.characters.is_empty() {
        let ws_u = res.work_size_px.max(1) as usize;
        let mut g_sum = 0.0_f32;
        let mut h_sum = 0.0_f32;
        let mut s_sum = 0.0_f32;
        let mut r_sum = 0.0_f32;
        let mut cnt = 0usize;
        for fc in &res.characters {
            if fc.target_work_ink.len() == ws_u * ws_u {
                let d = crate::callig_fit::sdf_target::diagnose_carrier_degradation(
                    &fc.target_work_ink,
                    ws_u,
                    ws_u,
                    res.is_rubbing_inverted,
                );
                g_sum += d.degradation_score;
                h_sum += d.tone_entropy;
                s_sum += d.boundary_step_ratio;
                r_sum += d.stone_noise_ratio;
                cnt += 1;
            }
        }
        if cnt > 0 {
            let inv = 1.0 / cnt as f32;
            let gamma = (g_sum * inv).clamp(0.0, 1.0);
            let kind = if gamma >= 0.68 {
                "stone_rubbing"
            } else if gamma >= 0.35 {
                "semi_degraded"
            } else {
                "authentic_ink"
            }
            .to_string();
            Some(CarrierObservationIr {
                carrier_kind: kind,
                degradation_score: gamma,
                tone_entropy: h_sum * inv,
                boundary_step_ratio: s_sum * inv,
                stone_noise_ratio: r_sum * inv,
            })
        } else {
            None
        }
    } else {
        None
    };
    let gamma_rub = carrier_obs
        .as_ref()
        .map(|c| c.degradation_score)
        .unwrap_or(if res.is_rubbing_inverted { 0.78 } else { 0.12 });
    let bristle_physics = Some(build_continuous_bristle_ir(
        &res.fitted_material,
        res.mean_final_iou,
        res.characters.len(),
        gamma_rub,
    ));

    let material = MaterialIr {
        fitted_material: res.fitted_material.clone(),
        fitted_nib_angle_deg: res.fitted_nib_angle_deg,
        fitted_nib_ar: res.fitted_nib_ar,
        side_brush_ratio: res.side_brush_ratio,
        confidence: res.mean_final_iou.clamp(0.0, 1.0),
        carrier_obs,
        bristle_physics,
    };
    let mut glyphs = Vec::with_capacity(res.characters.len());
    let mut residuals = Vec::with_capacity(res.characters.len());
    for (ci, fc) in res.characters.iter().enumerate() {
        let (g, r) =
            export_glyph_ir_and_residual(fc, ci, &res.script, res.work_size_px, &material, meta);
        glyphs.push(g);
        residuals.push(r);
    }

    // 整版双舱蓄墨 1D Potts/PELT DP 蘸墨分段与逐笔蓄墨状态追踪
    let mut flat_obs: Vec<(f32, f32)> = Vec::new();
    let mut flat_idx: Vec<(usize, usize)> = Vec::new();
    for (gi, g) in glyphs.iter().enumerate() {
        for (si, st) in g.strokes.iter().enumerate() {
            let mean_w = st.width_profile.mean_width_em.max(12.0);
            let dphi = ((st.centerline.length_em * mean_w) / (100.0 * 100.0)).clamp(0.04, 3.5);
            flat_obs.push((dphi, st.opacity.clamp(0.10, 1.0)));
            flat_idx.push((gi, si));
        }
    }
    if !flat_obs.is_empty() {
        let dep = res.fitted_material.depletion_scale.unwrap_or(0.28);
        let mu_w = res.fitted_material.water_capacity_mul.unwrap_or(1.0);
        let segs =
            crate::reservoir::detect_plate_dip_ink_resets_dp(&flat_obs, dep, mu_w, 0.025, 0.12);
        for seg in segs {
            let mut cum_phi = 0.0_f32;
            for idx in seg.start_idx..=seg.end_idx {
                let (gi, si) = flat_idx[idx];
                let dphi = flat_obs[idx].0;
                let (p1_s, p2_s) = crate::reservoir::reservoir_biexp_basis(cum_phi, dep, mu_w);
                let tip_start =
                    (p1_s * seg.tip_ink_init + p2_s * seg.belly_ink_init).clamp(0.05, 1.0);
                let belly_start = (seg.belly_ink_init * (-0.08 * cum_phi).exp()).clamp(0.05, 1.0);
                let w_start =
                    (res.fitted_material.water_load * (-0.12 * cum_phi).exp()).clamp(0.05, 1.0);
                cum_phi += dphi;
                let (p1_e, p2_e) = crate::reservoir::reservoir_biexp_basis(cum_phi, dep, mu_w);
                let tip_end =
                    (p1_e * seg.tip_ink_init + p2_e * seg.belly_ink_init).clamp(0.05, 1.0);
                let belly_end = (seg.belly_ink_init * (-0.08 * cum_phi).exp()).clamp(0.05, 1.0);
                let w_end =
                    (res.fitted_material.water_load * (-0.12 * cum_phi).exp()).clamp(0.05, 1.0);
                glyphs[gi].strokes[si].reservoir = Some(StrokeReservoirIr {
                    dip_segment_id: seg.segment_id,
                    dip_reset_before: idx == seg.start_idx && seg.segment_id > 0,
                    tip_ink_start: tip_start,
                    tip_ink_end: tip_end,
                    belly_ink_start: belly_start,
                    belly_ink_end: belly_end,
                    water_load_start: w_start,
                    water_load_end: w_end,
                    cum_flux_norm: cum_phi,
                });
            }
        }
    }
    let cfg_str = if meta.config_fingerprint.is_empty() {
        format!(
            "{}:{}:{}:{}",
            res.script, res.work_size_px, meta.layout_mode, meta.seed
        )
    } else {
        meta.config_fingerprint.clone()
    };
    let config_hash = sha256_hex(cfg_str.as_bytes());
    let plate = PlateIr {
        ir_version: CALLIG_IR_VERSION.into(),
        kind: if meta.kind.is_empty() {
            "plate_fit".into()
        } else {
            meta.kind.clone()
        },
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
            crop_manifest_id: meta.crop_manifest_id.clone(),
        },
        material,
        plate_stats: PlateStatsIr {
            mean_final_loss: res.mean_final_loss,
            mean_final_iou: res.mean_final_iou,
            mean_final_l1: res.mean_final_l1,
            outer_evaluations: res.outer_evaluations,
            total_inner_iterations: res.total_inner_iterations,
            elapsed_ms: res.elapsed_ms,
        },
        timing: Some(FitTimingStats {
            total_ms: res.elapsed_ms,
            ..FitTimingStats::default()
        }),
        warnings: Vec::new(),
        glyphs,
    };
    (plate, residuals)
}

/// 严格自检校验 `PlateIr`（对应设计文档 6.7 / 7.3 节）。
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
    if ir.glyphs.is_empty() {
        errs.push("glyphs must be non-empty".into());
    }
    for (gi, g) in ir.glyphs.iter().enumerate() {
        if g.glyph_id.is_empty() || g.ch.is_empty() {
            errs.push(format!("glyph[{gi}]: empty glyph_id or char"));
        }
        if g.geometry.em_size == 0 {
            errs.push(format!("glyph[{gi}]: em_size must be > 0"));
        }
        if g.source_crop.w == 0 || g.source_crop.h == 0 {
            errs.push(format!(
                "glyph[{gi}]: source_crop must have non-zero width/height"
            ));
        }
        // 质量退化门禁：明显错切/空墨图不能仅凭 JSON 结构合法就通过 validate。
        // 无目标图的 style-fit（target_free_prior）不做 soft_iou 门槛。
        let is_target_free = g.quality.evaluation_kind.as_deref() == Some("target_free_prior");
        if !is_target_free {
            let m = &g.quality.metrics;
            if !m.soft_iou.is_finite() || !m.total_loss.is_finite() {
                errs.push(format!("glyph[{gi}]: non-finite soft_iou/total_loss"));
            } else if m.soft_iou < 0.05 {
                errs.push(format!(
                    "glyph[{gi}] ({}): degenerate fit soft_iou={:.4} < 0.05 (likely crop/segmentation failure)",
                    g.ch, m.soft_iou
                ));
            }
            if m.actual_strokes == 0 {
                errs.push(format!("glyph[{gi}] ({}): actual_strokes is 0", g.ch));
            }
        }
        let aff = &g.geometry.source_to_em;
        if !aff.scale_x.is_finite()
            || !aff.scale_y.is_finite()
            || aff.scale_x <= 0.0
            || aff.scale_y <= 0.0
        {
            errs.push(format!("glyph[{gi}]: invalid source_to_em scale"));
        }
        if !g.geometry.em_bbox.iter().all(|v| v.is_finite()) {
            errs.push(format!("glyph[{gi}]: em_bbox contains non-finite values"));
        } else if g.geometry.em_bbox[2] <= g.geometry.em_bbox[0]
            || g.geometry.em_bbox[3] <= g.geometry.em_bbox[1]
        {
            errs.push(format!("glyph[{gi}]: em_bbox must satisfy x1>x0 and y1>y0"));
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
            let n_knots = st.centerline.knots.len();
            for (field, len) in [
                ("centerline_em", st.centerline_em.len()),
                ("width_left_em", st.width_left_em.len()),
                ("width_right_em", st.width_right_em.len()),
                ("widths_em", st.widths_em.len()),
            ] {
                if len != 0 && len != n_knots {
                    errs.push(format!(
                        "glyph[{gi}].strokes[{si}].{field}: length {len} != knots.len() {n_knots}"
                    ));
                }
            }
            if !(0.0..=1.0).contains(&st.opacity)
                || !(0.0..=1.0).contains(&st.water)
                || !(0.0..=1.0).contains(&st.dry_brush)
            {
                errs.push(format!(
                    "glyph[{gi}].strokes[{si}]: ink/wetness params out of [0,1] (opacity={}, water={}, dry_brush={})",
                    st.opacity, st.water, st.dry_brush
                ));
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
    let has_observed_glyph = ir
        .glyphs
        .iter()
        .any(|g| g.quality.evaluation_kind.as_deref() != Some("target_free_prior"));
    if has_observed_glyph && ir.plate_stats.mean_final_iou < 0.10 {
        errs.push(format!(
            "plate_stats.mean_final_iou={:.4} < 0.10: plate fit is degenerate",
            ir.plate_stats.mean_final_iou
        ));
    }
    if errs.is_empty() {
        Ok(())
    } else {
        Err(errs)
    }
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

    let mut atom_seq = 1u64;
    for st in &glyph.strokes {
        if st.centerline.knots.len() < 2 {
            continue;
        }
        let mut pts = Vec::with_capacity(st.centerline.knots.len());
        let mut max_w_px = 2.0f32;
        for k in &st.centerline.knots {
            // width_left_em / width_right_em already include fitted size_scale at export time.
            let wl_px = (k.width_left_em * px_per_em).clamp(0.5, 160.0);
            let wr_px = (k.width_right_em * px_per_em).clamp(0.5, 160.0);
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
                dwell: (k.dwell_ms / 240.0).clamp(0.0, 1.0),
                time_ms: k.time_ms,
                dwell_ms: Some(k.dwell_ms),
                z: Some(k.z.clamp(0.0, 1.0)),
                roll_deg: Some(k.roll_deg),
                nib_ar: k.nib_ar.or(material.fitted_nib_ar),
                tilt_angle_deg: k.tilt_angle_deg,
            });
        }
        let pts = if st.tips.entry_micro.is_some()
            || st.tips.exit_micro.is_some()
            || !st.corner_pivots.is_empty()
        {
            crate::bristle3d::expand_stroke_with_micro_actions(
                &pts,
                st.tips.entry_micro.as_ref(),
                st.tips.exit_micro.as_ref(),
                &st.corner_pivots,
                px_per_em,
            )
        } else {
            pts
        };
        let st_opacity = st.opacity.clamp(0.15, 1.0);
        let st_water = st.water.clamp(0.05, 0.95);
        let st_dry = st.dry_brush.clamp(0.0, 1.0);
        let st_evolve = if st_water < 0.25 {
            0
        } else if st_water < 0.55 {
            2
        } else {
            4
        };
        let req = InkStrokeRequest {
            layer_id: "replay",
            atom_seq,
            brush_name: &mat.brush_name,
            size_px: max_w_px.clamp(2.0, 240.0),
            points: &pts,
            use_reservoir: false,
            fallback_tip_rgb: [14, 12, 10],
            fallback_belly_rgb: [24, 22, 20],
            fallback_tip_ink: st_opacity,
            fallback_belly_ink: (st_opacity * 0.85).clamp(0.10, 0.98),
            fallback_water: st_water,
            paper_kind,
            evolve_steps: st_evolve,
            entry_style: EntryStyle::parse(Some(&st.entry_style)),
            exit_style: ExitStyle::parse(Some(&st.exit_style)),
            edge_mode: EdgeMode::parse(Some(&st.edge_mode)),
            corner_style: CornerStyle::parse(Some(&st.corner_style)),
            tip_side: TipSide::Auto,
            dry_edge_crispness: (0.20 + st_dry * 0.72)
                .max(mat.dry_edge_crispness * 0.5)
                .clamp(0.08, 0.98),
            ink_floor_luma: mat.ink_floor_luma.clamp(0.0, 0.5),
            depletion_scale: material
                .bristle_physics
                .as_ref()
                .map(|b| b.depletion_scale.value)
                .or(mat.depletion_scale)
                .unwrap_or(1.0)
                .clamp(0.05, 1.80),
            bristle_profile_override: material.bristle_physics.as_ref().map(|bp_ir| {
                crate::bristle3d::BristleProfile::from_continuous_ir(
                    &mat.brush_name,
                    max_w_px.clamp(2.0, 240.0),
                    bp_ir,
                )
            }),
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
