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
use crate::hanzi_skeleton::{
    plan_calligraphy_strokes, resolve_master_style_dna, PlanCalligraphyStrokesRequest,
    PlannedStroke,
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
    pub material: MaterialIr,
    pub stroke_kind_distributions: BTreeMap<String, StrokeKindDistribution>,
    pub slot_distributions: BTreeMap<u8, SlotDistribution>,
    pub radical_prototypes: Vec<RadicalPrototypeV2>,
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

/// 将多份 `PlateIr` 稳健聚合为 `StylePackIr`（`harvest` 子命令核心实现）。
pub fn aggregate_plates_to_style_pack(plates: &[PlateIr], style_id: &str) -> StylePackIr {
    let mut source_plate_ids = Vec::with_capacity(plates.len());
    let mut total_glyphs = 0usize;
    let mut accepted_glyphs = 0usize;
    let mut glyph_weights: Vec<f32> = Vec::new();

    let mut zg_samples: Vec<(f32, f32)> = Vec::new();
    let mut ar_samples: Vec<(f32, f32)> = Vec::new();
    let mut fill_samples: Vec<(f32, f32)> = Vec::new();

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

    let mut script = "kaishu".to_string();
    let mut master: Option<String> = None;

    for plate in plates {
        source_plate_ids.push(plate.source.plate_id.clone());
        if script == "kaishu" && !plate.source.script_variant.is_empty() {
            script = plate.source.script_variant.clone();
        }
        if master.is_none() {
            master = plate.source.master_id.clone();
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
            if has_any_accepted && g.quality.accepted == Some(false) {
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

            let mut by_slot: BTreeMap<u8, Vec<&crate::callig_fit_ir::StrokeIr>> = BTreeMap::new();
            for st in &g.strokes {
                by_slot.entry(st.component_slot).or_default().push(st);
                let acc = kind_map.entry(st.kind.clone()).or_insert_with(|| KindAcc {
                    width: Vec::new(),
                    length: Vec::new(),
                    nib_angle: Vec::new(),
                    nib_ar: Vec::new(),
                    entry: BTreeMap::new(),
                    exit: BTreeMap::new(),
                    corner: BTreeMap::new(),
                    edge: BTreeMap::new(),
                });
                acc.width.push((st.width_profile.mean_width_em, w));
                let mut len = 0.0f32;
                for win in st.centerline_em.windows(2) {
                    len += libm::hypotf(win[1][0] - win[0][0], win[1][1] - win[0][1]);
                }
                acc.length.push((len, w));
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
        },
        fitted_nib_angle_deg: None,
        fitted_nib_ar: None,
        side_brush_ratio: 0.0,
        confidence: (n_eff / (n_eff + 3.0)).clamp(0.0, 1.0),
    };

    StylePackIr {
        schema_version: STYLE_PACK_SCHEMA_VERSION.to_string(),
        style_id: style_id.to_string(),
        script,
        master,
        source_plate_ids,
        total_glyphs,
        accepted_glyphs,
        n_eff,
        zhonggong_ratio: compute_robust_stat(&zg_samples),
        aspect_ratio: compute_robust_stat(&ar_samples),
        ink_fill_ratio: compute_robust_stat(&fill_samples),
        material,
        stroke_kind_distributions,
        slot_distributions,
        radical_prototypes,
    }
}

/// `style-fit` 未见新字风格迁移求解请求。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StyleFitRequest {
    pub text: String,
    #[serde(default = "default_style_script")]
    pub script: String,
    #[serde(default)]
    pub master: Option<String>,
    #[serde(default)]
    pub style_pack: Option<StylePackIr>,
    #[serde(default = "default_num_candidates")]
    pub num_candidates: usize,
    #[serde(default = "default_style_work_size")]
    pub work_size_px: u32,
    #[serde(default = "default_style_seed")]
    pub seed: u64,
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
}

fn apply_style_params(
    base: &[PlannedStroke],
    p: StyleCandidateParams,
    work_size: f32,
    style_pack: Option<&StylePackIr>,
) -> Vec<PlannedStroke> {
    let cx = work_size * 0.5;
    let cy = work_size * 0.5;
    let mut out = base.to_vec();
    for st in &mut out {
        let kind_str = stroke_kind_str(st.kind);
        let mut kind_w_mul = p.width_mul;
        let mut target_ang = p.nib_angle_deg;
        let mut target_ar = p.nib_ar;
        if let Some(sp) = style_pack {
            if let Some(dist) = sp.stroke_kind_distributions.get(kind_str) {
                if dist.width_em.sample_count > 0 && dist.width_em.median > 1.0 {
                    let cur_em = (st.brush_size_px / work_size) * 1000.0;
                    if cur_em > 1.0 {
                        let ratio = (dist.width_em.median / cur_em).clamp(0.65, 1.55);
                        kind_w_mul *= 0.55 + 0.45 * ratio;
                    }
                }
                if dist.nib_angle_deg.sample_count > 0 {
                    target_ang = 0.5 * target_ang + 0.5 * dist.nib_angle_deg.median;
                }
                if dist.nib_ar.sample_count > 0 {
                    target_ar = 0.5 * target_ar + 0.5 * dist.nib_ar.median;
                }
                st.entry_style = dist.dominant_entry_style.clone();
                st.exit_style = dist.dominant_exit_style.clone();
                st.corner_style = dist.dominant_corner_style.clone();
                st.edge_mode = dist.dominant_edge_mode.clone();
            }
        }
        st.brush_size_px = (st.brush_size_px * kind_w_mul).clamp(1.5, work_size * 0.25);
        let n = st.points.len();
        for (i, pt) in st.points.iter_mut().enumerate() {
            let t = if n > 1 {
                i as f32 / (n - 1) as f32
            } else {
                0.0
            };
            let arch = libm::sinf(t * core::f32::consts::PI) * p.arch_px;
            pt.x = (cx + (pt.x - cx) * p.scale_x).clamp(2.0, work_size - 3.0);
            pt.y = (cy + (pt.y - cy) * p.scale_y - arch).clamp(2.0, work_size - 3.0);
            pt.nib_angle_deg = Some(target_ang.rem_euclid(180.0));
            pt.nib_ar = Some(target_ar.clamp(0.30, 1.0));
        }
    }
    out
}

fn evaluate_style_energy(
    base: &[PlannedStroke],
    cand: &[PlannedStroke],
    work_size: f32,
    style_pack: Option<&StylePackIr>,
    target_zhonggong: f32,
    target_aspect: f32,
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
    if let Some(sp) = style_pack {
        for st in cand {
            let k = stroke_kind_str(st.kind);
            if let Some(dist) = sp.stroke_kind_distributions.get(k) {
                let w_em = st.brush_size_px * inv_ws * 1000.0;
                if dist.width_em.sample_count > 0 {
                    let denom = (dist.width_em.mad * 1.4826).max(12.0);
                    stroke_err += ((w_em - dist.width_em.median).abs() / denom).min(2.0) * 0.35;
                }
                if dist.nib_angle_deg.sample_count > 0 {
                    if let Some(ang) = st.points.first().and_then(|p| p.nib_angle_deg) {
                        let d_ang = (ang - dist.nib_angle_deg.median).abs().min(90.0);
                        stroke_err += (d_ang / 45.0) * 0.25;
                    }
                }
                if dist.nib_ar.sample_count > 0 {
                    if let Some(nar) = st.points.first().and_then(|p| p.nib_ar) {
                        stroke_err += (nar - dist.nib_ar.median).abs() * 0.6;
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

    let total = 0.30 * struct_e + 0.25 * layout + 0.25 * stroke + 0.10 * radical + 0.10 * smooth;
    StyleEnergyBreakdown {
        struct_e,
        layout,
        stroke,
        radical,
        smooth,
        total,
    }
}

/// 对未见新字执行多起点 5 项能量风格迁移求解，返回标准 `PlateIr`（`kind: "style_fit"`, `accepted: null`）与预览墨图。
pub fn style_fit(req: &StyleFitRequest) -> StyleFitOutput {
    let work_size = req.work_size_px.clamp(64, 512);
    let ws_f = work_size as f32;
    let num_cand = req.num_candidates.clamp(1, 6);
    let master_id = req
        .master
        .clone()
        .or_else(|| req.style_pack.as_ref().and_then(|sp| sp.master.clone()));
    let dna = resolve_master_style_dna(&req.script, master_id.as_deref());

    let mat = if let Some(ref sp) = req.style_pack {
        let fm = &sp.material.fitted_material;
        FittedMaterialParams {
            paper_kind: fm.paper_kind.clone(),
            brush_name: fm.brush_name.clone(),
            size_scale: fm.size_scale.clamp(0.5, 2.2),
            water_load: fm.water_load.clamp(0.15, 0.90),
            tip_ink: fm.tip_ink.clamp(0.25, 1.0),
            belly_ink: fm.belly_ink.clamp(0.20, 0.95),
            dry_edge_crispness: fm.dry_edge_crispness.clamp(0.0, 1.0),
            ink_floor_luma: 0.0,
        }
    } else {
        FittedMaterialParams {
            paper_kind: "xuan_half".to_string(),
            brush_name: "maobi-jianhao".to_string(),
            size_scale: 1.0,
            water_load: 0.45,
            tip_ink: 0.88,
            belly_ink: 0.72,
            dry_edge_crispness: 0.35,
            ink_floor_luma: 0.0,
        }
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

    let chars: Vec<char> = req.text.chars().filter(|c| !c.is_whitespace()).collect();
    let plate_id = format!(
        "style_fit_{}_{}",
        req.script,
        master_id.as_deref().unwrap_or("generic")
    );
    let config_hash = sha256_hex(
        format!(
            "style_fit|{}|{}|{}|{}|{}",
            req.text,
            req.script,
            master_id.as_deref().unwrap_or(""),
            work_size,
            req.seed
        )
        .as_bytes(),
    );

    let export_meta = IrExportMeta {
        plate_id: plate_id.clone(),
        image_path: "<style-fit:unseen>".to_string(),
        image_sha256: sha256_hex(req.text.as_bytes()),
        image_width: work_size,
        image_height: work_size,
        layout_mode: "single_char".to_string(),
        script_variant: req.script.clone(),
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
    };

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
            },
        ),
        (
            "tight_zhonggong",
            StyleCandidateParams {
                scale_x: 0.94,
                scale_y: 1.03,
                width_mul: 1.06,
                nib_angle_deg: 48.0,
                nib_ar: 0.56,
                arch_px: 1.2,
            },
        ),
        (
            "expansive_open",
            StyleCandidateParams {
                scale_x: 1.05,
                scale_y: 0.97,
                width_mul: 0.94,
                nib_angle_deg: 40.0,
                nib_ar: 0.68,
                arch_px: -0.8,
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
            },
        ),
    ];

    let mut glyphs = Vec::new();
    let mut preview_inks = Vec::new();

    for (ci, ch) in chars.iter().enumerate() {
        let ch_str = ch.to_string();
        let plan_req = PlanCalligraphyStrokesRequest {
            text: ch_str.clone(),
            script: req.script.clone(),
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
            script_variant: None,
            harvested_radicals: Vec::new(),
            taming: None,
            rhythm: None,
        };
        let plan = plan_calligraphy_strokes(&plan_req);
        let base_strokes: Vec<PlannedStroke> = plan
            .characters
            .first()
            .map(|c| c.strokes.clone())
            .unwrap_or_default();

        let mut solved: Vec<(&str, Vec<PlannedStroke>, StyleEnergyBreakdown)> =
            Vec::with_capacity(num_cand);
        for &(init_name, mut params) in init_presets.iter().take(num_cand) {
            let mut best_strokes =
                apply_style_params(&base_strokes, params, ws_f, req.style_pack.as_ref());
            let mut best_e = evaluate_style_energy(
                &base_strokes,
                &best_strokes,
                ws_f,
                req.style_pack.as_ref(),
                target_zg,
                target_ar,
            );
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
                cand_p.scale_x = (cand_p.scale_x + dsx).clamp(0.82, 1.18);
                cand_p.scale_y = (cand_p.scale_y + dsy).clamp(0.82, 1.18);
                cand_p.width_mul = (cand_p.width_mul + dw).clamp(0.72, 1.35);
                cand_p.nib_angle_deg = (cand_p.nib_angle_deg + da).rem_euclid(180.0);
                let cand_st =
                    apply_style_params(&base_strokes, cand_p, ws_f, req.style_pack.as_ref());
                let cand_e = evaluate_style_energy(
                    &base_strokes,
                    &cand_st,
                    ws_f,
                    req.style_pack.as_ref(),
                    target_zg,
                    target_ar,
                );
                if cand_e.total + 1e-4 < best_e.total {
                    params = cand_p;
                    best_e = cand_e;
                    best_strokes = cand_st;
                }
            }
            solved.push((init_name, best_strokes, best_e));
        }

        solved.sort_by(|a, b| a.2.total.total_cmp(&b.2.total));

        for (rank, (init_name, strokes, energy)) in solved.into_iter().enumerate() {
            let cand_seed = req
                .seed
                .wrapping_add((ci as u64) * 1009 + (rank as u64) * 97);
            let render_ink = render_strokes_to_ink_map(&strokes, &mat, work_size, cand_seed);
            let glyph_id = format!("{plate_id}_g{ci:03}_c{rank:02}");
            let fc = FittedCharResult {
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
                warm_start_metrics: FitLossMetrics::default(),
                post_material_metrics: FitLossMetrics::default(),
                final_metrics: FitLossMetrics::default(),
                iterations: 8,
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
                confidence: 0.75,
            };
            let (mut gir, _res) = export_glyph_ir_and_residual(
                &fc,
                ci * num_cand + rank,
                &req.script,
                work_size,
                &mat_ir,
                &export_meta,
            );
            gir.glyph_id = glyph_id.clone();
            gir.quality.accepted = None;
            gir.style_candidate = Some(StyleCandidateMeta {
                candidate_id: format!("c{rank:02}"),
                initializer: init_name.to_string(),
                energy,
                render_preview: Some(format!("glyphs/{}/render.png", ci * num_cand + rank)),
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
            script: req.script.clone(),
            script_variant: req.script.clone(),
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
        },
        plate_stats: PlateStatsIr {
            mean_final_loss: 0.0,
            mean_final_iou: 0.0,
            mean_final_l1: 0.0,
            outer_evaluations: 0,
            total_inner_iterations: glyphs.len() * 8,
            elapsed_ms: 0,
        },
        timing: None,
        warnings: Vec::new(),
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
            style_pack: None,
            num_candidates: 3,
            work_size_px: 64,
            seed: 42,
        };
        let out = style_fit(&req);
        assert_eq!(out.plate_ir.kind, "style_fit");
        assert_eq!(out.plate_ir.glyphs.len(), 3);
        assert_eq!(out.preview_inks.len(), 3);
        let mut prev_e = -1.0f32;
        for g in &out.plate_ir.glyphs {
            assert_eq!(g.quality.accepted, None);
            let meta = g.style_candidate.as_ref().expect("style_candidate present");
            assert!(meta.energy.total >= prev_e - 1e-5);
            prev_e = meta.energy.total;
        }
    }

    #[test]
    fn harvest_aggregates_style_pack_from_plates() {
        let req = StyleFitRequest {
            text: "永大".to_string(),
            script: "kaishu".to_string(),
            master: Some("yanti".to_string()),
            style_pack: None,
            num_candidates: 1,
            work_size_px: 64,
            seed: 99,
        };
        let mut p1 = style_fit(&req).plate_ir;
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
}
