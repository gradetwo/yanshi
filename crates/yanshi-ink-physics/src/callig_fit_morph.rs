//! Stage 2B/3 morphology prior consumption for `style-fit`.
//!
//! `mogu` exports per-category / per-master / per-character morphology statistics
//! (stroke class distribution, length ratios, tip/taper ratios, pressure envelope,
//! stroke connection topology, component layout and char layout).  This module:
//! 1. parses the `morphology_prior.metrics` payload from a style-fit request;
//! 2. derives matching geometric proxies from `PlannedStroke` candidates;
//! 3. returns a dimensionless [0, 1] residual energy for the style-fit optimizer;
//! 4. applies a bounded taper / pressure-envelope transfer so candidates actually move
//!    toward the target morphology instead of only carrying a constant penalty.

use std::collections::{BTreeMap, HashMap};

use crate::callig_fit_ir::stroke_kind_str;
use crate::hanzi_skeleton::PlannedStroke;

#[derive(Clone, Copy, Debug)]
pub struct MorphTarget {
    pub mean: f32,
    pub tolerance: f32,
    pub weight: f32,
}

#[derive(Clone, Debug, Default)]
pub struct MorphologyPrior {
    pub targets: BTreeMap<String, MorphTarget>,
}

impl MorphologyPrior {
    pub fn from_json(v: &serde_json::Value) -> Option<Self> {
        let metrics = v.get("metrics")?.as_object()?;
        let mut targets = BTreeMap::new();
        for (k, val) in metrics {
            let mean = val
                .get("mean")
                .and_then(|x| x.as_f64())
                .map(|x| x as f32)
                .filter(|x| x.is_finite());
            let Some(mean) = mean else { continue };
            let tolerance = val
                .get("tolerance")
                .and_then(|x| x.as_f64())
                .map(|x| x as f32)
                .filter(|x| x.is_finite() && *x > 1e-6)
                .unwrap_or(0.20);
            let weight = val
                .get("weight")
                .and_then(|x| x.as_f64())
                .map(|x| x as f32)
                .filter(|x| x.is_finite() && *x > 0.0)
                .unwrap_or(1.0);
            targets.insert(k.clone(), MorphTarget { mean, tolerance, weight });
        }
        if targets.is_empty() { None } else { Some(Self { targets }) }
    }
}

fn median(vals: &mut [f32]) -> f32 {
    if vals.is_empty() {
        return 1.0;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let m = vals[vals.len() / 2];
    if m.abs() > 1e-6 { m } else { 1.0 }
}

fn resample_widths(ws: &[f32], k: usize) -> Vec<f32> {
    if ws.is_empty() {
        return Vec::new();
    }
    if ws.len() == 1 {
        return vec![ws[0]; k];
    }
    let n = ws.len();
    let mut out = Vec::with_capacity(k);
    for i in 0..k {
        let pos = i as f32 * (n - 1) as f32 / (k - 1).max(1) as f32;
        let lo = (pos.floor() as usize).min(n - 1);
        let hi = (lo + 1).min(n - 1);
        let frac = pos - lo as f32;
        out.push(ws[lo] * (1.0 - frac) + ws[hi] * frac);
    }
    out
}

fn angle_deg(dx: f32, dy: f32) -> f32 {
    dy.atan2(dx).to_degrees().rem_euclid(180.0)
}

fn abs_ang_diff_180(a: f32, b: f32) -> f32 {
    let d = (a - b).abs() % 180.0;
    d.min(180.0 - d)
}

fn point_width(pt: &crate::hanzi_skeleton::PlannedStrokePoint, fallback: f32) -> f32 {
    match (pt.width_left, pt.width_right) {
        (Some(l), Some(r)) => (l + r).max(1e-4),
        (Some(l), None) => (l * 2.0).max(1e-4),
        (None, Some(r)) => (r * 2.0).max(1e-4),
        (None, None) => fallback.max(1e-4),
    }
}

fn kind_class(kind: &str) -> Option<&'static str> {
    match kind {
        "heng" | "horizontal" | "zhe" | "turn" => Some("heng"),
        "shu" | "vertical" | "gou" | "hook" => Some("shu"),
        "pie" | "left_falling" | "wan" | "curve" => Some("pie"),
        "na" | "right_falling" => Some("na"),
        "dian" | "dot" => Some("dian"),
        "ti" | "rising" => Some("ti"),
        _ => None,
    }
}

/// Geometric morphology proxies computed from planned stroke centerlines + per-point widths.
/// Kept aligned with `mogu.compose.morphology_prior.extract_prototype_morphology`.
pub fn extract_morphology(strokes: &[PlannedStroke], work_size: f32) -> HashMap<&'static str, f32> {
    let mut out: HashMap<&'static str, f32> = HashMap::new();
    if strokes.is_empty() {
        return out;
    }
    let ws_scale = work_size.max(1.0);
    let mut class_counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut chords: Vec<f32> = Vec::new();
    let mut entry_ratios: Vec<f32> = Vec::new();
    let mut exit_ratios: Vec<f32> = Vec::new();
    let mut pointed = 0usize;
    let mut tip_total = 0usize;
    let mut peak_positions: Vec<f32> = Vec::new();
    let mut peak_counts: Vec<f32> = Vec::new();
    let mut rises: Vec<f32> = Vec::new();
    let mut asyms: Vec<f32> = Vec::new();
    let mut angles: Vec<f32> = Vec::new();
    let mut endpoints: Vec<([f32; 2], [f32; 2])> = Vec::new();

    // Per-slot bbox accumulation for component-area distribution.
    let mut slot_bbox: BTreeMap<u8, [f32; 4]> = BTreeMap::new();
    let mut slot_pts: BTreeMap<u8, usize> = BTreeMap::new();
    let mut all_x0 = ws_scale;
    let mut all_y0 = ws_scale;
    let mut all_x1 = 0.0f32;
    let mut all_y1 = 0.0f32;
    let mut all_cx = 0.0f32;
    let mut all_cy = 0.0f32;
    let mut all_n = 0usize;

    for st in strokes {
        let kstr = stroke_kind_str(st.kind);
        if let Some(cls) = kind_class(kstr) {
            *class_counts.entry(cls).or_insert(0) += 1;
        }
        let pts: Vec<[f32; 2]> = st.points.iter().map(|p| [p.x, p.y]).collect();
        for p in &pts {
            all_x0 = all_x0.min(p[0]);
            all_y0 = all_y0.min(p[1]);
            all_x1 = all_x1.max(p[0]);
            all_y1 = all_y1.max(p[1]);
            all_cx += p[0];
            all_cy += p[1];
            all_n += 1;
            if st.component_slot != 255 {
                let e = slot_bbox
                    .entry(st.component_slot)
                    .or_insert([ws_scale, ws_scale, 0.0, 0.0]);
                e[0] = e[0].min(p[0]);
                e[1] = e[1].min(p[1]);
                e[2] = e[2].max(p[0]);
                e[3] = e[3].max(p[1]);
                *slot_pts.entry(st.component_slot).or_insert(0) += 1;
            }
        }
        if pts.len() < 2 {
            continue;
        }
        let dx = pts[pts.len() - 1][0] - pts[0][0];
        let dy = pts[pts.len() - 1][1] - pts[0][1];
        let c = dx.hypot(dy) / ws_scale;
        if c <= 1e-9 {
            continue;
        }
        chords.push(c);
        angles.push(angle_deg(dx, dy));
        endpoints.push((pts[0], pts[pts.len() - 1]));

        let fallback = st.brush_size_px.max(1e-4);
        let ws: Vec<f32> = st.points.iter().map(|p| point_width(p, fallback)).collect();
        if ws.len() >= 2 {
            let mut ws_sorted = ws.clone();
            let med = median(&mut ws_sorted);
            let er = ws[0] / med;
            let xr = ws[ws.len() - 1] / med;
            entry_ratios.push(er);
            exit_ratios.push(xr);
            for r in [er, xr] {
                tip_total += 1;
                if r <= 0.70 {
                    pointed += 1;
                }
            }
            let env = resample_widths(&ws, 12);
            let mean_env = env.iter().sum::<f32>() / env.len().max(1) as f32;
            let mean_env = if mean_env.abs() > 1e-6 { mean_env } else { 1.0 };
            let mut peak_i = 0usize;
            let mut peak_v = f32::MIN;
            for (i, v) in env.iter().enumerate() {
                if *v > peak_v {
                    peak_v = *v;
                    peak_i = i;
                }
            }
            peak_positions.push(peak_i as f32 / (env.len() - 1).max(1) as f32);
            let mut pcount = 0usize;
            for i in 1..env.len().saturating_sub(1) {
                if env[i] >= env[i - 1] && env[i] > env[i + 1] && env[i] > mean_env * 1.05 {
                    pcount += 1;
                }
            }
            peak_counts.push(pcount as f32);
            let half = (env.len() / 2).max(1);
            let first = env[..half].iter().sum::<f32>() / half as f32;
            let second = env[half..].iter().sum::<f32>() / (env.len() - half).max(1) as f32;
            rises.push(if first > 1e-9 { second / first } else { 1.0 });
            let k = env.len().min(4);
            let head = env[..k].iter().sum::<f32>() / k as f32;
            let tail = env[env.len() - k..].iter().sum::<f32>() / k as f32;
            asyms.push((tail - head) / mean_env);
        }
    }

    let total = chords.len();
    if total > 0 {
        let n_cls = class_counts.values().sum::<usize>().max(1);
        for cls in ["heng", "shu", "pie", "na", "dian", "ti"] {
            let ratio = class_counts.get(cls).copied().unwrap_or(0) as f32 / n_cls as f32;
            let key: &'static str = match cls {
                "heng" => "class_heng_ratio",
                "shu" => "class_shu_ratio",
                "pie" => "class_pie_ratio",
                "na" => "class_na_ratio",
                "dian" => "class_dian_ratio",
                _ => "class_ti_ratio",
            };
            out.insert(key, ratio);
        }
        let probs: Vec<f32> = class_counts
            .values()
            .filter(|v| **v > 0)
            .map(|v| *v as f32 / n_cls as f32)
            .collect();
        let ent = if probs.len() > 1 {
            let h = -probs.iter().map(|p| p * p.ln()).sum::<f32>();
            h / 6.0f32.ln()
        } else {
            0.0
        };
        out.insert("stroke_class_entropy", ent);
        let mean_c = chords.iter().sum::<f32>() / total as f32;
        let var_c = chords.iter().map(|x| (x - mean_c).powi(2)).sum::<f32>() / total as f32;
        out.insert(
            "length_ratio_cv",
            if mean_c > 1e-9 { var_c.sqrt() / mean_c } else { 0.0 },
        );
        let sum_c = chords.iter().sum::<f32>();
        let max_c = chords.iter().cloned().fold(0.0f32, f32::max);
        out.insert(
            "max_stroke_ratio",
            if sum_c > 1e-9 { max_c / sum_c } else { 0.0 },
        );
    }
    if !entry_ratios.is_empty() {
        out.insert("entry_tip_ratio_mean", entry_ratios.iter().sum::<f32>() / entry_ratios.len() as f32);
    }
    if !exit_ratios.is_empty() {
        out.insert("exit_tip_ratio_mean", exit_ratios.iter().sum::<f32>() / exit_ratios.len() as f32);
    }
    if tip_total > 0 {
        out.insert("pointed_tip_ratio", pointed as f32 / tip_total as f32);
    }
    if !peak_positions.is_empty() {
        out.insert("pressure_peak_index_mean", peak_positions.iter().sum::<f32>() / peak_positions.len() as f32);
        out.insert("pressure_peak_count_mean", peak_counts.iter().sum::<f32>() / peak_counts.len() as f32);
        out.insert("pressure_rise_ratio_mean", rises.iter().sum::<f32>() / rises.len() as f32);
        out.insert("pressure_asymmetry_mean", asyms.iter().sum::<f32>() / asyms.len() as f32);
    }

    // Connected stroke-pair graph + junction-derived square / round turn ratio.
    let thresh = ws_scale * 0.04;
    let n = endpoints.len();
    let mut degrees = vec![0usize; n];
    let mut turns: Vec<f32> = Vec::new();
    for i in 0..n {
        for j in (i + 1)..n {
            let mut d = f32::MAX;
            for a in [endpoints[i].0, endpoints[i].1] {
                for b in [endpoints[j].0, endpoints[j].1] {
                    d = d.min((a[0] - b[0]).hypot(a[1] - b[1]));
                }
            }
            if d <= thresh {
                degrees[i] += 1;
                degrees[j] += 1;
                let t = abs_ang_diff_180(angles[i], angles[j]);
                if t >= 20.0 {
                    turns.push(t);
                }
            }
        }
    }
    if n > 0 {
        out.insert("mean_degree", degrees.iter().sum::<usize>() as f32 / n as f32);
        out.insert(
            "isolated_stroke_ratio",
            degrees.iter().filter(|d| **d == 0).count() as f32 / n as f32,
        );
    }
    if !turns.is_empty() {
        out.insert(
            "square_turn_ratio",
            turns.iter().filter(|t| **t >= 45.0).count() as f32 / turns.len() as f32,
        );
        out.insert(
            "round_turn_ratio",
            turns.iter().filter(|t| **t < 45.0).count() as f32 / turns.len() as f32,
        );
    }

    // Component slot area distribution + global centroid offset.
    if !slot_bbox.is_empty() {
        let areas: Vec<f32> = slot_bbox
            .values()
            .map(|b| (b[2] - b[0]).max(1.0) * (b[3] - b[1]).max(1.0))
            .collect();
        let sum_a = areas.iter().sum::<f32>().max(1e-6);
        let max_a = areas.iter().cloned().fold(0.0f32, f32::max);
        out.insert("max_component_area_ratio", max_a / sum_a);
        if areas.len() > 1 {
            let ent = -areas
                .iter()
                .filter(|a| **a > 0.0)
                .map(|a| {
                    let p = *a / sum_a;
                    p * p.ln()
                })
                .sum::<f32>()
                / (areas.len() as f32).ln();
            out.insert("component_area_entropy", ent.max(0.0));
        } else {
            out.insert("component_area_entropy", 0.0);
        }
    }
    if all_n > 0 {
        let bw = (all_x1 - all_x0).max(1.0);
        let bh = (all_y1 - all_y0).max(1.0);
        let cx = all_cx / all_n as f32;
        let cy = all_cy / all_n as f32;
        let bx = 0.5 * (all_x0 + all_x1);
        let by = 0.5 * (all_y0 + all_y1);
        let span = bw.max(bh).max(1.0);
        out.insert("centroid_offset_x", (cx - bx) / span);
        out.insert("centroid_offset_y", (cy - by) / span);
    }
    out
}

/// Weighted residual energy in [0, 1]; 0 means every computable proxy matches the prior.
pub fn morphology_energy(prior: &MorphologyPrior, cand: &[PlannedStroke], work_size: f32) -> f32 {
    let feats = extract_morphology(cand, work_size);
    let mut num = 0.0f32;
    let mut den = 0.0f32;
    for (k, t) in &prior.targets {
        if let Some(v) = feats.get(k.as_str()) {
            let err = ((v - t.mean).abs() / t.tolerance.max(1e-6)).clamp(0.0, 1.0);
            num += t.weight * err;
            den += t.weight;
        }
    }
    if den > 1e-9 {
        (num / den).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Apply a bounded taper / pressure-envelope transfer toward target morphology so the
/// style-fit candidate geometry responds to the prior (not just a constant energy offset).
pub fn apply_morphology_transfer(
    strokes: &mut [PlannedStroke],
    prior: &MorphologyPrior,
    work_size: f32,
    style_strength: f32,
) {
    let strength = style_strength.clamp(0.0, 1.5);
    if strength <= 1e-4 || strokes.is_empty() {
        return;
    }
    let feats = extract_morphology(strokes, work_size);
    let get_t = |k: &str| prior.targets.get(k).map(|t| t.mean);
    let cur_entry = feats.get("entry_tip_ratio_mean").copied().unwrap_or(1.0);
    let cur_exit = feats.get("exit_tip_ratio_mean").copied().unwrap_or(1.0);
    let entry_mul = get_t("entry_tip_ratio_mean")
        .map(|t| (t / cur_entry.max(1e-3)).clamp(0.65, 1.55))
        .unwrap_or(1.0);
    let exit_mul = get_t("exit_tip_ratio_mean")
        .map(|t| (t / cur_exit.max(1e-3)).clamp(0.65, 1.55))
        .unwrap_or(1.0);
    let cur_asym = feats.get("pressure_asymmetry_mean").copied().unwrap_or(0.0);
    let asym_delta = get_t("pressure_asymmetry_mean")
        .map(|t| (t - cur_asym).clamp(-0.6, 0.6))
        .unwrap_or(0.0);
    let target_p2 = get_t("pointed_tip_ratio").or_else(|| get_t("exit_tip_ratio_mean").map(|t| {
        // Exit ratio ~0.7 or below counts as pointed; use target ratio to bias the tip taper.
        if t <= 0.75 { 0.5 } else { 0.2 }
    }));
    let pointed_bias = target_p2
        .map(|t| ((t - feats.get("pointed_tip_ratio").copied().unwrap_or(0.0)) * 0.25).clamp(-0.18, 0.18))
        .unwrap_or(0.0);
    let max_w = (work_size * 0.35).max(1.0);
    for st in strokes.iter_mut() {
        let n = st.points.len();
        if n == 0 {
            continue;
        }
        let base_w = st.brush_size_px.max(1e-3);
        let mut scaled_sum = 0.0f32;
        for (i, pt) in st.points.iter_mut().enumerate() {
            let u = if n > 1 { i as f32 / (n - 1) as f32 } else { 0.5 };
            let start_w = (1.0 - u).powi(2);
            let end_w = u.powi(2);
            let mut factor = 1.0
                + (entry_mul - 1.0) * strength * start_w
                + (exit_mul - 1.0) * strength * end_w;
            factor *= 1.0 + asym_delta * strength * (u - 0.5) * 0.6;
            if u > 0.78 {
                factor *= 1.0 - pointed_bias * strength * ((u - 0.78) / 0.22);
            }
            let w_l = pt.width_left.unwrap_or(base_w * 0.5) * factor;
            let w_r = pt.width_right.unwrap_or(base_w * 0.5) * factor;
            let w_l = w_l.clamp(0.15, max_w);
            let w_r = w_r.clamp(0.15, max_w);
            pt.width_left = Some(w_l);
            pt.width_right = Some(w_r);
            scaled_sum += w_l + w_r;
        }
        if n > 0 {
            let mean_w = scaled_sum / n as f32;
            st.brush_size_px = (mean_w * 0.5).clamp(0.4, max_w);
        }
    }
}
