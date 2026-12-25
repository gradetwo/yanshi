//! `callig_fit_refine` — 视觉 Agent 约束执行、7 类显式拓扑编辑、局部 ROI 物理精修、状态持久化与 L3 证据包渲染。
//!
//! 职责：
//! 1. 动态 6-DoF 可辨识性分析（`estimate_kinematics_identifiability`）；
//! 2. 统一执行设计文档 6.9 与 `mogu` 全部 `stroke_hints` / `topology_actions` / `global_hints` / `fix_stroke`；
//! 3. 基于 `TargetFieldCache` + 可选空间 `weight_map` 的局部 ROI 分层损失重优化与严格单调回滚；
//! 4. `fit_state.bin` 状态持久化与 `delta.json` 前后对比报告；
//! 5. L3 证据图渲染（`target.png` / `render.png` / `diff.png` / `overlay_strokes.png` / `zoom_*.png`）。

use serde::{Deserialize, Serialize};

use crate::callig_fit::{
    render_strokes_to_ink_map, render_strokes_to_ink_map_ex, CharCropBox, FitLossMetrics,
    FittedCharResult, FittedMaterialParams, SourceToWorkAffine,
};
use crate::callig_fit_ir::{
    compute_extended_metrics_with_cache, parse_stroke_kind, AgentConstraints,
    ApplyConstraintsReport, ConstraintConflict, QualityMetricsIr, TargetFieldCache,
};
use crate::hanzi_skeleton::{ConnectionStyle, PlannedStroke, PlannedStrokePoint};

/// 当前 `fit_state.bin` 格式版本号。
pub const FIT_STATE_VERSION: u32 = 2;

/// 压缩 `fit_state.bin` 魔数头（后接 zlib-rs 压缩 JSON 负载；解码时自动兼容旧版明文 JSON）。
pub const FIT_STATE_MAGIC: &[u8; 4] = b"YSFS";

/// `fit_state.bin` 持久化状态（用于 `refine` 断点续修与可复现审计）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FitState {
    pub state_version: u32,
    pub plate_id: String,
    pub config_hash: String,
    pub script: String,
    pub work_size_px: u32,
    pub round: u32,
    pub seed: u64,
    pub paper_rgb: [u8; 3],
    pub is_rubbing_inverted: bool,
    pub seal_pixels_removed: usize,
    pub material: FittedMaterialParams,
    #[serde(default)]
    pub image_path: String,
    #[serde(default)]
    pub image_sha256: String,
    #[serde(default)]
    pub image_width: u32,
    #[serde(default)]
    pub image_height: u32,
    #[serde(default)]
    pub layout_mode: String,
    #[serde(default)]
    pub script_variant: String,
    #[serde(default)]
    pub master_id: Option<String>,
    #[serde(default)]
    pub work_id: Option<String>,
    #[serde(default)]
    pub provenance_grade: String,
    #[serde(default)]
    pub crop_manifest_id: Option<String>,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub fitted_nib_angle_deg: Option<f32>,
    #[serde(default)]
    pub fitted_nib_ar: Option<f32>,
    #[serde(default)]
    pub side_brush_ratio: f32,
    #[serde(default)]
    pub material_confidence: f32,
    pub glyphs: Vec<FitGlyphState>,
}

/// 将 `FitState` 编码为带 `YSFS` 魔数头的 zlib 压缩二进制（显著缩减 `fit_state.bin` 磁盘体积）。
pub fn encode_fit_state_bytes(state: &FitState) -> Result<Vec<u8>, String> {
    use flate2::{write::ZlibEncoder, Compression};
    use std::io::Write;
    let json = serde_json::to_vec(state).map_err(|e| format!("序列化 FitState 失败: {e}"))?;
    let mut enc = ZlibEncoder::new(Vec::with_capacity(json.len() / 6 + 16), Compression::fast());
    enc.write_all(&json)
        .map_err(|e| format!("压缩 FitState 失败: {e}"))?;
    let compressed = enc
        .finish()
        .map_err(|e| format!("完成 FitState 压缩失败: {e}"))?;
    let mut out = Vec::with_capacity(4 + compressed.len());
    out.extend_from_slice(FIT_STATE_MAGIC);
    out.extend_from_slice(&compressed);
    Ok(out)
}

/// 解码 `fit_state.bin`（自动兼容 `YSFS` zlib 压缩格式与旧版明文 JSON，并严格校验 `state_version`）。
pub fn decode_fit_state_bytes(bytes: &[u8]) -> Result<FitState, String> {
    use flate2::read::ZlibDecoder;
    use std::io::Read;
    let state: FitState = if bytes.len() >= 4 && &bytes[..4] == FIT_STATE_MAGIC {
        let mut dec = ZlibDecoder::new(&bytes[4..]);
        let mut plain = Vec::new();
        dec.read_to_end(&mut plain)
            .map_err(|e| format!("解压 fit_state.bin 失败: {e}"))?;
        serde_json::from_slice(&plain).map_err(|e| format!("解析解压后 FitState 失败: {e}"))?
    } else {
        serde_json::from_slice(bytes).map_err(|e| format!("解析明文 FitState 失败: {e}"))?
    };
    if state.state_version != FIT_STATE_VERSION {
        return Err(format!(
            "fit_state.bin 版本不兼容: state_version={}, 期望 {}",
            state.state_version, FIT_STATE_VERSION
        ));
    }
    Ok(state)
}

/// 单字持久化拟合状态。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FitGlyphState {
    pub glyph_id: String,
    pub ch: String,
    pub topology_source: String,
    #[serde(default)]
    pub expected_strokes: usize,
    pub crop_box: CharCropBox,
    pub source_to_work: SourceToWorkAffine,
    pub strokes: Vec<PlannedStroke>,
    pub target_work_ink: Vec<f32>,
    pub final_work_ink: Vec<f32>,
    pub final_metrics: FitLossMetrics,
    pub iterations: usize,
}

/// 单轮 `refine` 单字前后变化报告（写入 `delta.json`）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GlyphDeltaEntry {
    pub glyph_id: String,
    pub ch: String,
    pub round_before: u32,
    pub round_after: u32,
    pub before: QualityMetricsIr,
    pub after: QualityMetricsIr,
    pub delta_total_loss: f32,
    pub delta_iou: f32,
    pub delta_l1_fine: f32,
    pub improved: bool,
    pub rolled_back: bool,
    pub stroke_count_before: usize,
    pub stroke_count_after: usize,
    pub constraints_report: ApplyConstraintsReport,
}

/// 整轮 `refine` 汇总对比报告（`delta.json`）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeltaReport {
    pub plate_id: String,
    pub round_before: u32,
    pub round_after: u32,
    pub glyphs: Vec<GlyphDeltaEntry>,
    /// 本轮实际被精修（并写出证据）的 glyph_id 列表，便于下游按 id 校验证据完整性。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_glyph_ids: Vec<String>,
}

/// 局部 ROI 重优化输出摘要。
#[derive(Clone, Debug)]
pub struct RefineGlyphOutput {
    pub before_metrics: QualityMetricsIr,
    pub after_metrics: QualityMetricsIr,
    pub improved: bool,
    pub rolled_back: bool,
    pub stroke_count_before: usize,
    pub stroke_count_after: usize,
    pub constraints_report: ApplyConstraintsReport,
    pub eval_count: usize,
}

/// 基于笔画实际轨迹方差与多维动态范围，实时判定 6-DoF 物理参数的可辨识集合与模糊集合。
///
/// 消除硬编码静态数组：若 `nib_ar` 显著偏离圆锋且 `nib_angle_deg` 具备稳定方向性，则 `nib_angle` / `nib_ar`
/// 进入 `identified`；若 `tilt` / `roll_deg` / `z` 存在真实非平凡调制，也按方差阈值动态归类。
pub fn estimate_kinematics_identifiability(
    strokes: &[PlannedStroke],
) -> (Vec<String>, Vec<String>) {
    let mut identified = Vec::new();
    let mut ambiguous = Vec::new();

    if strokes.is_empty() {
        ambiguous.extend(
            [
                "x",
                "y",
                "width",
                "entry_style",
                "nib_angle",
                "nib_ar",
                "tilt",
                "roll_deg",
                "z",
            ]
            .into_iter()
            .map(String::from),
        );
        return (identified, ambiguous);
    }

    let mut total_pts = 0usize;
    let mut x_min = f32::INFINITY;
    let mut x_max = f32::NEG_INFINITY;
    let mut y_min = f32::INFINITY;
    let mut y_max = f32::NEG_INFINITY;
    let mut p_min = f32::INFINITY;
    let mut p_max = f32::NEG_INFINITY;
    let mut z_min = f32::INFINITY;
    let mut z_max = f32::NEG_INFINITY;
    let mut tilt_energy = 0.0f32;
    let mut roll_min = f32::INFINITY;
    let mut roll_max = f32::NEG_INFINITY;
    let mut nib_ar_sum = 0.0f32;
    let mut nib_ar_cnt = 0usize;
    let mut nib_angle_cnt = 0usize;
    let mut non_default_entry = 0usize;
    let mut asym_width_cnt = 0usize;

    for st in strokes {
        if !st.entry_style.is_empty() && st.entry_style != "default" {
            non_default_entry += 1;
        }
        for pt in &st.points {
            total_pts += 1;
            x_min = x_min.min(pt.x);
            x_max = x_max.max(pt.x);
            y_min = y_min.min(pt.y);
            y_max = y_max.max(pt.y);
            p_min = p_min.min(pt.pressure);
            p_max = p_max.max(pt.pressure);
            z_min = z_min.min(pt.z);
            z_max = z_max.max(pt.z);
            tilt_energy += pt.tilt_x * pt.tilt_x + pt.tilt_y * pt.tilt_y;
            roll_min = roll_min.min(pt.roll_deg);
            roll_max = roll_max.max(pt.roll_deg);
            if let Some(ar) = pt.nib_ar {
                nib_ar_sum += ar;
                nib_ar_cnt += 1;
            }
            if pt.nib_angle_deg.is_some() {
                nib_angle_cnt += 1;
            }
            if let (Some(wl), Some(wr)) = (pt.width_left, pt.width_right) {
                if (wl - wr).abs() > 0.35 {
                    asym_width_cnt += 1;
                }
            }
        }
    }

    let n = total_pts.max(1) as f32;
    // x, y
    if (x_max - x_min) > 0.5 || (y_max - y_min) > 0.5 {
        identified.push("x".to_string());
        identified.push("y".to_string());
    } else {
        ambiguous.push("x".to_string());
        ambiguous.push("y".to_string());
    }

    // width
    if (p_max - p_min) > 0.04 || asym_width_cnt > 0 || strokes.iter().any(|s| s.brush_size_px > 1.0)
    {
        identified.push("width".to_string());
    } else {
        ambiguous.push("width".to_string());
    }

    // entry_style
    if non_default_entry > 0 {
        identified.push("entry_style".to_string());
    } else {
        ambiguous.push("entry_style".to_string());
    }

    // nib_ar & nib_angle: 仅当扁锋特征显著（平均 nib_ar < 0.88 或存在显式非对称侧锋切角）时可辨识
    let mean_nib_ar = if nib_ar_cnt > 0 {
        nib_ar_sum / nib_ar_cnt as f32
    } else {
        1.0
    };
    if nib_ar_cnt > 0 && mean_nib_ar < 0.88 {
        identified.push("nib_ar".to_string());
    } else {
        ambiguous.push("nib_ar".to_string());
    }
    if nib_angle_cnt * 2 >= total_pts && (mean_nib_ar < 0.88 || asym_width_cnt > 0) {
        identified.push("nib_angle".to_string());
    } else {
        ambiguous.push("nib_angle".to_string());
    }

    // tilt: 静态 2D 墨迹中仅当非对称侧锋与倾角能量显著时可弱辨识，否则归入 ambiguous
    let mean_tilt_rms = libm::sqrtf(tilt_energy / n);
    if mean_tilt_rms > 0.25 && asym_width_cnt * 4 >= total_pts {
        identified.push("tilt".to_string());
    } else {
        ambiguous.push("tilt".to_string());
    }

    // roll_deg: 2D 图像中自转角通常高度模糊，仅在大幅显著转锋且具备扁锋证据时可辨识
    if (roll_max - roll_min) > 25.0 && mean_nib_ar < 0.80 {
        identified.push("roll_deg".to_string());
    } else {
        ambiguous.push("roll_deg".to_string());
    }

    // z: 提按高度在 2D 中与 width 强耦合，仅当存在显著提离/重按范围时可辨识
    if (z_max - z_min) > 0.45 {
        identified.push("z".to_string());
    } else {
        ambiguous.push("z".to_string());
    }

    (identified, ambiguous)
}

/// 计算笔画累计弧长表。
fn stroke_arc_lengths(pts: &[PlannedStrokePoint]) -> Vec<f32> {
    let mut acc = Vec::with_capacity(pts.len());
    let mut total = 0.0f32;
    for (i, p) in pts.iter().enumerate() {
        if i > 0 {
            let dx = p.x - pts[i - 1].x;
            let dy = p.y - pts[i - 1].y;
            total += libm::hypotf(dx, dy);
        }
        acc.push(total);
    }
    acc
}

fn lerp_point(a: &PlannedStrokePoint, b: &PlannedStrokePoint, t: f32) -> PlannedStrokePoint {
    let lerp_opt = |oa: Option<f32>, ob: Option<f32>| -> Option<f32> {
        match (oa, ob) {
            (Some(va), Some(vb)) => Some(va + (vb - va) * t),
            (Some(va), None) => Some(va),
            (None, Some(vb)) => Some(vb),
            (None, None) => None,
        }
    };
    PlannedStrokePoint {
        x: a.x + (b.x - a.x) * t,
        y: a.y + (b.y - a.y) * t,
        z: a.z + (b.z - a.z) * t,
        pressure: a.pressure + (b.pressure - a.pressure) * t,
        tilt_x: a.tilt_x + (b.tilt_x - a.tilt_x) * t,
        tilt_y: a.tilt_y + (b.tilt_y - a.tilt_y) * t,
        roll_deg: a.roll_deg + (b.roll_deg - a.roll_deg) * t,
        speed_px_s: a.speed_px_s + (b.speed_px_s - a.speed_px_s) * t,
        dwell_ms: a.dwell_ms + (b.dwell_ms - a.dwell_ms) * t,
        time_ms: a.time_ms + (b.time_ms - a.time_ms) * t,
        width_scale: lerp_opt(a.width_scale, b.width_scale),
        width_left: lerp_opt(a.width_left, b.width_left),
        width_right: lerp_opt(a.width_right, b.width_right),
        nib_angle_deg: lerp_opt(a.nib_angle_deg, b.nib_angle_deg),
        nib_ar: lerp_opt(a.nib_ar, b.nib_ar),
        tilt_angle_deg: lerp_opt(a.tilt_angle_deg, b.tilt_angle_deg),
    }
}

fn reindex_strokes(strokes: &mut [PlannedStroke]) {
    for (i, st) in strokes.iter_mut().enumerate() {
        st.stroke_index = i;
    }
}

/// 区域筛选辅助：根据 `region`（`"entry"` / `"exit"` / `"mid"` / `"all"`）返回该点归一化弧长 `s` 的调制权重 `0..=1`。
fn region_weight(s: f32, region: Option<&str>) -> f32 {
    match region.unwrap_or("all") {
        "entry" | "start" | "head" => {
            if s <= 0.35 {
                1.0 - (s / 0.35) * 0.4
            } else {
                0.0
            }
        }
        "exit" | "end" | "tail" => {
            if s >= 0.65 {
                0.6 + ((s - 0.65) / 0.35) * 0.4
            } else {
                0.0
            }
        }
        "mid" | "middle" | "body" => {
            if (0.20..=0.80).contains(&s) {
                let d = (s - 0.50).abs() / 0.30;
                (1.0 - d * d).clamp(0.0, 1.0)
            } else {
                0.0
            }
        }
        "corner" | "turn" => {
            if (0.25..=0.75).contains(&s) {
                1.0
            } else {
                0.0
            }
        }
        _ => 1.0,
    }
}

/// 在笔画起笔或收笔端沿切线延伸或缩短（`delta_px > 0` 延伸，`< 0` 缩短）。
fn adjust_stroke_endpoint(st: &mut PlannedStroke, is_entry: bool, delta_px: f32, work_size: f32) {
    let n = st.points.len();
    if n < 2 || delta_px.abs() < 1e-4 {
        return;
    }
    if delta_px > 0.0 {
        if is_entry {
            let p0 = st.points[0].clone();
            let p1 = &st.points[1];
            let dx = p0.x - p1.x;
            let dy = p0.y - p1.y;
            let len = libm::hypotf(dx, dy).max(1e-4);
            let ux = dx / len;
            let uy = dy / len;
            let mut new_p = p0;
            new_p.x = (new_p.x + ux * delta_px).clamp(0.0, work_size - 1.0);
            new_p.y = (new_p.y + uy * delta_px).clamp(0.0, work_size - 1.0);
            st.points.insert(0, new_p);
        } else {
            let pn = st.points[n - 1].clone();
            let pm = &st.points[n - 2];
            let dx = pn.x - pm.x;
            let dy = pn.y - pm.y;
            let len = libm::hypotf(dx, dy).max(1e-4);
            let ux = dx / len;
            let uy = dy / len;
            let mut new_p = pn;
            new_p.x = (new_p.x + ux * delta_px).clamp(0.0, work_size - 1.0);
            new_p.y = (new_p.y + uy * delta_px).clamp(0.0, work_size - 1.0);
            st.points.push(new_p);
        }
    } else {
        // 缩短：裁剪不超过总长 45%，保证至少保留 2 个点
        let acc = stroke_arc_lengths(&st.points);
        let total = *acc.last().unwrap_or(&0.0);
        if total < 2.0 {
            return;
        }
        let trim = (-delta_px).min(total * 0.45);
        if is_entry {
            let target_s = trim;
            let mut cut_idx = 0usize;
            while cut_idx + 1 < n && acc[cut_idx + 1] < target_s {
                cut_idx += 1;
            }
            if cut_idx + 1 < n {
                let seg = (acc[cut_idx + 1] - acc[cut_idx]).max(1e-4);
                let t = ((target_s - acc[cut_idx]) / seg).clamp(0.0, 1.0);
                let new_start = lerp_point(&st.points[cut_idx], &st.points[cut_idx + 1], t);
                let mut rest = Vec::with_capacity(n - cut_idx);
                rest.push(new_start);
                rest.extend_from_slice(&st.points[cut_idx + 1..]);
                if rest.len() >= 2 {
                    st.points = rest;
                }
            }
        } else {
            let target_s = (total - trim).max(total * 0.1);
            let mut cut_idx = n - 1;
            while cut_idx > 1 && acc[cut_idx - 1] > target_s {
                cut_idx -= 1;
            }
            if cut_idx >= 1 {
                let seg = (acc[cut_idx] - acc[cut_idx - 1]).max(1e-4);
                let t = ((target_s - acc[cut_idx - 1]) / seg).clamp(0.0, 1.0);
                let new_end = lerp_point(&st.points[cut_idx - 1], &st.points[cut_idx], t);
                st.points.truncate(cut_idx);
                st.points.push(new_end);
            }
        }
    }
}

/// 缩放笔画宽度（支持按 `region` 局部加粗/变细）。
fn scale_stroke_width(st: &mut PlannedStroke, ratio: f32, region: Option<&str>) {
    let r = ratio.clamp(0.45, 2.2);
    if region.is_none() || region == Some("all") {
        st.brush_size_px = (st.brush_size_px * r).clamp(1.2, 64.0);
        for p in &mut st.points {
            if let Some(wl) = p.width_left.as_mut() {
                *wl = (*wl * r).clamp(0.4, 42.0);
            }
            if let Some(wr) = p.width_right.as_mut() {
                *wr = (*wr * r).clamp(0.4, 42.0);
            }
        }
    } else {
        let acc = stroke_arc_lengths(&st.points);
        let total = acc.last().copied().unwrap_or(1.0).max(1e-4);
        for (i, p) in st.points.iter_mut().enumerate() {
            let s = acc[i] / total;
            let w = region_weight(s, region);
            if w > 1e-4 {
                let eff = 1.0 + (r - 1.0) * w;
                p.pressure = (p.pressure * eff).clamp(0.05, 1.0);
                if let Some(ws) = p.width_scale.as_mut() {
                    *ws = (*ws * eff).clamp(0.25, 2.5);
                } else {
                    p.width_scale = Some(eff.clamp(0.25, 2.5));
                }
                if let Some(wl) = p.width_left.as_mut() {
                    *wl = (*wl * eff).clamp(0.4, 42.0);
                }
                if let Some(wr) = p.width_right.as_mut() {
                    *wr = (*wr * eff).clamp(0.4, 42.0);
                }
            }
        }
    }
}

/// 将 `AgentConstraints`（含 7 类拓扑编辑、设计文档 6.9 与 `mogu` 全动作别名、全局提示与冻结冲突检测）应用到笔画集合。
pub fn apply_agent_constraints(
    strokes: &mut Vec<PlannedStroke>,
    constraints: &AgentConstraints,
    work_size: u32,
    em_to_work_scale: f32,
    em_origin_work: [f32; 2],
) -> ApplyConstraintsReport {
    let mut report = ApplyConstraintsReport::default();
    let ws_f = work_size as f32;
    let scale = if em_to_work_scale.is_finite() && em_to_work_scale > 1e-5 {
        em_to_work_scale
    } else {
        ws_f / 1000.0
    };

    report.hard_veto_triggered = !constraints.hard_veto.is_empty();
    // 维护原始 stroke_id -> 当前下标映射，确保拓扑增删/拆分/合并/重排后 stroke_hints 与冻结列表仍精准命中原笔画
    let mut uid_to_idx: Vec<Option<usize>> = (0..strokes.len()).map(Some).collect();

    // 1. 先收集所有 fix_stroke 冻结列表
    for hint in &constraints.stroke_hints {
        if hint.action == "fix_stroke" {
            if hint.stroke_id < strokes.len() {
                if !report.frozen_strokes.contains(&hint.stroke_id) {
                    report.frozen_strokes.push(hint.stroke_id);
                }
                report.applied_count += 1;
            } else {
                report.constraint_conflicts.push(ConstraintConflict {
                    stroke_id: Some(hint.stroke_id),
                    action: hint.action.clone(),
                    reason: format!(
                        "stroke_id {} out of range (len={})",
                        hint.stroke_id,
                        strokes.len()
                    ),
                });
            }
        }
    }

    // 2. 执行 7 类显式拓扑编辑
    for topo in &constraints.topology_actions {
        match topo.action.as_str() {
            "split_stroke" => {
                let Some(sid) = topo.stroke_id else {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: None,
                        action: topo.action.clone(),
                        reason: "split_stroke missing stroke_id".to_string(),
                    });
                    continue;
                };
                if sid >= strokes.len() || strokes[sid].points.len() < 2 {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: Some(sid),
                        action: topo.action.clone(),
                        reason: "stroke_id out of range or too few points".to_string(),
                    });
                    continue;
                }
                if report.frozen_strokes.contains(&sid) {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: Some(sid),
                        action: topo.action.clone(),
                        reason: "stroke is frozen by fix_stroke".to_string(),
                    });
                    continue;
                }
                let at_s = topo.at_s.unwrap_or(0.5).clamp(0.15, 0.85);
                let orig = strokes[sid].clone();
                let acc = stroke_arc_lengths(&orig.points);
                let total = acc.last().copied().unwrap_or(0.0);
                if total < 1e-4 {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: Some(sid),
                        action: topo.action.clone(),
                        reason: "zero-length degenerate stroke cannot be split".to_string(),
                    });
                    continue;
                }
                let target_s = total * at_s;
                let max_k = orig.points.len().saturating_sub(2);
                let mut k = 0usize;
                while k < max_k && acc[k + 1] < target_s {
                    k += 1;
                }
                let seg = (acc[k + 1] - acc[k]).max(1e-4);
                let t = ((target_s - acc[k]) / seg).clamp(0.0, 1.0);
                let mid_pt = lerp_point(&orig.points[k], &orig.points[k + 1], t);

                let mut first = orig.clone();
                first.points.truncate(k + 1);
                first.points.push(mid_pt.clone());

                let mut second = orig;
                let mut sec_pts = Vec::with_capacity(second.points.len().saturating_sub(k));
                sec_pts.push(mid_pt);
                sec_pts.extend_from_slice(&second.points[k + 1..]);
                second.points = sec_pts;
                if let Some(ref kstr) = topo.kind {
                    second.kind = parse_stroke_kind(kstr);
                }

                strokes[sid] = first;
                strokes.insert(sid + 1, second);
                for cur in uid_to_idx.iter_mut().flatten() {
                    if *cur > sid {
                        *cur += 1;
                    }
                }
                for f in &mut report.frozen_strokes {
                    if *f > sid {
                        *f += 1;
                    }
                }
                reindex_strokes(strokes);
                report.topology_edits_applied += 1;
                report.applied_count += 1;
                if !report.affected_strokes.contains(&sid) {
                    report.affected_strokes.push(sid);
                }
                if !report.affected_strokes.contains(&(sid + 1)) {
                    report.affected_strokes.push(sid + 1);
                }
            }
            "merge_strokes" => {
                let (Some(a), Some(b)) = (topo.stroke_id, topo.other_stroke_id) else {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: topo.stroke_id,
                        action: topo.action.clone(),
                        reason: "merge_strokes requires stroke_id and other_stroke_id".to_string(),
                    });
                    continue;
                };
                if a >= strokes.len() || b >= strokes.len() || a == b {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: Some(a),
                        action: topo.action.clone(),
                        reason: "invalid stroke_id or other_stroke_id for merge".to_string(),
                    });
                    continue;
                }
                if report.frozen_strokes.contains(&a) || report.frozen_strokes.contains(&b) {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: Some(a),
                        action: topo.action.clone(),
                        reason: "cannot merge frozen stroke".to_string(),
                    });
                    continue;
                }
                // 按笔顺合并（first < second），避免 b < a 时轨迹倒序拼接
                let (first_idx, second_idx) = if a < b { (a, b) } else { (b, a) };
                let second = strokes[second_idx].clone();
                strokes[first_idx].points.extend(second.points);
                strokes[first_idx].exit_style = second.exit_style;
                strokes[first_idx].duration_ms += second.duration_ms;
                strokes.remove(second_idx);
                let kept = first_idx;
                for slot in &mut uid_to_idx {
                    if let Some(cur) = *slot {
                        if cur == second_idx {
                            *slot = Some(kept);
                        } else if cur > second_idx {
                            *slot = Some(cur - 1);
                        }
                    }
                }
                for f in &mut report.frozen_strokes {
                    if *f > second_idx {
                        *f -= 1;
                    }
                }
                reindex_strokes(strokes);
                report.topology_edits_applied += 1;
                report.applied_count += 1;
                if !report.affected_strokes.contains(&kept) {
                    report.affected_strokes.push(kept);
                }
            }
            "add_stroke" => {
                let Some(ref poly_em) = topo.approx_polyline_em else {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: None,
                        action: topo.action.clone(),
                        reason: "add_stroke missing approx_polyline_em".to_string(),
                    });
                    continue;
                };
                if poly_em.len() < 2 {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: None,
                        action: topo.action.clone(),
                        reason: "add_stroke needs at least 2 points".to_string(),
                    });
                    continue;
                }
                let default_size = strokes
                    .first()
                    .map(|s| s.brush_size_px)
                    .unwrap_or((ws_f * 0.08).clamp(4.0, 24.0));
                let pts: Vec<PlannedStrokePoint> = poly_em
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let wx = (em_origin_work[0] + p[0] * scale).clamp(0.0, ws_f - 1.0);
                        let wy = (em_origin_work[1] + p[1] * scale).clamp(0.0, ws_f - 1.0);
                        PlannedStrokePoint {
                            x: wx,
                            y: wy,
                            z: 0.35,
                            pressure: 0.65,
                            tilt_x: 0.0,
                            tilt_y: 0.0,
                            roll_deg: 0.0,
                            speed_px_s: 120.0,
                            dwell_ms: if i == 0 || i + 1 == poly_em.len() {
                                25.0
                            } else {
                                0.0
                            },
                            time_ms: i as f32 * 30.0,
                            width_scale: None,
                            width_left: None,
                            width_right: None,
                            nib_angle_deg: None,
                            nib_ar: None,
                            tilt_angle_deg: None,
                        }
                    })
                    .collect();
                let insert_pos = topo
                    .stroke_id
                    .or_else(|| topo.order.as_ref().and_then(|o| o.first().copied()))
                    .map(|p| p.min(strokes.len()))
                    .unwrap_or(strokes.len());
                let new_id = insert_pos;
                strokes.insert(
                    insert_pos,
                    PlannedStroke {
                        stroke_index: new_id,
                        kind: topo
                            .kind
                            .as_deref()
                            .map(parse_stroke_kind)
                            .unwrap_or(crate::hanzi_skeleton::StrokeKind::Heng),
                        is_primary: false,
                        component_slot: topo.component_slot.unwrap_or(0),
                        entry_style: "cangfeng".to_string(),
                        exit_style: "huifeng".to_string(),
                        edge_mode: "zhongfeng".to_string(),
                        corner_style: "yuanzhuan".to_string(),
                        brush_size_px: default_size,
                        qiansi_from_prev: false,
                        duration_ms: pts.len() as f32 * 30.0,
                        recommended_pressure_curve: "kai_steady".to_string(),
                        recommended_speed_curve: "steady".to_string(),
                        points: pts,
                        airborne_to_next: Vec::new(),
                        qiansi_bridge_from_prev: Vec::new(),
                        connection_style: ConnectionStyle::Independent,
                        key_actions: Vec::new(),
                    },
                );
                for cur in uid_to_idx.iter_mut().flatten() {
                    if *cur >= insert_pos {
                        *cur += 1;
                    }
                }
                for f in &mut report.frozen_strokes {
                    if *f >= insert_pos {
                        *f += 1;
                    }
                }
                reindex_strokes(strokes);
                report.topology_edits_applied += 1;
                report.applied_count += 1;
                report.affected_strokes.push(new_id);
            }
            "delete_stroke" => {
                let Some(sid) = topo.stroke_id else {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: None,
                        action: topo.action.clone(),
                        reason: "delete_stroke missing stroke_id".to_string(),
                    });
                    continue;
                };
                if sid >= strokes.len() || strokes.len() <= 1 {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: Some(sid),
                        action: topo.action.clone(),
                        reason: "stroke_id out of range or cannot delete last remaining stroke"
                            .to_string(),
                    });
                    continue;
                }
                if report.frozen_strokes.contains(&sid) {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: Some(sid),
                        action: topo.action.clone(),
                        reason: "cannot delete frozen stroke".to_string(),
                    });
                    continue;
                }
                strokes.remove(sid);
                for slot in &mut uid_to_idx {
                    if let Some(cur) = *slot {
                        if cur == sid {
                            *slot = None;
                        } else if cur > sid {
                            *slot = Some(cur - 1);
                        }
                    }
                }
                for f in &mut report.frozen_strokes {
                    if *f > sid {
                        *f -= 1;
                    }
                }
                reindex_strokes(strokes);
                report.topology_edits_applied += 1;
                report.applied_count += 1;
            }
            "reorder_strokes" => {
                let Some(ref ord) = topo.order else {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: None,
                        action: topo.action.clone(),
                        reason: "reorder_strokes missing order".to_string(),
                    });
                    continue;
                };
                let mut seen = vec![false; strokes.len()];
                let valid = ord.len() == strokes.len()
                    && ord.iter().all(|&idx| {
                        if idx < strokes.len() && !seen[idx] {
                            seen[idx] = true;
                            true
                        } else {
                            false
                        }
                    });
                if !valid {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: None,
                        action: topo.action.clone(),
                        reason: "reorder_strokes order is not a valid permutation".to_string(),
                    });
                    continue;
                }
                let mut old_to_new = vec![0usize; ord.len()];
                for (new_i, &old_i) in ord.iter().enumerate() {
                    old_to_new[old_i] = new_i;
                }
                let reordered: Vec<PlannedStroke> =
                    ord.iter().map(|&idx| strokes[idx].clone()).collect();
                *strokes = reordered;
                for slot in &mut uid_to_idx {
                    if let Some(cur) = *slot {
                        if cur < old_to_new.len() {
                            *slot = Some(old_to_new[cur]);
                        }
                    }
                }
                for f in &mut report.frozen_strokes {
                    if *f < old_to_new.len() {
                        *f = old_to_new[*f];
                    }
                }
                reindex_strokes(strokes);
                report.topology_edits_applied += 1;
                report.applied_count += 1;
            }
            "reverse_stroke" => {
                let Some(sid) = topo.stroke_id else {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: None,
                        action: topo.action.clone(),
                        reason: "reverse_stroke missing stroke_id".to_string(),
                    });
                    continue;
                };
                if sid >= strokes.len() {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: Some(sid),
                        action: topo.action.clone(),
                        reason: "stroke_id out of range".to_string(),
                    });
                    continue;
                }
                if report.frozen_strokes.contains(&sid) {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: Some(sid),
                        action: topo.action.clone(),
                        reason: "cannot reverse frozen stroke".to_string(),
                    });
                    continue;
                }
                let st = &mut strokes[sid];
                st.points.reverse();
                for p in &mut st.points {
                    std::mem::swap(&mut p.width_left, &mut p.width_right);
                }
                std::mem::swap(&mut st.entry_style, &mut st.exit_style);
                report.topology_edits_applied += 1;
                report.applied_count += 1;
                if !report.affected_strokes.contains(&sid) {
                    report.affected_strokes.push(sid);
                }
            }
            "move_stroke_to_slot" => {
                let (Some(sid), Some(slot)) = (topo.stroke_id, topo.component_slot) else {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: topo.stroke_id,
                        action: topo.action.clone(),
                        reason: "move_stroke_to_slot requires stroke_id and component_slot"
                            .to_string(),
                    });
                    continue;
                };
                if sid >= strokes.len() {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: Some(sid),
                        action: topo.action.clone(),
                        reason: "stroke_id out of range".to_string(),
                    });
                    continue;
                }
                if report.frozen_strokes.contains(&sid) {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: Some(sid),
                        action: topo.action.clone(),
                        reason: "cannot move frozen stroke to another slot".to_string(),
                    });
                    continue;
                }
                strokes[sid].component_slot = slot;
                report.topology_edits_applied += 1;
                report.applied_count += 1;
                if !report.affected_strokes.contains(&sid) {
                    report.affected_strokes.push(sid);
                }
            }
            other => {
                report.constraint_conflicts.push(ConstraintConflict {
                    stroke_id: topo.stroke_id,
                    action: other.to_string(),
                    reason: format!("unsupported topology action '{other}'"),
                });
            }
        }
    }

    // 3. 执行笔画级 stroke_hints（兼容设计文档 6.9 与 mogu 全动作别名，并按 uid_to_idx 追踪拓扑编辑后的目标笔画）
    for hint in &constraints.stroke_hints {
        if hint.action == "fix_stroke" {
            continue;
        }
        let sid = if hint.stroke_id < uid_to_idx.len() {
            match uid_to_idx[hint.stroke_id] {
                Some(mapped) => mapped,
                None => {
                    report.constraint_conflicts.push(ConstraintConflict {
                        stroke_id: Some(hint.stroke_id),
                        action: hint.action.clone(),
                        reason: format!(
                            "stroke_id {} was deleted by topology action",
                            hint.stroke_id
                        ),
                    });
                    continue;
                }
            }
        } else {
            hint.stroke_id
        };
        if sid >= strokes.len() {
            report.constraint_conflicts.push(ConstraintConflict {
                stroke_id: Some(sid),
                action: hint.action.clone(),
                reason: format!("stroke_id {sid} out of range (len={})", strokes.len()),
            });
            continue;
        }
        if report.frozen_strokes.contains(&sid) {
            report.constraint_conflicts.push(ConstraintConflict {
                stroke_id: Some(sid),
                action: hint.action.clone(),
                reason: "stroke is frozen by fix_stroke".to_string(),
            });
            continue;
        }

        let st = &mut strokes[sid];
        let mut applied = true;
        match hint.action.as_str() {
            "extend_entry" | "shorten_entry" | "extend_exit" | "extend" | "shorten_exit"
            | "shorten" => {
                let is_entry = matches!(hint.action.as_str(), "extend_entry" | "shorten_entry")
                    || (matches!(hint.action.as_str(), "extend" | "shorten")
                        && matches!(hint.region.as_deref(), Some("entry" | "start" | "head")));
                let is_shorten = matches!(
                    hint.action.as_str(),
                    "shorten_entry" | "shorten_exit" | "shorten"
                );
                let signed_d_em = if let Some(d) = hint.delta_em {
                    // Project delta_em onto outward endpoint tangent to preserve sign & direction.
                    let mag = libm::hypotf(d[0], d[1]);
                    if st.points.len() >= 2 && mag > 1e-4 {
                        let (tx, ty) = if is_entry {
                            (
                                st.points[0].x - st.points[1].x,
                                st.points[0].y - st.points[1].y,
                            )
                        } else {
                            let n = st.points.len();
                            (
                                st.points[n - 1].x - st.points[n - 2].x,
                                st.points[n - 1].y - st.points[n - 2].y,
                            )
                        };
                        let tlen = libm::hypotf(tx, ty);
                        if tlen > 1e-4 {
                            let proj = (d[0] * tx + d[1] * ty) / tlen;
                            if proj.abs() > 1e-3 {
                                if is_shorten && proj > 0.0 {
                                    -proj
                                } else {
                                    proj
                                }
                            } else if is_shorten {
                                -mag
                            } else {
                                mag
                            }
                        } else if is_shorten {
                            -mag
                        } else {
                            mag
                        }
                    } else if is_shorten {
                        -mag
                    } else {
                        mag
                    }
                } else if let Some(r) = hint.ratio {
                    let mag = r.abs() * 40.0;
                    if is_shorten || r < 0.0 {
                        -mag
                    } else {
                        mag
                    }
                } else if is_shorten {
                    -28.0
                } else {
                    28.0
                };
                adjust_stroke_endpoint(st, is_entry, signed_d_em * scale, ws_f);
            }
            "shift_stroke" | "shift_anchor" | "shift" => {
                let d = hint.delta_em.unwrap_or([0.0, 0.0]);
                let dx = d[0] * scale;
                let dy = d[1] * scale;
                let acc = stroke_arc_lengths(&st.points);
                let total = acc.last().copied().unwrap_or(1.0).max(1e-4);
                for (i, p) in st.points.iter_mut().enumerate() {
                    let w = region_weight(acc[i] / total, hint.region.as_deref());
                    if w > 1e-4 {
                        p.x = (p.x + dx * w).clamp(0.0, ws_f - 1.0);
                        p.y = (p.y + dy * w).clamp(0.0, ws_f - 1.0);
                    }
                }
            }
            "widen_stroke" | "widen" => {
                let ratio = hint.ratio.unwrap_or(1.18).max(1.02);
                scale_stroke_width(st, ratio, hint.region.as_deref());
            }
            "narrow_stroke" | "narrow" | "thin" => {
                let r_in = hint.ratio.unwrap_or(0.84);
                let ratio = if r_in > 1.0 { 1.0 / r_in } else { r_in };
                scale_stroke_width(st, ratio.min(0.98), hint.region.as_deref());
            }
            "set_entry_style" => {
                if let Some(ref v) = hint.value {
                    st.entry_style = v.clone();
                } else {
                    applied = false;
                }
            }
            "set_exit_style" => {
                if let Some(ref v) = hint.value {
                    st.exit_style = v.clone();
                } else {
                    applied = false;
                }
            }
            "set_corner_style" => {
                if let Some(ref v) = hint.value {
                    st.corner_style = v.clone();
                } else {
                    applied = false;
                }
            }
            "set_edge_mode" => {
                if let Some(ref v) = hint.value {
                    st.edge_mode = v.clone();
                } else {
                    applied = false;
                }
            }
            "sharpen_corner" | "adjust_corner" => {
                st.corner_style = hint.value.clone().unwrap_or_else(|| "fangzhe".to_string());
                let boost = hint.ratio.unwrap_or(1.15).clamp(0.75, 1.45);
                let n = st.points.len();
                if n >= 3 {
                    // 寻找最大转角点并增强顿笔按压与停顿
                    let mut best_i = n / 2;
                    let mut best_dot = 2.0f32;
                    for i in 1..(n - 1) {
                        let ax = st.points[i].x - st.points[i - 1].x;
                        let ay = st.points[i].y - st.points[i - 1].y;
                        let bx = st.points[i + 1].x - st.points[i].x;
                        let by = st.points[i + 1].y - st.points[i].y;
                        let la = libm::hypotf(ax, ay);
                        let lb = libm::hypotf(bx, by);
                        if la > 1e-3 && lb > 1e-3 {
                            let dot = (ax * bx + ay * by) / (la * lb);
                            if dot < best_dot {
                                best_dot = dot;
                                best_i = i;
                            }
                        }
                    }
                    st.points[best_i].pressure =
                        (st.points[best_i].pressure * boost).clamp(0.1, 1.0);
                    st.points[best_i].dwell_ms = (st.points[best_i].dwell_ms + 30.0).min(240.0);
                    if let Some(d) = hint.delta_em {
                        st.points[best_i].x =
                            (st.points[best_i].x + d[0] * scale).clamp(0.0, ws_f - 1.0);
                        st.points[best_i].y =
                            (st.points[best_i].y + d[1] * scale).clamp(0.0, ws_f - 1.0);
                    }
                }
            }
            "adjust_arch" | "curve" => {
                let n = st.points.len();
                if n >= 3 {
                    let dx = st.points[n - 1].x - st.points[0].x;
                    let dy = st.points[n - 1].y - st.points[0].y;
                    let len = libm::hypotf(dx, dy).max(1e-4);
                    let nx = -dy / len;
                    let ny = dx / len;
                    let arch_px = hint
                        .delta_em
                        .map(|d| d[1] * scale)
                        .or_else(|| hint.ratio.map(|r| r * 24.0 * scale))
                        .unwrap_or(16.0 * scale);
                    let acc = stroke_arc_lengths(&st.points);
                    let total = acc.last().copied().unwrap_or(1.0).max(1e-4);
                    for i in 1..(n - 1) {
                        let s = acc[i] / total;
                        let bell = libm::sinf(s * core::f32::consts::PI);
                        st.points[i].x =
                            (st.points[i].x + nx * arch_px * bell).clamp(0.0, ws_f - 1.0);
                        st.points[i].y =
                            (st.points[i].y + ny * arch_px * bell).clamp(0.0, ws_f - 1.0);
                    }
                }
            }
            "rotate_nib" | "adjust_nib" | "set_nib" => {
                let acc = stroke_arc_lengths(&st.points);
                let total = acc.last().copied().unwrap_or(1.0).max(1e-4);
                for (i, p) in st.points.iter_mut().enumerate() {
                    if region_weight(acc[i] / total, hint.region.as_deref()) > 1e-4 {
                        if let Some(ang) = hint.nib_angle_deg {
                            p.nib_angle_deg = Some(ang.rem_euclid(180.0));
                        }
                        if let Some(delta) = hint.angle_delta_deg {
                            let cur = p.nib_angle_deg.unwrap_or(45.0);
                            p.nib_angle_deg = Some((cur + delta).rem_euclid(180.0));
                        }
                        if let Some(ar) = hint.nib_ar {
                            p.nib_ar = Some(ar.clamp(0.25, 1.0));
                        }
                    }
                }
            }
            other => {
                applied = false;
                report.constraint_conflicts.push(ConstraintConflict {
                    stroke_id: Some(sid),
                    action: other.to_string(),
                    reason: format!("unsupported stroke hint action '{other}'"),
                });
            }
        }

        if applied {
            report.applied_count += 1;
            if !report.affected_strokes.contains(&sid) {
                report.affected_strokes.push(sid);
            }
        }
    }

    // 4. 执行全局提示 global_hints（跳过被冻结的笔画）
    for gh in &constraints.global_hints {
        match gh.action.as_str() {
            "shift_all" | "translate_all" => {
                if let Some(d) = gh.delta_em {
                    let dx = d[0] * scale;
                    let dy = d[1] * scale;
                    for (sid, st) in strokes.iter_mut().enumerate() {
                        if report.frozen_strokes.contains(&sid) {
                            continue;
                        }
                        for p in &mut st.points {
                            p.x = (p.x + dx).clamp(0.0, ws_f - 1.0);
                            p.y = (p.y + dy).clamp(0.0, ws_f - 1.0);
                        }
                        if !report.affected_strokes.contains(&sid) {
                            report.affected_strokes.push(sid);
                        }
                    }
                    report.applied_count += 1;
                }
            }
            "widen_all" => {
                for (sid, st) in strokes.iter_mut().enumerate() {
                    if report.frozen_strokes.contains(&sid) {
                        continue;
                    }
                    scale_stroke_width(st, 1.10, None);
                    if !report.affected_strokes.contains(&sid) {
                        report.affected_strokes.push(sid);
                    }
                }
                report.applied_count += 1;
            }
            "narrow_all" => {
                for (sid, st) in strokes.iter_mut().enumerate() {
                    if report.frozen_strokes.contains(&sid) {
                        continue;
                    }
                    scale_stroke_width(st, 0.90, None);
                    if !report.affected_strokes.contains(&sid) {
                        report.affected_strokes.push(sid);
                    }
                }
                report.applied_count += 1;
            }
            other => {
                report.constraint_conflicts.push(ConstraintConflict {
                    stroke_id: None,
                    action: other.to_string(),
                    reason: format!("unsupported global hint action '{other}'"),
                });
            }
        }
    }

    report
}

/// 带可选空间权重图 `weight_map` 的局部 ROI 分层损失。
fn weighted_roi_loss(
    cache: &TargetFieldCache,
    target_ink: &[f32],
    pred_ink: &[f32],
    strokes: &[PlannedStroke],
    em_per_work_px: f32,
    weight_map: Option<&[f32]>,
) -> (f32, QualityMetricsIr) {
    let (m, _, _) =
        compute_extended_metrics_with_cache(target_ink, pred_ink, strokes, cache, em_per_work_px);
    let Some(wm) = weight_map else {
        return (m.total_loss, m);
    };
    if wm.len() != target_ink.len() || wm.len() != pred_ink.len() {
        return (m.total_loss, m);
    }
    let mut w_l1_num = 0.0f64;
    let mut w_den = 0.0f64;
    for i in 0..wm.len() {
        let w = wm[i].clamp(0.1, 8.0) as f64;
        w_l1_num += w * (target_ink[i] - pred_ink[i]).abs() as f64;
        w_den += w;
    }
    let wl1 = if w_den > 1e-6 {
        (w_l1_num / w_den) as f32
    } else {
        m.l1_fine
    };
    // 在标准 total_loss 上融入加权区域 L1 项，使 Agent 关注区具备更高梯度优先级
    let loss = m.total_loss + 0.65 * (wl1 - m.l1_fine).max(-0.15);
    (loss, m)
}

/// 轻量级内层搜索损失（O(N) 单遍 L1 + Soft-IoU + 可选权重图，避免内层循环重复全图 EDT 与 BFS）。
fn fast_weighted_roi_loss(target_ink: &[f32], pred_ink: &[f32], weight_map: Option<&[f32]>) -> f32 {
    let n = target_ink.len().min(pred_ink.len());
    if n == 0 {
        return 1.0;
    }
    let mut l1_sum = 0.0f64;
    let mut inter = 0.0f64;
    let mut union = 0.0f64;
    let mut w_l1_num = 0.0f64;
    let mut w_den = 0.0f64;
    let use_wm = weight_map.is_some_and(|wm| wm.len() >= n);
    let wm_slice = weight_map.unwrap_or(&[]);
    for i in 0..n {
        let t = target_ink[i].clamp(0.0, 1.0) as f64;
        let p = pred_ink[i].clamp(0.0, 1.0) as f64;
        let diff = (t - p).abs();
        l1_sum += diff;
        inter += t.min(p);
        union += t.max(p);
        if use_wm {
            let w = wm_slice[i].clamp(0.1, 8.0) as f64;
            w_l1_num += w * diff;
            w_den += w;
        }
    }
    let l1 = (l1_sum / n as f64) as f32;
    let soft_iou = if union > 1e-6 {
        (inter / union) as f32
    } else {
        1.0
    };
    let base = 0.55 * (1.0 - soft_iou) + 0.45 * l1;
    if use_wm && w_den > 1e-6 {
        let wl1 = (w_l1_num / w_den) as f32;
        base + 0.65 * (wl1 - l1).max(-0.15)
    } else {
        base
    }
}

/// 对单字执行 Agent 约束 + 局部 ROI 物理精修（带严格单调回滚保护与 `fix_stroke` 冻结）。
pub fn refine_glyph_roi(
    fc: &mut FittedCharResult,
    mat: &FittedMaterialParams,
    work_size: u32,
    seed: u64,
    constraints: &AgentConstraints,
    weight_map: Option<&[f32]>,
    max_local_steps: usize,
) -> RefineGlyphOutput {
    let ws = work_size as usize;
    let stroke_count_before = fc.strokes.len();
    let cache = TargetFieldCache::build(&fc.target_work_ink, ws);

    let baseline_ink = if fc.final_work_ink.len() == ws * ws {
        fc.final_work_ink.clone()
    } else {
        render_strokes_to_ink_map(&fc.strokes, mat, work_size, seed)
    };
    let (baseline_loss, before_metrics) = weighted_roi_loss(
        &cache,
        &fc.target_work_ink,
        &baseline_ink,
        &fc.strokes,
        1000.0 / ws as f32,
        weight_map,
    );

    let backup_strokes = fc.strokes.clone();
    let backup_ink = baseline_ink;

    // 计算当前字的 em→work 缩放与原点（使 delta_em 精准映射到 work_size 像素）
    let mut ink_x0 = ws as f32;
    let mut ink_y0 = ws as f32;
    let mut ink_x1 = 0.0f32;
    let mut ink_y1 = 0.0f32;
    for y in 0..ws {
        for x in 0..ws {
            if fc.target_work_ink[y * ws + x] > 0.14 {
                ink_x0 = ink_x0.min(x as f32);
                ink_y0 = ink_y0.min(y as f32);
                ink_x1 = ink_x1.max(x as f32);
                ink_y1 = ink_y1.max(y as f32);
            }
        }
    }
    let span = (ink_x1 - ink_x0).max(ink_y1 - ink_y0).max(ws as f32 * 0.5);
    let em_to_work = span / 880.0;
    let em_origin = [
        0.5 * (ink_x0 + ink_x1) - 500.0 * em_to_work,
        0.5 * (ink_y0 + ink_y1) - 500.0 * em_to_work,
    ];

    let mut report = apply_agent_constraints(
        &mut fc.strokes,
        constraints,
        work_size,
        em_to_work,
        em_origin,
    );

    let mut eval_count = 0usize;

    // 确定局部精修目标笔画（优先受约束影响的未冻结笔画；若无则按全部未冻结笔画）
    let target_sids: Vec<usize> = if !report.affected_strokes.is_empty() {
        report
            .affected_strokes
            .iter()
            .copied()
            .filter(|&sid| sid < fc.strokes.len() && !report.frozen_strokes.contains(&sid))
            .collect()
    } else {
        (0..fc.strokes.len())
            .filter(|sid| !report.frozen_strokes.contains(sid))
            .collect()
    };

    let step_budget = max_local_steps.clamp(2, 24);
    let ws_f = work_size as f32;
    let shift_step = (ws_f * 0.015).max(1.0);
    let dirs: [(f32, f32); 4] = [
        (shift_step, 0.0),
        (-shift_step, 0.0),
        (0.0, shift_step),
        (0.0, -shift_step),
    ];

    // 局部坐标 + 笔宽微调（预渲染逐笔墨图缓存，O(N) 一次光栅化替代 K*(N-1) 次全字重渲染）
    let mut step_used = 0usize;
    let n_px = ws * ws;
    let mut comp_buf = vec![0.0f32; n_px];
    let mut bg_ink = vec![0.0f32; n_px];
    let mut per_stroke_inks: Vec<Vec<f32>> = if fc.strokes.len() > 1 && !target_sids.is_empty() {
        (0..fc.strokes.len())
            .map(|i| render_strokes_to_ink_map_ex(&fc.strokes[i..=i], mat, work_size, seed, true))
            .collect()
    } else {
        Vec::new()
    };
    for &sid in &target_sids {
        if step_used >= step_budget || sid >= fc.strokes.len() {
            break;
        }
        let has_bg = fc.strokes.len() > 1;
        if has_bg {
            bg_ink.fill(0.0);
            for (j, s_ink) in per_stroke_inks.iter().enumerate() {
                if j == sid {
                    continue;
                }
                for i in 0..n_px {
                    if s_ink[i] > bg_ink[i] {
                        bg_ink[i] = s_ink[i];
                    }
                }
            }
        }
        let mut local_best_loss = {
            let cur_single = if has_bg {
                &per_stroke_inks[sid]
            } else {
                per_stroke_inks.clear();
                per_stroke_inks.push(render_strokes_to_ink_map_ex(
                    &fc.strokes[sid..=sid],
                    mat,
                    work_size,
                    seed,
                    true,
                ));
                &per_stroke_inks[0]
            };
            if has_bg {
                for i in 0..n_px {
                    comp_buf[i] = bg_ink[i].max(cur_single[i]);
                }
            } else {
                comp_buf.copy_from_slice(cur_single);
            }
            fast_weighted_roi_loss(&fc.target_work_ink, &comp_buf, weight_map)
        };
        let stroke_start_loss = local_best_loss;

        // 1) 4 向平移探索
        for &(dx, dy) in &dirs {
            if step_used >= step_budget {
                break;
            }
            let saved = fc.strokes[sid].clone();
            for p in &mut fc.strokes[sid].points {
                p.x = (p.x + dx).clamp(0.0, ws_f - 1.0);
                p.y = (p.y + dy).clamp(0.0, ws_f - 1.0);
            }
            let single_ink =
                render_strokes_to_ink_map_ex(&fc.strokes[sid..=sid], mat, work_size, seed, true);
            if has_bg {
                for i in 0..n_px {
                    comp_buf[i] = bg_ink[i].max(single_ink[i]);
                }
            } else {
                comp_buf.copy_from_slice(&single_ink);
            }
            eval_count += 1;
            step_used += 1;
            let cand_loss = fast_weighted_roi_loss(&fc.target_work_ink, &comp_buf, weight_map);
            if cand_loss + 1e-4 < local_best_loss {
                local_best_loss = cand_loss;
            } else {
                fc.strokes[sid] = saved;
            }
        }
        // 2) 笔宽微调（加粗/变细 8%）
        for &wr in &[1.08f32, 0.92f32] {
            if step_used >= step_budget {
                break;
            }
            let saved = fc.strokes[sid].clone();
            scale_stroke_width(&mut fc.strokes[sid], wr, None);
            let single_ink =
                render_strokes_to_ink_map_ex(&fc.strokes[sid..=sid], mat, work_size, seed, true);
            if has_bg {
                for i in 0..n_px {
                    comp_buf[i] = bg_ink[i].max(single_ink[i]);
                }
            } else {
                comp_buf.copy_from_slice(&single_ink);
            }
            eval_count += 1;
            step_used += 1;
            let cand_loss = fast_weighted_roi_loss(&fc.target_work_ink, &comp_buf, weight_map);
            if cand_loss + 1e-4 < local_best_loss {
                local_best_loss = cand_loss;
            } else {
                fc.strokes[sid] = saved;
            }
        }
        if has_bg && local_best_loss + 1e-5 < stroke_start_loss && sid < per_stroke_inks.len() {
            per_stroke_inks[sid] =
                render_strokes_to_ink_map_ex(&fc.strokes[sid..=sid], mat, work_size, seed, true);
        }
    }

    // 用完整物理管线做最终精确评估与严格单调回滚
    let final_full_ink = render_strokes_to_ink_map(&fc.strokes, mat, work_size, seed);
    eval_count += 1;
    let (final_loss, mut after_metrics) = weighted_roi_loss(
        &cache,
        &fc.target_work_ink,
        &final_full_ink,
        &fc.strokes,
        1000.0 / ws as f32,
        weight_map,
    );

    let mut rolled_back = false;
    let improved = final_loss + 1e-5 < baseline_loss;

    if !improved {
        // 严格单调回滚：只要最终损失未严格改善即回滚（hard_veto 仅作阻断/复核标记，绝不绕过回滚）
        fc.strokes = backup_strokes;
        fc.final_work_ink = backup_ink;
        after_metrics = before_metrics;
        if report.topology_edits_applied > 0 {
            report.topology_edits_rolled_back = report.topology_edits_applied;
        }
        rolled_back = true;
    } else {
        fc.final_work_ink = final_full_ink;
        fc.iterations += eval_count;
        // 严格保持 fc.final_metrics 与 evaluate_fit_loss 同口径，避免 256px+ 金字塔 refine_hi 因口径跳变误回滚
        fc.final_metrics = crate::callig_fit::evaluate_fit_loss(
            &fc.final_work_ink,
            &fc.target_work_ink,
            fc.target_stats,
            ws,
            fc.final_metrics.smooth_reg,
        );
    }

    RefineGlyphOutput {
        before_metrics,
        after_metrics,
        improved: !rolled_back && improved,
        rolled_back,
        stroke_count_before,
        stroke_count_after: fc.strokes.len(),
        constraints_report: report,
        eval_count,
    }
}

/// 将灰度墨韵图（`0.0=纸白`, `1.0=浓墨`）转为 RGBA8 图像（用于 `target.png` / `render.png`）。
pub fn render_gray_ink_rgba(ink: &[f32], size: u32) -> Vec<u8> {
    let n = (size as usize) * (size as usize);
    let mut rgba = vec![255u8; n * 4];
    for (i, &val) in ink.iter().enumerate().take(n) {
        let v = ((1.0 - val.clamp(0.0, 1.0)) * 255.0).round() as u8;
        let o = i * 4;
        rgba[o] = v;
        rgba[o + 1] = v;
        rgba[o + 2] = v;
        rgba[o + 3] = 255;
    }
    rgba
}

/// 渲染红蓝残差热力图 RGBA8（红 = 漏墨/欠墨，蓝 = 溢墨/多墨，白/浅灰 = 吻合）。
pub fn render_diff_heatmap_rgba(target: &[f32], pred: &[f32], size: u32) -> Vec<u8> {
    let n = (size as usize) * (size as usize);
    let mut rgba = vec![255u8; n * 4];
    for i in 0..n.min(target.len()).min(pred.len()) {
        let diff = target[i] - pred[i]; // >0: target 有墨但 pred 漏墨(红)；<0: pred 多墨(蓝)
        let mag = diff.abs().clamp(0.0, 1.0);
        let o = i * 4;
        if diff > 0.04 {
            // 漏墨 → 红色高亮
            rgba[o] = 255;
            rgba[o + 1] = ((1.0 - mag * 0.85) * 245.0).round() as u8;
            rgba[o + 2] = ((1.0 - mag * 0.90) * 245.0).round() as u8;
        } else if diff < -0.04 {
            // 多墨 → 蓝色高亮
            rgba[o] = ((1.0 - mag * 0.90) * 245.0).round() as u8;
            rgba[o + 1] = ((1.0 - mag * 0.72) * 245.0).round() as u8;
            rgba[o + 2] = 255;
        } else {
            // 吻合区 → 浅灰呈现底墨轮廓
            let base = ((1.0 - target[i].clamp(0.0, 1.0) * 0.35) * 248.0).round() as u8;
            rgba[o] = base;
            rgba[o + 1] = base;
            rgba[o + 2] = base;
        }
        rgba[o + 3] = 255;
    }
    rgba
}

fn draw_pixel_blend(rgba: &mut [u8], size: usize, x: i32, y: i32, rgb: [u8; 3], alpha: f32) {
    if x < 0 || y < 0 || x >= size as i32 || y >= size as i32 {
        return;
    }
    let o = (y as usize * size + x as usize) * 4;
    let a = alpha.clamp(0.0, 1.0);
    rgba[o] = (rgba[o] as f32 * (1.0 - a) + rgb[0] as f32 * a).round() as u8;
    rgba[o + 1] = (rgba[o + 1] as f32 * (1.0 - a) + rgb[1] as f32 * a).round() as u8;
    rgba[o + 2] = (rgba[o + 2] as f32 * (1.0 - a) + rgb[2] as f32 * a).round() as u8;
    rgba[o + 3] = 255;
}

fn draw_line(rgba: &mut [u8], size: usize, x0: f32, y0: f32, x1: f32, y1: f32, rgb: [u8; 3]) {
    let steps = libm::hypotf(x1 - x0, y1 - y0).ceil().max(1.0) as i32;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let px = (x0 + (x1 - x0) * t).round() as i32;
        let py = (y0 + (y1 - y0) * t).round() as i32;
        draw_pixel_blend(rgba, size, px, py, rgb, 0.92);
    }
}

fn draw_dot(rgba: &mut [u8], size: usize, cx: f32, cy: f32, radius: i32, rgb: [u8; 3]) {
    let ix = cx.round() as i32;
    let iy = cy.round() as i32;
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            if dx * dx + dy * dy <= radius * radius {
                draw_pixel_blend(rgba, size, ix + dx, iy + dy, rgb, 0.95);
            }
        }
    }
}

/// 渲染笔画编号着色骨架叠加图 RGBA8（浅灰原字底图 + 彩色笔画中心线 + 绿起笔/红收笔锚点）。
pub fn render_stroke_overlay_rgba(target: &[f32], strokes: &[PlannedStroke], size: u32) -> Vec<u8> {
    let sz = size as usize;
    let n = sz * sz;
    let mut rgba = vec![255u8; n * 4];
    for (i, &val) in target.iter().enumerate().take(n) {
        let v = ((1.0 - val.clamp(0.0, 1.0) * 0.45) * 252.0).round() as u8;
        let o = i * 4;
        rgba[o] = v;
        rgba[o + 1] = v;
        rgba[o + 2] = v;
        rgba[o + 3] = 255;
    }
    const PALETTE: [[u8; 3]; 8] = [
        [220, 38, 38],
        [37, 99, 235],
        [22, 163, 74],
        [217, 119, 6],
        [147, 51, 234],
        [13, 148, 136],
        [219, 39, 119],
        [79, 70, 229],
    ];
    for (si, st) in strokes.iter().enumerate() {
        let color = PALETTE[si % PALETTE.len()];
        for w in st.points.windows(2) {
            draw_line(&mut rgba, sz, w[0].x, w[0].y, w[1].x, w[1].y, color);
        }
        if let Some(first) = st.points.first() {
            draw_dot(&mut rgba, sz, first.x, first.y, 2, [22, 163, 74]);
        }
        if let Some(last) = st.points.last() {
            draw_dot(&mut rgba, sz, last.x, last.y, 2, [220, 38, 38]);
        }
    }
    rgba
}

/// 从 RGBA8 图像裁切并最近邻放大指定局部区域（用于 `zoom_entry.png` / `zoom_corner.png` / `zoom_exit.png` / `zoom_hotspot_0.png`）。
pub fn crop_zoom_rgba(
    rgba: &[u8],
    width: u32,
    height: u32,
    center_x: f32,
    center_y: f32,
    crop_half: i32,
    out_size: u32,
) -> Vec<u8> {
    let w = width as i32;
    let h = height as i32;
    let os = out_size.max(16) as usize;
    let half = crop_half.max(8);
    let x0 = (center_x.round() as i32 - half).clamp(0, (w - 2 * half).max(0));
    let y0 = (center_y.round() as i32 - half).clamp(0, (h - 2 * half).max(0));
    let span = (2 * half).min(w).min(h).max(1) as f32;

    let mut out = vec![255u8; os * os * 4];
    for oy in 0..os {
        let sy = ((y0 as f32 + (oy as f32 + 0.5) * span / os as f32) as i32).clamp(0, h - 1);
        for ox in 0..os {
            let sx = ((x0 as f32 + (ox as f32 + 0.5) * span / os as f32) as i32).clamp(0, w - 1);
            let si = (sy as usize * width as usize + sx as usize) * 4;
            let di = (oy * os + ox) * 4;
            if si + 3 < rgba.len() {
                out[di..di + 4].copy_from_slice(&rgba[si..si + 4]);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::callig_fit_ir::{GlobalHint, StrokeHint, TopologyAction};
    use crate::hanzi_skeleton::StrokeKind;

    fn sample_stroke(idx: usize, x0: f32, y0: f32, x1: f32, y1: f32) -> PlannedStroke {
        let pts: Vec<PlannedStrokePoint> = (0..5)
            .map(|i| {
                let t = i as f32 / 4.0;
                PlannedStrokePoint {
                    x: x0 + (x1 - x0) * t,
                    y: y0 + (y1 - y0) * t,
                    z: 0.3,
                    pressure: 0.6 + 0.2 * (1.0 - (t - 0.5).abs() * 2.0),
                    tilt_x: 0.0,
                    tilt_y: 0.0,
                    roll_deg: 0.0,
                    speed_px_s: 120.0,
                    dwell_ms: if i == 0 || i == 4 { 20.0 } else { 0.0 },
                    time_ms: i as f32 * 25.0,
                    width_scale: None,
                    width_left: Some(3.0),
                    width_right: Some(3.0),
                    nib_angle_deg: Some(45.0),
                    nib_ar: Some(0.60),
                    tilt_angle_deg: None,
                }
            })
            .collect();
        PlannedStroke {
            stroke_index: idx,
            kind: StrokeKind::Heng,
            is_primary: true,
            component_slot: 0,
            entry_style: "cangfeng".to_string(),
            exit_style: "huifeng".to_string(),
            edge_mode: "zhongfeng".to_string(),
            corner_style: "yuanzhuan".to_string(),
            brush_size_px: 8.0,
            qiansi_from_prev: false,
            duration_ms: 100.0,
            recommended_pressure_curve: "kai_steady".to_string(),
            recommended_speed_curve: "steady".to_string(),
            points: pts,
            airborne_to_next: Vec::new(),
            qiansi_bridge_from_prev: Vec::new(),
            connection_style: ConnectionStyle::Independent,
            key_actions: Vec::new(),
        }
    }

    #[test]
    fn identifiability_adapts_to_nib_features() {
        let flat_strokes = vec![sample_stroke(0, 10.0, 32.0, 54.0, 32.0)];
        let (id, amb) = estimate_kinematics_identifiability(&flat_strokes);
        assert!(id.contains(&"x".to_string()));
        assert!(id.contains(&"nib_ar".to_string()));
        assert!(id.contains(&"nib_angle".to_string()));
        assert!(amb.contains(&"roll_deg".to_string()));

        let mut round_strokes = flat_strokes;
        for p in &mut round_strokes[0].points {
            p.nib_ar = Some(1.0);
            p.nib_angle_deg = None;
        }
        let (id2, amb2) = estimate_kinematics_identifiability(&round_strokes);
        assert!(!id2.contains(&"nib_ar".to_string()));
        assert!(amb2.contains(&"nib_ar".to_string()));
        assert!(amb2.contains(&"nib_angle".to_string()));
    }

    #[test]
    fn all_seven_topology_edits_and_mogu_aliases_work() {
        let mut strokes = vec![
            sample_stroke(0, 12.0, 20.0, 52.0, 20.0),
            sample_stroke(1, 32.0, 10.0, 32.0, 54.0),
        ];
        // 1. split + move_slot + reverse + add + reorder + merge + delete
        let c1 = AgentConstraints {
            topology_actions: vec![
                TopologyAction {
                    action: "split_stroke".to_string(),
                    stroke_id: Some(0),
                    other_stroke_id: None,
                    at_s: Some(0.5),
                    component_slot: None,
                    kind: None,
                    approx_polyline_em: None,
                    order: None,
                },
                TopologyAction {
                    action: "move_stroke_to_slot".to_string(),
                    stroke_id: Some(2),
                    other_stroke_id: None,
                    at_s: None,
                    component_slot: Some(1),
                    kind: None,
                    approx_polyline_em: None,
                    order: None,
                },
                TopologyAction {
                    action: "reverse_stroke".to_string(),
                    stroke_id: Some(1),
                    other_stroke_id: None,
                    at_s: None,
                    component_slot: None,
                    kind: None,
                    approx_polyline_em: None,
                    order: None,
                },
                TopologyAction {
                    action: "add_stroke".to_string(),
                    stroke_id: None,
                    other_stroke_id: None,
                    at_s: None,
                    component_slot: Some(2),
                    kind: Some("dian".to_string()),
                    approx_polyline_em: Some(vec![[450.0, 450.0], [520.0, 510.0]]),
                    order: None,
                },
            ],
            ..Default::default()
        };
        let rep1 = apply_agent_constraints(&mut strokes, &c1, 64, 0.064, [0.0, 0.0]);
        assert_eq!(rep1.topology_edits_applied, 4);
        assert_eq!(strokes.len(), 4);
        assert_eq!(strokes[2].component_slot, 1);
        assert_eq!(strokes[3].kind, StrokeKind::Dian);

        // reorder + merge + delete
        let c2 = AgentConstraints {
            topology_actions: vec![
                TopologyAction {
                    action: "reorder_strokes".to_string(),
                    stroke_id: None,
                    other_stroke_id: None,
                    at_s: None,
                    component_slot: None,
                    kind: None,
                    approx_polyline_em: None,
                    order: Some(vec![0, 1, 3, 2]),
                },
                TopologyAction {
                    action: "merge_strokes".to_string(),
                    stroke_id: Some(1),
                    other_stroke_id: Some(2),
                    at_s: None,
                    component_slot: None,
                    kind: None,
                    approx_polyline_em: None,
                    order: None,
                },
                TopologyAction {
                    action: "delete_stroke".to_string(),
                    stroke_id: Some(2),
                    other_stroke_id: None,
                    at_s: None,
                    component_slot: None,
                    kind: None,
                    approx_polyline_em: None,
                    order: None,
                },
            ],
            stroke_hints: vec![
                StrokeHint {
                    stroke_id: 0,
                    action: "fix_stroke".to_string(),
                    delta_em: None,
                    region: None,
                    ratio: None,
                    value: None,
                    nib_angle_deg: None,
                    angle_delta_deg: None,
                    nib_ar: None,
                    max_steps: None,
                },
                StrokeHint {
                    stroke_id: 0,
                    action: "widen_stroke".to_string(),
                    delta_em: None,
                    region: None,
                    ratio: Some(1.3),
                    value: None,
                    nib_angle_deg: None,
                    angle_delta_deg: None,
                    nib_ar: None,
                    max_steps: None,
                },
                StrokeHint {
                    stroke_id: 1,
                    action: "shorten_exit".to_string(),
                    delta_em: Some([40.0, 0.0]),
                    region: None,
                    ratio: None,
                    value: None,
                    nib_angle_deg: None,
                    angle_delta_deg: None,
                    nib_ar: None,
                    max_steps: None,
                },
                StrokeHint {
                    stroke_id: 1,
                    action: "sharpen_corner".to_string(),
                    delta_em: None,
                    region: None,
                    ratio: Some(1.2),
                    value: None,
                    nib_angle_deg: None,
                    angle_delta_deg: None,
                    nib_ar: None,
                    max_steps: None,
                },
                StrokeHint {
                    stroke_id: 1,
                    action: "adjust_arch".to_string(),
                    delta_em: Some([0.0, 20.0]),
                    region: None,
                    ratio: None,
                    value: None,
                    nib_angle_deg: None,
                    angle_delta_deg: None,
                    nib_ar: None,
                    max_steps: None,
                },
                StrokeHint {
                    stroke_id: 1,
                    action: "rotate_nib".to_string(),
                    delta_em: None,
                    region: None,
                    ratio: None,
                    value: None,
                    nib_angle_deg: Some(52.0),
                    angle_delta_deg: None,
                    nib_ar: Some(0.55),
                    max_steps: None,
                },
            ],
            global_hints: vec![GlobalHint {
                action: "shift_all".to_string(),
                delta_em: Some([10.0, -5.0]),
            }],
            ..Default::default()
        };
        let rep2 = apply_agent_constraints(&mut strokes, &c2, 64, 0.064, [0.0, 0.0]);
        assert_eq!(rep2.topology_edits_applied, 3);
        assert_eq!(strokes.len(), 2);
        // stroke 0 was frozen, so widen_stroke on stroke 0 must record a conflict
        assert!(rep2
            .constraint_conflicts
            .iter()
            .any(|c| c.stroke_id == Some(0) && c.action == "widen_stroke"));
        assert_eq!(strokes[1].corner_style, "fangzhe");
        assert_eq!(strokes[1].points[0].nib_angle_deg, Some(52.0));
    }

    #[test]
    fn evidence_pack_renders_valid_dimensions() {
        let target = vec![0.2f32; 64 * 64];
        let pred = vec![0.5f32; 64 * 64];
        let st = vec![sample_stroke(0, 10.0, 32.0, 54.0, 32.0)];
        let g = render_gray_ink_rgba(&target, 64);
        let d = render_diff_heatmap_rgba(&target, &pred, 64);
        let o = render_stroke_overlay_rgba(&target, &st, 64);
        let z = crop_zoom_rgba(&o, 64, 64, 10.0, 32.0, 12, 96);
        assert_eq!(g.len(), 64 * 64 * 4);
        assert_eq!(d.len(), 64 * 64 * 4);
        assert_eq!(o.len(), 64 * 64 * 4);
        assert_eq!(z.len(), 96 * 96 * 4);
    }

    #[test]
    fn regression_weighted_roi_loss_arg_order_and_strict_hard_veto_rollback() {
        let ws = 64usize;
        let mut target = vec![0.0f32; ws * ws];
        let mut pred = vec![0.0f32; ws * ws];
        for y in 20..28 {
            for x in 12..52 {
                target[y * ws + x] = 0.85;
            }
        }
        for y in 36..44 {
            for x in 12..52 {
                pred[y * ws + x] = 0.85;
            }
        }
        let st = vec![sample_stroke(0, 12.0, 24.0, 52.0, 24.0)];
        let cache = TargetFieldCache::build(&target, ws);
        let (_, m_roi) = weighted_roi_loss(&cache, &target, &pred, &st, 1000.0 / ws as f32, None);
        let (m_ref, _, _) =
            compute_extended_metrics_with_cache(&target, &pred, &st, &cache, 1000.0 / ws as f32);
        // 参数顺序修复后 edge_chamfer_em 必须非零且与 compute_extended_metrics_with_cache 完全一致
        assert!(
            m_roi.edge_chamfer_em > 50.0,
            "edge_chamfer_em={}",
            m_roi.edge_chamfer_em
        );
        assert!((m_roi.edge_chamfer_em - m_ref.edge_chamfer_em).abs() < 1e-4);

        // 即使带 hard_veto，使拟合变差的约束也必须严格回滚
        let mat = FittedMaterialParams::default();
        let good_ink = render_strokes_to_ink_map(&st, &mat, 64, 7);
        let mut fc = FittedCharResult {
            expected_strokes: 0,
            ch: "一".into(),
            topology_source: "prior".into(),
            crop_box: CharCropBox {
                x: 0,
                y: 0,
                w: 64,
                h: 64,
                col: 0,
                row: 0,
            },
            source_to_work: SourceToWorkAffine::from_crop(
                CharCropBox {
                    x: 0,
                    y: 0,
                    w: 64,
                    h: 64,
                    col: 0,
                    row: 0,
                },
                64,
            ),
            target_stats: crate::callig_fit::compute_ink_image_stats(&good_ink, 64),
            warm_start_metrics: FitLossMetrics::default(),
            post_material_metrics: FitLossMetrics::default(),
            final_metrics: FitLossMetrics::default(),
            iterations: 1,
            strokes: st.clone(),
            target_work_ink: good_ink.clone(),
            warm_work_ink: Vec::new(),
            final_work_ink: good_ink,
        };
        let bad_constraints = AgentConstraints {
            hard_veto: vec!["broken_structure".into()],
            stroke_hints: vec![StrokeHint {
                stroke_id: 0,
                action: "shift".into(),
                delta_em: Some([0.0, 300.0]),
                region: None,
                ratio: None,
                value: None,
                nib_angle_deg: None,
                angle_delta_deg: None,
                nib_ar: None,
                max_steps: None,
            }],
            ..Default::default()
        };
        let out = refine_glyph_roi(&mut fc, &mat, 64, 7, &bad_constraints, None, 2);
        assert!(
            out.rolled_back,
            "degrading constraints must strictly roll back even with hard_veto"
        );
        assert!(out.constraints_report.hard_veto_triggered);
        assert!((fc.strokes[0].points[0].y - 24.0).abs() < 1e-3);
    }

    #[test]
    fn regression_topology_remaps_hints_merge_order_mogu_aliases_and_state_compression() {
        let mut strokes = vec![
            sample_stroke(0, 10.0, 20.0, 50.0, 20.0),
            sample_stroke(1, 10.0, 40.0, 50.0, 40.0),
        ];
        // split_stroke(0) 会把原 stroke 1 推到下标 2；后续针对原 stroke 1 的 widen/thin/curve/set_nib 必须命中下标 2
        let c = AgentConstraints {
            topology_actions: vec![TopologyAction {
                action: "split_stroke".into(),
                stroke_id: Some(0),
                other_stroke_id: None,
                at_s: Some(0.5),
                component_slot: None,
                kind: None,
                approx_polyline_em: None,
                order: None,
            }],
            stroke_hints: vec![
                StrokeHint {
                    stroke_id: 1,
                    action: "widen".into(),
                    delta_em: None,
                    region: None,
                    ratio: Some(1.25),
                    value: None,
                    nib_angle_deg: None,
                    angle_delta_deg: None,
                    nib_ar: None,
                    max_steps: None,
                },
                StrokeHint {
                    stroke_id: 1,
                    action: "thin".into(),
                    delta_em: None,
                    region: None,
                    ratio: Some(0.90),
                    value: None,
                    nib_angle_deg: None,
                    angle_delta_deg: None,
                    nib_ar: None,
                    max_steps: None,
                },
                StrokeHint {
                    stroke_id: 1,
                    action: "curve".into(),
                    delta_em: Some([0.0, 15.0]),
                    region: None,
                    ratio: None,
                    value: None,
                    nib_angle_deg: None,
                    angle_delta_deg: None,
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
                    nib_angle_deg: Some(48.0),
                    angle_delta_deg: None,
                    nib_ar: Some(0.60),
                    max_steps: None,
                },
                StrokeHint {
                    stroke_id: 1,
                    action: "shorten".into(),
                    delta_em: Some([10.0, 0.0]),
                    region: Some("exit".into()),
                    ratio: None,
                    value: None,
                    nib_angle_deg: None,
                    angle_delta_deg: None,
                    nib_ar: None,
                    max_steps: None,
                },
            ],
            ..Default::default()
        };
        let rep = apply_agent_constraints(&mut strokes, &c, 64, 0.064, [0.0, 0.0]);
        assert_eq!(strokes.len(), 3);
        assert!(
            rep.constraint_conflicts.is_empty(),
            "all mogu aliases must succeed: {:?}",
            rep.constraint_conflicts
        );
        // 确认被改到的是原 stroke 1（现位于 strokes[2]），而不是拆分出来的 strokes[1]
        assert_eq!(strokes[1].points[0].nib_angle_deg, Some(45.0));
        assert_eq!(strokes[2].points[0].nib_angle_deg, Some(48.0));

        // 测试 merge_strokes(b, a) 当 a > b 时依然保持笔顺（先小下标后大下标）
        let mut s_order = vec![
            sample_stroke(0, 10.0, 10.0, 20.0, 10.0),
            sample_stroke(1, 30.0, 10.0, 40.0, 10.0),
        ];
        let c_merge = AgentConstraints {
            topology_actions: vec![TopologyAction {
                action: "merge_strokes".into(),
                stroke_id: Some(1),
                other_stroke_id: Some(0),
                at_s: None,
                component_slot: None,
                kind: None,
                approx_polyline_em: None,
                order: None,
            }],
            ..Default::default()
        };
        let _ = apply_agent_constraints(&mut s_order, &c_merge, 64, 0.064, [0.0, 0.0]);
        assert_eq!(s_order.len(), 1);
        assert!(s_order[0].points.first().unwrap().x < s_order[0].points.last().unwrap().x);

        // 测试压缩 fit_state.bin 编解码与版本校验
        let state = FitState {
            state_version: FIT_STATE_VERSION,
            plate_id: "p0".into(),
            config_hash: "h".into(),
            script: "kaishu".into(),
            work_size_px: 64,
            round: 0,
            seed: 1,
            paper_rgb: [244, 240, 232],
            is_rubbing_inverted: false,
            seal_pixels_removed: 0,
            material: FittedMaterialParams::default(),
            image_path: "test.png".into(),
            image_sha256: "abc".into(),
            image_width: 256,
            image_height: 256,
            layout_mode: "vertical_rtl".into(),
            script_variant: "auto".into(),
            master_id: Some("yanti".into()),
            work_id: Some("w0".into()),
            provenance_grade: "authentic".into(),
            crop_manifest_id: None,
            kind: "plate_fit".into(),
            fitted_nib_angle_deg: Some(45.0),
            fitted_nib_ar: Some(0.62),
            side_brush_ratio: 0.15,
            material_confidence: 0.88,
            glyphs: vec![FitGlyphState {
                glyph_id: "yanti/w0/永/0".into(),
                ch: "永".into(),
                topology_source: "prior".into(),
                expected_strokes: 5,
                crop_box: CharCropBox {
                    x: 0,
                    y: 0,
                    w: 64,
                    h: 64,
                    col: 0,
                    row: 0,
                },
                source_to_work: SourceToWorkAffine::from_crop(
                    CharCropBox {
                        x: 0,
                        y: 0,
                        w: 64,
                        h: 64,
                        col: 0,
                        row: 0,
                    },
                    64,
                ),
                strokes,
                target_work_ink: vec![0.1f32; 64 * 64],
                final_work_ink: vec![0.1f32; 64 * 64],
                final_metrics: FitLossMetrics::default(),
                iterations: 4,
            }],
        };
        let raw_json = serde_json::to_vec(&state).unwrap();
        let compressed = encode_fit_state_bytes(&state).unwrap();
        assert!(
            compressed.len() * 4 < raw_json.len(),
            "zlib compression should shrink fit_state.bin >4x"
        );
        let decoded = decode_fit_state_bytes(&compressed).unwrap();
        assert_eq!(decoded.image_path, "test.png");
        assert_eq!(decoded.glyphs[0].glyph_id, "yanti/w0/永/0");
        assert_eq!(decoded.glyphs[0].expected_strokes, 5);

        let mut bad_ver = state;
        bad_ver.state_version = 999;
        let bad_bytes = encode_fit_state_bytes(&bad_ver).unwrap();
        assert!(decode_fit_state_bytes(&bad_bytes).is_err());
    }

    #[test]
    fn refine_glyph_roi_keeps_fit_loss_scale_parity() {
        let ws = 64usize;
        let mut target = vec![0.0f32; ws * ws];
        for y in 28..36 {
            for x in 10..54 {
                target[y * ws + x] = 0.92;
            }
        }
        let target_stats = crate::callig_fit::compute_ink_image_stats(&target, ws);
        // 故意偏置一条横画 4px，让 refine_glyph_roi 通过局部平移获得改善
        let mut strokes = vec![sample_stroke(0, 10.0, 27.0, 54.0, 27.0)];
        strokes[0].brush_size_px = 7.5;
        let mat = FittedMaterialParams {
            size_scale: 1.0,
            ..FittedMaterialParams::default()
        };
        let init_ink = render_strokes_to_ink_map(&strokes, &mat, ws as u32, 3);
        let init_m =
            crate::callig_fit::evaluate_fit_loss(&init_ink, &target, target_stats, ws, 0.0);
        let crop = CharCropBox {
            x: 0,
            y: 0,
            w: ws as u32,
            h: ws as u32,
            col: 0,
            row: 0,
        };
        let mut fc = FittedCharResult {
            ch: "一".into(),
            topology_source: "prior".into(),
            expected_strokes: 1,
            crop_box: crop,
            source_to_work: SourceToWorkAffine::from_crop(crop, ws as u32),
            target_stats,
            warm_start_metrics: init_m,
            post_material_metrics: init_m,
            final_metrics: init_m,
            iterations: 1,
            strokes,
            target_work_ink: target.clone(),
            warm_work_ink: Vec::new(),
            final_work_ink: init_ink,
        };
        let out = refine_glyph_roi(
            &mut fc,
            &mat,
            ws as u32,
            3,
            &AgentConstraints::default(),
            None,
            12,
        );
        assert!(
            out.improved,
            "offset stroke should improve under refine_glyph_roi"
        );
        let recomputed = crate::callig_fit::evaluate_fit_loss(
            &fc.final_work_ink,
            &target,
            target_stats,
            ws,
            0.0,
        );
        assert!(
            (fc.final_metrics.total_loss - recomputed.total_loss).abs() < 1e-5,
            "fc.final_metrics.total_loss ({:.5}) must match evaluate_fit_loss ({:.5}), not QualityMetricsIr ({:.5})",
            fc.final_metrics.total_loss,
            recomputed.total_loss,
            out.after_metrics.total_loss
        );
        assert!(
            fc.final_metrics.total_loss < init_m.total_loss,
            "improved refine should lower evaluate_fit_loss: init={:.4}, after={:.4}",
            init_m.total_loss,
            fc.final_metrics.total_loss
        );
    }

    #[test]
    fn split_stroke_zero_length_does_not_panic() {
        let mut strokes = vec![sample_stroke(0, 32.0, 32.0, 32.0, 32.0)];
        let c = AgentConstraints {
            topology_actions: vec![TopologyAction {
                action: "split_stroke".into(),
                stroke_id: Some(0),
                other_stroke_id: None,
                at_s: Some(0.5),
                component_slot: None,
                kind: None,
                approx_polyline_em: None,
                order: None,
            }],
            ..Default::default()
        };
        let _ = apply_agent_constraints(&mut strokes, &c, 64, 0.064, [0.0, 0.0]);
        assert!(!strokes.is_empty());
    }

    #[test]
    fn angle_delta_deg_applies_relative_offset() {
        let mut s0 = sample_stroke(0, 10.0, 20.0, 50.0, 20.0);
        for pt in &mut s0.points {
            pt.nib_angle_deg = Some(45.0);
        }
        let mut strokes = vec![s0];
        let c = AgentConstraints {
            stroke_hints: vec![StrokeHint {
                stroke_id: 0,
                action: "rotate_nib".into(),
                delta_em: None,
                region: None,
                ratio: None,
                value: None,
                nib_angle_deg: None,
                angle_delta_deg: Some(15.0),
                nib_ar: None,
                max_steps: None,
            }],
            ..Default::default()
        };
        let rep = apply_agent_constraints(&mut strokes, &c, 64, 0.064, [0.0, 0.0]);
        assert!(rep.applied_count >= 1);
        let ang = strokes[0].points[0]
            .nib_angle_deg
            .expect("nib_angle_deg should be set");
        assert!((ang - 60.0).abs() < 1e-4, "expected 60.0, got {ang}");
    }

    #[test]
    fn chamfer_interior_edt_handles_truncated_mask_without_panic() {
        let out = crate::callig_fit_ir::chamfer_interior_edt(&[1u8; 4], 8);
        assert_eq!(out.len(), 64);
        assert!(out.iter().all(|&v| v == 0.0));
    }

    #[test]
    fn morphology_transfer_identity_preserves_brush_size_px() {
        let mut strokes = vec![sample_stroke(0, 10.0, 20.0, 54.0, 20.0)];
        for pt in &mut strokes[0].points {
            pt.width_left = None;
            pt.width_right = None;
        }
        let orig_brush = strokes[0].brush_size_px;
        let prior = crate::callig_fit_morph::MorphologyPrior::default();
        crate::callig_fit_morph::apply_morphology_transfer(&mut strokes, &prior, 128.0, 1.0);
        assert!(
            (strokes[0].brush_size_px - orig_brush).abs() < 1e-3,
            "identity morphology transfer must not halve brush_size_px: got {} vs {}",
            strokes[0].brush_size_px,
            orig_brush
        );
    }
}
