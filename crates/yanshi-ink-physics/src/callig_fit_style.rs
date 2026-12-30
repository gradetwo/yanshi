#![allow(clippy::needless_range_loop, clippy::field_reassign_with_default)]
//! `callig_fit_style` — 多版真迹稳健聚合（`harvest` / `StylePackIr`）与未见新字 5 项能量风格迁移求解器（`style-fit`）。
//!
//! 职责：
//! 1. `aggregate_plates_to_style_pack`：从多份 `PlateIr` 聚合加权中位数、加权 MAD、q10/q90、
//!    `MAD > 3.5` 离群剔除、有效样本量 `N_eff`、分笔类与分槽位分布以及 `RadicalPrototypeV2`；
//! 2. `style_fit`：对未见新字以 `E_struct + E_layout + E_stroke + E_radical + E_smooth` 五项能量
//!    执行多起点候选求解，生成带 `InkPhysicsWorld` 确定性预览渲染与 `accepted: null` 的 `PlateIr`。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::callig_fit::{
    compute_ink_image_stats, render_strokes_to_ink_map, CharCropBox, FitLossMetrics,
    FittedCharResult, FittedMaterialParams, SourceToWorkAffine,
};
use crate::callig_fit_ir::{
    export_glyph_ir_and_residual, sha256_hex, stroke_kind_str, IrExportMeta, IrProducer, IrSource,
    MaterialIr, PlateIr, PlateStatsIr, StyleCandidateMeta, StyleEnergyBreakdown, CALLIG_IR_VERSION,
};
use crate::callig_fit_morph::{apply_morphology_transfer, morphology_energy, MorphologyPrior};
use crate::hanzi_skeleton::{
    normalize_script_name, plan_calligraphy_strokes, resolve_master_style_dna, ConnectionStyle,
    PlanCalligraphyStrokesRequest, PlannedStroke, PlannedStrokePoint, StrokeKind,
};

/// `StylePackIr` schema 版本。
pub const STYLE_PACK_SCHEMA_VERSION: &str = "callig-style-pack/2.0";

/// 单个标量维度的稳健统计量（加权中位数 / 加权 MAD / q10 / q90 / 离群剔除数 / 有效样本量）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RobustStat {
    pub median: f32,
    pub mad: f32,
    pub q10: f32,
    pub q90: f32,
    pub sample_count: usize,
    pub rejected_outliers: usize,
    pub n_eff: f32,
}

/// 分笔类稳健统计（按 `heng` / `shu` / `pie` / `na` / `dian` / `ti` / `zhe` / `gou` / `wan` 归类）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StrokeKindDistribution {
    pub kind: String,
    pub width_em: RobustStat,
    pub length_em: RobustStat,
    pub nib_angle_deg: RobustStat,
    pub nib_ar: RobustStat,
    pub dominant_entry_style: String,
    pub dominant_exit_style: String,
    pub dominant_corner_style: String,
    pub dominant_edge_mode: String,
    /// Optional geometric style-transfer tokens harvested from authentic plates.
    #[serde(default)]
    pub chord_angle_deg: RobustStat,
    #[serde(default)]
    pub arc_chord_ratio: RobustStat,
    #[serde(default)]
    pub thick_thin_ratio: RobustStat,
    #[serde(default)]
    pub entry_width_ratio: RobustStat,
    #[serde(default)]
    pub exit_width_ratio: RobustStat,
}

/// 分部首槽位分布（0=左/上/外，1=右/下/内，2=第三部首）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SlotDistribution {
    pub slot: u8,
    pub stroke_count: RobustStat,
    pub width_ratio: RobustStat,
    pub height_ratio: RobustStat,
    pub center_x_em: RobustStat,
    pub center_y_em: RobustStat,
}

/// V2 子字偏旁原型（从高置信真迹字自动收割，保留代表性 em-space 笔画与统计置信度）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RadicalPrototypeV2 {
    pub radical_key: String,
    pub component_slot: u8,
    pub sample_count: usize,
    pub n_eff: f32,
    pub mean_iou: f32,
    pub stroke_kinds: Vec<String>,
    pub canonical_centerlines_em: Vec<Vec<[f32; 2]>>,
    pub canonical_widths_em: Vec<f32>,
}

/// 角色条件化笔画分布（`(stroke_kind, structural_role)`：`primary` / `frame` / `secondary`）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StrokeRoleDistribution {
    pub kind: String,
    pub role: String,
    #[serde(default)]
    pub width_em: RobustStat,
    #[serde(default)]
    pub width_ratio: RobustStat,
    #[serde(default)]
    pub overhang_ratio: RobustStat,
    #[serde(default)]
    pub chord_angle_deg: RobustStat,
    #[serde(default)]
    pub length_em: RobustStat,
}

/// 6-DoF 笔法器官原型（在局部 Frenet-Serret 弧长标架下描述起笔/转折/收笔几何与左右半宽比）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct OrganPrototypeIr {
    pub organ_class: String,
    pub stroke_kind: String,
    pub style_label: String,
    #[serde(default)]
    pub delta_uv: Vec<[f32; 2]>,
    #[serde(default)]
    pub width_left_ratio: Vec<f32>,
    #[serde(default)]
    pub width_right_ratio: Vec<f32>,
    #[serde(default)]
    pub nib_angle_deg: f32,
    #[serde(default)]
    pub sample_count: usize,
}

/// 8-DoF 全局字势投影笼（四角点归一化偏移 + 上紧下松/左敛右舒/全局倾角）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PostureCageIr {
    #[serde(default)]
    pub tl: [f32; 2],
    #[serde(default)]
    pub tr: [f32; 2],
    #[serde(default)]
    pub br: [f32; 2],
    #[serde(default)]
    pub bl: [f32; 2],
    #[serde(default = "default_one_f32")]
    pub top_bottom_ratio: f32,
    #[serde(default = "default_one_f32")]
    pub left_right_taper: f32,
    #[serde(default)]
    pub global_tilt_deg: f32,
    #[serde(default)]
    pub sample_count: usize,
}

fn default_one_f32() -> f32 {
    1.0
}

/// 多版真迹聚合后的风格包（`style_pack.json`）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StylePackIr {
    pub schema_version: String,
    pub style_id: String,
    pub script: String,
    pub master: Option<String>,
    pub source_plate_ids: Vec<String>,
    pub total_glyphs: usize,
    pub accepted_glyphs: usize,
    pub n_eff: f32,
    pub zhonggong_ratio: RobustStat,
    pub aspect_ratio: RobustStat,
    pub ink_fill_ratio: RobustStat,
    /// 字形几何包围盒面积占 em² 的比例（与真实墨迹覆盖率语义区分）
    #[serde(default)]
    pub bbox_area_ratio: RobustStat,
    /// 4-2 全局光学重心 x（em 坐标 0..1000）
    #[serde(default)]
    pub optical_centroid_x: RobustStat,
    /// 4-2 全局光学重心 y（em 坐标 0..1000）
    #[serde(default)]
    pub optical_centroid_y: RobustStat,
    /// 低样本笔类向书体类别收缩后的保留权重（kind -> master_weight）
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shrinkage_weights: BTreeMap<String, f32>,
    /// 由 physics prior 观察到的笔画连接风格（flowing / independent）
    #[serde(default)]
    pub connection_style: String,
    #[serde(default)]
    pub low_sample: bool,
    #[serde(default)]
    pub sample_size_tier: String,
    #[serde(default)]
    pub effective_sample_size: f32,
    #[serde(default)]
    pub quality_mean_confidence: f32,
    pub material: MaterialIr,
    pub stroke_kind_distributions: BTreeMap<String, StrokeKindDistribution>,
    pub slot_distributions: BTreeMap<u8, SlotDistribution>,
    pub radical_prototypes: Vec<RadicalPrototypeV2>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stroke_role_distributions: BTreeMap<String, StrokeRoleDistribution>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub organ_prototypes: Vec<OrganPrototypeIr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch_bowing_coeff: Option<RobustStat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posture_cage: Option<PostureCageIr>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input_files: Vec<String>,
}

/// `harvest` 聚合过滤与一致性选项。
#[derive(Clone, Copy, Debug)]
pub struct HarvestOptions {
    /// 是否允许纳入 `style_fit` / `synthetic` 合成结果（默认 `false`，防止合成污染真迹风格包）
    pub allow_synthetic: bool,
    /// 当无 `accepted == Some(true)` 标注时是否允许纳入 `accepted == None` 的真迹（默认 `true`，但始终拒绝 `Some(false)`）
    pub allow_unaccepted: bool,
    /// 当多版 `master_id` 或 `script` 不一致时是否跳过不一致版（默认 `true`）
    pub strict_consistency: bool,
}

impl Default for HarvestOptions {
    fn default() -> Self {
        Self {
            allow_synthetic: false,
            allow_unaccepted: true,
            strict_consistency: true,
        }
    }
}

fn weighted_quantile_sorted(pairs: &[(f32, f32)], q: f32) -> f32 {
    if pairs.is_empty() {
        return 0.0;
    }
    if pairs.len() == 1 {
        return pairs[0].0;
    }
    let total_w: f64 = pairs.iter().map(|&(_, w)| f64::from(w)).sum();
    if total_w <= 1e-12 {
        return pairs[pairs.len() / 2].0;
    }
    let target = total_w * f64::from(q.clamp(0.0, 1.0));
    let mut acc = 0.0f64;
    for &(v, w) in pairs {
        acc += f64::from(w);
        if acc >= target {
            return v;
        }
    }
    pairs.last().map(|p| p.0).unwrap_or(0.0)
}

/// 计算稳健统计量：先求加权中位数与加权 MAD，再按 `|x - median| > 3.5 * (1.4826 * MAD)` 剔除离群点，
/// 最后基于保留样本重算加权中位数、MAD、q10、q90 与有效样本量 `N_eff = (\sum w)^2 / \sum w^2`。
pub fn compute_robust_stat(samples: &[(f32, f32)]) -> RobustStat {
    let mut clean: Vec<(f32, f32)> = samples
        .iter()
        .copied()
        .filter(|&(v, w)| v.is_finite() && w.is_finite() && w > 0.0)
        .collect();
    if clean.is_empty() {
        return RobustStat::default();
    }
    clean.sort_by(|a, b| a.0.total_cmp(&b.0));

    let med0 = weighted_quantile_sorted(&clean, 0.5);
    let mut devs: Vec<(f32, f32)> = clean.iter().map(|&(v, w)| ((v - med0).abs(), w)).collect();
    devs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mad0 = weighted_quantile_sorted(&devs, 0.5);
    let sigma0 = 1.4826 * mad0;

    let mut filtered = Vec::with_capacity(clean.len());
    let mut rejected = 0usize;
    if sigma0 > 1e-6 && clean.len() >= 4 {
        let thresh = 3.5 * sigma0;
        for &(v, w) in &clean {
            if (v - med0).abs() <= thresh {
                filtered.push((v, w));
            } else {
                rejected += 1;
            }
        }
        if filtered.is_empty() {
            filtered = clean;
            rejected = 0;
        }
    } else {
        filtered = clean;
    }

    let median = weighted_quantile_sorted(&filtered, 0.5);
    let mut devs2: Vec<(f32, f32)> = filtered
        .iter()
        .map(|&(v, w)| ((v - median).abs(), w))
        .collect();
    devs2.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mad = weighted_quantile_sorted(&devs2, 0.5);
    let q10 = weighted_quantile_sorted(&filtered, 0.10);
    let q90 = weighted_quantile_sorted(&filtered, 0.90);

    let sum_w: f64 = filtered.iter().map(|&(_, w)| f64::from(w)).sum();
    let sum_w2: f64 = filtered
        .iter()
        .map(|&(_, w)| f64::from(w) * f64::from(w))
        .sum();
    let n_eff = if sum_w2 > 1e-12 {
        ((sum_w * sum_w) / sum_w2) as f32
    } else {
        0.0
    };

    RobustStat {
        median,
        mad,
        q10,
        q90,
        sample_count: filtered.len(),
        rejected_outliers: rejected,
        n_eff,
    }
}

fn dominant_weighted_label(counts: &BTreeMap<String, f32>, fallback: &str) -> String {
    counts
        .iter()
        .max_by(|a, b| a.1.total_cmp(b.1).then_with(|| a.0.cmp(b.0)))
        .map(|(k, _)| k.clone())
        .unwrap_or_else(|| fallback.to_string())
}

/// 将多份 `PlateIr` 稳健聚合为 `StylePackIr`（默认拒绝 `style_fit`/`synthetic` 合成污染并检查书体/名家一致性）。
pub fn aggregate_plates_to_style_pack(plates: &[PlateIr], style_id: &str) -> StylePackIr {
    aggregate_plates_to_style_pack_with_options(plates, style_id, &HarvestOptions::default())
}

/// 带显式过滤选项的 `PlateIr` -> `StylePackIr` 聚合器。
pub fn aggregate_plates_to_style_pack_with_options(
    plates: &[PlateIr],
    style_id: &str,
    opts: &HarvestOptions,
) -> StylePackIr {
    let mut source_plate_ids = Vec::with_capacity(plates.len());
    let mut warnings: Vec<String> = Vec::new();
    let mut total_glyphs = 0usize;
    let mut accepted_glyphs = 0usize;
    let mut glyph_weights: Vec<f32> = Vec::new();

    let mut zg_samples: Vec<(f32, f32)> = Vec::new();
    let mut ar_samples: Vec<(f32, f32)> = Vec::new();
    let mut fill_samples: Vec<(f32, f32)> = Vec::new();
    let mut ink_samples: Vec<(f32, f32)> = Vec::new();
    let mut mat_nib_angle: Vec<(f32, f32)> = Vec::new();
    let mut mat_nib_ar: Vec<(f32, f32)> = Vec::new();

    let mut mat_size: Vec<(f32, f32)> = Vec::new();
    let mut mat_water: Vec<(f32, f32)> = Vec::new();
    let mut mat_tip: Vec<(f32, f32)> = Vec::new();
    let mut mat_belly: Vec<(f32, f32)> = Vec::new();
    let mut mat_crisp: Vec<(f32, f32)> = Vec::new();
    let mut paper_votes: BTreeMap<String, f32> = BTreeMap::new();
    let mut brush_votes: BTreeMap<String, f32> = BTreeMap::new();

    struct KindAcc {
        width: Vec<(f32, f32)>,
        length: Vec<(f32, f32)>,
        nib_angle: Vec<(f32, f32)>,
        nib_ar: Vec<(f32, f32)>,
        chord: Vec<(f32, f32)>,
        arc: Vec<(f32, f32)>,
        thick_thin: Vec<(f32, f32)>,
        entry_w: Vec<(f32, f32)>,
        exit_w: Vec<(f32, f32)>,
        entry: BTreeMap<String, f32>,
        exit: BTreeMap<String, f32>,
        corner: BTreeMap<String, f32>,
        edge: BTreeMap<String, f32>,
    }
    let mut kind_map: BTreeMap<String, KindAcc> = BTreeMap::new();

    struct SlotAcc {
        stroke_cnt: Vec<(f32, f32)>,
        w_ratio: Vec<(f32, f32)>,
        h_ratio: Vec<(f32, f32)>,
        cx: Vec<(f32, f32)>,
        cy: Vec<(f32, f32)>,
    }
    let mut slot_map: BTreeMap<u8, SlotAcc> = BTreeMap::new();

    struct RadicalBucket {
        slot: u8,
        stroke_kinds: Vec<String>,
        best_iou: f32,
        best_centerlines: Vec<Vec<[f32; 2]>>,
        best_widths: Vec<f32>,
        weights: Vec<f32>,
        iou_sum: f32,
    }
    let mut rad_buckets: BTreeMap<String, RadicalBucket> = BTreeMap::new();

    let mut script: Option<String> = None;
    let mut master: Option<String> = None;

    for plate in plates {
        let is_synth_plate = plate.kind == "style_fit"
            || matches!(
                plate.source.provenance_grade.as_str(),
                "unseen_style_fit" | "synthetic" | "imitation"
            );
        if is_synth_plate && !opts.allow_synthetic {
            warnings.push(format!(
                "skipped synthetic/style_fit plate '{}' (kind={}, provenance_grade={})",
                plate.source.plate_id, plate.kind, plate.source.provenance_grade
            ));
            continue;
        }
        let plate_script = normalize_script_name(if !plate.source.script.is_empty() {
            &plate.source.script
        } else if !plate.source.script_variant.is_empty() {
            &plate.source.script_variant
        } else {
            "kaishu"
        });
        if let Some(ref cur_script) = script {
            if cur_script != &plate_script {
                warnings.push(format!(
                    "plate '{}' script '{}' mismatches baseline '{}'",
                    plate.source.plate_id, plate_script, cur_script
                ));
                if opts.strict_consistency {
                    continue;
                }
            }
        } else {
            script = Some(plate_script);
        }
        if let Some(ref pm) = plate.source.master_id {
            if let Some(ref cur_m) = master {
                if cur_m != pm {
                    warnings.push(format!(
                        "plate '{}' master '{}' mismatches baseline '{}'",
                        plate.source.plate_id, pm, cur_m
                    ));
                    if opts.strict_consistency {
                        continue;
                    }
                }
            } else {
                master = Some(pm.clone());
            }
        }
        if !source_plate_ids.contains(&plate.source.plate_id) {
            source_plate_ids.push(plate.source.plate_id.clone());
        }
        let plate_w = (plate.plate_stats.mean_final_iou.clamp(0.1, 1.0)
            * (plate.glyphs.len().max(1) as f32).sqrt())
        .max(0.1);
        let fm = &plate.material.fitted_material;
        mat_size.push((fm.size_scale, plate_w));
        mat_water.push((fm.water_load, plate_w));
        mat_tip.push((fm.tip_ink, plate_w));
        mat_belly.push((fm.belly_ink, plate_w));
        mat_crisp.push((fm.dry_edge_crispness, plate_w));
        *paper_votes.entry(fm.paper_kind.clone()).or_insert(0.0) += plate_w;
        *brush_votes.entry(fm.brush_name.clone()).or_insert(0.0) += plate_w;

        let has_any_accepted = plate
            .glyphs
            .iter()
            .any(|g| g.quality.accepted == Some(true));
        for g in &plate.glyphs {
            total_glyphs += 1;
            let is_acc = g.quality.accepted == Some(true);
            if is_acc {
                accepted_glyphs += 1;
            }
            if g.quality.accepted == Some(false) {
                continue;
            }
            if !opts.allow_unaccepted && !is_acc {
                continue;
            }
            if has_any_accepted && !is_acc {
                continue;
            }
            if g.strokes.is_empty() {
                warnings.push(format!("skipped empty-stroke glyph '{}'", g.glyph_id));
                continue;
            }
            let w = (g.quality.metrics.soft_iou.clamp(0.08, 1.0)
                / (0.15 + g.quality.metrics.total_loss.max(0.0)))
            .clamp(0.05, 5.0);
            glyph_weights.push(w);
            zg_samples.push((g.geometry.zhonggong_ratio, w));

            let b = g.geometry.ink_bbox_em;
            let bw = (b[2] - b[0]).max(1.0);
            let bh = (b[3] - b[1]).max(1.0);
            ar_samples.push((bw / bh, w));
            fill_samples.push(((bw * bh) / 1_000_000.0, w));

            let mut glyph_ink_area_em2 = 0.0f32;
            let mut by_slot: BTreeMap<u8, Vec<&crate::callig_fit_ir::StrokeIr>> = BTreeMap::new();
            for st in &g.strokes {
                // 真实墨量近似：中心线分段长度 × 该段平均笔宽（em²），与 bbox 面积语义区分。
                let ks = &st.centerline.knots;
                let mut stroke_ink = 0.0f32;
                if ks.len() >= 2 {
                    for win in ks.windows(2) {
                        let len =
                            libm::hypotf(win[1].x_em - win[0].x_em, win[1].y_em - win[0].y_em);
                        let w0 = win[0].width_left_em + win[0].width_right_em;
                        let w1 = win[1].width_left_em + win[1].width_right_em;
                        stroke_ink += len * 0.5 * (w0 + w1);
                    }
                } else {
                    let mut len = 0.0f32;
                    for win in st.centerline_em.windows(2) {
                        len += libm::hypotf(win[1][0] - win[0][0], win[1][1] - win[0][1]);
                    }
                    stroke_ink = len * st.width_profile.mean_width_em;
                }
                glyph_ink_area_em2 += stroke_ink.max(0.0);
                let k_count = ks.len().max(1) as f32;
                for k in ks {
                    if let Some(ang) = k.nib_angle_deg {
                        mat_nib_angle.push((ang, w / k_count));
                    }
                    if let Some(ar) = k.nib_ar {
                        mat_nib_ar.push((ar, w / k_count));
                    }
                }
                by_slot.entry(st.component_slot).or_default().push(st);
                let acc = kind_map.entry(st.kind.clone()).or_insert_with(|| KindAcc {
                    width: Vec::new(),
                    length: Vec::new(),
                    nib_angle: Vec::new(),
                    nib_ar: Vec::new(),
                    chord: Vec::new(),
                    arc: Vec::new(),
                    thick_thin: Vec::new(),
                    entry_w: Vec::new(),
                    exit_w: Vec::new(),
                    entry: BTreeMap::new(),
                    exit: BTreeMap::new(),
                    corner: BTreeMap::new(),
                    edge: BTreeMap::new(),
                });
                let kind_max_em = match st.kind.as_str() {
                    "heng" => 38.0f32,
                    "ti" => 36.0,
                    "shu" => 44.0,
                    "dian" => 48.0,
                    _ => 46.0,
                };
                acc.width
                    .push((st.width_profile.mean_width_em.clamp(8.0, kind_max_em), w));
                let mut len = 0.0f32;
                for win in st.centerline_em.windows(2) {
                    len += libm::hypotf(win[1][0] - win[0][0], win[1][1] - win[0][1]);
                }
                acc.length.push((len, w));
                if st.centerline_em.len() >= 2 {
                    let p0 = st.centerline_em[0];
                    let pn = st.centerline_em[st.centerline_em.len() - 1];
                    let dx = pn[0] - p0[0];
                    let dy = pn[1] - p0[1];
                    let raw_chord = libm::hypotf(dx, dy);
                    if raw_chord >= 1e-3 {
                        acc.chord.push((libm::atan2f(dy, dx).to_degrees(), w));
                    }
                    let chord = raw_chord.max(1.0);
                    acc.arc.push(((len / chord).clamp(1.0, 2.5), w));
                    let ws: Vec<f32> = if !st.widths_em.is_empty() {
                        st.widths_em.clone()
                    } else {
                        vec![st.width_profile.mean_width_em.max(1.0)]
                    };
                    let mean_w = (ws.iter().sum::<f32>() / ws.len() as f32).max(1.0);
                    acc.entry_w.push(((ws[0] / mean_w).clamp(0.3, 2.5), w));
                    acc.exit_w
                        .push(((ws[ws.len() - 1] / mean_w).clamp(0.3, 2.5), w));
                    let mut sorted = ws.clone();
                    sorted.sort_by(|a, b| a.total_cmp(b));
                    let p10 = sorted[((sorted.len() as f32 * 0.1) as usize).min(sorted.len() - 1)]
                        .max(1.0);
                    let p90 = sorted[((sorted.len() as f32 * 0.9) as usize).min(sorted.len() - 1)]
                        .max(1.0);
                    acc.thick_thin.push(((p10 / p90).clamp(0.1, 1.5), w));
                }
                for k in &st.centerline.knots {
                    if let Some(ang) = k.nib_angle_deg {
                        acc.nib_angle.push((ang, w));
                    }
                    if let Some(ar) = k.nib_ar {
                        acc.nib_ar.push((ar, w));
                    }
                }
                *acc.entry.entry(st.tips.entry.style.clone()).or_insert(0.0) += w;
                *acc.exit.entry(st.tips.exit.style.clone()).or_insert(0.0) += w;
                *acc.corner.entry(st.corner_style.clone()).or_insert(0.0) += w;
                *acc.edge.entry(st.edge_mode.clone()).or_insert(0.0) += w;
            }

            ink_samples.push(((glyph_ink_area_em2 / 1_000_000.0).clamp(0.0, 1.0), w));

            for (slot, sts) in by_slot {
                let mut sx0 = 1000.0f32;
                let mut sy0 = 1000.0f32;
                let mut sx1 = 0.0f32;
                let mut sy1 = 0.0f32;
                for st in &sts {
                    for p in &st.centerline_em {
                        sx0 = sx0.min(p[0]);
                        sy0 = sy0.min(p[1]);
                        sx1 = sx1.max(p[0]);
                        sy1 = sy1.max(p[1]);
                    }
                }
                let sw = (sx1 - sx0).max(1.0);
                let sh = (sy1 - sy0).max(1.0);
                let scx = 0.5 * (sx0 + sx1);
                let scy = 0.5 * (sy0 + sy1);
                let sacc = slot_map.entry(slot).or_insert_with(|| SlotAcc {
                    stroke_cnt: Vec::new(),
                    w_ratio: Vec::new(),
                    h_ratio: Vec::new(),
                    cx: Vec::new(),
                    cy: Vec::new(),
                });
                sacc.stroke_cnt.push((sts.len() as f32, w));
                sacc.w_ratio.push(((sw / bw).clamp(0.05, 1.5), w));
                sacc.h_ratio.push(((sh / bh).clamp(0.05, 1.5), w));
                sacc.cx.push((scx, w));
                sacc.cy.push((scy, w));

                let sig: Vec<String> = sts.iter().map(|s| s.kind.clone()).collect();
                let rad_key = format!("slot{}_{}", slot, sig.join("-"));
                let bucket = rad_buckets.entry(rad_key).or_insert_with(|| RadicalBucket {
                    slot,
                    stroke_kinds: sig.clone(),
                    best_iou: -1.0,
                    best_centerlines: Vec::new(),
                    best_widths: Vec::new(),
                    weights: Vec::new(),
                    iou_sum: 0.0,
                });
                bucket.weights.push(w);
                bucket.iou_sum += g.quality.metrics.soft_iou;
                if g.quality.metrics.soft_iou > bucket.best_iou {
                    bucket.best_iou = g.quality.metrics.soft_iou;
                    bucket.best_centerlines = sts.iter().map(|s| s.centerline_em.clone()).collect();
                    bucket.best_widths =
                        sts.iter().map(|s| s.width_profile.mean_width_em).collect();
                }
            }
        }
    }

    let sum_w: f64 = glyph_weights.iter().map(|&w| f64::from(w)).sum();
    let sum_w2: f64 = glyph_weights
        .iter()
        .map(|&w| f64::from(w) * f64::from(w))
        .sum();
    let n_eff = if sum_w2 > 1e-12 {
        ((sum_w * sum_w) / sum_w2) as f32
    } else {
        0.0
    };

    let stroke_kind_distributions = kind_map
        .into_iter()
        .map(|(k, acc)| {
            let dist = StrokeKindDistribution {
                kind: k.clone(),
                width_em: compute_robust_stat(&acc.width),
                length_em: compute_robust_stat(&acc.length),
                nib_angle_deg: compute_robust_stat(&acc.nib_angle),
                nib_ar: compute_robust_stat(&acc.nib_ar),
                dominant_entry_style: dominant_weighted_label(&acc.entry, "cangfeng"),
                dominant_exit_style: dominant_weighted_label(&acc.exit, "huifeng"),
                dominant_corner_style: dominant_weighted_label(&acc.corner, "yuanzhuan"),
                dominant_edge_mode: dominant_weighted_label(&acc.edge, "zhongfeng"),
                chord_angle_deg: compute_robust_stat(&acc.chord),
                arc_chord_ratio: compute_robust_stat(&acc.arc),
                thick_thin_ratio: compute_robust_stat(&acc.thick_thin),
                entry_width_ratio: compute_robust_stat(&acc.entry_w),
                exit_width_ratio: compute_robust_stat(&acc.exit_w),
            };
            (k, dist)
        })
        .collect();

    let slot_distributions = slot_map
        .into_iter()
        .map(|(slot, acc)| {
            (
                slot,
                SlotDistribution {
                    slot,
                    stroke_count: compute_robust_stat(&acc.stroke_cnt),
                    width_ratio: compute_robust_stat(&acc.w_ratio),
                    height_ratio: compute_robust_stat(&acc.h_ratio),
                    center_x_em: compute_robust_stat(&acc.cx),
                    center_y_em: compute_robust_stat(&acc.cy),
                },
            )
        })
        .collect();

    let radical_prototypes: Vec<RadicalPrototypeV2> = rad_buckets
        .into_iter()
        .map(|(key, b)| {
            let sw: f64 = b.weights.iter().map(|&w| f64::from(w)).sum();
            let sw2: f64 = b.weights.iter().map(|&w| f64::from(w) * f64::from(w)).sum();
            let r_neff = if sw2 > 1e-12 {
                ((sw * sw) / sw2) as f32
            } else {
                0.0
            };
            RadicalPrototypeV2 {
                radical_key: key,
                component_slot: b.slot,
                sample_count: b.weights.len(),
                n_eff: r_neff,
                mean_iou: b.iou_sum / b.weights.len().max(1) as f32,
                stroke_kinds: b.stroke_kinds,
                canonical_centerlines_em: b.best_centerlines,
                canonical_widths_em: b.best_widths,
            }
        })
        .collect();

    let material = MaterialIr {
        fitted_material: FittedMaterialParams {
            paper_kind: dominant_weighted_label(&paper_votes, "xuan_half"),
            brush_name: dominant_weighted_label(&brush_votes, "maobi-jianhao"),
            size_scale: compute_robust_stat(&mat_size).median.max(0.5),
            water_load: compute_robust_stat(&mat_water).median.clamp(0.15, 0.90),
            tip_ink: compute_robust_stat(&mat_tip).median.clamp(0.25, 1.0),
            belly_ink: compute_robust_stat(&mat_belly).median.clamp(0.20, 0.95),
            dry_edge_crispness: compute_robust_stat(&mat_crisp).median.clamp(0.0, 1.0),
            ink_floor_luma: 0.0,
            ..FittedMaterialParams::default()
        },
        fitted_nib_angle_deg: if mat_nib_angle.is_empty() {
            None
        } else {
            Some(compute_robust_stat(&mat_nib_angle).median)
        },
        fitted_nib_ar: if mat_nib_ar.is_empty() {
            None
        } else {
            Some(compute_robust_stat(&mat_nib_ar).median)
        },
        side_brush_ratio: {
            let total_w: f32 = mat_nib_ar.iter().map(|(_, w)| *w).sum();
            if total_w > 1e-6 {
                let side_w: f32 = mat_nib_ar
                    .iter()
                    .filter(|(ar, _)| *ar < 0.75)
                    .map(|(_, w)| *w)
                    .sum();
                (side_w / total_w).clamp(0.0, 1.0)
            } else {
                0.0
            }
        },
        confidence: (n_eff / (n_eff + 3.0)).clamp(0.0, 1.0),
        carrier_obs: None,
        bristle_physics: None,
    };

    if glyph_weights.len() < 3 {
        warnings.push(format!(
            "low sample count ({} usable glyphs); style statistics may have low confidence",
            glyph_weights.len()
        ));
    }
    if radical_prototypes.is_empty() {
        warnings.push("no radical_prototypes extracted from input plates".to_string());
    }
    let bbox_area_stat = compute_robust_stat(&fill_samples);
    let ink_fill_stat = compute_robust_stat(&ink_samples);
    StylePackIr {
        schema_version: STYLE_PACK_SCHEMA_VERSION.to_string(),
        style_id: style_id.to_string(),
        script: normalize_script_name(&script.unwrap_or_else(|| "kaishu".to_string())),
        master,
        source_plate_ids,
        total_glyphs,
        accepted_glyphs,
        n_eff,
        zhonggong_ratio: compute_robust_stat(&zg_samples),
        aspect_ratio: compute_robust_stat(&ar_samples),
        ink_fill_ratio: ink_fill_stat,
        bbox_area_ratio: bbox_area_stat,
        optical_centroid_x: RobustStat::default(),
        optical_centroid_y: RobustStat::default(),
        shrinkage_weights: BTreeMap::new(),
        connection_style: "independent".to_string(),
        low_sample: false,
        sample_size_tier: String::new(),
        effective_sample_size: n_eff,
        quality_mean_confidence: 0.0,
        material,
        stroke_kind_distributions,
        slot_distributions,
        radical_prototypes,
        stroke_role_distributions: BTreeMap::new(),
        organ_prototypes: Vec::new(),
        arch_bowing_coeff: None,
        posture_cage: None,
        warnings,
        created_at: None,
        input_files: Vec::new(),
    }
}

/// `style-fit` 未见新字风格迁移求解请求（兼容 yanshi 原生格式与 mogu `style-fit-request/1.0`）。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StyleFitRequest {
    #[serde(default)]
    pub schema_version: Option<String>,
    /// Canonical field name.
    #[serde(default)]
    pub text: String,
    /// Legacy/compat alias accepted as an independent field to avoid serde duplicate-alias errors
    /// when a producer sends both `text` and `char`.
    #[serde(default)]
    pub char: Option<String>,
    #[serde(default = "default_style_script")]
    pub script: String,
    #[serde(default)]
    pub master: Option<String>,
    /// Legacy/compat alias accepted alongside `master` without duplicate-field rejection.
    #[serde(default)]
    pub master_id: Option<String>,
    #[serde(default)]
    pub variant: Option<String>,
    #[serde(default)]
    pub style_pack: Option<StylePackIr>,
    #[serde(default)]
    pub weights: Option<serde_json::Value>,
    #[serde(default)]
    pub skeleton_prior: Option<serde_json::Value>,
    #[serde(default)]
    pub token_priors: Option<serde_json::Value>,
    #[serde(default)]
    pub material_bounds: Option<serde_json::Value>,
    /// mogu Stage 2B/3 morphology prior (metrics/weights/tolerances/layout/material hints).
    #[serde(default)]
    pub morphology_prior: Option<serde_json::Value>,
    #[serde(default)]
    pub retrieval: Option<serde_json::Value>,
    #[serde(default = "default_num_candidates")]
    pub num_candidates: usize,
    #[serde(default = "default_style_work_size")]
    pub work_size_px: u32,
    #[serde(default = "default_style_seed")]
    pub seed: u64,
    /// 风格迁移强度：0.0 = 稳健保守（贴近大类骨架），1.0 = 标准，1.5 = 强风格迁移。
    #[serde(default = "default_style_strength")]
    pub style_strength: f32,
    /// mogu provenance/audit metadata carried in style-fit-request/1.0 (recorded, not used by solver).
    #[serde(default)]
    pub allow_imitation: Option<bool>,
    #[serde(default)]
    pub provenance_versions: Option<serde_json::Value>,
    #[serde(default)]
    pub request_sha256: Option<String>,
}

impl StyleFitRequest {
    pub fn resolved_text(&self) -> &str {
        if !self.text.is_empty() {
            &self.text
        } else {
            self.char.as_deref().unwrap_or("")
        }
    }

    pub fn resolved_master(&self) -> Option<String> {
        self.master
            .clone()
            .or_else(|| self.master_id.clone())
            .filter(|s| !s.is_empty())
    }
}

impl Default for StyleFitRequest {
    fn default() -> Self {
        Self {
            schema_version: None,
            text: String::new(),
            char: None,
            script: default_style_script(),
            master: None,
            master_id: None,
            variant: None,
            style_pack: None,
            weights: None,
            skeleton_prior: None,
            token_priors: None,
            material_bounds: None,
            morphology_prior: None,
            retrieval: None,
            num_candidates: default_num_candidates(),
            work_size_px: default_style_work_size(),
            seed: default_style_seed(),
            style_strength: default_style_strength(),
            allow_imitation: None,
            provenance_versions: None,
            request_sha256: None,
        }
    }
}

fn default_style_script() -> String {
    "kaishu".to_string()
}
fn default_num_candidates() -> usize {
    3
}
fn default_style_work_size() -> u32 {
    128
}
fn default_style_seed() -> u64 {
    2026
}
fn default_style_strength() -> f32 {
    1.0
}

/// `style-fit` 求解输出：标准 `PlateIr`（`kind: "style_fit"`, `quality.accepted: None`）与确定性预览墨图。
#[derive(Clone, Debug)]
pub struct StyleFitOutput {
    pub plate_ir: PlateIr,
    /// `(glyph_id, work_size_px, preview_ink)`
    pub preview_inks: Vec<(String, u32, Vec<f32>)>,
}

#[derive(Clone, Copy, Debug)]
struct StyleCandidateParams {
    scale_x: f32,
    scale_y: f32,
    width_mul: f32,
    nib_angle_deg: f32,
    nib_ar: f32,
    arch_px: f32,
    /// 整字斜势（度，正值右肩上扬），用于拉开候选姿态差异。
    slant_deg: f32,
    /// 主次笔宽窄反差（0..0.35），主笔加粗、次笔收细。
    contrast: f32,
}

#[derive(Clone, Copy, Debug)]
struct StyleEnergyWeights {
    struct_e: f32,
    layout: f32,
    stroke: f32,
    radical: f32,
    smooth: f32,
    morphology: f32,
    interlock: f32,
    whitespace: f32,
    /// Share of style-fit budget assigned to material priors. Not an energy term; it
    /// scales how strongly material_bounds may pull the base material toward observed values.
    material: f32,
}

impl Default for StyleEnergyWeights {
    fn default() -> Self {
        Self {
            struct_e: 0.30,
            layout: 0.25,
            stroke: 0.25,
            radical: 0.10,
            smooth: 0.10,
            morphology: 0.0,
            interlock: 0.0,
            whitespace: 0.0,
            material: 0.10,
        }
    }
}

fn parse_style_weights(
    raw: Option<&serde_json::Value>,
    radical_available: bool,
    morphology_available: bool,
) -> StyleEnergyWeights {
    let mut w = StyleEnergyWeights::default();
    let mut any_explicit = false;
    if let Some(obj) = raw.and_then(|v| v.as_object()) {
        let read = |keys: &[&str]| -> Option<f32> {
            keys.iter()
                .find_map(|k| obj.get(*k).and_then(|v| v.as_f64()).map(|x| x as f32))
        };
        if let Some(v) = read(&["struct_e", "struct", "structure"]) {
            w.struct_e = v.max(0.0);
            any_explicit = true;
        }
        if let Some(v) = read(&["layout", "layout_e"]) {
            w.layout = v.max(0.0);
            any_explicit = true;
        }
        if let Some(v) = read(&["stroke", "stroke_e"]) {
            w.stroke = v.max(0.0);
            any_explicit = true;
        }
        if let Some(v) = read(&["radical", "radical_e"]) {
            w.radical = v.max(0.0);
            any_explicit = true;
        }
        if let Some(v) = read(&["smooth", "smooth_e"]) {
            w.smooth = v.max(0.0);
            any_explicit = true;
        }
        if let Some(v) = read(&["morphology", "morphology_e"]) {
            w.morphology = v.max(0.0);
            any_explicit = true;
        }
        if let Some(v) = read(&["interlock", "interlock_e"]) {
            w.interlock = v.max(0.0);
            any_explicit = true;
        }
        if let Some(v) = read(&["whitespace", "whitespace_e"]) {
            w.whitespace = v.max(0.0);
            any_explicit = true;
        }
        if let Some(v) = read(&["material", "material_e"]) {
            w.material = v.max(0.0);
            any_explicit = true;
        }
    }
    if !any_explicit && radical_available {
        // Retrieval signal without explicit weights: favour radical fidelity.
        w.radical = 0.24;
        w.smooth = 0.08;
    }
    if !morphology_available {
        w.morphology = 0.0;
    } else if w.morphology <= 1e-6 {
        w.morphology = 0.12;
    }
    let sum = w.struct_e + w.layout + w.stroke + w.radical + w.smooth + w.morphology;
    if sum > 1e-6 {
        w.struct_e /= sum;
        w.layout /= sum;
        w.stroke /= sum;
        w.radical /= sum;
        w.smooth /= sum;
        w.morphology /= sum;
        w
    } else {
        StyleEnergyWeights::default()
    }
}

fn parse_planned_stroke_kind(raw: &str, normalized_pts: &[[f32; 2]]) -> StrokeKind {
    match raw.trim().to_ascii_lowercase().as_str() {
        "heng" | "horizontal" => StrokeKind::Heng,
        "shu" | "vertical" => StrokeKind::Shu,
        "pie" | "left_falling" => StrokeKind::Pie,
        "na" | "right_falling" => StrokeKind::Na,
        "dian" | "dot" => StrokeKind::Dian,
        "ti" | "rising" => StrokeKind::Ti,
        "zhe" | "turn" => StrokeKind::Zhe,
        "gou" | "hook" => StrokeKind::Gou,
        "wan" | "curve" => StrokeKind::Wan,
        _ => crate::hanzi_skeleton::classify_stroke(normalized_pts),
    }
}

fn json_slot_id(v: Option<&serde_json::Value>) -> u8 {
    match v {
        Some(serde_json::Value::Number(n)) => n.as_u64().unwrap_or(255).min(255) as u8,
        Some(serde_json::Value::String(raw)) => {
            let t = raw.trim().to_ascii_lowercase();
            if let Ok(n) = t.parse::<u64>() {
                return n.min(255) as u8;
            }
            match t.as_str() {
                "left" | "top" | "outer" | "single" | "left_top" => 0,
                "right" | "bottom" | "inner" | "right_bottom" => 1,
                "third" | "middle" | "center" => 2,
                _ => 255,
            }
        }
        _ => 255,
    }
}

fn parse_em_pair(p: &serde_json::Value) -> Option<[f32; 2]> {
    if let Some(pair) = p.as_array() {
        if pair.len() >= 2 {
            let x = pair[0].as_f64()?;
            let y = pair[1].as_f64()?;
            if x.is_finite() && y.is_finite() {
                return Some([x as f32, y as f32]);
            }
        }
        return None;
    }
    if let Some(obj) = p.as_object() {
        let x = obj.get("x_em").or_else(|| obj.get("x"))?.as_f64()?;
        let y = obj.get("y_em").or_else(|| obj.get("y"))?.as_f64()?;
        if x.is_finite() && y.is_finite() {
            return Some([x as f32, y as f32]);
        }
    }
    None
}

fn parse_em_scalar_arr(v: &serde_json::Value) -> Vec<f32> {
    if let Some(arr) = v.as_array() {
        return arr
            .iter()
            .filter_map(|x| {
                x.as_f64()
                    .or_else(|| x.get("median").and_then(|m| m.as_f64()))
                    .map(|f| f as f32)
            })
            .collect();
    }
    if let Some(med) = v.get("median").and_then(|m| m.as_f64()) {
        return vec![med as f32];
    }
    Vec::new()
}

fn build_planned_strokes_from_items(
    items: &[serde_json::Value],
    work_size: f32,
    default_slot: u8,
) -> Vec<PlannedStroke> {
    let margin = work_size * 0.08;
    let span = work_size * 0.84;
    let to_px = |x: f32, y: f32| -> (f32, f32) {
        (
            (margin + (x / 1000.0) * span).clamp(0.0, work_size - 1.0),
            (margin + (y / 1000.0) * span).clamp(0.0, work_size - 1.0),
        )
    };
    let mut out = Vec::new();
    for (si, item) in items.iter().enumerate() {
        let raw_arr = item
            .get("points_em")
            .or_else(|| item.get("control_points_em"))
            .or_else(|| item.get("centerline_em"))
            .or_else(|| item.get("centerline_mean_em"))
            .or_else(|| item.get("centerline"))
            .and_then(|v| v.as_array());
        let Some(raw_arr) = raw_arr else { continue };
        let pts_em: Vec<[f32; 2]> = raw_arr.iter().filter_map(parse_em_pair).collect();
        if pts_em.len() < 2 {
            continue;
        }
        let width_em = item
            .get("width_mean_em")
            .and_then(|v| {
                v.as_f64().or_else(|| {
                    v.get("median").and_then(|m| m.as_f64()).or_else(|| {
                        v.get("width_em")
                            .and_then(|m| m.get("median"))
                            .and_then(|m| m.as_f64())
                    })
                })
            })
            .unwrap_or(24.0) as f32;
        let scale_w = |w_em: f32| (w_em.max(0.5) / 1000.0 * span).clamp(0.75, work_size * 0.25);
        let width_px = (width_em.max(1.0) / 1000.0 * span).clamp(1.5, work_size * 0.25);
        let n_pts = pts_em.len();
        // Rich width profile: per-sample widths array takes precedence over scalar mean.
        let w_arr: Vec<f32> = item
            .get("widths_em")
            .or_else(|| item.get("width_profile"))
            .map(parse_em_scalar_arr)
            .unwrap_or_default();
        let left_arr: Vec<f32> = item
            .get("width_left_em")
            .map(parse_em_scalar_arr)
            .unwrap_or_default();
        let right_arr: Vec<f32> = item
            .get("width_right_em")
            .map(parse_em_scalar_arr)
            .unwrap_or_default();
        let sample = |arr: &[f32], i: usize| -> Option<f32> {
            if arr.is_empty() {
                None
            } else if arr.len() == n_pts {
                Some(arr[i])
            } else if arr.len() == 1 {
                Some(arr[0])
            } else {
                let pos = i as f32 / (n_pts - 1).max(1) as f32 * (arr.len() - 1) as f32;
                let i0 = pos.floor() as usize;
                let i1 = (i0 + 1).min(arr.len() - 1);
                let frac = pos - i0 as f32;
                Some(arr[i0] * (1.0 - frac) + arr[i1] * frac)
            }
        };
        let normalized: Vec<[f32; 2]> = pts_em
            .iter()
            .map(|p| [p[0] / 1000.0, p[1] / 1000.0])
            .collect();
        let kind_str = item.get("kind").and_then(|v| v.as_str()).unwrap_or("");
        let kind = if kind_str.is_empty() {
            crate::hanzi_skeleton::classify_stroke(&normalized)
        } else {
            parse_planned_stroke_kind(kind_str, &normalized)
        };
        let slot = item
            .get("slot")
            .or_else(|| item.get("component_slot"))
            .map(|v| json_slot_id(Some(v)))
            .unwrap_or(default_slot);
        let entry_style = item
            .get("entry_style")
            .and_then(|v| v.as_str())
            .unwrap_or("round")
            .to_string();
        let exit_style = item
            .get("exit_style")
            .and_then(|v| v.as_str())
            .unwrap_or("round")
            .to_string();
        let corner_style = item
            .get("corner_style")
            .and_then(|v| v.as_str())
            .unwrap_or("round")
            .to_string();
        let edge_mode = item
            .get("edge_mode")
            .and_then(|v| v.as_str())
            .unwrap_or("smooth")
            .to_string();
        let points: Vec<PlannedStrokePoint> = pts_em
            .iter()
            .enumerate()
            .map(|(pi, p)| {
                let (x, y) = to_px(p[0], p[1]);
                let left_px = sample(&left_arr, pi)
                    .map(scale_w)
                    .or_else(|| sample(&w_arr, pi).map(|w| scale_w(w * 0.5)))
                    .unwrap_or(width_px * 0.5);
                let right_px = sample(&right_arr, pi)
                    .map(scale_w)
                    .or_else(|| sample(&w_arr, pi).map(|w| scale_w(w * 0.5)))
                    .unwrap_or(width_px * 0.5);
                PlannedStrokePoint {
                    x,
                    y,
                    z: 0.25,
                    pressure: 0.72,
                    tilt_x: 0.0,
                    tilt_y: 0.0,
                    roll_deg: 0.0,
                    speed_px_s: 120.0,
                    dwell_ms: if pi == 0 || pi + 1 == pts_em.len() {
                        12.0
                    } else {
                        0.0
                    },
                    time_ms: pi as f32 * 20.0,
                    width_scale: None,
                    width_left: Some(left_px.clamp(0.5, work_size * 0.2)),
                    width_right: Some(right_px.clamp(0.5, work_size * 0.2)),
                    nib_angle_deg: None,
                    nib_ar: None,
                    tilt_angle_deg: None,
                }
            })
            .collect();
        let duration_ms = (points.len() as f32 * 20.0).max(40.0);
        out.push(PlannedStroke {
            stroke_index: item
                .get("index")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize)
                .unwrap_or(si + 1),
            kind,
            is_primary: true,
            component_slot: slot,
            entry_style,
            exit_style,
            edge_mode,
            corner_style,
            brush_size_px: width_px,
            qiansi_from_prev: false,
            duration_ms,
            recommended_pressure_curve: "default".to_string(),
            recommended_speed_curve: "default".to_string(),
            points,
            airborne_to_next: Vec::new(),
            qiansi_bridge_from_prev: Vec::new(),
            connection_style: ConnectionStyle::Independent,
            key_actions: Vec::new(),
        });
    }
    out
}

/// Convert mogu L1 skeleton_prior into `PlannedStroke`s, honoring rich centerline,
/// width-profile, entry/exit and component-slot metadata (with legacy fallbacks).
fn strokes_from_skeleton_prior(prior: &serde_json::Value, work_size: f32) -> Vec<PlannedStroke> {
    let Some(items) = prior.get("strokes").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    build_planned_strokes_from_items(items, work_size, 255)
}

/// Geometry fallback when no skeleton_prior strokes exist: use the highest-scoring
/// retrieval prototype's canonical strokes carried in `retrieval.prototypes[].geometry`.
fn strokes_from_retrieval_geometry(
    retrieval: &serde_json::Value,
    work_size: f32,
) -> Vec<PlannedStroke> {
    let Some(protos) = retrieval.get("prototypes").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    for proto in protos {
        let Some(items) = proto
            .get("geometry")
            .and_then(|g| g.get("strokes"))
            .and_then(|v| v.as_array())
        else {
            continue;
        };
        let slot = json_slot_id(proto.get("matched_slot"));
        let default_slot = if slot == 255 {
            json_slot_id(proto.get("slot"))
        } else {
            slot
        };
        let strokes = build_planned_strokes_from_items(items, work_size, default_slot);
        if !strokes.is_empty() {
            return strokes;
        }
    }
    Vec::new()
}

fn _json_stat_median(v: Option<&serde_json::Value>, key: &str) -> Option<f32> {
    let s = v?.get(key)?;
    let n = s
        .get("n")
        .or_else(|| s.get("sample_count"))
        .and_then(|x| x.as_f64())
        .unwrap_or(1.0);
    if n <= 0.0 {
        return None;
    }
    s.get("median")
        .or_else(|| s.get("value"))
        .and_then(|x| x.as_f64())
        .filter(|x| x.is_finite())
        .map(|x| x as f32)
}

fn _json_stat_q90(v: Option<&serde_json::Value>, key: &str) -> Option<f32> {
    let s = v?.get(key)?;
    let n = s
        .get("n")
        .or_else(|| s.get("sample_count"))
        .and_then(|x| x.as_f64())
        .unwrap_or(1.0);
    if n <= 0.0 {
        return None;
    }
    s.get("q90")
        .and_then(|x| x.as_f64())
        .filter(|x| x.is_finite())
        .map(|x| x as f32)
}

/// Compact view of the physics-prior dimensions that directly drive stroke kinematics,
/// tip micro-shape, reservoir depletion and continuous bristle material parameters.
#[derive(Clone, Copy, Default, Debug)]
struct PhysicsPriorLite {
    pressure: Option<f32>,
    speed_em_s: Option<f32>,
    dwell_med: Option<f32>,
    dwell_end: Option<f32>,
    roll_deg: Option<f32>,
    z: Option<f32>,
    width_asymmetry: Option<f32>,
    apex_sharpness: Option<f32>,
    bevel_flatness: Option<f32>,
    cut_angle_deg: Option<f32>,
    left_shoulder_bulge: Option<f32>,
    right_shoulder_bulge: Option<f32>,
    #[allow(dead_code)]
    ink_gradient: Option<f32>,
    stiffness: Option<f32>,
    rebound_speed: Option<f32>,
    split_threshold: Option<f32>,
    water_capacity_mul: Option<f32>,
    tip_sharpness: Option<f32>,
    depletion_scale: Option<f32>,
}

fn parse_physics_prior(req: &StyleFitRequest) -> PhysicsPriorLite {
    let Some(pp) = req
        .retrieval
        .as_ref()
        .and_then(|r| r.get("physics_prior"))
        .filter(|v| v.is_object())
    else {
        return PhysicsPriorLite::default();
    };
    let kin = pp.get("kinematics");
    let tip = pp.get("tip_micro");
    let res = pp.get("reservoir");
    let br = pp.get("bristle_physics");
    let start = _json_stat_median(res, "tip_ink_start");
    let end = _json_stat_median(res, "tip_ink_end");
    let ink_gradient = match (start, end) {
        (Some(a), Some(b)) => Some(((a - b).clamp(-1.0, 1.0) * 0.60).clamp(-0.6, 0.6)),
        _ => None,
    };
    PhysicsPriorLite {
        pressure: _json_stat_median(kin, "pressure"),
        speed_em_s: _json_stat_median(kin, "speed_em_s"),
        dwell_med: _json_stat_median(kin, "dwell_ms"),
        dwell_end: _json_stat_q90(kin, "dwell_ms"),
        roll_deg: _json_stat_median(kin, "roll_deg"),
        z: _json_stat_median(kin, "z"),
        width_asymmetry: _json_stat_median(kin, "width_asymmetry"),
        apex_sharpness: _json_stat_median(tip, "apex_sharpness"),
        bevel_flatness: _json_stat_median(tip, "bevel_flatness"),
        cut_angle_deg: _json_stat_median(tip, "cut_angle_deg"),
        left_shoulder_bulge: _json_stat_median(tip, "left_shoulder_bulge"),
        right_shoulder_bulge: _json_stat_median(tip, "right_shoulder_bulge"),
        ink_gradient,
        stiffness: _json_stat_median(br, "stiffness"),
        rebound_speed: _json_stat_median(br, "rebound_speed"),
        split_threshold: _json_stat_median(br, "split_threshold"),
        water_capacity_mul: _json_stat_median(br, "water_capacity_mul"),
        tip_sharpness: _json_stat_median(br, "tip_sharpness"),
        depletion_scale: _json_stat_median(br, "depletion_scale"),
    }
}

fn legendre_basis_at(u: f32) -> [f32; 5] {
    let p0 = 1.0f32;
    let p1 = u;
    let p2 = 0.5 * (3.0 * u * u - 1.0);
    let p3 = 0.5 * (5.0 * u * u * u - 3.0 * u);
    let p4 = 0.125 * (35.0 * u * u * u * u - 30.0 * u * u + 3.0);
    [p0, p1, p2, p3, p4]
}

fn stroke_log_width_legendre(st: &PlannedStroke) -> Option<[f32; 5]> {
    let n = st.points.len();
    if n < 3 {
        return None;
    }
    let mut logs: Vec<f32> = Vec::with_capacity(n);
    for pt in &st.points {
        let w = match (pt.width_left, pt.width_right) {
            (Some(l), Some(r)) => l + r,
            (Some(l), None) => l * 2.0,
            (None, Some(r)) => r * 2.0,
            (None, None) => st.brush_size_px,
        };
        logs.push((w.max(0.15)).ln());
    }
    let mean = logs.iter().sum::<f32>() / n as f32;
    let mut coeff = [0.0f32; 5];
    for (i, logw) in logs.iter().enumerate() {
        let t = i as f32 / (n - 1) as f32;
        let u = 2.0 * t - 1.0;
        let basis = legendre_basis_at(u);
        let f = *logw - mean;
        for k in 0..5 {
            coeff[k] += f * basis[k];
        }
    }
    for k in 0..5 {
        coeff[k] = coeff[k] / n as f32 * (2 * k + 1) as f32;
    }
    Some(coeff)
}

/// Apply advanced 44-d Stage2B width-profile Legendre tokens (by_stroke_kind[*].log_width_legendre)
/// to per-stroke width profiles. Coeff 1..4 shape end/mid distribution while coeff 0 (scale) is
/// left to the explicit width_em tokens to avoid double amplification.
fn apply_advanced_width_profile(
    strokes: &mut [PlannedStroke],
    token_priors: Option<&serde_json::Value>,
    strength: f32,
) {
    let Some(by_kind) = token_priors
        .and_then(|tp| tp.get("advanced"))
        .and_then(|a| a.get("by_stroke_kind"))
        .and_then(|v| v.as_object())
    else {
        return;
    };
    let gain = 0.18 * strength.clamp(0.0, 1.5);
    if gain <= 1e-4 {
        return;
    }
    for st in strokes.iter_mut() {
        let kind_str = stroke_kind_str(st.kind);
        let Some(arr) = by_kind
            .get(kind_str)
            .and_then(|v| v.get("log_width_legendre"))
            .and_then(|v| v.as_array())
        else {
            continue;
        };
        if arr.len() < 5 {
            continue;
        }
        let Some(cur) = stroke_log_width_legendre(st) else {
            continue;
        };
        let mut delta = [0.0f32; 5];
        let mut obs = 0usize;
        for k in 1..5 {
            let stat = &arr[k];
            let n = stat
                .get("n")
                .or_else(|| stat.get("sample_count"))
                .and_then(|x| x.as_f64())
                .unwrap_or(0.0);
            let Some(tgt) = stat.get("median").and_then(|x| x.as_f64()) else {
                continue;
            };
            if n <= 0.0 || !tgt.is_finite() {
                continue;
            }
            let conf = (n / (n + 50.0)).clamp(0.0, 1.0) as f32;
            delta[k] = (tgt as f32 - cur[k]) * conf;
            obs += 1;
        }
        if obs == 0 {
            continue;
        }
        let n = st.points.len();
        // L1..L4 encode the along-stroke *shape*; normalize their multiplicative effect to
        // mean ~= 1 so shape transfer never inflates/deflates overall stroke weight.
        let mut raw_factors: Vec<f32> = Vec::with_capacity(n);
        let mut mean_factor = 0.0f32;
        for i in 0..n {
            let t = if n > 1 {
                i as f32 / (n - 1) as f32
            } else {
                0.5
            };
            let basis = legendre_basis_at(2.0 * t - 1.0);
            let mut adj = 0.0f32;
            for k in 1..5 {
                adj += delta[k] * basis[k];
            }
            let factor = libm::expf((gain * adj).clamp(-0.35, 0.35)).clamp(0.75, 1.32);
            mean_factor += factor;
            raw_factors.push(factor);
        }
        let norm = (mean_factor / n.max(1) as f32).max(0.2);
        let mean_before: f32 = st
            .points
            .iter()
            .map(|p| p.width_left.unwrap_or(0.0) + p.width_right.unwrap_or(0.0))
            .sum::<f32>()
            / n.max(1) as f32;
        for (i, pt) in st.points.iter_mut().enumerate() {
            let factor = (raw_factors[i] / norm).clamp(0.35, 2.50);
            if let Some(w) = pt.width_left {
                pt.width_left = Some((w * factor).clamp(0.4, 64.0));
            }
            if let Some(w) = pt.width_right {
                pt.width_right = Some((w * factor).clamp(0.4, 64.0));
            }
        }
        // Restore the original mean half-width after clamping; shape transfer should only
        // redistribute width along the stroke, never change its overall weight.
        let mean_after: f32 = st
            .points
            .iter()
            .map(|p| p.width_left.unwrap_or(0.0) + p.width_right.unwrap_or(0.0))
            .sum::<f32>()
            / n.max(1) as f32;
        if mean_after > 1e-4 && mean_before > 1e-4 {
            let fix = (mean_before / mean_after).clamp(0.5, 2.0);
            for pt in st.points.iter_mut() {
                if let Some(w) = pt.width_left {
                    pt.width_left = Some((w * fix).clamp(0.4, 64.0));
                }
                if let Some(w) = pt.width_right {
                    pt.width_right = Some((w * fix).clamp(0.4, 64.0));
                }
            }
        }
    }
}

/// Retrieval-prototype geometry projected into slot-normalized statistics. This lets
/// retrieval geometry influence candidates and radical energy even when L1 skeleton_prior
/// exists (previously prototype geometry was only a no-skeleton fallback).
#[derive(Clone, Copy, Debug)]
struct RetrievalSlotPrior {
    cx: f32,
    cy: f32,
    sx: f32,
    sy: f32,
    width_ratio: f32,
    weight: f32,
}

#[derive(Clone, Debug, Default)]
struct RetrievalGeometryPrior {
    slots: BTreeMap<u8, RetrievalSlotPrior>,
}

fn parse_retrieval_geometry_prior(
    retrieval: Option<&serde_json::Value>,
) -> Option<RetrievalGeometryPrior> {
    let protos = retrieval?.get("prototypes")?.as_array()?;
    let mut slots: BTreeMap<u8, RetrievalSlotPrior> = BTreeMap::new();
    for proto in protos {
        let slot_raw = proto.get("matched_slot").or_else(|| proto.get("slot"));
        let slot = json_slot_id(slot_raw);
        if slot == 255 {
            continue;
        }
        let Some(items) = proto
            .get("geometry")
            .and_then(|g| g.get("strokes"))
            .and_then(|v| v.as_array())
        else {
            continue;
        };
        let mut pts: Vec<(f32, f32, f32)> = Vec::new();
        let mut stroke_widths: Vec<f32> = Vec::new();
        for item in items {
            let arr = item
                .get("centerline_em")
                .or_else(|| item.get("centerline_mean_em"))
                .and_then(|v| v.as_array());
            let Some(arr) = arr else { continue };
            let ws: Vec<f32> = item
                .get("widths_em")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_f64().map(|v| v as f32))
                        .collect()
                })
                .unwrap_or_default();
            for (i, p) in arr.iter().enumerate() {
                let Some(x) = p.get(0).and_then(|v| v.as_f64()) else {
                    continue;
                };
                let Some(y) = p.get(1).and_then(|v| v.as_f64()) else {
                    continue;
                };
                let w = ws.get(i).or_else(|| ws.first()).copied().unwrap_or(24.0);
                pts.push((x as f32, y as f32, w));
                stroke_widths.push(w);
            }
        }
        if pts.len() < 4 {
            continue;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        );
        for &(x, y, _) in &pts {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        let bw = (x1 - x0).max(1.0);
        let bh = (y1 - y0).max(1.0);
        let cx = pts.iter().map(|p| (p.0 - x0) / bw).sum::<f32>() / pts.len() as f32;
        let cy = pts.iter().map(|p| (p.1 - y0) / bh).sum::<f32>() / pts.len() as f32;
        let sx = (pts
            .iter()
            .map(|p| ((p.0 - x0) / bw - cx).powi(2))
            .sum::<f32>()
            / pts.len() as f32)
            .sqrt();
        let sy = (pts
            .iter()
            .map(|p| ((p.1 - y0) / bh - cy).powi(2))
            .sum::<f32>()
            / pts.len() as f32)
            .sqrt();
        let mean_w = stroke_widths.iter().sum::<f32>() / stroke_widths.len().max(1) as f32;
        let width_ratio = (mean_w / bw.max(bh)).clamp(0.02, 2.5);
        let score = proto.get("score").and_then(|v| v.as_f64()).unwrap_or(0.5) as f32;
        let qual = proto
            .get("breakdown")
            .and_then(|b| b.get("quality"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.7) as f32;
        let weight = (score.max(0.05) * qual.clamp(0.2, 1.0)).clamp(0.05, 1.0);
        let cand = RetrievalSlotPrior {
            cx,
            cy,
            sx: sx.max(0.05),
            sy: sy.max(0.05),
            width_ratio,
            weight,
        };
        let replace = slots
            .get(&slot)
            .map(|old| cand.weight > old.weight)
            .unwrap_or(true);
        if replace {
            slots.insert(slot, cand);
        }
    }
    if slots.is_empty() {
        None
    } else {
        Some(RetrievalGeometryPrior { slots })
    }
}

fn apply_retrieval_slot_prior(
    strokes: &mut [PlannedStroke],
    prior: Option<&RetrievalGeometryPrior>,
    work_size: f32,
    strength: f32,
) {
    let Some(prior) = prior else { return };
    let s = strength.clamp(0.0, 1.5);
    if s <= 1e-4 {
        return;
    }
    let mut groups: BTreeMap<u8, Vec<usize>> = BTreeMap::new();
    for (i, st) in strokes.iter().enumerate() {
        if st.component_slot != 255 {
            groups.entry(st.component_slot).or_default().push(i);
        }
    }
    for (slot, idxs) in groups {
        let Some(p) = prior.slots.get(&slot) else {
            continue;
        };
        let mut x0 = f32::INFINITY;
        let mut y0 = f32::INFINITY;
        let mut x1 = f32::NEG_INFINITY;
        let mut y1 = f32::NEG_INFINITY;
        let mut n_pt = 0usize;
        let mut sum_x = 0.0f32;
        let mut sum_y = 0.0f32;
        let mut sum_w = 0.0f32;
        for &i in &idxs {
            for pt in &strokes[i].points {
                x0 = x0.min(pt.x);
                y0 = y0.min(pt.y);
                x1 = x1.max(pt.x);
                y1 = y1.max(pt.y);
                sum_x += pt.x;
                sum_y += pt.y;
                n_pt += 1;
                let w = match (pt.width_left, pt.width_right) {
                    (Some(l), Some(r)) => l + r,
                    (Some(l), None) => l * 2.0,
                    (None, Some(r)) => r * 2.0,
                    (None, None) => strokes[i].brush_size_px,
                };
                sum_w += w;
            }
        }
        if n_pt < 2 || !x0.is_finite() || x1 <= x0 || y1 <= y0 {
            continue;
        }
        let bw = (x1 - x0).max(1.0);
        let bh = (y1 - y0).max(1.0);
        let cx = (sum_x / n_pt as f32 - x0) / bw;
        let cy = (sum_y / n_pt as f32 - y0) / bh;
        let sx = (idxs
            .iter()
            .flat_map(|&i| strokes[i].points.iter())
            .map(|pt| ((pt.x - x0) / bw - cx).powi(2))
            .sum::<f32>()
            / n_pt as f32)
            .sqrt()
            .max(0.05);
        let sy = (idxs
            .iter()
            .flat_map(|&i| strokes[i].points.iter())
            .map(|pt| ((pt.y - y0) / bh - cy).powi(2))
            .sum::<f32>()
            / n_pt as f32)
            .sqrt()
            .max(0.05);
        let cur_wr = ((sum_w / n_pt as f32) / bw.max(bh)).max(0.01);
        let g = s * p.weight.clamp(0.05, 1.0);
        // Normalized centroid shift (bounded to 6% of work_size).
        let dx = ((p.cx - cx) * bw * 0.22 * g).clamp(-work_size * 0.06, work_size * 0.06);
        let dy = ((p.cy - cy) * bh * 0.22 * g).clamp(-work_size * 0.06, work_size * 0.06);
        let fx = (1.0 + (p.sx / sx - 1.0) * 0.16 * g).clamp(0.84, 1.16);
        let fy = (1.0 + (p.sy / sy - 1.0) * 0.16 * g).clamp(0.84, 1.16);
        let wf = (1.0 + (p.width_ratio / cur_wr - 1.0) * 0.08 * g).clamp(0.90, 1.10);
        let mid_x = 0.5 * (x0 + x1);
        let mid_y = 0.5 * (y0 + y1);
        for &i in &idxs {
            for pt in strokes[i].points.iter_mut() {
                pt.x = (mid_x + (pt.x - mid_x) * fx + dx).clamp(2.0, work_size - 3.0);
                pt.y = (mid_y + (pt.y - mid_y) * fy + dy).clamp(2.0, work_size - 3.0);
            }
            strokes[i].brush_size_px = (strokes[i].brush_size_px * wf).clamp(1.0, work_size * 0.25);
            for pt in strokes[i].points.iter_mut() {
                if let Some(w) = pt.width_left {
                    pt.width_left = Some((w * wf).clamp(0.4, work_size * 0.12));
                }
                if let Some(w) = pt.width_right {
                    pt.width_right = Some((w * wf).clamp(0.4, work_size * 0.12));
                }
            }
        }
    }
}

/// Apply physics-prior kinematics (pressure/z/roll/speed/dwell), tip micro-shape,
/// reservoir ink gradient and connection style to candidate strokes.
fn apply_physics_runtime_prior(
    strokes: &mut [PlannedStroke],
    phys: &PhysicsPriorLite,
    sp: Option<&StylePackIr>,
    work_size: f32,
    strength: f32,
) {
    let s = strength.clamp(0.0, 1.5);
    if s <= 1e-4 {
        return;
    }
    let _ = phys.cut_angle_deg;
    let strength01 = s.min(1.0);
    let speed_px = phys
        .speed_em_s
        .map(|v| (v * work_size / 1000.0).clamp(20.0, 1200.0));
    let sharp = phys.apex_sharpness.unwrap_or(0.35);
    let bevel = phys.bevel_flatness.unwrap_or(0.30);
    let tip_mul = (1.0 + 0.18 * (bevel - 0.30) - 0.18 * (sharp - 0.35)).clamp(0.80, 1.18);
    let tip_gain = (tip_mul - 1.0) * 0.8 * strength01;
    let flowing = sp
        .map(|v| v.connection_style.as_str() == "flowing")
        .unwrap_or(false);
    for st in strokes.iter_mut() {
        let n = st.points.len();
        if n == 0 {
            continue;
        }
        // Entry/exit micro-shape: apex sharpness/bevel flatness/shoulder bulge from tip_micro.
        for (idx, pt) in st.points.iter_mut().enumerate() {
            let is_first = idx == 0;
            let is_last = idx + 1 == n;
            let mut l_mul = 1.0f32;
            let mut r_mul = 1.0f32;
            if is_first || is_last {
                let tip = 1.0 + tip_gain;
                l_mul *= tip;
                r_mul *= tip;
            }
            if is_first {
                let lb = phys.left_shoulder_bulge.unwrap_or(0.0);
                let rb = phys.right_shoulder_bulge.unwrap_or(0.0);
                l_mul *= (1.0 + lb * 0.20 * strength01).clamp(0.82, 1.18);
                r_mul *= (1.0 + rb * 0.20 * strength01).clamp(0.82, 1.18);
            }
            if let Some(wa) = phys.width_asymmetry {
                let a = wa.clamp(-0.5, 0.5) * 0.5 * strength01;
                l_mul *= 1.0 + a;
                r_mul *= 1.0 - a;
            }
            if let Some(w) = pt.width_left {
                pt.width_left = Some((w * l_mul).clamp(0.35, work_size * 0.14));
            }
            if let Some(w) = pt.width_right {
                pt.width_right = Some((w * r_mul).clamp(0.35, work_size * 0.14));
            }
            if let Some(pv) = phys.pressure {
                pt.pressure = (pt.pressure + (pv.clamp(0.08, 1.0) - pt.pressure) * strength01)
                    .clamp(0.05, 1.0);
            }
            if let Some(zv) = phys.z {
                pt.z = (pt.z + (zv.clamp(0.0, 0.9) - pt.z) * strength01).clamp(0.0, 1.0);
            }
            if let Some(rv) = phys.roll_deg {
                pt.roll_deg = pt.roll_deg + (rv.clamp(-90.0, 90.0) - pt.roll_deg) * strength01;
            }
            if let Some(dm) = phys.dwell_med {
                let target = if is_first || is_last {
                    phys.dwell_end.map(|q| dm.max(q * 0.5)).unwrap_or(dm)
                } else {
                    dm
                };
                pt.dwell_ms =
                    (pt.dwell_ms + (target.clamp(0.0, 220.0) - pt.dwell_ms) * strength01).max(0.0);
            }
        }
        if let Some(spx) = speed_px {
            let mut t = 0.0f32;
            for i in 0..n {
                st.points[i].speed_px_s = spx;
                if i > 0 {
                    let dx = st.points[i].x - st.points[i - 1].x;
                    let dy = st.points[i].y - st.points[i - 1].y;
                    let dist = libm::hypotf(dx, dy);
                    t += (dist / spx.max(1.0)) * 1000.0 + st.points[i].dwell_ms * 0.35;
                }
                st.points[i].time_ms = t;
            }
            st.duration_ms = t.max(40.0);
        }
        if flowing && s >= 0.4 {
            st.connection_style = ConnectionStyle::Flowing;
        }
    }
    // Global optical centroid recenter (bounded): pulls the candidate's point centroid
    // toward the master's observed optical centroid instead of always assuming canvas center.
    if let Some(sp) = sp {
        if sp.optical_centroid_x.sample_count > 0 && sp.optical_centroid_y.sample_count > 0 {
            let margin = work_size * 0.08;
            let span = work_size * 0.84;
            let tx = margin + (sp.optical_centroid_x.median / 1000.0) * span;
            let ty = margin + (sp.optical_centroid_y.median / 1000.0) * span;
            let mut cnt = 0usize;
            let mut sx0 = 0.0f32;
            let mut sy0 = 0.0f32;
            for st in strokes.iter() {
                for pt in &st.points {
                    sx0 += pt.x;
                    sy0 += pt.y;
                    cnt += 1;
                }
            }
            if cnt > 0 {
                let cur_x = sx0 / cnt as f32;
                let cur_y = sy0 / cnt as f32;
                let dx =
                    ((tx - cur_x) * 0.20 * strength01).clamp(-work_size * 0.035, work_size * 0.035);
                let dy =
                    ((ty - cur_y) * 0.20 * strength01).clamp(-work_size * 0.035, work_size * 0.035);
                for st in strokes.iter_mut() {
                    for pt in st.points.iter_mut() {
                        pt.x = (pt.x + dx).clamp(2.0, work_size - 3.0);
                        pt.y = (pt.y + dy).clamp(2.0, work_size - 3.0);
                    }
                }
            }
        }
    }
}

fn apply_style_params(
    base: &[PlannedStroke],
    p: StyleCandidateParams,
    work_size: f32,
    style_pack: Option<&StylePackIr>,
    token_priors: Option<&serde_json::Value>,
    strength: f32,
) -> Vec<PlannedStroke> {
    let strength = strength.clamp(0.0, 1.5);
    let cx = work_size * 0.5;
    let cy = work_size * 0.5;
    let sx_eff = 1.0 + (p.scale_x - 1.0) * strength;
    let sy_eff = 1.0 + (p.scale_y - 1.0) * strength;
    let w_eff = 1.0 + (p.width_mul - 1.0) * strength;
    let slant_tan = (p.slant_deg * strength).to_radians().tan();
    let contrast_eff = p.contrast * strength;
    let mut out = base.to_vec();
    for st in &mut out {
        let kind_str = stroke_kind_str(st.kind);
        let kind_strength = strength
            * style_pack
                .and_then(|sp| sp.shrinkage_weights.get(kind_str).copied())
                .unwrap_or(1.0)
                .clamp(0.25, 1.0);
        let orig_brush_px = st.brush_size_px;
        let mut kind_w_mul = w_eff;
        let mut target_ang = p.nib_angle_deg;
        let mut target_ar = p.nib_ar;
        if let Some(sp) = style_pack {
            if let Some(dist) = sp.stroke_kind_distributions.get(kind_str) {
                if dist.width_em.sample_count > 0 && dist.width_em.median > 1.0 {
                    let cur_em = (st.brush_size_px / work_size) * 1000.0;
                    if cur_em > 1.0 {
                        // 锚定大类骨架自身笔宽：风格包只做有界收细/微调，不再把上游拟合的
                        // 绝对宽度令牌（可能已膨胀）成倍放大到未见字上。
                        let ratio = (dist.width_em.median / cur_em).clamp(0.55, 1.12);
                        kind_w_mul *= 1.0 + (ratio - 1.0) * kind_strength;
                    }
                }
                if dist.nib_angle_deg.sample_count > 0 {
                    target_ang = 0.5 * target_ang + 0.5 * dist.nib_angle_deg.median;
                }
                if dist.nib_ar.sample_count > 0 {
                    target_ar = 0.5 * target_ar + 0.5 * dist.nib_ar.median;
                }
                // Style-fit synthesizes strokes from explicit width profiles. Non-default
                // entry/exit enums switch bristle3d into the calligraphy crisp-tip branch,
                // which with sparse-sample low-water material fragments strokes into dry
                // hollow shells (verified on real kai 国). Keep the measured entry/exit
                // width ratios (already applied above) and stable corner metadata instead;
                // do not emit gesture enums that re-enter the incompatible branch.
                st.entry_style = "default".to_string();
                st.exit_style = "default".to_string();
                st.corner_style = dist.dominant_corner_style.clone();
                st.edge_mode = dist.dominant_edge_mode.clone();
            }
        }
        if let Some(tp) = token_priors {
            let kind_tp = tp
                .get("by_stroke_kind")
                .and_then(|m| m.get(kind_str))
                .or_else(|| tp.get(kind_str));
            if let Some(kt) = kind_tp {
                let cw = kt
                    .get("constraint_weight")
                    .and_then(|v| v.as_f64())
                    .map(|v| (v as f32).clamp(0.1, 1.0))
                    .unwrap_or(1.0);
                let med = |v: Option<&serde_json::Value>| -> Option<f32> {
                    let v = v?;
                    v.get("median")
                        .and_then(|m| m.as_f64())
                        .or_else(|| v.as_f64())
                        .map(|x| x as f32)
                };
                // Nib stats may be zero-filled placeholders (sample_count=0 /
                // identified_rate=0) in style tokens. Never let them pull the nib
                // angle/AR to zero; only consume real observations.
                let med_nib = |v: Option<&serde_json::Value>| -> Option<(f32, f32)> {
                    let v = v?;
                    let n = v
                        .get("sample_count")
                        .or_else(|| v.get("n"))
                        .and_then(|x| x.as_f64())
                        .unwrap_or(1.0);
                    if n <= 0.0 {
                        return None;
                    }
                    if let Some(rate) = v.get("identified_rate").and_then(|x| x.as_f64()) {
                        if rate <= 0.0 {
                            return None;
                        }
                    }
                    // Caller may specify an effective nib weight (e.g. physics-prior
                    // fallback replacing zero-filled style-pack nib fields); otherwise
                    // scale gently by sample confidence.
                    let conf = v
                        .get("nib_weight")
                        .and_then(|x| x.as_f64())
                        .map(|x| x.clamp(0.05, 1.0) as f32)
                        .unwrap_or_else(|| (n / (n + 3.0)).clamp(0.0, 1.0) as f32);
                    Some((med(Some(v))?, conf))
                };
                if let Some(tw) = med(kt.get("width_mean_em")).or_else(|| med(kt.get("width_em"))) {
                    if tw > 1.0 {
                        let cur_em = (st.brush_size_px / work_size) * 1000.0;
                        if cur_em > 1.0 {
                            let ratio =
                                ((tw / cur_em).clamp(0.60, 1.12) - 1.0) * 0.30 * cw * strength;
                            kind_w_mul *= 1.0 + ratio;
                        }
                    }
                }
                if let Some((tang, wf)) = med_nib(kt.get("nib_angle_deg")) {
                    let w_nib = (0.3 * cw).max(wf);
                    target_ang = (1.0 - w_nib) * target_ang + w_nib * tang;
                }
                if let Some((tar, wf)) = med_nib(kt.get("nib_ar")) {
                    if tar > 0.05 {
                        let w_nib = (0.3 * cw).max(wf);
                        target_ar = (1.0 - w_nib) * target_ar + w_nib * tar;
                    }
                }
            }
        }
        let primary_kind = matches!(
            st.kind,
            StrokeKind::Heng
                | StrokeKind::Shu
                | StrokeKind::Zhe
                | StrokeKind::Gou
                | StrokeKind::Wan
        );
        let contrast_mul = if primary_kind {
            1.0 + contrast_eff
        } else {
            1.0 - contrast_eff
        };
        // 相对大类骨架自身笔宽的硬上限：防止风格包宽度令牌、候选宽度倍率与主次反差叠乘导致
        // 未见字系统性膨胀（实测可叠到 1.5× 以上）。
        let max_style_brush = (orig_brush_px * (1.0 + 0.22 * strength)).max(1.5);
        let new_brush = (st.brush_size_px * kind_w_mul * contrast_mul)
            .clamp(1.5, work_size * 0.25)
            .min(max_style_brush);
        // Independent width assignment: style width/contrast applies to the per-point width
        // profile as well as the nominal brush size. Geometry scaling below never multiplies
        // point widths, so slot bbox deformation cannot silently compress/stretch brush width.
        let width_ratio = if orig_brush_px > 1e-3 {
            new_brush / orig_brush_px
        } else {
            1.0
        };
        st.brush_size_px = new_brush;
        for pt in st.points.iter_mut() {
            if let Some(w) = pt.width_left {
                pt.width_left = Some((w * width_ratio).clamp(0.5, work_size * 0.20));
            }
            if let Some(w) = pt.width_right {
                pt.width_right = Some((w * width_ratio).clamp(0.5, work_size * 0.20));
            }
        }
        let n = st.points.len();
        for (i, pt) in st.points.iter_mut().enumerate() {
            let t = if n > 1 {
                i as f32 / (n - 1) as f32
            } else {
                0.0
            };
            let arch = libm::sinf(t * core::f32::consts::PI) * p.arch_px * strength;
            let nx = cx + (pt.x - cx) * sx_eff;
            let ny = (cy + (pt.y - cy) * sy_eff - arch).clamp(2.0, work_size - 3.0);
            pt.x = (nx + (cy - ny) * slant_tan).clamp(2.0, work_size - 3.0);
            pt.y = ny;
            pt.nib_angle_deg = Some(target_ang.rem_euclid(180.0));
            pt.nib_ar = Some(target_ar.clamp(0.30, 1.0));
        }
    }
    if let Some(sp) = style_pack {
        apply_geometric_style_transfer(&mut out, sp, work_size, strength);
    }
    apply_advanced_width_profile(&mut out, token_priors, strength);
    out
}

/// Apply authentic-plate geometric tokens to candidate strokes:
/// slot bbox aspect/width transfer, per-stroke chord rotation, and entry/exit width profiles.
fn apply_geometric_style_transfer(
    strokes: &mut [PlannedStroke],
    sp: &StylePackIr,
    work_size: f32,
    strength: f32,
) {
    let strength = strength.clamp(0.0, 1.5);
    if strength <= 1e-4 {
        return;
    }
    let span = work_size * 0.84;
    // 1) Per-stroke chord angle + width taper / thick-thin transfer.
    let is_complex_glyph = strokes.len() >= 10;
    for st in strokes.iter_mut() {
        let kind_str = stroke_kind_str(st.kind);
        let Some(dist) = sp.stroke_kind_distributions.get(kind_str) else {
            continue;
        };
        let kind_strength = strength
            * sp.shrinkage_weights
                .get(kind_str)
                .copied()
                .unwrap_or(1.0)
                .clamp(0.25, 1.0);
        if dist.chord_angle_deg.sample_count > 0 && st.points.len() >= 2 {
            let p0 = &st.points[0];
            let p1 = st.points.last().unwrap();
            let cur_ang = (p1.y - p0.y).atan2(p1.x - p0.x) * 180.0 / core::f32::consts::PI;
            let mut delta = dist.chord_angle_deg.median - cur_ang;
            while delta > 90.0 {
                delta -= 180.0;
            }
            while delta < -90.0 {
                delta += 180.0;
            }
            let complex_damp = if is_complex_glyph { 0.48f32 } else { 1.0 };
            let max_rot = if is_complex_glyph { 5.0f32 } else { 10.0 };
            let rot = (delta * 0.22 * kind_strength * complex_damp).clamp(-max_rot, max_rot)
                * core::f32::consts::PI
                / 180.0;
            if rot.abs() > 1e-4 {
                let cx = st.points.iter().map(|p| p.x).sum::<f32>() / st.points.len() as f32;
                let cy = st.points.iter().map(|p| p.y).sum::<f32>() / st.points.len() as f32;
                let (sin_r, cos_r) = rot.sin_cos();
                for pt in st.points.iter_mut() {
                    let dx = pt.x - cx;
                    let dy = pt.y - cy;
                    pt.x = (cx + dx * cos_r - dy * sin_r).clamp(2.0, work_size - 3.0);
                    pt.y = (cy + dx * sin_r + dy * cos_r).clamp(2.0, work_size - 3.0);
                }
            }
        }
        if (dist.entry_width_ratio.sample_count > 0
            || dist.exit_width_ratio.sample_count > 0
            || dist.thick_thin_ratio.sample_count > 0)
            && !st.points.is_empty()
        {
            let raw_entry = if dist.entry_width_ratio.sample_count > 0 {
                dist.entry_width_ratio.median.clamp(0.70, 1.25)
            } else {
                1.0
            };
            let raw_exit = if dist.exit_width_ratio.sample_count > 0 {
                dist.exit_width_ratio.median.clamp(0.70, 1.25)
            } else {
                1.0
            };
            let raw_mid = if dist.thick_thin_ratio.sample_count > 0 {
                (1.0 / dist.thick_thin_ratio.median.clamp(0.65, 1.35)).clamp(0.75, 1.15)
            } else {
                1.0
            };
            // 归一化起/行/收剖面均值至 1.0，只迁移粗细节奏而不系统性放大整笔笔宽
            let raw_mean = (0.25 * raw_entry + 0.50 * raw_mid + 0.25 * raw_exit).max(0.5);
            let entry_mul = 1.0 + (raw_entry / raw_mean - 1.0) * strength.min(1.0);
            let exit_mul = 1.0 + (raw_exit / raw_mean - 1.0) * strength.min(1.0);
            let mid_mul = 1.0 + (raw_mid / raw_mean - 1.0) * kind_strength.min(1.0);
            let n = st.points.len();
            for (i, pt) in st.points.iter_mut().enumerate() {
                let t = if n > 1 {
                    i as f32 / (n - 1) as f32
                } else {
                    0.5
                };
                let profile = if t < 0.5 {
                    entry_mul * (1.0 - t * 2.0) + mid_mul * (t * 2.0)
                } else {
                    mid_mul * (2.0 - t * 2.0) + exit_mul * (t * 2.0 - 1.0)
                };
                let base_half = pt
                    .width_left
                    .or(pt.width_right)
                    .unwrap_or(st.brush_size_px * 0.5)
                    .clamp(0.5, work_size * 0.12);
                let capped = (st.brush_size_px * 0.5 * 1.08).clamp(0.6, work_size * 0.12);
                pt.width_left = Some((base_half * profile).clamp(0.5, capped));
                pt.width_right = Some((base_half * profile).clamp(0.5, capped));
            }
        }
    }

    // 2) Component-slot bbox transfer (width_ratio / height_ratio in em-space proportions).
    let mut groups: BTreeMap<u8, Vec<usize>> = BTreeMap::new();
    for (i, st) in strokes.iter().enumerate() {
        if st.component_slot != 255 {
            groups.entry(st.component_slot).or_default().push(i);
        }
    }
    let complex_slot_count = groups.len();
    let slot_stability = if complex_slot_count > 2 || strokes.len() >= 10 {
        0.45
    } else {
        1.0
    };
    for (slot, idxs) in groups {
        let Some(dist) = sp.slot_distributions.get(&slot) else {
            continue;
        };
        let mut x0 = f32::INFINITY;
        let mut y0 = f32::INFINITY;
        let mut x1 = f32::NEG_INFINITY;
        let mut y1 = f32::NEG_INFINITY;
        for &i in &idxs {
            for pt in &strokes[i].points {
                x0 = x0.min(pt.x);
                y0 = y0.min(pt.y);
                x1 = x1.max(pt.x);
                y1 = y1.max(pt.y);
            }
        }
        if !x0.is_finite() || !y0.is_finite() || x1 <= x0 || y1 <= y0 {
            continue;
        }
        let cur_w = (x1 - x0).max(1.0);
        let cur_h = (y1 - y0).max(1.0);
        let mut sx = 1.0f32;
        let mut sy = 1.0f32;
        if dist.width_ratio.sample_count > 0 && dist.width_ratio.median > 0.02 {
            sx = ((dist.width_ratio.median * span) / cur_w).clamp(0.78, 1.18);
            sx = 1.0 + (sx - 1.0) * strength * slot_stability;
        }
        if dist.height_ratio.sample_count > 0 && dist.height_ratio.median > 0.02 {
            sy = ((dist.height_ratio.median * span) / cur_h).clamp(0.78, 1.18);
            sy = 1.0 + (sy - 1.0) * strength * slot_stability;
        }
        if (sx - 1.0).abs() < 1e-3 && (sy - 1.0).abs() < 1e-3 {
            continue;
        }
        // Near-rigid guard: preserve area and cap local anisotropy so component-slot layout
        // transfer deforms bbox proportions without shearing individual stroke angles wildly.
        let raw_sx = sx;
        let raw_sy = sy;
        let aniso = (raw_sx / raw_sy.max(1e-4)).clamp(0.82, 1.22);
        let iso = (raw_sx * raw_sy).max(1e-4).sqrt();
        let damp = 0.65;
        let damped_sx = 1.0 + (iso * aniso.sqrt() - 1.0) * damp;
        let damped_sy = 1.0 + (iso / aniso.sqrt() - 1.0) * damp;
        // Blend tightly around the original slot transform: keeps measurable width/height
        // transfer while avoiding full anisotropic affine distortion of local stroke topology.
        let sx = 0.5 * raw_sx + 0.5 * damped_sx;
        let sy = 0.5 * raw_sy + 0.5 * damped_sy;
        let cx = 0.5 * (x0 + x1);
        let cy = 0.5 * (y0 + y1);
        for &i in &idxs {
            for pt in strokes[i].points.iter_mut() {
                pt.x = (cx + (pt.x - cx) * sx).clamp(2.0, work_size - 3.0);
                pt.y = (cy + (pt.y - cy) * sy).clamp(2.0, work_size - 3.0);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
/// 计算多部件之间的 SDF 最小净距穿插避让能量 `E_interlock`（防撞笔 + 消除死板矩形白缝）。
pub fn compute_interlock_energy(
    strokes: &[PlannedStroke],
    work_size: f32,
    target_gap_px: f32,
) -> f32 {
    let mut slots: BTreeMap<u8, Vec<&PlannedStroke>> = BTreeMap::new();
    for st in strokes {
        if st.points.len() >= 2 && st.component_slot < 250 {
            slots.entry(st.component_slot).or_default().push(st);
        }
    }
    if slots.len() < 2 {
        return 0.0;
    }
    let slot_keys: Vec<u8> = slots.keys().copied().collect();
    let d_safe = (work_size * 0.018).max(1.2);
    let d_gap = target_gap_px.max(d_safe * 1.5);
    let inv_norm = 1.0 / (work_size * 0.08).max(4.0);
    let mut energy = 0.0f32;
    let mut pairs = 0usize;

    for i in 0..slot_keys.len() {
        for j in (i + 1)..slot_keys.len() {
            let group_a = &slots[&slot_keys[i]];
            let group_b = &slots[&slot_keys[j]];
            let mut min_clearance = f32::INFINITY;
            for sa in group_a {
                let ra = sa.brush_size_px * 0.42;
                for pa in &sa.points {
                    for sb in group_b {
                        let rb = sb.brush_size_px * 0.42;
                        for pb in &sb.points {
                            let d = libm::hypotf(pa.x - pb.x, pa.y - pb.y) - (ra + rb);
                            if d < min_clearance {
                                min_clearance = d;
                            }
                        }
                    }
                }
            }
            if min_clearance.is_finite() {
                let collide = (d_safe - min_clearance).max(0.0) * inv_norm;
                let gap_excess = (min_clearance - d_gap).max(0.0) * inv_norm;
                energy += 2.5 * collide * collide + 0.6 * gap_excess * gap_excess;
                pairs += 1;
            }
        }
    }
    if pairs > 0 {
        (energy / pairs as f32).clamp(0.0, 2.0)
    } else {
        0.0
    }
}

/// 计算“计白当黑”内部留白匀称能量 `E_whitespace`（64x64 栅格背景 EDT 最大内切圆方差 + 防糊孔惩罚）。
pub fn compute_whitespace_energy(strokes: &[PlannedStroke], work_size: f32) -> f32 {
    let g = 64usize;
    let gf = g as f32;
    let scale = gf / work_size.max(1.0);
    let mut fg = vec![false; g * g];
    let mut min_gx = g;
    let mut max_gx = 0usize;
    let mut min_gy = g;
    let mut max_gy = 0usize;

    for st in strokes {
        if st.points.is_empty() {
            continue;
        }
        let rad = (st.brush_size_px * 0.45 * scale).clamp(0.8, 6.0);
        let r_ceil = rad.ceil() as isize;
        let r2 = rad * rad;
        for pt in &st.points {
            let cx = (pt.x * scale).round() as isize;
            let cy = (pt.y * scale).round() as isize;
            for dy in -r_ceil..=r_ceil {
                let yy = cy + dy;
                if yy < 0 || yy >= g as isize {
                    continue;
                }
                for dx in -r_ceil..=r_ceil {
                    let xx = cx + dx;
                    if xx < 0 || xx >= g as isize {
                        continue;
                    }
                    if (dx * dx + dy * dy) as f32 <= r2 {
                        let ux = xx as usize;
                        let uy = yy as usize;
                        fg[uy * g + ux] = true;
                        min_gx = min_gx.min(ux);
                        max_gx = max_gx.max(ux);
                        min_gy = min_gy.min(uy);
                        max_gy = max_gy.max(uy);
                    }
                }
            }
        }
    }
    if max_gx <= min_gx + 4 || max_gy <= min_gy + 4 {
        return 0.0;
    }

    // 2-pass Chamfer EDT on background pixels inside bbox
    let inf = 1e6f32;
    let mut edt = vec![inf; g * g];
    for y in 0..g {
        for x in 0..g {
            if fg[y * g + x] {
                edt[y * g + x] = 0.0;
            }
        }
    }
    for y in 0..g {
        for x in 0..g {
            let idx = y * g + x;
            let mut d = edt[idx];
            if x > 0 {
                d = d.min(edt[idx - 1] + 1.0);
            }
            if y > 0 {
                d = d.min(edt[idx - g] + 1.0);
                if x > 0 {
                    d = d.min(edt[idx - g - 1] + 1.414);
                }
                if x + 1 < g {
                    d = d.min(edt[idx - g + 1] + 1.414);
                }
            }
            edt[idx] = d;
        }
    }
    for y in (0..g).rev() {
        for x in (0..g).rev() {
            let idx = y * g + x;
            let mut d = edt[idx];
            if x + 1 < g {
                d = d.min(edt[idx + 1] + 1.0);
            }
            if y + 1 < g {
                d = d.min(edt[idx + g] + 1.0);
                if x > 0 {
                    d = d.min(edt[idx + g - 1] + 1.414);
                }
                if x + 1 < g {
                    d = d.min(edt[idx + g + 1] + 1.414);
                }
            }
            edt[idx] = d;
        }
    }

    // Extract interior local maxima empty-circle radii
    let mut radii: Vec<f32> = Vec::new();
    let x_lo = (min_gx + 2).min(g - 2);
    let x_hi = max_gx.saturating_sub(2).max(x_lo);
    let y_lo = (min_gy + 2).min(g - 2);
    let y_hi = max_gy.saturating_sub(2).max(y_lo);
    for y in y_lo..=y_hi {
        for x in x_lo..=x_hi {
            let v = edt[y * g + x];
            if v < 1.0 || v > 20.0 {
                continue;
            }
            let mut is_max = true;
            'nbr: for dy in -1isize..=1 {
                for dx in -1isize..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nv = edt[(y as isize + dy) as usize * g + (x as isize + dx) as usize];
                    if nv > v + 1e-4 {
                        is_max = false;
                        break 'nbr;
                    }
                }
            }
            if is_max {
                radii.push(v);
            }
        }
    }
    if radii.len() < 2 {
        return 0.0;
    }
    let n = radii.len() as f32;
    let mean = radii.iter().sum::<f32>() / n;
    let var = radii.iter().map(|&r| (r - mean) * (r - mean)).sum::<f32>() / n;
    let cv = var.sqrt() / (mean + 1e-4);
    let target_cv = 0.35f32;
    let r_min = 1.6f32;
    let choke: f32 = radii
        .iter()
        .map(|&r| {
            let deficit = (r_min - r).max(0.0);
            deficit * deficit
        })
        .sum::<f32>()
        / n;
    ((cv - target_cv).powi(2) + 0.8 * choke).clamp(0.0, 2.0)
}

/// Phase 1: 部件穿插避让坐标搜索优化（平移各部首槽位使凸出笔画嵌入相邻留白同时零碰撞）。
/// Phase 2 拉格朗日/Gauss-Seidel 拓扑搭接投影锁（保持 L0 原始 T/L/X 笔画搭接关系，防止封口裂开或穿底）。
fn apply_gauss_seidel_topology_lock(
    base_strokes: &[PlannedStroke],
    strokes: &mut [PlannedStroke],
    ws_f: f32,
) {
    let n = base_strokes.len().min(strokes.len());
    if n < 2 {
        return;
    }
    let tol = (ws_f * 0.045).max(3.5);
    let tol2 = tol * tol;
    // Collect endpoint-to-point attachments present in base_strokes: (stroke_i, pt_idx_i, stroke_j, pt_idx_j, base_dx, base_dy)
    let mut locks: Vec<(usize, usize, usize, usize, f32, f32)> = Vec::new();
    for i in 0..n {
        let bi = &base_strokes[i].points;
        if bi.len() < 2 || strokes[i].points.len() != bi.len() {
            continue;
        }
        for &ei in &[0usize, bi.len() - 1] {
            let p = &bi[ei];
            let mut best: Option<(usize, usize, f32)> = None;
            for j in 0..n {
                if i == j {
                    continue;
                }
                let bj = &base_strokes[j].points;
                if bj.len() < 2 || strokes[j].points.len() != bj.len() {
                    continue;
                }
                for (kj, q) in bj.iter().enumerate() {
                    let dx = p.x - q.x;
                    let dy = p.y - q.y;
                    let d2 = dx * dx + dy * dy;
                    if d2 <= tol2 && best.is_none_or(|(_, _, bd2)| d2 < bd2) {
                        best = Some((j, kj, d2));
                    }
                }
            }
            if let Some((j, kj, _)) = best {
                let q = &base_strokes[j].points[kj];
                locks.push((i, ei, j, kj, p.x - q.x, p.y - q.y));
            }
        }
    }
    if locks.is_empty() {
        return;
    }
    for _iter in 0..4 {
        for &(i, ei, j, kj, bdx, bdy) in &locks {
            let qx = strokes[j].points[kj].x;
            let qy = strokes[j].points[kj].y;
            let target_x = qx + bdx;
            let target_y = qy + bdy;
            let cur_x = strokes[i].points[ei].x;
            let cur_y = strokes[i].points[ei].y;
            let ex = (target_x - cur_x).clamp(-tol * 1.5, tol * 1.5);
            let ey = (target_y - cur_y).clamp(-tol * 1.5, tol * 1.5);
            // Smooth falloff along the first/last 3 points of stroke i so the endpoint locks cleanly without kinking
            let len_i = strokes[i].points.len();
            for k in 0..len_i {
                let dist_idx = if ei == 0 { k } else { len_i - 1 - k };
                if dist_idx <= 2 {
                    let w = match dist_idx {
                        0 => 0.55f32,
                        1 => 0.25f32,
                        _ => 0.10f32,
                    };
                    strokes[i].points[k].x = (strokes[i].points[k].x + ex * w).clamp(0.0, ws_f);
                    strokes[i].points[k].y = (strokes[i].points[k].y + ey * w).clamp(0.0, ws_f);
                }
            }
        }
    }
}

fn optimize_component_interlock(strokes: &mut [PlannedStroke], work_size: f32, target_gap_px: f32) {
    let mut slot_set: Vec<u8> = strokes
        .iter()
        .filter(|s| s.component_slot < 250 && s.points.len() >= 2)
        .map(|s| s.component_slot)
        .collect();
    slot_set.sort_unstable();
    slot_set.dedup();
    if slot_set.len() < 2 {
        return;
    }
    let mut best_e = compute_interlock_energy(strokes, work_size, target_gap_px);
    if best_e < 1e-3 {
        return;
    }
    let step = (work_size * 0.025).clamp(1.5, 6.0);
    for &s_step in &[step, step * 0.5] {
        for &slot in &slot_set {
            for &(dx, dy) in &[(s_step, 0.0), (-s_step, 0.0), (0.0, s_step), (0.0, -s_step)] {
                let mut trial: Vec<PlannedStroke> = strokes.to_vec();
                for st in &mut trial {
                    if st.component_slot == slot {
                        for pt in &mut st.points {
                            pt.x = (pt.x + dx).clamp(2.0, work_size - 2.0);
                            pt.y = (pt.y + dy).clamp(2.0, work_size - 2.0);
                        }
                    }
                }
                let e = compute_interlock_energy(&trial, work_size, target_gap_px);
                if e + 1e-4 < best_e {
                    best_e = e;
                    strokes.clone_from_slice(&trial);
                }
            }
        }
    }
}

/// Phase 2 & 3: 融合角色条件分布、内擫/外拓曲率、8-DoF 全局字势笼与 6-DoF 笔法器官 Frenet 标架嫁接。
pub fn apply_role_posture_and_organs(
    strokes: &mut [PlannedStroke],
    work_size: f32,
    style_pack: &StylePackIr,
    style_strength: f32,
) {
    let alpha = style_strength.clamp(0.0, 1.0);
    if alpha <= 1e-4 || strokes.is_empty() {
        return;
    }

    // 1. Compute glyph bbox
    let mut gx0 = work_size;
    let mut gy0 = work_size;
    let mut gx1 = 0.0f32;
    let mut gy1 = 0.0f32;
    for st in strokes.iter() {
        for pt in &st.points {
            gx0 = gx0.min(pt.x);
            gy0 = gy0.min(pt.y);
            gx1 = gx1.max(pt.x);
            gy1 = gy1.max(pt.y);
        }
    }
    let gw = (gx1 - gx0).max(4.0);
    let gh = (gy1 - gy0).max(4.0);
    let g_mid_x = 0.5 * (gx0 + gx1);

    // 2. Role-conditioned overhang & width ratio
    if !style_pack.stroke_role_distributions.is_empty() {
        for st in strokes.iter_mut() {
            if st.points.len() < 2 {
                continue;
            }
            let kind = stroke_kind_str(st.kind);
            let p0 = st.points.first().unwrap();
            let p1 = st.points.last().unwrap();
            let dx = p1.x - p0.x;
            let dy = p1.y - p0.y;
            let chord = libm::hypotf(dx, dy);
            if chord < 4.0 {
                continue;
            }
            let role = if ((kind == "heng" || kind == "na") && dx.abs() / gw >= 0.70)
                || ((kind == "shu" || kind == "pie" || kind == "gou") && dy.abs() / gh >= 0.70)
            {
                "primary"
            } else {
                "secondary"
            };
            let key = format!("{kind}:{role}");
            if let Some(rd) = style_pack.stroke_role_distributions.get(&key) {
                if rd.overhang_ratio.sample_count >= 2 && role == "primary" {
                    let span_ref = if dx.abs() >= dy.abs() { gw } else { gh };
                    let cur_oh = chord / span_ref.max(4.0);
                    let target_oh = rd.overhang_ratio.median.clamp(0.55, 1.15);
                    if cur_oh > 0.1 {
                        let scale =
                            (1.0 + (target_oh / cur_oh - 1.0) * 0.35 * alpha).clamp(0.88, 1.15);
                        let cx = 0.5 * (p0.x + p1.x);
                        let cy = 0.5 * (p0.y + p1.y);
                        for pt in &mut st.points {
                            pt.x = (cx + (pt.x - cx) * scale).clamp(2.0, work_size - 2.0);
                            pt.y = (cy + (pt.y - cy) * scale).clamp(2.0, work_size - 2.0);
                        }
                    }
                }
                if rd.width_ratio.sample_count >= 2 {
                    let w_mul = (1.0
                        + (rd.width_ratio.median.clamp(0.65, 1.45) - 1.0) * 0.30 * alpha)
                        .clamp(0.82, 1.22);
                    st.brush_size_px = (st.brush_size_px * w_mul).clamp(0.4, work_size * 0.12);
                }
            }
        }
    }

    // 3. Arch bowing (内擫 < 0 vs 外拓 > 0) on left/right vertical frame pillars
    if let Some(ref bow_stat) = style_pack.arch_bowing_coeff {
        if bow_stat.sample_count >= 2 && bow_stat.median.abs() > 0.005 {
            let bow = bow_stat.median.clamp(-0.15, 0.15) * 0.65 * alpha;
            for st in strokes.iter_mut() {
                if stroke_kind_str(st.kind) != "shu" || st.points.len() < 3 {
                    continue;
                }
                let dy = st.points.last().unwrap().y - st.points.first().unwrap().y;
                if dy < gh * 0.30 {
                    continue;
                }
                let mean_x = st.points.iter().map(|p| p.x).sum::<f32>() / st.points.len() as f32;
                let offset_norm = (mean_x - g_mid_x) / (0.5 * gw);
                if offset_norm.abs() < 0.25 {
                    continue;
                }
                let sign = if offset_norm > 0.0 { 1.0 } else { -1.0 };
                let n = st.points.len();
                for (i, pt) in st.points.iter_mut().enumerate() {
                    let t = i as f32 / (n - 1).max(1) as f32;
                    let arch = (std::f32::consts::PI * t).sin();
                    pt.x = (pt.x + sign * bow * dy * arch).clamp(2.0, work_size - 2.0);
                }
            }
        }
    }

    // 4. 8-DoF Global Posture Cage bilinear warp
    if let Some(ref cage) = style_pack.posture_cage {
        if cage.sample_count >= 2 {
            let s = 0.55 * alpha;
            let tl = [
                cage.tl[0].clamp(-0.15, 0.15) * s,
                cage.tl[1].clamp(-0.15, 0.15) * s,
            ];
            let tr = [
                cage.tr[0].clamp(-0.15, 0.15) * s,
                cage.tr[1].clamp(-0.15, 0.15) * s,
            ];
            let br = [
                cage.br[0].clamp(-0.15, 0.15) * s,
                cage.br[1].clamp(-0.15, 0.15) * s,
            ];
            let bl = [
                cage.bl[0].clamp(-0.15, 0.15) * s,
                cage.bl[1].clamp(-0.15, 0.15) * s,
            ];
            for st in strokes.iter_mut() {
                for pt in &mut st.points {
                    let u = ((pt.x - gx0) / gw).clamp(0.0, 1.0);
                    let v = ((pt.y - gy0) / gh).clamp(0.0, 1.0);
                    let du = (1.0 - u) * (1.0 - v) * tl[0]
                        + u * (1.0 - v) * tr[0]
                        + u * v * br[0]
                        + (1.0 - u) * v * bl[0];
                    let dv = (1.0 - u) * (1.0 - v) * tl[1]
                        + u * (1.0 - v) * tr[1]
                        + u * v * br[1]
                        + (1.0 - u) * v * bl[1];
                    pt.x = (pt.x + du * gw).clamp(2.0, work_size - 2.0);
                    pt.y = (pt.y + dv * gh).clamp(2.0, work_size - 2.0);
                }
            }
        }
    }

    // 5. 6-DoF Calligraphic Organ grafting in local Frenet frame (Hermite C1 smooth blend)
    if !style_pack.organ_prototypes.is_empty() {
        for st in strokes.iter_mut() {
            let n = st.points.len();
            if n < 3 {
                continue;
            }
            let kind = stroke_kind_str(st.kind);
            let entry_org = style_pack.organ_prototypes.iter().find(|o| {
                o.organ_class == "entry" && o.stroke_kind == kind && !o.width_left_ratio.is_empty()
            });
            let exit_org = style_pack.organ_prototypes.iter().find(|o| {
                o.organ_class == "exit" && o.stroke_kind == kind && !o.width_left_ratio.is_empty()
            });
            if entry_org.is_none() && exit_org.is_none() {
                continue;
            }
            let base_half = (st.brush_size_px * 0.5).max(0.4);
            let blend_w = 0.50 * alpha;
            for (i, pt) in st.points.iter_mut().enumerate() {
                let s = i as f32 / (n - 1) as f32;
                let mut l_mul = 1.0f32;
                let mut r_mul = 1.0f32;
                if let Some(org) = entry_org {
                    if s <= 0.22 {
                        let u = (s / 0.22).clamp(0.0, 1.0);
                        // Hermite C1 fade-out h00(u) = 2u^3 - 3u^2 + 1
                        let fade = (2.0 * u * u * u - 3.0 * u * u + 1.0) * blend_w;
                        let oi = ((u * (org.width_left_ratio.len() - 1) as f32).round() as usize)
                            .min(org.width_left_ratio.len() - 1);
                        let ol = org.width_left_ratio[oi].clamp(0.35, 2.0);
                        let or_v = org
                            .width_right_ratio
                            .get(oi)
                            .copied()
                            .unwrap_or(ol)
                            .clamp(0.35, 2.0);
                        l_mul *= 1.0 + (ol - 1.0) * fade;
                        r_mul *= 1.0 + (or_v - 1.0) * fade;
                    }
                }
                if let Some(org) = exit_org {
                    if s >= 0.78 {
                        let u = ((s - 0.78) / 0.22).clamp(0.0, 1.0);
                        // Hermite C1 fade-in h01(u) = -2u^3 + 3u^2
                        let fade = (-2.0 * u * u * u + 3.0 * u * u) * blend_w;
                        let oi = ((u * (org.width_left_ratio.len() - 1) as f32).round() as usize)
                            .min(org.width_left_ratio.len() - 1);
                        let ol = org.width_left_ratio[oi].clamp(0.35, 2.0);
                        let or_v = org
                            .width_right_ratio
                            .get(oi)
                            .copied()
                            .unwrap_or(ol)
                            .clamp(0.35, 2.0);
                        l_mul *= 1.0 + (ol - 1.0) * fade;
                        r_mul *= 1.0 + (or_v - 1.0) * fade;
                    }
                }
                let wl = pt.width_left.unwrap_or(base_half);
                let wr = pt.width_right.unwrap_or(base_half);
                pt.width_left = Some((wl * l_mul).clamp(0.2, work_size * 0.12));
                pt.width_right = Some((wr * r_mul).clamp(0.2, work_size * 0.12));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_style_energy(
    base: &[PlannedStroke],
    cand: &[PlannedStroke],
    work_size: f32,
    style_pack: Option<&StylePackIr>,
    weights: &StyleEnergyWeights,
    target_zhonggong: f32,
    target_aspect: f32,
    morphology_prior: Option<&MorphologyPrior>,
    token_priors: Option<&serde_json::Value>,
    retrieval_prior: Option<&RetrievalGeometryPrior>,
) -> StyleEnergyBreakdown {
    let inv_ws = 1.0 / work_size.max(1.0);
    let mut struct_sum = 0.0f32;
    let mut struct_cnt = 0usize;
    for (b, c) in base.iter().zip(cand.iter()) {
        for (bp, cp) in b.points.iter().zip(c.points.iter()) {
            let d = libm::hypotf(cp.x - bp.x, cp.y - bp.y) * inv_ws;
            struct_sum += d;
            struct_cnt += 1;
        }
    }
    let struct_e = if struct_cnt > 0 {
        (struct_sum / struct_cnt as f32 * 4.0).clamp(0.0, 2.0)
    } else {
        0.5
    };

    let mut x0 = work_size;
    let mut y0 = work_size;
    let mut x1 = 0.0f32;
    let mut y1 = 0.0f32;
    let mut pt_cnt = 0usize;
    let mut inner_cnt = 0usize;
    for st in cand {
        for pt in &st.points {
            x0 = x0.min(pt.x);
            y0 = y0.min(pt.y);
            x1 = x1.max(pt.x);
            y1 = y1.max(pt.y);
            pt_cnt += 1;
        }
    }
    let bw = (x1 - x0).max(1.0);
    let bh = (y1 - y0).max(1.0);
    let cx = 0.5 * (x0 + x1);
    let cy = 0.5 * (y0 + y1);
    for st in cand {
        for pt in &st.points {
            if (pt.x - cx).abs() <= bw * 0.28 && (pt.y - cy).abs() <= bh * 0.28 {
                inner_cnt += 1;
            }
        }
    }
    let zg = inner_cnt as f32 / pt_cnt.max(1) as f32;
    let ar = bw / bh;
    let layout =
        ((zg - target_zhonggong).abs() * 1.6 + (ar - target_aspect).abs() * 0.8).clamp(0.0, 2.0);

    let mut stroke_err = 0.0f32;
    let mut stroke_n = 0usize;
    let token_by_kind = token_priors.and_then(|tp| tp.get("by_stroke_kind"));
    let token_nib = |kind: &str, field: &str| -> Option<(f32, f32, f32)> {
        let stat = token_by_kind?.get(kind)?.get(field)?;
        let n = stat
            .get("sample_count")
            .or_else(|| stat.get("n"))
            .and_then(|x| x.as_f64())
            .unwrap_or(1.0);
        if n <= 0.0 {
            return None;
        }
        if let Some(rate) = stat.get("identified_rate").and_then(|x| x.as_f64()) {
            if rate <= 0.0 {
                return None;
            }
        }
        let median = stat.get("median").and_then(|x| x.as_f64())? as f32;
        let tol = stat
            .get("mad")
            .and_then(|x| x.as_f64())
            .map(|x| x as f32)
            .unwrap_or(0.0);
        let conf = (n / (n + 3.0)).clamp(0.0, 1.0) as f32;
        Some((median, tol, conf))
    };
    if let Some(sp) = style_pack {
        for st in cand {
            let k = stroke_kind_str(st.kind);
            if let Some(dist) = sp.stroke_kind_distributions.get(k) {
                // Measure the actual per-point total width profile (left+right half-widths),
                // not only nominal brush_size; otherwise independent width mutations or
                // geometric profile edits would be invisible to the stroke energy.
                let mut point_widths: Vec<f32> = st
                    .points
                    .iter()
                    .filter_map(|pt| match (pt.width_left, pt.width_right) {
                        (Some(l), Some(r)) => Some(l + r),
                        (Some(l), None) => Some(l * 2.0),
                        (None, Some(r)) => Some(r * 2.0),
                        (None, None) => None,
                    })
                    .collect();
                let w_px = if point_widths.is_empty() {
                    st.brush_size_px
                } else {
                    point_widths.sort_by(|a, b| a.total_cmp(b));
                    point_widths[point_widths.len() / 2]
                };
                let w_em = w_px * inv_ws * 1000.0;
                // Dead-zone distribution energy: natural variation inside the observed
                // [q10, q90] interval is free; only departures beyond it are penalized.
                let interval_gap = |value: f32, q10: f32, q90: f32, slack: f32| -> f32 {
                    let (lo, hi) = if q10 <= q90 { (q10, q90) } else { (q90, q10) };
                    let lo = lo - slack * 0.5;
                    let hi = hi + slack * 0.5;
                    if value < lo {
                        lo - value
                    } else if value > hi {
                        value - hi
                    } else {
                        0.0
                    }
                };
                if dist.width_em.sample_count > 0 {
                    let denom = (dist.width_em.mad * 1.4826).max(12.0);
                    let gap = if dist.width_em.q90 > dist.width_em.q10 {
                        interval_gap(w_em, dist.width_em.q10, dist.width_em.q90, denom * 0.25)
                    } else {
                        ((w_em - dist.width_em.median).abs() - denom * 0.35).max(0.0)
                    };
                    stroke_err += (gap / denom).min(2.0) * 0.35;
                }
                if dist.nib_angle_deg.sample_count > 0 {
                    if let Some(ang) = st.points.first().and_then(|p| p.nib_angle_deg) {
                        let d_ang = if dist.nib_angle_deg.q90 > dist.nib_angle_deg.q10 {
                            interval_gap(ang, dist.nib_angle_deg.q10, dist.nib_angle_deg.q90, 2.0)
                        } else {
                            ((ang - dist.nib_angle_deg.median).abs() - 3.0).max(0.0)
                        };
                        stroke_err += (d_ang.min(90.0) / 45.0) * 0.25;
                    }
                }
                if dist.nib_ar.sample_count > 0 {
                    if let Some(nar) = st.points.first().and_then(|p| p.nib_ar) {
                        let d_ar = if dist.nib_ar.q90 > dist.nib_ar.q10 {
                            interval_gap(nar, dist.nib_ar.q10, dist.nib_ar.q90, 0.03)
                        } else {
                            ((nar - dist.nib_ar.median).abs() - 0.02).max(0.0)
                        };
                        stroke_err += d_ar * 0.6;
                    }
                }
                // When the style pack lacks identified nib stats, fall back to real
                // token-prior nib observations (e.g. injected from the master physics
                // prior) so candidate search is actually guided by nib physics.
                if dist.nib_angle_deg.sample_count == 0 {
                    if let Some((med, mad, conf)) = token_nib(k, "nib_angle_deg") {
                        if let Some(ang) = st.points.first().and_then(|p| p.nib_angle_deg) {
                            let d = ((ang - med + 90.0).rem_euclid(180.0) - 90.0).abs();
                            let slack = 3.0 + mad.max(0.0) * 0.5;
                            stroke_err += ((d - slack).max(0.0) / 45.0) * 0.25 * conf;
                        }
                    }
                }
                if dist.nib_ar.sample_count == 0 {
                    if let Some((med, mad, conf)) = token_nib(k, "nib_ar") {
                        if med > 0.05 {
                            if let Some(nar) = st.points.first().and_then(|p| p.nib_ar) {
                                let slack = 0.02 + mad.max(0.0) * 0.5;
                                stroke_err += ((nar - med).abs() - slack).max(0.0) * 0.6 * conf;
                            }
                        }
                    }
                }
                // length_em and arc_chord_ratio were harvested but previously never scored.
                if st.points.len() >= 2 {
                    let mut arc = 0.0f32;
                    for w in st.points.windows(2) {
                        arc += libm::hypotf(w[1].x - w[0].x, w[1].y - w[0].y);
                    }
                    let first = &st.points[0];
                    let last = &st.points[st.points.len() - 1];
                    let chord = libm::hypotf(last.x - first.x, last.y - first.y).max(1e-3);
                    let len_em = arc * inv_ws * 1000.0;
                    if dist.length_em.sample_count > 0 && dist.length_em.median > 1.0 {
                        let tol = (dist.length_em.mad * 1.4826).max(12.0);
                        let gap = if dist.length_em.q90 > dist.length_em.q10 {
                            interval_gap(len_em, dist.length_em.q10, dist.length_em.q90, tol)
                        } else {
                            ((len_em - dist.length_em.median).abs() - tol).max(0.0)
                        };
                        stroke_err += (gap / tol).min(2.0) * 0.25;
                    }
                    if dist.arc_chord_ratio.sample_count > 0 && dist.arc_chord_ratio.median > 0.0 {
                        let ratio = arc / chord;
                        let tol = (dist.arc_chord_ratio.mad * 1.4826).max(0.05);
                        let gap = if dist.arc_chord_ratio.q90 > dist.arc_chord_ratio.q10 {
                            interval_gap(
                                ratio,
                                dist.arc_chord_ratio.q10,
                                dist.arc_chord_ratio.q90,
                                tol,
                            )
                        } else {
                            ((ratio - dist.arc_chord_ratio.median).abs() - tol).max(0.0)
                        };
                        stroke_err += (gap / tol).min(2.0) * 0.20;
                    }
                }
                // Advanced 44-d per-kind log-width Legendre shape residual (coeff 1..4).
                if let Some(arr) = token_priors
                    .and_then(|tp| tp.get("advanced"))
                    .and_then(|a| a.get("by_stroke_kind"))
                    .and_then(|m| m.get(k))
                    .and_then(|v| v.get("log_width_legendre"))
                    .and_then(|v| v.as_array())
                {
                    if arr.len() >= 5 {
                        if let Some(cur) = stroke_log_width_legendre(st) {
                            for ci in 1..5 {
                                let stat = &arr[ci];
                                let n = stat
                                    .get("n")
                                    .or_else(|| stat.get("sample_count"))
                                    .and_then(|x| x.as_f64())
                                    .unwrap_or(0.0);
                                if n <= 0.0 {
                                    continue;
                                }
                                let Some(tgt) = stat.get("median").and_then(|x| x.as_f64()) else {
                                    continue;
                                };
                                let mad =
                                    stat.get("mad").and_then(|x| x.as_f64()).unwrap_or(0.2) as f32;
                                let tol = (mad * 1.4826).max(0.15);
                                let gap = ((cur[ci] - tgt as f32).abs() - tol * 0.5).max(0.0);
                                let conf = (n / (n + 50.0)) as f32;
                                stroke_err += (gap / tol).min(2.0) * 0.12 * conf;
                            }
                        }
                    }
                }
                stroke_n += 1;
            }
        }
    }
    let stroke = if stroke_n > 0 {
        (stroke_err / stroke_n as f32).clamp(0.0, 2.0)
    } else {
        0.12
    };

    let mut rad_err = 0.0f32;
    let mut rad_n = 0usize;
    if let Some(sp) = style_pack {
        let mut by_slot: BTreeMap<u8, (f32, f32, f32, f32)> = BTreeMap::new();
        for st in cand {
            let e = by_slot
                .entry(st.component_slot)
                .or_insert((work_size, work_size, 0.0, 0.0));
            for p in &st.points {
                e.0 = e.0.min(p.x);
                e.1 = e.1.min(p.y);
                e.2 = e.2.max(p.x);
                e.3 = e.3.max(p.y);
            }
        }
        for (slot, (sx0, sy0, sx1, sy1)) in by_slot {
            if let Some(sdist) = sp.slot_distributions.get(&slot) {
                if sdist.width_ratio.sample_count > 0 {
                    let wr = (sx1 - sx0).max(1.0) / bw;
                    let hr = (sy1 - sy0).max(1.0) / bh;
                    rad_err += (wr - sdist.width_ratio.median).abs()
                        + (hr - sdist.height_ratio.median).abs();
                    rad_n += 1;
                }
            }
        }
    }
    // Retrieval prototype geometry enters radical energy even when L1 skeleton exists.
    if let Some(rp) = retrieval_prior {
        let mut groups: BTreeMap<u8, Vec<usize>> = BTreeMap::new();
        for (i, st) in cand.iter().enumerate() {
            if st.component_slot != 255 {
                groups.entry(st.component_slot).or_default().push(i);
            }
        }
        for (slot, idxs) in groups {
            let Some(p) = rp.slots.get(&slot) else {
                continue;
            };
            let mut gx0 = f32::INFINITY;
            let mut gy0 = f32::INFINITY;
            let mut gx1 = f32::NEG_INFINITY;
            let mut gy1 = f32::NEG_INFINITY;
            let mut cnt = 0usize;
            let mut sum_x = 0.0f32;
            let mut sum_y = 0.0f32;
            let mut sum_w = 0.0f32;
            for &i in &idxs {
                for pt in &cand[i].points {
                    gx0 = gx0.min(pt.x);
                    gy0 = gy0.min(pt.y);
                    gx1 = gx1.max(pt.x);
                    gy1 = gy1.max(pt.y);
                    sum_x += pt.x;
                    sum_y += pt.y;
                    cnt += 1;
                    let w = match (pt.width_left, pt.width_right) {
                        (Some(l), Some(r)) => l + r,
                        (Some(l), None) => l * 2.0,
                        (None, Some(r)) => r * 2.0,
                        (None, None) => cand[i].brush_size_px,
                    };
                    sum_w += w;
                }
            }
            if cnt < 2 || gx1 <= gx0 || gy1 <= gy0 {
                continue;
            }
            let gbw = (gx1 - gx0).max(1.0);
            let gbh = (gy1 - gy0).max(1.0);
            let gcx = (sum_x / cnt as f32 - gx0) / gbw;
            let gcy = (sum_y / cnt as f32 - gy0) / gbh;
            let gsx = (idxs
                .iter()
                .flat_map(|&i| cand[i].points.iter())
                .map(|pt| ((pt.x - gx0) / gbw - gcx).powi(2))
                .sum::<f32>()
                / cnt as f32)
                .sqrt()
                .max(0.05);
            let gsy = (idxs
                .iter()
                .flat_map(|&i| cand[i].points.iter())
                .map(|pt| ((pt.y - gy0) / gbh - gcy).powi(2))
                .sum::<f32>()
                / cnt as f32)
                .sqrt()
                .max(0.05);
            let gwr = ((sum_w / cnt as f32) / gbw.max(gbh)).max(0.01);
            let err = (gcx - p.cx).abs()
                + (gcy - p.cy).abs()
                + 0.5 * (gsx - p.sx).abs()
                + 0.5 * (gsy - p.sy).abs()
                + 0.3 * (gwr / p.width_ratio.max(0.01)).ln().abs();
            rad_err += err * p.weight.clamp(0.05, 1.0);
            rad_n += 1;
        }
    }
    let radical = if rad_n > 0 {
        (rad_err / rad_n as f32).clamp(0.0, 2.0)
    } else {
        0.08
    };

    let mut smooth_sum = 0.0f32;
    let mut smooth_n = 0usize;
    for st in cand {
        for w in st.points.windows(3) {
            let ax = w[1].x - w[0].x;
            let ay = w[1].y - w[0].y;
            let bx = w[2].x - w[1].x;
            let by = w[2].y - w[1].y;
            let la = libm::hypotf(ax, ay);
            let lb = libm::hypotf(bx, by);
            if la > 1e-3 && lb > 1e-3 {
                let cos_t = ((ax * bx + ay * by) / (la * lb)).clamp(-1.0, 1.0);
                smooth_sum += 1.0 - cos_t;
                smooth_n += 1;
            }
        }
    }
    let smooth = if smooth_n > 0 {
        (smooth_sum / smooth_n as f32).clamp(0.0, 2.0)
    } else {
        0.0
    };

    let morphology = morphology_prior.map(|p| morphology_energy(p, cand, work_size));
    let total = weights.struct_e * struct_e
        + weights.layout * layout
        + weights.stroke * stroke
        + weights.radical * radical
        + weights.smooth * smooth
        + weights.morphology * morphology.unwrap_or(0.0);
    let target_gap_px =
        (work_size * (0.045 + 0.04 * (1.0 - target_zhonggong.clamp(0.3, 0.9)))).max(2.0);
    let interlock_val = compute_interlock_energy(cand, work_size, target_gap_px);
    let whitespace_val = compute_whitespace_energy(cand, work_size);
    let total = total + weights.interlock * interlock_val + weights.whitespace * whitespace_val;
    StyleEnergyBreakdown {
        struct_e,
        layout,
        stroke,
        radical,
        smooth,
        morphology,
        interlock: Some(interlock_val),
        whitespace: Some(whitespace_val),
        total,
    }
}

/// 对未见新字执行多起点 5 项能量风格迁移求解，返回标准 `PlateIr`（`kind: "style_fit"`, `accepted: null`）与预览墨图。
pub fn style_fit(req: &StyleFitRequest) -> StyleFitOutput {
    let t_style_fit_start = std::time::Instant::now();
    let work_size = req.work_size_px.clamp(64, 512);
    let ws_f = work_size as f32;
    let num_cand = req.num_candidates.clamp(1, 6);
    let script = normalize_script_name(&req.script);
    let master_id = req
        .resolved_master()
        .or_else(|| req.style_pack.as_ref().and_then(|sp| sp.master.clone()));
    let dna = resolve_master_style_dna(&script, master_id.as_deref());
    let radical_available = req
        .retrieval
        .as_ref()
        .and_then(|r| r.get("radical_available"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let morphology = req
        .morphology_prior
        .as_ref()
        .and_then(MorphologyPrior::from_json);
    let energy_weights = parse_style_weights(
        req.weights.as_ref(),
        radical_available,
        morphology.is_some(),
    );
    let morphology_transfer = if energy_weights.morphology > 1e-6 {
        morphology.as_ref()
    } else {
        None
    };
    let token_priors = req.token_priors.as_ref();
    let physics_prior = parse_physics_prior(req);
    let retrieval_prior = parse_retrieval_geometry_prior(req.retrieval.as_ref());
    // Sample-size / quality gate: low-sample style packs or very low quality digests must
    // not be transferred at full strength. Large-sample packs keep trust ~= 1.0.
    let style_trust = req
        .style_pack
        .as_ref()
        .map(|sp| {
            let mut t = 1.0f32;
            if sp.low_sample {
                t *= 0.65;
            }
            if sp.effective_sample_size > 0.0 && sp.effective_sample_size < 50.0 {
                t *= (sp.effective_sample_size / 50.0).clamp(0.35, 1.0);
            }
            if sp.quality_mean_confidence > 0.0 && sp.quality_mean_confidence < 0.50 {
                t *= 0.75;
            }
            t.clamp(0.35, 1.0)
        })
        .unwrap_or(1.0);
    let style_strength = req.style_strength.clamp(0.0, 1.5) * style_trust;
    let material_prior_scale = (energy_weights.material / 0.087).clamp(0.0, 1.0);

    let base_mat = FittedMaterialParams {
        paper_kind: "xuan_half".to_string(),
        brush_name: "maobi-jianhao".to_string(),
        size_scale: 1.0,
        water_load: 0.45,
        tip_ink: 0.88,
        belly_ink: 0.72,
        dry_edge_crispness: 0.35,
        ink_floor_luma: 0.0,
        stiffness: physics_prior.stiffness.map(|v| v.clamp(0.15, 0.95)),
        rebound_speed: physics_prior.rebound_speed.map(|v| v.clamp(0.20, 0.98)),
        split_threshold: physics_prior.split_threshold.map(|v| v.clamp(0.18, 0.65)),
        water_capacity_mul: physics_prior
            .water_capacity_mul
            .map(|v| v.clamp(0.55, 1.85)),
        tip_sharpness: physics_prior.tip_sharpness.map(|v| v.clamp(0.30, 0.98)),
        depletion_scale: physics_prior.depletion_scale.map(|v| v.clamp(0.05, 1.50)),
    };
    let mat_blend = style_strength.clamp(0.0, 1.0);
    let mat = if let Some(ref sp) = req.style_pack {
        if mat_blend <= 1e-4 {
            base_mat
        } else {
            let fm = &sp.material.fitted_material;
            // 笔画宽已在 apply_style_params 中由 stroke_kind_distributions.width_em 迁移；
            // 此处仅对 size_scale 做有界微调（[0.88, 1.12]）并按 style_strength 线性混合，
            // 避免将拟合阶段的材质倍率（常达 1.5..2.2）叠乘到未见字上导致 1.75× 膨胀与 strength 语义反转。
            let target_size_scale = fm.size_scale.clamp(0.88, 1.12);
            let target_water = fm.water_load.clamp(0.15, 0.90);
            let target_tip = fm.tip_ink.clamp(0.25, 1.0);
            let target_belly = fm.belly_ink.clamp(0.20, 0.95);
            let target_crisp = fm.dry_edge_crispness.clamp(0.0, 1.0);
            FittedMaterialParams {
                paper_kind: fm.paper_kind.clone(),
                brush_name: fm.brush_name.clone(),
                size_scale: base_mat.size_scale
                    + (target_size_scale - base_mat.size_scale) * mat_blend,
                water_load: base_mat.water_load + (target_water - base_mat.water_load) * mat_blend,
                tip_ink: base_mat.tip_ink + (target_tip - base_mat.tip_ink) * mat_blend,
                belly_ink: base_mat.belly_ink + (target_belly - base_mat.belly_ink) * mat_blend,
                dry_edge_crispness: base_mat.dry_edge_crispness
                    + (target_crisp - base_mat.dry_edge_crispness) * mat_blend,
                ink_floor_luma: 0.0,
                stiffness: base_mat.stiffness,
                rebound_speed: base_mat.rebound_speed,
                split_threshold: base_mat.split_threshold,
                water_capacity_mul: base_mat.water_capacity_mul,
                tip_sharpness: base_mat.tip_sharpness,
                depletion_scale: base_mat.depletion_scale,
            }
        }
    } else {
        base_mat
    };

    let target_zg = req
        .style_pack
        .as_ref()
        .filter(|sp| sp.zhonggong_ratio.sample_count > 0)
        .map(|sp| sp.zhonggong_ratio.median)
        .unwrap_or_else(|| (0.34f32 + 0.14 * dna.structure.spacing_evenness).clamp(0.20, 0.65));
    let target_ar = req
        .style_pack
        .as_ref()
        .filter(|sp| sp.aspect_ratio.sample_count > 0)
        .map(|sp| sp.aspect_ratio.median)
        .unwrap_or_else(|| (1.0 / dna.structure.aspect_ratio.max(0.5)).clamp(0.65, 1.35));

    let resolved_text = req.resolved_text().to_string();
    let chars: Vec<char> = resolved_text
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let plate_id = format!(
        "style_fit_{}_{}",
        script,
        master_id.as_deref().unwrap_or("generic")
    );
    let config_hash = sha256_hex(
        format!(
            "style_fit|{}|{}|{}|{}|{}|{:.3}",
            resolved_text,
            script,
            master_id.as_deref().unwrap_or(""),
            work_size,
            req.seed,
            req.style_strength
        )
        .as_bytes(),
    );

    let export_meta = IrExportMeta {
        plate_id: plate_id.clone(),
        image_path: "<style-fit:unseen>".to_string(),
        image_sha256: sha256_hex(resolved_text.as_bytes()),
        image_width: work_size,
        image_height: work_size,
        layout_mode: "single_char".to_string(),
        script_variant: script.clone(),
        master_id: master_id.clone(),
        work_id: req.style_pack.as_ref().map(|sp| sp.style_id.clone()),
        provenance_grade: "unseen_style_fit".to_string(),
        crop_manifest_id: None,
        seed: req.seed,
        run_id: format!("style_fit_{}", req.seed),
        commit: option_env!("YANSHI_GIT_COMMIT")
            .unwrap_or("next")
            .to_string(),
        created_at: "1970-01-01T00:00:00Z".to_string(),
        config_fingerprint: config_hash.clone(),
        fit_round: 0,
        compute_real_replay_hash: true,
        kind: "style_fit".to_string(),
    };

    // 融合 mogu `material_bounds`（仅在 style_strength > 0 时生效，保证 style_strength == 0 为严格恒等基线）
    let mut mat = mat;
    if style_strength > 1e-4 {
        if let Some(ref mb) = req.material_bounds {
            let extract_mid = |key: &str| -> Option<f32> {
                let v = mb.get(key)?;
                if let Some(n) = v.as_f64() {
                    return Some(n as f32);
                }
                if let Some(med) = v.get("median").and_then(|x| x.as_f64()) {
                    return Some(med as f32);
                }
                if let Some(arr) = v.as_array() {
                    if arr.len() == 2 {
                        let a = arr[0].as_f64()?;
                        let b = arr[1].as_f64()?;
                        return Some(((a + b) * 0.5) as f32);
                    }
                }
                None
            };
            let blend =
                |cur: f32, target: f32| -> f32 { cur + (target - cur) * material_prior_scale };
            if let Some(v) = extract_mid("water_load") {
                mat.water_load = blend(mat.water_load, v.clamp(0.05, 1.0)).clamp(0.05, 1.0);
            }
            if let Some(v) = extract_mid("size_scale") {
                mat.size_scale = blend(mat.size_scale, v.clamp(0.4, 2.0)).clamp(0.4, 2.0);
            }
            if let Some(v) = extract_mid("tip_ink") {
                mat.tip_ink = blend(mat.tip_ink, v.clamp(0.1, 1.0)).clamp(0.1, 1.0);
            }
            if let Some(v) = extract_mid("belly_ink") {
                mat.belly_ink = blend(mat.belly_ink, v.clamp(0.1, 1.0)).clamp(0.1, 1.0);
            }
            if let Some(v) = extract_mid("dry_edge_crispness") {
                mat.dry_edge_crispness =
                    blend(mat.dry_edge_crispness, v.clamp(0.0, 1.0)).clamp(0.0, 1.0);
            }
        }
    }

    // 将 StylePackIr.radical_prototypes 转换为 HarvestedRadicalPrototype，真正参与候选骨架生成
    // （style_strength == 0 时保持纯基线骨架，不注入风格包偏旁原型）
    let harvested_radicals: Vec<crate::hanzi_skeleton::HarvestedRadicalPrototype> = req
        .style_pack
        .as_ref()
        .filter(|_| style_strength > 1e-4)
        .map(|sp| {
            sp.radical_prototypes
                .iter()
                .filter(|rp| !rp.canonical_centerlines_em.is_empty())
                .map(|rp| {
                    let mut x0 = f32::INFINITY;
                    let mut y0 = f32::INFINITY;
                    let mut x1 = f32::NEG_INFINITY;
                    let mut y1 = f32::NEG_INFINITY;
                    for cl in &rp.canonical_centerlines_em {
                        for p in cl {
                            x0 = x0.min(p[0]);
                            y0 = y0.min(p[1]);
                            x1 = x1.max(p[0]);
                            y1 = y1.max(p[1]);
                        }
                    }
                    let rw_raw = x1 - x0;
                    let rh_raw = y1 - y0;
                    // Degenerate single-axis components (e.g. a lone horizontal stroke) must map
                    // to the slot center on that axis instead of collapsing onto the top/left edge.
                    let norm_axis = |v: f32, lo: f32, span: f32| -> f32 {
                        if span > 1e-3 {
                            (v - lo) / span
                        } else {
                            0.5
                        }
                    };
                    let strokes_norm: Vec<Vec<[f32; 2]>> = rp
                        .canonical_centerlines_em
                        .iter()
                        .map(|cl| {
                            cl.iter()
                                .map(|p| [norm_axis(p[0], x0, rw_raw), norm_axis(p[1], y0, rh_raw)])
                                .collect()
                        })
                        .collect();
                    let med_w = rp
                        .canonical_widths_em
                        .iter()
                        .copied()
                        .fold(0.0f32, |a, b| a + b)
                        / rp.canonical_widths_em.len().max(1) as f32;
                    let stroke_width_ratios: Vec<f32> = rp
                        .canonical_widths_em
                        .iter()
                        .map(|&w| {
                            if med_w > 1e-3 {
                                (w / med_w).clamp(0.4, 2.5)
                            } else {
                                1.0
                            }
                        })
                        .collect();
                    crate::hanzi_skeleton::HarvestedRadicalPrototype {
                        source_char: '字',
                        component_slot: rp.component_slot,
                        structure_kind: crate::hanzi_skeleton::StructureKind::LeftRight,
                        stroke_kinds: rp
                            .stroke_kinds
                            .iter()
                            .map(|k| crate::callig_fit_ir::parse_stroke_kind(k))
                            .collect(),
                        strokes_norm,
                        entry_styles: Vec::new(),
                        exit_styles: Vec::new(),
                        mean_heng_tilt_deg: 0.0,
                        stroke_width_ratios,
                        aspect_ratio: (rh_raw.max(20.0) / rw_raw.max(20.0)).clamp(0.25, 4.0),
                        width_ratio: (rw_raw.max(20.0) / 1000.0).clamp(0.05, 0.85),
                        source_iou: 0.85,
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let init_presets: [(&str, StyleCandidateParams); 6] = [
        (
            "canonical_balanced",
            StyleCandidateParams {
                scale_x: 1.0,
                scale_y: 1.0,
                width_mul: 1.0,
                nib_angle_deg: 45.0,
                nib_ar: 0.62,
                arch_px: 0.0,
                slant_deg: 0.0,
                contrast: 0.12,
            },
        ),
        (
            "tight_zhonggong",
            StyleCandidateParams {
                scale_x: 0.88,
                scale_y: 1.09,
                width_mul: 1.08,
                nib_angle_deg: 54.0,
                nib_ar: 0.52,
                arch_px: 2.8,
                slant_deg: -7.5,
                contrast: 0.26,
            },
        ),
        (
            "expansive_open",
            StyleCandidateParams {
                scale_x: 1.11,
                scale_y: 0.92,
                width_mul: 0.92,
                nib_angle_deg: 35.0,
                nib_ar: 0.72,
                arch_px: -2.4,
                slant_deg: 7.5,
                contrast: 0.10,
            },
        ),
        (
            "slender_sharp",
            StyleCandidateParams {
                scale_x: 0.92,
                scale_y: 1.08,
                width_mul: 0.88,
                nib_angle_deg: 52.0,
                nib_ar: 0.52,
                arch_px: 1.6,
                slant_deg: -6.5,
                contrast: 0.28,
            },
        ),
        (
            "bold_monumental",
            StyleCandidateParams {
                scale_x: 1.04,
                scale_y: 1.02,
                width_mul: 1.15,
                nib_angle_deg: 43.0,
                nib_ar: 0.72,
                arch_px: 0.5,
                slant_deg: 6.5,
                contrast: 0.24,
            },
        ),
        (
            "flowing_arch",
            StyleCandidateParams {
                scale_x: 0.98,
                scale_y: 1.00,
                width_mul: 1.00,
                nib_angle_deg: 38.0,
                nib_ar: 0.58,
                arch_px: 2.0,
                slant_deg: -2.0,
                contrast: 0.16,
            },
        ),
    ];

    let mut glyphs = Vec::new();
    let mut preview_inks = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut total_eval_iters = 0usize;

    for (ci, ch) in chars.iter().enumerate() {
        let ch_str = ch.to_string();
        // 繁体/异体输入若内置表未精确收录而回退到简体或正体，必须显式告警而非静默替换。
        if !crate::hanzi_skeleton::has_exact_hanzi_record(*ch) {
            let alt = crate::script_topology::resolve_orthodox_variant_char(*ch);
            let alt = if alt == *ch {
                crate::script_topology::resolve_variant_char(*ch)
            } else {
                alt
            };
            if alt != *ch && crate::hanzi_skeleton::has_exact_hanzi_record(alt) {
                let simplified = crate::script_topology::resolve_variant_char(*ch);
                let label = if simplified != *ch {
                    format!("fallback_to_simplified: {ch}->{simplified}")
                } else {
                    format!("fallback_to_variant: {ch}->{alt}")
                };
                if !warnings.iter().any(|w| w == &label) {
                    warnings.push(label);
                }
            }
        }
        let plan_req = PlanCalligraphyStrokesRequest {
            text: ch_str.clone(),
            script: script.clone(),
            master: master_id.clone(),
            practice_mode: None,
            material_override: None,
            canvas_w: ws_f,
            canvas_h: ws_f,
            layout_mode: Some("single_char".to_string()),
            format: None,
            char_size_px: Some(ws_f * 0.84),
            origin_x: None,
            origin_y: None,
            include_airborne: false,
            sample_step_px: Some((ws_f / 28.0).max(2.0)),
            seed: req.seed.wrapping_add(ci as u64 * 7919),
            colophon_text: None,
            colophon_script: None,
            enable_inter_char_qiansi: None,
            blend_masters: None,
            dna_override: None,
            column_spacing_px: None,
            row_spacing_px: None,
            target_box: None,
            enable_intra_char_qiansi: None,
            dip_every_n_chars: None,
            script_variant: req.variant.clone(),
            harvested_radicals: harvested_radicals.clone(),
            taming: None,
            rhythm: None,
        };
        let plan = plan_calligraphy_strokes(&plan_req);
        let mut base_strokes: Vec<PlannedStroke> = plan
            .characters
            .first()
            .map(|c| c.strokes.clone())
            .unwrap_or_default();
        // L1 大类骨架先验优先于内置字形表：既让 mogu 海量真迹骨架驱动迁移，也补齐内置表外字符。
        if let Some(prior) = req.skeleton_prior.as_ref() {
            let prior_strokes = strokes_from_skeleton_prior(prior, ws_f);
            if !prior_strokes.is_empty() {
                base_strokes = prior_strokes;
            }
        }
        // Fallback: compose from retrieved master radical prototype geometry when no L1 prior exists.
        if base_strokes.is_empty() {
            if let Some(ret) = req.retrieval.as_ref() {
                let proto_strokes = strokes_from_retrieval_geometry(ret, ws_f);
                if !proto_strokes.is_empty() {
                    base_strokes = proto_strokes;
                }
            }
        }
        if base_strokes.is_empty() {
            warnings.push(format!(
                "character '{ch}' has no skeleton_prior strokes and is outside the built-in skeleton table; skipped"
            ));
            continue;
        }

        let mut solved: Vec<(&str, Vec<PlannedStroke>, StyleEnergyBreakdown, f32, usize)> =
            Vec::with_capacity(init_presets.len());
        // 所有预设都参与竞争，再按能量截取 num_candidates；避免 num_candidates<6 时
        // 后几个预设永远不会被求值。
        for &(init_name, mut params) in init_presets.iter() {
            // 为每个候选预设锚定差异化的目标中宫与高宽比偏置，防止坐标下降把所有候选拉回同一姿态极小点
            let (preset_zg_mul, preset_ar_mul) = match init_name {
                "tight_zhonggong" => (0.86f32, 1.14f32),
                "expansive_open" => (1.14f32, 0.88f32),
                "slender_sharp" => (0.90f32, 1.18f32),
                "bold_monumental" => (1.08f32, 0.92f32),
                "flowing_arch" => (0.96f32, 1.04f32),
                _ => (1.0f32, 1.0f32),
            };
            let cand_target_zg = (target_zg * preset_zg_mul).clamp(0.32, 0.92);
            let cand_target_ar = (target_ar * preset_ar_mul).clamp(0.65, 1.65);
            let mut best_strokes = apply_style_params(
                &base_strokes,
                params,
                ws_f,
                req.style_pack.as_ref(),
                token_priors,
                style_strength,
            );
            if let Some(mp) = morphology_transfer {
                apply_morphology_transfer(&mut best_strokes, mp, ws_f, style_strength);
                let max_style_brush = (ws_f * 0.085).clamp(4.0, 32.0);
                for st in &mut best_strokes {
                    st.brush_size_px = st.brush_size_px.clamp(0.4, max_style_brush);
                }
            }
            apply_retrieval_slot_prior(
                &mut best_strokes,
                retrieval_prior.as_ref(),
                ws_f,
                style_strength,
            );
            apply_physics_runtime_prior(
                &mut best_strokes,
                &physics_prior,
                req.style_pack.as_ref(),
                ws_f,
                style_strength,
            );
            if style_strength > 1e-4 {
                if let Some(sp) = req.style_pack.as_ref() {
                    apply_role_posture_and_organs(&mut best_strokes, ws_f, sp, style_strength);
                }
                let gap_px =
                    (ws_f * (0.045 + 0.04 * (1.0 - cand_target_zg.clamp(0.3, 0.9)))).max(2.0);
                optimize_component_interlock(&mut best_strokes, ws_f, gap_px);
                apply_gauss_seidel_topology_lock(&base_strokes, &mut best_strokes, ws_f);
            }
            let mut best_e = evaluate_style_energy(
                &base_strokes,
                &best_strokes,
                ws_f,
                req.style_pack.as_ref(),
                &energy_weights,
                cand_target_zg,
                cand_target_ar,
                morphology.as_ref(),
                token_priors,
                retrieval_prior.as_ref(),
            );
            let init_total = best_e.total;
            let mut eval_steps = 1usize;
            // 两轮由粗到细坐标下降（1.0x -> 0.5x 步长）
            for &step_scale in &[1.0f32, 0.5f32] {
                for &(dsx, dsy, dw, da) in &[
                    (0.03, 0.0, 0.0, 0.0),
                    (-0.03, 0.0, 0.0, 0.0),
                    (0.0, 0.03, 0.0, 0.0),
                    (0.0, -0.03, 0.0, 0.0),
                    (0.0, 0.0, 0.06, 0.0),
                    (0.0, 0.0, -0.06, 0.0),
                    (0.0, 0.0, 0.0, 4.0),
                    (0.0, 0.0, 0.0, -4.0),
                ] {
                    let mut cand_p = params;
                    cand_p.scale_x = (cand_p.scale_x + dsx * step_scale).clamp(0.82, 1.18);
                    cand_p.scale_y = (cand_p.scale_y + dsy * step_scale).clamp(0.82, 1.18);
                    cand_p.width_mul = (cand_p.width_mul + dw * step_scale).clamp(0.72, 1.35);
                    cand_p.nib_angle_deg =
                        (cand_p.nib_angle_deg + da * step_scale).rem_euclid(180.0);
                    let mut cand_st = apply_style_params(
                        &base_strokes,
                        cand_p,
                        ws_f,
                        req.style_pack.as_ref(),
                        token_priors,
                        style_strength,
                    );
                    if let Some(mp) = morphology_transfer {
                        apply_morphology_transfer(&mut cand_st, mp, ws_f, style_strength);
                        let max_style_brush = (ws_f * 0.085).clamp(4.0, 32.0);
                        for st in &mut cand_st {
                            st.brush_size_px = st.brush_size_px.clamp(0.4, max_style_brush);
                        }
                    }
                    apply_retrieval_slot_prior(
                        &mut cand_st,
                        retrieval_prior.as_ref(),
                        ws_f,
                        style_strength,
                    );
                    apply_physics_runtime_prior(
                        &mut cand_st,
                        &physics_prior,
                        req.style_pack.as_ref(),
                        ws_f,
                        style_strength,
                    );
                    let cand_e = evaluate_style_energy(
                        &base_strokes,
                        &cand_st,
                        ws_f,
                        req.style_pack.as_ref(),
                        &energy_weights,
                        cand_target_zg,
                        cand_target_ar,
                        morphology.as_ref(),
                        token_priors,
                        retrieval_prior.as_ref(),
                    );
                    eval_steps += 1;
                    if cand_e.total + 1e-4 < best_e.total {
                        params = cand_p;
                        best_e = cand_e;
                        best_strokes = cand_st;
                    }
                }
            }
            solved.push((init_name, best_strokes, best_e, init_total, eval_steps));
        }

        solved.sort_by(|a, b| a.2.total.total_cmp(&b.2.total));

        for (rank, (init_name, strokes, energy, init_total, eval_steps)) in
            solved.into_iter().take(num_cand).enumerate()
        {
            let cand_seed = req
                .seed
                .wrapping_add((ci as u64) * 1009 + (rank as u64) * 97);
            // Keep the legacy render path for synthesized crops: the style-fit
            // width profiles and sparse-sample material are not yet compatible with
            // the calligraphy render branch (verified as dry hollow streaks on real kai).
            // Physics ink gradients / continuous bristle parameters remain consumed
            // by energy and material priors, but are not forwarded as renderer overrides.
            let render_ink = render_strokes_to_ink_map(&strokes, &mat, work_size, cand_seed);
            let glyph_id = format!("{plate_id}_g{ci:03}_c{rank:02}");
            let actual_strokes_n = strokes.len();
            let fc = FittedCharResult {
                expected_strokes: base_strokes.len(),
                ch: ch_str.clone(),
                topology_source: "style_fit_prior".to_string(),
                crop_box: CharCropBox {
                    x: 0,
                    y: 0,
                    w: work_size,
                    h: work_size,
                    col: 0,
                    row: 0,
                },
                source_to_work: SourceToWorkAffine::from_crop(
                    CharCropBox {
                        x: 0,
                        y: 0,
                        w: work_size,
                        h: work_size,
                        col: 0,
                        row: 0,
                    },
                    work_size,
                ),
                target_stats: compute_ink_image_stats(&render_ink, work_size as usize),
                warm_start_metrics: FitLossMetrics {
                    total_loss: init_total,
                    ..FitLossMetrics::default()
                },
                post_material_metrics: FitLossMetrics::default(),
                final_metrics: FitLossMetrics {
                    total_loss: energy.total,
                    ..FitLossMetrics::default()
                },
                iterations: eval_steps,
                strokes,
                target_work_ink: render_ink.clone(),
                warm_work_ink: Vec::new(),
                final_work_ink: render_ink.clone(),
            };
            let mat_ir = MaterialIr {
                fitted_material: mat.clone(),
                fitted_nib_angle_deg: None,
                fitted_nib_ar: None,
                side_brush_ratio: 0.0,
                confidence: (1.0 / (1.0 + energy.total)).clamp(0.1, 0.95),
                carrier_obs: None,
                bristle_physics: None,
            };
            let (mut gir, _res) = export_glyph_ir_and_residual(
                &fc,
                ci * num_cand + rank,
                &script,
                work_size,
                &mat_ir,
                &export_meta,
            );
            gir.glyph_id = glyph_id.clone();
            gir.quality.accepted = None;
            // 无真迹目标图：严禁输出 target==pred 自比虚高指标（soft_iou≈1.0），改标记 target_free_prior 并以风格能量度量
            gir.quality.evaluation_kind = Some("target_free_prior".to_string());
            let topo_count_ok = gir.quality.metrics.topology_count_ok;
            let white_ratio = gir.quality.metrics.internal_white_ratio;
            let topo_ok = gir.quality.metrics.topology_ok;
            gir.quality.metrics = crate::callig_fit_ir::QualityMetricsIr {
                total_loss: energy.total,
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
                expected_strokes: base_strokes.len(),
                actual_strokes: actual_strokes_n,
                topology_count_ok: topo_count_ok,
                internal_white_ratio: white_ratio,
                topology_ok: topo_ok,
            };
            gir.quality.confidence = (1.0 / (1.0 + energy.total)).clamp(0.1, 0.95);
            gir.provenance.warm_start_loss = init_total;
            gir.provenance.final_loss = energy.total;
            gir.provenance.iterations = eval_steps;
            total_eval_iters += eval_steps;

            let cand_idx = glyphs.len();
            gir.style_candidate = Some(StyleCandidateMeta {
                candidate_id: format!("c{rank:02}"),
                initializer: init_name.to_string(),
                energy,
                render_preview: Some(format!("cand_{cand_idx:03}/render.png")),
                constraints_satisfied: energy.total < 1.2,
            });
            glyphs.push(gir);
            preview_inks.push((glyph_id, work_size, render_ink));
        }
    }

    let plate_ir = PlateIr {
        ir_version: CALLIG_IR_VERSION.to_string(),
        kind: "style_fit".to_string(),
        producer: IrProducer {
            system: "yanshi-fit".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            commit: export_meta.commit.clone(),
            run_id: export_meta.run_id.clone(),
            seed: req.seed,
            config_hash,
            created_at: export_meta.created_at.clone(),
        },
        source: IrSource {
            plate_id,
            image_path: export_meta.image_path,
            image_sha256: export_meta.image_sha256,
            width: work_size,
            height: work_size,
            script: script.clone(),
            script_variant: script.clone(),
            layout_mode: "single_char".to_string(),
            master_id,
            work_id: export_meta.work_id,
            provenance_grade: "unseen_style_fit".to_string(),
            crop_manifest_id: None,
        },
        material: MaterialIr {
            fitted_material: mat,
            fitted_nib_angle_deg: None,
            fitted_nib_ar: None,
            side_brush_ratio: 0.0,
            confidence: 0.75,
            carrier_obs: None,
            bristle_physics: None,
        },
        plate_stats: PlateStatsIr {
            mean_final_loss: if glyphs.is_empty() {
                0.0
            } else {
                glyphs
                    .iter()
                    .map(|g| g.quality.metrics.total_loss)
                    .sum::<f32>()
                    / glyphs.len() as f32
            },
            mean_final_iou: 0.0,
            mean_final_l1: 0.0,
            outer_evaluations: 0,
            total_inner_iterations: total_eval_iters,
            elapsed_ms: t_style_fit_start.elapsed().as_millis() as u64,
        },
        timing: None,
        warnings,
        glyphs,
    };

    StyleFitOutput {
        plate_ir,
        preview_inks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn robust_stat_rejects_outliers_and_computes_neff() {
        let samples = vec![
            (10.0, 1.0),
            (10.2, 1.0),
            (9.8, 1.0),
            (10.1, 1.0),
            (9.9, 1.0),
            (100.0, 1.0),
        ];
        let stat = compute_robust_stat(&samples);
        assert_eq!(stat.rejected_outliers, 1);
        assert_eq!(stat.sample_count, 5);
        assert!((stat.median - 10.0).abs() < 0.25);
        assert!((stat.n_eff - 5.0).abs() < 1e-3);
        assert!(stat.q10 <= stat.median && stat.median <= stat.q90);
    }

    #[test]
    fn style_fit_produces_ranked_candidates_with_null_accepted() {
        let req = StyleFitRequest {
            text: "永".to_string(),
            script: "kaishu".to_string(),
            master: Some("yanti".to_string()),
            num_candidates: 3,
            work_size_px: 64,
            seed: 42,
            ..StyleFitRequest::default()
        };
        let out = style_fit(&req);
        assert_eq!(out.plate_ir.kind, "style_fit");
        assert_eq!(out.plate_ir.glyphs.len(), 3);
        assert_eq!(out.preview_inks.len(), 3);
        let mut prev_e = -1.0f32;
        for g in &out.plate_ir.glyphs {
            assert_eq!(g.quality.accepted, None);
            assert_eq!(
                g.quality.evaluation_kind.as_deref(),
                Some("target_free_prior")
            );
            // 严禁 target==pred 自比虚高 soft_iou=1.0
            assert!(g.quality.metrics.soft_iou < 0.01);
            let meta = g.style_candidate.as_ref().expect("style_candidate present");
            assert!(meta.energy.total >= prev_e - 1e-5);
            prev_e = meta.energy.total;
        }
    }

    #[test]
    fn style_fit_accepts_mogu_request_schema_and_rejects_unknown_fields() {
        let mogu_json = r#"{
            "schema_version": "style-fit-request/1.0",
            "char": "永",
            "script": "kaishu",
            "master_id": "yanti",
            "variant": "standard",
            "weights": {"structure": 1.0},
            "material_bounds": {"water_load": [0.3, 0.5], "size_scale": 1.05},
            "num_candidates": 2,
            "work_size_px": 64,
            "seed": 7
        }"#;
        let req: StyleFitRequest = serde_json::from_str(mogu_json).expect("mogu request parses");
        assert_eq!(req.resolved_text(), "永");
        assert_eq!(req.resolved_master().as_deref(), Some("yanti"));
        let out = style_fit(&req);
        assert_eq!(out.plate_ir.glyphs.len(), 2);
        assert!((out.plate_ir.material.fitted_material.water_load - 0.4).abs() < 1e-3);

        let bad_json = r#"{"text": "永", "unknown_typo_field": 123}"#;
        assert!(serde_json::from_str::<StyleFitRequest>(bad_json).is_err());
    }

    #[test]
    fn style_fit_skips_missing_chars_with_warning_instead_of_empty_strokes() {
        let req = StyleFitRequest {
            text: "𠀀".to_string(),
            script: "kaishu".to_string(),
            num_candidates: 2,
            work_size_px: 64,
            seed: 1,
            ..StyleFitRequest::default()
        };
        let out = style_fit(&req);
        assert!(out.plate_ir.glyphs.is_empty());
        assert!(!out.plate_ir.warnings.is_empty());
    }

    #[test]
    fn harvest_aggregates_authentic_plates_and_rejects_synthetic_style_fit() {
        let req = StyleFitRequest {
            text: "永大".to_string(),
            script: "kaishu".to_string(),
            master: Some("yanti".to_string()),
            num_candidates: 1,
            work_size_px: 64,
            seed: 99,
            ..StyleFitRequest::default()
        };
        let synth_plate = style_fit(&req).plate_ir;
        // 默认 harvest 必须拒绝 kind=style_fit 合成结果
        let rejected_sp =
            aggregate_plates_to_style_pack(std::slice::from_ref(&synth_plate), "synth_check");
        assert_eq!(rejected_sp.accepted_glyphs, 0);
        assert!(!rejected_sp.warnings.is_empty());

        // 模拟真实真迹 plate_fit + authentic 才纳入统计
        let mut p1 = synth_plate;
        p1.kind = "plate_fit".to_string();
        p1.source.provenance_grade = "authentic".to_string();
        for g in &mut p1.glyphs {
            g.quality.accepted = Some(true);
            g.quality.metrics.soft_iou = 0.82;
            g.quality.metrics.total_loss = 0.14;
        }
        let sp = aggregate_plates_to_style_pack(&[p1], "yanti_demo");
        assert_eq!(sp.schema_version, STYLE_PACK_SCHEMA_VERSION);
        assert_eq!(sp.accepted_glyphs, 2);
        assert!(sp.n_eff > 1.5);
        assert!(!sp.stroke_kind_distributions.is_empty());
        assert!(!sp.radical_prototypes.is_empty());
    }
    #[test]
    fn style_fit_accepts_full_mogu_v1_contract_with_dual_fields_and_short_script() {
        let mogu_json = r#"{
            "schema_version": "style-fit-request/1.0",
            "text": "永",
            "char": "永",
            "master": "yanti",
            "master_id": "yanti",
            "script": "kai",
            "style_pack": null,
            "variant": "auto",
            "num_candidates": 2,
            "allow_imitation": false,
            "provenance_versions": {"skeleton_version": "2.0.0", "style_pack_version": "none"},
            "weights": {"radical": 0.25, "stroke": 0.35, "struct": 0.25, "material": 0.15},
            "skeleton_prior": {"chars": ["永"], "strokes": [
                {"index": 1, "kind": "dian", "slot": 1, "width_mean_em": 36.0,
                 "centerline_mean_em": [[430, 100], [470, 180], [500, 240]]},
                {"index": 2, "kind": "heng", "slot": 0, "width_mean_em": 28.0,
                 "centerline_mean_em": [[200, 430], [500, 410], [800, 420]]},
                {"index": 3, "kind": "shu", "slot": 1, "width_mean_em": 30.0,
                 "centerline_mean_em": [[470, 240], [470, 500], [465, 860]]}
            ]},
            "token_priors": {"by_stroke_kind": {"heng": {"width_mean_em": {"median": 30.0}, "constraint_weight": 0.8}}},
            "material_bounds": {"water_load": {"median": 0.42, "min": 0.25, "max": 0.6}},
            "retrieval": {"radical_available": true, "prototypes": []},
            "work_size_px": 64,
            "seed": 7,
            "request_sha256": "deadbeef"
        }"#;
        let req: StyleFitRequest =
            serde_json::from_str(mogu_json).expect("full mogu v1 request parses");
        assert_eq!(req.resolved_text(), "永");
        assert_eq!(req.resolved_master().as_deref(), Some("yanti"));
        assert_eq!(req.request_sha256.as_deref(), Some("deadbeef"));
        let out = style_fit(&req);
        assert_eq!(out.plate_ir.glyphs.len(), 2);
        // script normalized to full yanshi name and skeleton_prior strokes actually consumed (3 strokes)
        assert_eq!(out.plate_ir.source.script, "kaishu");
        assert_eq!(out.plate_ir.glyphs[0].strokes.len(), 3);
        assert_eq!(out.plate_ir.glyphs[0].strokes[0].kind, "dian");
    }

    #[test]
    fn style_fit_skeleton_prior_enables_char_outside_builtin_table() {
        let req: StyleFitRequest = serde_json::from_str(
            r#"{
                "text": "𠀀",
                "script": "kaishu",
                "num_candidates": 1,
                "work_size_px": 64,
                "skeleton_prior": {"strokes": [
                    {"index": 1, "kind": "heng", "slot": 0, "width_mean_em": 40.0,
                     "centerline_mean_em": [[100, 300], [500, 300], [900, 300]]}
                ]}
            }"#,
        )
        .unwrap();
        let out = style_fit(&req);
        assert_eq!(out.plate_ir.glyphs.len(), 1);
        assert_eq!(out.plate_ir.glyphs[0].strokes.len(), 1);
    }

    #[test]
    fn style_fit_ignores_zero_sample_nib_token_placeholders() {
        let req: StyleFitRequest = serde_json::from_str(
            r#"{
                "text": "永",
                "script": "kaishu",
                "num_candidates": 1,
                "work_size_px": 64,
                "style_strength": 0.9,
                "skeleton_prior": {"strokes": [
                    {"index": 1, "kind": "heng", "slot": 0, "width_mean_em": 40.0,
                     "centerline_mean_em": [[100, 300], [500, 300], [900, 300]]}
                ]},
                "token_priors": {"by_stroke_kind": {"heng": {
                    "nib_angle_deg": {"median": 0.0, "mad": 0.0, "sample_count": 0, "identified_rate": 0.0},
                    "nib_ar": {"median": 0.0, "mad": 0.0, "sample_count": 0, "identified_rate": 0.0}
                }}}
            }"#,
        )
        .unwrap();
        let out = style_fit(&req);
        let pt = &out.plate_ir.glyphs[0].strokes[0].centerline.knots[0];
        assert!(
            pt.nib_ar.unwrap_or(0.0) > 0.35,
            "zero-sample nib_ar placeholder must not collapse nib AR: {:?}",
            pt.nib_ar
        );
        assert!(
            pt.nib_angle_deg.unwrap_or(0.0) > 15.0,
            "zero-sample nib_angle placeholder must not collapse nib angle: {:?}",
            pt.nib_angle_deg
        );
    }

    #[test]
    fn style_fit_uses_physics_nib_token_without_style_pack_nib() {
        let req: StyleFitRequest = serde_json::from_str(
            r#"{
                "text": "永",
                "script": "kaishu",
                "num_candidates": 1,
                "work_size_px": 64,
                "style_strength": 0.9,
                "skeleton_prior": {"strokes": [
                    {"index": 1, "kind": "heng", "slot": 0, "width_mean_em": 40.0,
                     "centerline_mean_em": [[100, 300], [500, 300], [900, 300]]}
                ]},
                "token_priors": {"by_stroke_kind": {"heng": {
                    "nib_angle_deg": {"median": 34.0, "mad": 5.0, "sample_count": 200, "identified_rate": 1.0},
                    "nib_ar": {"median": 0.72, "mad": 0.02, "sample_count": 200, "identified_rate": 1.0}
                }}}
            }"#,
        )
        .unwrap();
        let out = style_fit(&req);
        let pt = &out.plate_ir.glyphs[0].strokes[0].centerline.knots[0];
        let ang = pt.nib_angle_deg.unwrap_or(0.0);
        let angle_err = ((ang - 34.0 + 90.0).rem_euclid(180.0) - 90.0).abs();
        assert!(
            angle_err < 8.0,
            "nib angle should track physics token: {ang}"
        );
        assert!(
            (pt.nib_ar.unwrap_or(0.0) - 0.72).abs() < 0.08,
            "nib AR should track physics token: {:?}",
            pt.nib_ar
        );
    }

    #[test]
    fn style_fit_respects_explicit_weights_breakdown() {
        let req: StyleFitRequest = serde_json::from_str(
            r#"{
                "text": "永",
                "script": "kaishu",
                "num_candidates": 1,
                "work_size_px": 64,
                "weights": {"struct": 1.0, "layout": 0.0, "stroke": 0.0, "radical": 0.0, "smooth": 0.0}
            }"#,
        ).unwrap();
        let out = style_fit(&req);
        let e = out.plate_ir.glyphs[0]
            .style_candidate
            .as_ref()
            .unwrap()
            .energy;
        assert!(
            (e.total - e.struct_e).abs() < 1e-4,
            "total={} struct={}",
            e.total,
            e.struct_e
        );
    }

    fn style_pack_with_kind_and_slot() -> serde_json::Value {
        serde_json::json!({
            "schema_version": "callig-style-pack/2.0",
            "style_id": "yanti:kaishu",
            "script": "kaishu",
            "master": "yanti",
            "source_plate_ids": ["p1"],
            "total_glyphs": 12,
            "accepted_glyphs": 12,
            "n_eff": 9.0,
            "zhonggong_ratio": {"median": 0.38, "mad": 0.04, "q10": 0.3, "q90": 0.45, "sample_count": 12, "rejected_outliers": 0, "n_eff": 9.0},
            "aspect_ratio": {"median": 0.95, "mad": 0.05, "q10": 0.85, "q90": 1.05, "sample_count": 12, "rejected_outliers": 0, "n_eff": 9.0},
            "ink_fill_ratio": {"median": 0.25, "mad": 0.03, "q10": 0.2, "q90": 0.32, "sample_count": 12, "rejected_outliers": 0, "n_eff": 9.0},
            "bbox_area_ratio": {"median": 0.6, "mad": 0.05, "q10": 0.5, "q90": 0.7, "sample_count": 12, "rejected_outliers": 0, "n_eff": 9.0},
            "material": {
                "fitted_material": {
                    "brush_name": "langhao", "paper_kind": "xuan_half",
                    "water_load": 0.45, "dry_edge_crispness": 0.3,
                    "ink_floor_luma": 0.0, "tip_ink": 0.88, "belly_ink": 0.72, "size_scale": 1.0
                },
                "fitted_nib_angle_deg": 44.0, "fitted_nib_ar": 0.6,
                "side_brush_ratio": 0.0, "confidence": 0.8
            },
            "stroke_kind_distributions": {
                "heng": {
                    "kind": "heng",
                    "width_em": {"median": 32.0, "mad": 4.0, "q10": 26.0, "q90": 38.0, "sample_count": 12, "rejected_outliers": 0, "n_eff": 9.0},
                    "length_em": {"median": 0.0, "mad": 0.0, "q10": 0.0, "q90": 0.0, "sample_count": 0, "rejected_outliers": 0, "n_eff": 0.0},
                    "nib_angle_deg": {"median": 44.0, "mad": 4.0, "q10": 38.0, "q90": 50.0, "sample_count": 12, "rejected_outliers": 0, "n_eff": 9.0},
                    "nib_ar": {"median": 0.6, "mad": 0.05, "q10": 0.5, "q90": 0.7, "sample_count": 12, "rejected_outliers": 0, "n_eff": 9.0},
                    "dominant_entry_style": "hidden_tip", "dominant_exit_style": "return_tip",
                    "dominant_corner_style": "round", "dominant_edge_mode": "zhongfeng",
                    "chord_angle_deg": {"median": -6.0, "mad": 2.0, "q10": -8.0, "q90": -4.0, "sample_count": 12, "rejected_outliers": 0, "n_eff": 9.0},
                    "arc_chord_ratio": {"median": 1.02, "mad": 0.01, "q10": 1.01, "q90": 1.03, "sample_count": 12, "rejected_outliers": 0, "n_eff": 9.0},
                    "thick_thin_ratio": {"median": 0.65, "mad": 0.05, "q10": 0.6, "q90": 0.7, "sample_count": 12, "rejected_outliers": 0, "n_eff": 9.0},
                    "entry_width_ratio": {"median": 1.25, "mad": 0.05, "q10": 1.2, "q90": 1.3, "sample_count": 12, "rejected_outliers": 0, "n_eff": 9.0},
                    "exit_width_ratio": {"median": 0.75, "mad": 0.05, "q10": 0.7, "q90": 0.8, "sample_count": 12, "rejected_outliers": 0, "n_eff": 9.0}
                }
            },
            "slot_distributions": {
                "0": {
                    "slot": 0,
                    "stroke_count": {"median": 2.0, "mad": 0.5, "q10": 1.0, "q90": 3.0, "sample_count": 10, "rejected_outliers": 0, "n_eff": 8.0},
                    "width_ratio": {"median": 0.30, "mad": 0.02, "q10": 0.27, "q90": 0.33, "sample_count": 10, "rejected_outliers": 0, "n_eff": 8.0},
                    "height_ratio": {"median": 0.55, "mad": 0.03, "q10": 0.5, "q90": 0.6, "sample_count": 10, "rejected_outliers": 0, "n_eff": 8.0},
                    "center_x_em": {"median": 0.0, "mad": 0.0, "q10": 0.0, "q90": 0.0, "sample_count": 0, "rejected_outliers": 0, "n_eff": 0.0},
                    "center_y_em": {"median": 0.0, "mad": 0.0, "q10": 0.0, "q90": 0.0, "sample_count": 0, "rejected_outliers": 0, "n_eff": 0.0}
                }
            },
            "radical_prototypes": []
        })
    }

    #[test]
    fn style_fit_consumes_rich_skeleton_geometry_and_width_profile() {
        let req: StyleFitRequest = serde_json::from_value(serde_json::json!({
            "text": "永",
            "script": "kaishu",
            "num_candidates": 1,
            "work_size_px": 128,
            "skeleton_prior": {"strokes": [{
                "index": 1, "kind": "heng", "slot": 0,
                "entry_style": "hidden_tip", "exit_style": "tapered",
                "width_mean_em": 30.0,
                "centerline_em": [[150, 300], [500, 280], [850, 300]],
                "widths_em": [20.0, 60.0, 15.0]
            }]}
        }))
        .unwrap();
        let out = style_fit(&req);
        let st = &out.plate_ir.glyphs[0].strokes[0];
        assert_eq!(st.entry_style, "hidden_tip");
        assert_eq!(st.exit_style, "tapered");
        assert_eq!(st.centerline_em.len(), 3);
        assert!(st.widths_em.len() >= 3);
        let w_max = st.widths_em.iter().cloned().fold(0.0f32, f32::max);
        let w_min = st.widths_em.iter().cloned().fold(f32::INFINITY, f32::min);
        assert!(
            w_max > w_min * 1.4,
            "width profile should not be uniform: {w_min}..{w_max}"
        );
    }

    #[test]
    fn style_fit_applies_slot_and_chord_style_transfer() {
        let baseline: StyleFitRequest = serde_json::from_value(serde_json::json!({
            "text": "永", "script": "kaishu", "num_candidates": 1, "work_size_px": 128,
            "skeleton_prior": {"strokes": [
                {"index": 1, "kind": "heng", "slot": 0, "width_mean_em": 30.0,
                 "centerline_em": [[100, 200], [500, 200], [900, 200]]}
            ]}
        }))
        .unwrap();
        let styled: StyleFitRequest = serde_json::from_value(serde_json::json!({
            "text": "永", "script": "kaishu", "num_candidates": 1, "work_size_px": 128,
            "style_pack": style_pack_with_kind_and_slot(),
            "skeleton_prior": {"strokes": [
                {"index": 1, "kind": "heng", "slot": 0, "width_mean_em": 30.0,
                 "centerline_em": [[100, 200], [500, 200], [900, 200]]}
            ]}
        }))
        .unwrap();
        let _ = style_fit(&baseline);
        let _ = style_fit(&styled);
        let prior = styled.skeleton_prior.as_ref().unwrap();
        let sp = styled.style_pack.as_ref().unwrap();
        let mut base = strokes_from_skeleton_prior(prior, 128.0);
        let before_x0 = base[0]
            .points
            .iter()
            .map(|p| p.x)
            .fold(f32::INFINITY, f32::min);
        let before_x1 = base[0]
            .points
            .iter()
            .map(|p| p.x)
            .fold(f32::NEG_INFINITY, f32::max);
        let before_dy = (base[0].points.last().unwrap().y - base[0].points[0].y).abs();
        let before_w0 = base[0].points[0].width_left.unwrap_or(0.0);
        let before_w1 = base[0].points.last().unwrap().width_left.unwrap_or(0.0);
        apply_geometric_style_transfer(&mut base, sp, 128.0, 1.0);
        let after_x0 = base[0]
            .points
            .iter()
            .map(|p| p.x)
            .fold(f32::INFINITY, f32::min);
        let after_x1 = base[0]
            .points
            .iter()
            .map(|p| p.x)
            .fold(f32::NEG_INFINITY, f32::max);
        let after_dy = (base[0].points.last().unwrap().y - base[0].points[0].y).abs();
        assert!(
            (after_x1 - after_x0) < (before_x1 - before_x0) * 0.85,
            "slot width transfer should narrow component bbox"
        );
        assert!(
            after_dy > before_dy + 1.0,
            "chord angle transfer should tilt horizontal stroke"
        );
        let after_w0 = base[0].points[0].width_left.unwrap_or(0.0);
        let after_w1 = base[0].points.last().unwrap().width_left.unwrap_or(0.0);
        assert!(
            after_w0 > after_w1,
            "entry/exit width ratios should taper stroke: {after_w0} vs {after_w1}"
        );
        assert!((after_w0 - before_w0).abs() > 0.01 || (after_w1 - before_w1).abs() > 0.01);
    }

    #[test]
    fn style_fit_width_candidates_change_independent_of_geometry_and_deadzone_preserves_spread() {
        let prior: serde_json::Value = serde_json::json!({"strokes": [
            {"index": 1, "kind": "heng", "slot": 0, "width_mean_em": 30.0,
             "centerline_em": [[100, 200], [500, 200], [900, 200]], "widths_em": [24.0, 30.0, 24.0]}
        ]});
        let base = strokes_from_skeleton_prior(&prior, 128.0);
        let sp_json = style_pack_with_kind_and_slot();
        let sp: StylePackIr = serde_json::from_value(sp_json).unwrap();
        let mk_params = |wm: f32| StyleCandidateParams {
            scale_x: 1.0,
            scale_y: 1.0,
            width_mul: wm,
            nib_angle_deg: 44.0,
            nib_ar: 0.6,
            arch_px: 0.0,
            slant_deg: 0.0,
            contrast: 0.0,
        };
        let narrow_s = apply_style_params(&base, mk_params(0.80), 128.0, Some(&sp), None, 1.0);
        let inside_s = apply_style_params(&base, mk_params(1.0), 128.0, Some(&sp), None, 1.0);
        let wide_s = apply_style_params(&base, mk_params(1.20), 128.0, Some(&sp), None, 1.0);
        // Geometry (centrelines) must be identical for pure width changes.
        for (a, b) in narrow_s[0].points.iter().zip(wide_s[0].points.iter()) {
            assert!((a.x - b.x).abs() < 1e-4 && (a.y - b.y).abs() < 1e-4);
        }
        assert!(wide_s[0].brush_size_px > narrow_s[0].brush_size_px * 1.05);
        let nw = narrow_s[0].points[0].width_left.unwrap_or(0.0);
        let ww = wide_s[0].points[0].width_left.unwrap_or(0.0);
        assert!(
            ww > nw * 1.05,
            "per-point width should follow independent width multiplier: {nw} vs {ww}"
        );

        // A candidate within the observed q10..q90 width/nib interval incurs zero stroke penalty.
        let mut weights = StyleEnergyWeights::default();
        weights.struct_e = 0.0;
        weights.layout = 0.0;
        weights.stroke = 1.0;
        weights.radical = 0.0;
        weights.smooth = 0.0;
        let inside = evaluate_style_energy(
            &base,
            &inside_s,
            128.0,
            Some(&sp),
            &weights,
            0.38,
            1.0,
            None,
            None,
            None,
        );
        assert!(
            inside.stroke <= 1e-4,
            "inside observed interval stroke energy should be zero, got {}",
            inside.stroke
        );
        let mut outside_s = inside_s.clone();
        for p in outside_s[0].points.iter_mut() {
            p.width_left = Some(120.0);
            p.width_right = Some(120.0);
        }
        let outside = evaluate_style_energy(
            &base,
            &outside_s,
            128.0,
            Some(&sp),
            &weights,
            0.38,
            1.0,
            None,
            None,
            None,
        );
        assert!(outside.stroke > inside.stroke);
    }

    #[test]
    fn style_fit_falls_back_to_retrieval_prototype_geometry() {
        let req: StyleFitRequest = serde_json::from_value(serde_json::json!({
            "text": "𠀀",
            "script": "kaishu",
            "num_candidates": 1,
            "work_size_px": 64,
            "skeleton_prior": {"strokes": []},
            "retrieval": {
                "radical_available": true,
                "prototypes": [{
                    "component_id": "水", "slot": "left", "matched_slot": "left", "score": 0.9,
                    "geometry": {"strokes": [{
                        "kind": "dian", "component_slot": "left", "widths_em": [28.0, 34.0],
                        "centerline_em": [[300, 300], [360, 380]]
                    }]}
                }]
            }
        }))
        .unwrap();
        let out = style_fit(&req);
        assert_eq!(out.plate_ir.glyphs.len(), 1);
        assert_eq!(out.plate_ir.glyphs[0].strokes.len(), 1);
        assert_eq!(out.plate_ir.glyphs[0].strokes[0].component_slot, 0);
    }

    #[test]
    fn traditional_xia_keeps_traditional_xingshu_skeleton() {
        let req: StyleFitRequest = serde_json::from_value(serde_json::json!({
            "text": "蝦", "script": "xingshu", "num_candidates": 1, "work_size_px": 128
        }))
        .unwrap();
        let out = style_fit(&req);
        let g = &out.plate_ir.glyphs[0];
        assert!(
            g.strokes.len() >= 10,
            "traditional 蝦 must not collapse to 7-stroke simplified 虾, got {}",
            g.strokes.len()
        );
        assert!(out
            .plate_ir
            .warnings
            .iter()
            .all(|w| !w.contains("fallback_to_simplified: 蝦")));
    }

    #[test]
    fn style_strength_and_candidate_presets_diversify_skeletons() {
        let base = serde_json::json!({
            "text": "永", "script": "xingshu", "num_candidates": 2, "work_size_px": 128,
            "seed": 11, "style_strength": 1.2
        });
        let out = style_fit(&serde_json::from_value::<StyleFitRequest>(base.clone()).unwrap());
        assert_eq!(out.plate_ir.glyphs.len(), 2);
        let a = &out.plate_ir.glyphs[0].strokes;
        let b = &out.plate_ir.glyphs[1].strokes;
        assert_eq!(a.len(), b.len());
        let mut sum = 0.0f32;
        let mut n = 0usize;
        for (sa, sb) in a.iter().zip(b.iter()) {
            for (pa, pb) in sa.centerline_em.iter().zip(sb.centerline_em.iter()) {
                sum += (pa[0] - pb[0]).hypot(pa[1] - pb[1]);
                n += 1;
            }
        }
        let mean_diff = sum / n.max(1) as f32;
        assert!(
            mean_diff > 3.0,
            "candidates should have visibly different pose, mean_diff={mean_diff}"
        );
        let mut strong = base.clone();
        strong["style_strength"] = serde_json::json!(0.0);
        let weak = style_fit(&serde_json::from_value::<StyleFitRequest>(strong).unwrap());
        let wa = &weak.plate_ir.glyphs[0].strokes;
        assert_eq!(wa.len(), a.len());
    }

    #[test]
    fn oversized_style_pack_width_does_not_inflate_unseen_strokes() {
        let sp = style_pack_with_kind_and_slot();
        let mut sp_inflated = sp.clone();
        if let Some(d) = sp_inflated
            .get_mut("stroke_kind_distributions")
            .and_then(|v| v.get_mut("heng"))
        {
            d["width_em"]["median"] = serde_json::json!(46.0);
        }
        let base = serde_json::json!({
            "text": "永", "script": "kaishu", "num_candidates": 1, "work_size_px": 128,
            "skeleton_prior": {"strokes": [
                {"index": 1, "kind": "heng", "slot": 0, "width_mean_em": 30.0,
                 "centerline_em": [[100, 200], [500, 200], [900, 200]]}
            ]}
        });
        let mut styled_normal = base.clone();
        styled_normal["style_pack"] = sp;
        let mut styled = base.clone();
        styled["style_pack"] = sp_inflated;
        let out_normal =
            style_fit(&serde_json::from_value::<StyleFitRequest>(styled_normal).unwrap());
        let out_styled = style_fit(&serde_json::from_value::<StyleFitRequest>(styled).unwrap());
        let wn = out_normal.plate_ir.glyphs[0].strokes[0]
            .width_profile
            .mean_width_em;
        let ws = out_styled.plate_ir.glyphs[0].strokes[0]
            .width_profile
            .mean_width_em;
        assert!(
            ws <= wn * 1.12,
            "pack width 46em vs 32em must stay anchored to prior: {ws} vs {wn}"
        );
    }

    #[test]
    fn fit_ir_reports_topology_count_and_internal_white_fields() {
        let req: StyleFitRequest = serde_json::from_value(serde_json::json!({
            "text": "永", "script": "kaishu", "num_candidates": 1, "work_size_px": 128
        }))
        .unwrap();
        let out = style_fit(&req);
        let m = &out.plate_ir.glyphs[0].quality.metrics;
        assert_eq!(m.expected_strokes, m.actual_strokes);
        assert!(m.topology_count_ok);
    }

    #[test]
    fn style_fit_strength_zero_matches_baseline_and_bounds_high_size_scale_pack() {
        let mut sp = style_pack_with_kind_and_slot();
        sp["material"]["fitted_material"]["size_scale"] = serde_json::json!(2.0);
        let base_req = serde_json::json!({
            "text": "永",
            "script": "kaishu",
            "num_candidates": 1,
            "work_size_px": 128,
            "seed": 42,
            "style_strength": 1.0
        });
        let out_no_pack =
            style_fit(&serde_json::from_value::<StyleFitRequest>(base_req.clone()).unwrap());
        let ink_density = |out: &StyleFitOutput| -> f32 {
            let ink = &out.preview_inks[0].2;
            ink.iter().filter(|&&v| v >= 0.25).count() as f32 / ink.len().max(1) as f32
        };
        let d_base = ink_density(&out_no_pack);

        let mut req_s0 = base_req.clone();
        req_s0["style_pack"] = sp.clone();
        req_s0["style_strength"] = serde_json::json!(0.0);
        let out_s0 = style_fit(&serde_json::from_value::<StyleFitRequest>(req_s0).unwrap());
        let d_s0 = ink_density(&out_s0);

        let mut req_s1 = base_req.clone();
        req_s1["style_pack"] = sp;
        req_s1["style_strength"] = serde_json::json!(1.0);
        let out_s1 = style_fit(&serde_json::from_value::<StyleFitRequest>(req_s1).unwrap());
        let d_s1 = ink_density(&out_s1);

        assert!(
            (d_s0 - d_base).abs() <= d_base * 0.15 + 0.01,
            "style_strength=0.0 with high size_scale pack must match no-pack baseline: d_s0={d_s0:.4}, d_base={d_base:.4}"
        );
        assert!(
            d_s1 <= d_base * 1.35 + 0.02,
            "style_strength=1.0 with size_scale=2.0 pack must not bloat 1.75x: d_s1={d_s1:.4}, d_base={d_base:.4}"
        );
    }

    #[test]
    fn regression_style_strength_zero_parity_and_no_bloat() {
        let ink_ratio = |out: &StyleFitOutput| -> f32 {
            let ink = &out.preview_inks[0].2;
            let dark = ink.iter().filter(|&&v| v > 0.15).count();
            dark as f32 / ink.len().max(1) as f32
        };
        let mut sp_val = style_pack_with_kind_and_slot();
        sp_val["material"]["fitted_material"]["size_scale"] = serde_json::json!(1.85);
        let sp: StylePackIr = serde_json::from_value(sp_val).expect("parse StylePackIr");

        let mut req_base = StyleFitRequest {
            text: "永".to_string(),
            script: "kaishu".to_string(),
            num_candidates: 2,
            work_size_px: 128,
            style_strength: 0.0,
            seed: 42,
            ..StyleFitRequest::default()
        };
        let out_nopack = style_fit(&req_base);
        let r_nopack = ink_ratio(&out_nopack);

        req_base.style_pack = Some(sp);
        let out_s0 = style_fit(&req_base);
        let r_s0 = ink_ratio(&out_s0);
        println!("[V2-style_strength] nopack={r_nopack:.4}, s0={r_s0:.4}");
        assert!(
            (r_s0 - r_nopack).abs() <= 0.015,
            "style_strength=0.0 must match no-pack baseline (nopack={r_nopack:.4}, s0={r_s0:.4})"
        );

        let mut req_s1 = req_base.clone();
        req_s1.style_strength = 1.0;
        let out_s1 = style_fit(&req_s1);
        let r_s1 = ink_ratio(&out_s1);
        println!("[V2-style_strength] s1={r_s1:.4}");
        assert!(
            r_s1 <= r_nopack * 1.45,
            "style_strength=1.0 must not bloat ink > 1.45x baseline (nopack={r_nopack:.4}, s1={r_s1:.4})"
        );
    }

    #[test]
    fn style_fit_consumes_morphology_prior_energy_and_transfer() {
        let base = serde_json::json!({
            "text": "永", "script": "kaishu", "num_candidates": 2,
            "work_size_px": 128, "seed": 42, "style_strength": 1.0
        });
        let out_plain =
            style_fit(&serde_json::from_value::<StyleFitRequest>(base.clone()).unwrap());
        assert!(out_plain.plate_ir.glyphs[0]
            .style_candidate
            .as_ref()
            .unwrap()
            .energy
            .morphology
            .is_none());

        let mut with_prior = base;
        with_prior["morphology_prior"] = serde_json::json!({
            "schema_version": "morphology-prior/1.0",
            "metrics": {
                "entry_tip_ratio_mean": {"mean": 1.45, "var": 0.01, "n": 50, "tolerance": 0.20, "weight": 0.9},
                "exit_tip_ratio_mean": {"mean": 0.55, "var": 0.01, "n": 50, "tolerance": 0.20, "weight": 0.9},
                "pointed_tip_ratio": {"mean": 0.55, "tolerance": 0.20, "weight": 0.7},
                "square_turn_ratio": {"mean": 0.75, "tolerance": 0.18, "weight": 0.9},
                "ink_tone_mean": {"mean": 0.84, "tolerance": 0.2, "weight": 0.5}
            },
            "layout_hints": {"char_gap_ratio": 0.23}
        });
        let out_m = style_fit(&serde_json::from_value::<StyleFitRequest>(with_prior).unwrap());
        let cand = out_m.plate_ir.glyphs[0].style_candidate.as_ref().unwrap();
        let morph_e = cand
            .energy
            .morphology
            .expect("morphology energy must be reported");
        assert!((0.0..=1.0).contains(&morph_e));
        // weights are renormalized over 6 terms and morphology contributes to total.
        let w = parse_style_weights(None, false, true);
        assert!((w.morphology - 0.12 / 1.12).abs() < 1e-4);
        let summed = w.struct_e * cand.energy.struct_e
            + w.layout * cand.energy.layout
            + w.stroke * cand.energy.stroke
            + w.radical * cand.energy.radical
            + w.smooth * cand.energy.smooth
            + w.morphology * morph_e;
        assert!((summed - cand.energy.total).abs() < 1e-4);
        // explicit weights from mogu payload are honored.
        let w_explicit = parse_style_weights(
            Some(&serde_json::json!({
                "radical": 0.4, "stroke": 0.3, "struct": 0.2,
                "material": 0.1, "morphology": 0.2
            })),
            true,
            true,
        );
        assert!((w_explicit.morphology - 0.2 / 1.45).abs() < 1e-4);
        assert!(w_explicit.morphology > w_explicit.smooth);
        // transfer changed the candidate width profile relative to the no-prior run.
        let w_plain = out_plain.plate_ir.glyphs[0].strokes[0]
            .width_profile
            .mean_width_em;
        let w_prior = out_m.plate_ir.glyphs[0].strokes[0]
            .width_profile
            .mean_width_em;
        assert!(
            (w_plain - w_prior).abs() > 1e-4,
            "prior must affect stroke geometry: {w_plain} vs {w_prior}"
        );
    }

    #[test]
    fn morphology_extended_proxy_set_matches_tolerance_variance_and_transfer() {
        use crate::callig_fit_morph::{
            apply_morphology_transfer, extract_morphology, morphology_energy, MorphologyPrior,
        };
        let items = serde_json::json!([
            {"kind": "heng", "component_slot": 0,
             "centerline_em": [[100, 100], [200, 110], [500, 100], [800, 105]],
             "widths_em": [12, 18, 15, 12]},
            {"kind": "shu", "component_slot": 0,
             "centerline_em": [[500, 100], [505, 300], [500, 500], [495, 800]],
             "widths_em": [12, 20, 18, 12]},
            {"kind": "na", "component_slot": 1,
             "centerline_em": [[500, 460], [650, 620], [780, 760], [880, 900]],
             "widths_em": [14, 24, 20, 10]}
        ]);
        let strokes = build_planned_strokes_from_items(items.as_array().unwrap(), 128.0, 0);
        let feats = extract_morphology(&strokes, 128.0);
        for k in [
            "transition_pair_count",
            "main_stroke_position",
            "main_stroke_y_norm",
            "entry_angle_abs_mean_deg",
            "exit_angle_abs_mean_deg",
            "curvature_deg_per_1000",
            "connected_pair_count",
            "ligature_length_mean",
            "ligature_turn_angle_mean_deg",
            "turn_max_angle_mean_deg",
            "turn_mean_angle_deg",
            "component_count",
            "component_area_entropy",
            "max_component_area_ratio",
            "centroid_offset_x",
            "centroid_offset_y",
        ] {
            assert!(
                feats.contains_key(k),
                "missing extended morphology metric: {k}"
            );
        }

        let cur_entry = feats["entry_tip_ratio_mean"];
        let target = cur_entry + 0.25;
        let mk = |var: f64| {
            MorphologyPrior::from_json(&serde_json::json!({"metrics": {
                "entry_tip_ratio_mean": {"mean": target, "var": var, "tolerance": 0.20, "weight": 0.9}
            }})).unwrap()
        };
        let e_narrow = morphology_energy(&mk(0.0001), &strokes, 128.0);
        let e_wide = morphology_energy(&mk(0.40), &strokes, 128.0);
        assert!(
            e_wide < e_narrow,
            "wider variance must widen effective tolerance: {e_wide} vs {e_narrow}"
        );

        let move_prior = MorphologyPrior::from_json(&serde_json::json!({"metrics": {
            "pressure_peak_index_mean": {"mean": 0.92, "var": 0.001, "tolerance": 0.15, "weight": 0.7},
            "pressure_rise_ratio_mean": {"mean": 1.35, "var": 0.001, "tolerance": 0.20, "weight": 0.5},
            "max_stroke_ratio": {"mean": 0.80, "var": 0.001, "tolerance": 0.06, "weight": 0.6}
        }})).unwrap();
        let mut moved = strokes.clone();
        apply_morphology_transfer(&mut moved, &move_prior, 128.0, 1.0);
        let after = extract_morphology(&moved, 128.0);
        assert!(after["pressure_peak_index_mean"] > feats["pressure_peak_index_mean"]);
        assert!(after["max_stroke_ratio"] > feats["max_stroke_ratio"]);
    }

    #[test]
    fn style_fit_all_six_presets_compete_and_anchor_names_match() {
        let req: StyleFitRequest = serde_json::from_value(serde_json::json!({
            "text": "永", "script": "kaishu", "num_candidates": 6,
            "work_size_px": 64, "seed": 7, "style_strength": 1.0
        }))
        .unwrap();
        let out = style_fit(&req);
        assert_eq!(out.plate_ir.glyphs.len(), 6);
        let mut names: Vec<&str> = out
            .plate_ir
            .glyphs
            .iter()
            .map(|g| g.style_candidate.as_ref().unwrap().initializer.as_str())
            .collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 6);
        assert!(names.contains(&"bold_monumental"));
        assert!(names.contains(&"flowing_arch"));
    }

    #[test]
    fn p0_interlock_whitespace_organs_and_posture_cage_work() {
        let mk_prior = |x0_a: f32, x1_a: f32, x0_b: f32, x1_b: f32| {
            serde_json::json!({
                "strokes": [
                    {
                        "index": 1,
                        "kind": "heng",
                        "slot": 0,
                        "width_mean_em": 46.0,
                        "centerline_mean_em": [[x0_a, 500.0], [(x0_a + x1_a) * 0.5, 500.0], [x1_a, 500.0]]
                    },
                    {
                        "index": 2,
                        "kind": "heng",
                        "slot": 1,
                        "width_mean_em": 46.0,
                        "centerline_mean_em": [[x0_b, 500.0], [(x0_b + x1_b) * 0.5, 500.0], [x1_b, 500.0]]
                    }
                ]
            })
        };
        let overlapping = strokes_from_skeleton_prior(&mk_prior(160.0, 500.0, 480.0, 840.0), 128.0);
        let separated = strokes_from_skeleton_prior(&mk_prior(120.0, 390.0, 520.0, 860.0), 128.0);
        let e_overlap = compute_interlock_energy(&overlapping, 128.0, 6.0);
        let e_sep = compute_interlock_energy(&separated, 128.0, 6.0);
        assert!(
            e_overlap > e_sep,
            "overlapping={e_overlap} should exceed separated={e_sep}"
        );

        let ws_e = compute_whitespace_energy(&separated, 128.0);
        assert!(ws_e.is_finite() && ws_e >= 0.0);

        let sp = StylePackIr {
            schema_version: STYLE_PACK_SCHEMA_VERSION.to_string(),
            style_id: "test".to_string(),
            script: "kaishu".to_string(),
            master: Some("m".to_string()),
            source_plate_ids: vec![],
            total_glyphs: 5,
            accepted_glyphs: 5,
            n_eff: 5.0,
            zhonggong_ratio: RobustStat::default(),
            aspect_ratio: RobustStat::default(),
            ink_fill_ratio: RobustStat::default(),
            bbox_area_ratio: RobustStat::default(),
            optical_centroid_x: RobustStat::default(),
            optical_centroid_y: RobustStat::default(),
            shrinkage_weights: BTreeMap::new(),
            connection_style: "independent".to_string(),
            low_sample: false,
            sample_size_tier: String::new(),
            effective_sample_size: 0.0,
            quality_mean_confidence: 0.0,
            material: MaterialIr {
                fitted_material: FittedMaterialParams::default(),
                fitted_nib_angle_deg: None,
                fitted_nib_ar: None,
                side_brush_ratio: 0.0,
                confidence: 0.9,
                carrier_obs: None,
                bristle_physics: None,
            },
            stroke_kind_distributions: BTreeMap::new(),
            slot_distributions: BTreeMap::new(),
            radical_prototypes: vec![],
            stroke_role_distributions: BTreeMap::new(),
            organ_prototypes: vec![OrganPrototypeIr {
                organ_class: "entry".to_string(),
                stroke_kind: "heng".to_string(),
                style_label: "square".to_string(),
                delta_uv: vec![[0.0, 0.0], [1.0, 0.0]],
                width_left_ratio: vec![1.6, 1.3, 1.1, 1.0, 1.0, 1.0],
                width_right_ratio: vec![1.5, 1.2, 1.1, 1.0, 1.0, 1.0],
                nib_angle_deg: 45.0,
                sample_count: 5,
            }],
            arch_bowing_coeff: None,
            posture_cage: Some(PostureCageIr {
                tl: [0.05, 0.0],
                tr: [-0.05, -0.04],
                br: [0.0, 0.0],
                bl: [0.0, 0.0],
                top_bottom_ratio: 0.9,
                left_right_taper: 1.04,
                global_tilt_deg: -2.5,
                sample_count: 5,
            }),
            warnings: vec![],
            created_at: None,
            input_files: vec![],
        };
        let mut strokes = separated.clone();
        let w0_before = strokes[0].points[0]
            .width_left
            .unwrap_or(strokes[0].brush_size_px * 0.5);
        apply_role_posture_and_organs(&mut strokes, 128.0, &sp, 1.0);
        assert!(strokes[0].points[0].width_left.unwrap() > w0_before);
    }

    #[test]
    fn p1_ink_dip_sawtooth_and_corner_pivot_work() {
        let dark = vec![0.85f32; 64];
        let mid = vec![0.55f32; 64];
        let dry = vec![0.30f32; 64];
        let mults =
            crate::callig_fit::estimate_plate_ink_dip_multipliers(&[dark.clone(), mid, dry, dark]);
        assert_eq!(mults.len(), 4);
        assert!(
            mults[0] > mults[2],
            "fresh dip should exceed dry glyph: {:?}",
            mults
        );
        assert!(mults[3] > mults[2], "redip should rebound: {:?}", mults);

        let zhe_prior = serde_json::json!({
            "strokes": [{
                "index": 1,
                "kind": "zhe",
                "slot": 0,
                "width_mean_em": 45.0,
                "centerline_mean_em": [[160.0, 220.0], [740.0, 220.0], [740.0, 800.0]]
            }]
        });
        let zhe_strokes = strokes_from_skeleton_prior(&zhe_prior, 128.0);
        let corners = crate::callig_fit::detect_compound_stroke_corners(&zhe_strokes[0], 45.0);
        assert!(
            !corners.is_empty(),
            "expected at least one sharp corner in zhe"
        );
    }
}
