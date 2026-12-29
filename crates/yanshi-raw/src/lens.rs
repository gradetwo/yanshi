//! 镜头校正数学（设计 5.9.2／5.9.3／5.9.6，第四包）：标定插值、

use crate::frame::{
    AppliedLensProfile, LensCorrectionPlan, LensExif, TcaParams, VignetteModel, WarpModel,
    WarpRectilinearSet,
};
use crate::lens_db::{DistortionEntry, LensEntry, TcaEntry, VignettingEntry};

fn bracket(scale: &[f32], x: f32) -> (usize, usize, f32) {
    if scale.len() == 1 || x <= scale[0] {
        return (0, 0, 0.0);
    }
    let last = scale.len() - 1;
    if x >= scale[last] {
        return (last, last, 0.0);
    }
    let mut i = 0;
    while i + 1 < scale.len() && scale[i + 1] < x {
        i += 1;
    }
    let t = (x - scale[i]) / (scale[i + 1] - scale[i]);
    (i, i + 1, t)
}

fn sorted_unique(values: impl Iterator<Item = f32>) -> Vec<f32> {
    let mut out: Vec<f32> = values.filter(|v| v.is_finite()).collect();
    out.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    out.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    out
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// 畸变插值结果：PTLens 参数 + 是否只有非 PTLens 条目（被跳过）。
pub struct DistortionInterp {
    pub ptlens: Option<[f32; 3]>,
    /// 库里有畸变条目但模型全非 ptlens ⇒ true（调用方留痕「跳过」）。
    pub skipped_non_ptlens: bool,
}

/// 对焦距线性插值 PTLens (a, b, c)；同焦距多条取第一条（库数据口径）。
pub fn interpolate_distortion(entries: &[DistortionEntry], focal: f32) -> DistortionInterp {
    let usable: Vec<&DistortionEntry> = entries
        .iter()
        .filter(|e| e.model.eq_ignore_ascii_case("ptlens"))
        .collect();
    if usable.is_empty() {
        return DistortionInterp {
            ptlens: None,
            skipped_non_ptlens: !entries.is_empty(),
        };
    }
    let scale = sorted_unique(usable.iter().map(|e| e.focal));
    let coeffs_at = |f: f32| -> [f32; 3] {
        let e = usable
            .iter()
            .find(|e| (e.focal - f).abs() < 1e-6)
            .expect("刻度来自条目本身，必有对应条目");
        [e.a, e.b, e.c]
    };
    let (i0, i1, t) = bracket(&scale, focal);
    let ptlens = if i0 == i1 {
        coeffs_at(scale[i0])
    } else {
        lerp3(coeffs_at(scale[i0]), coeffs_at(scale[i1]), t)
    };
    DistortionInterp {
        ptlens: Some(ptlens),
        skipped_non_ptlens: false,
    }
}

/// 对焦距线性插值 TCA（linear/poly3 归一到 `TcaParams`）。
pub fn interpolate_tca(entries: &[TcaEntry], focal: f32) -> Option<TcaParams> {
    let usable: Vec<&TcaEntry> = entries
        .iter()
        .filter(|e| e.model.eq_ignore_ascii_case("linear") || e.model.eq_ignore_ascii_case("poly3"))
        .collect();
    if usable.is_empty() {
        return None;
    }
    let scale = sorted_unique(usable.iter().map(|e| e.focal));
    let at = |f: f32| -> (bool, [f32; 4]) {
        let e = usable
            .iter()
            .find(|e| (e.focal - f).abs() < 1e-6)
            .expect("刻度来自条目本身，必有对应条目");
        (
            e.model.eq_ignore_ascii_case("poly3"),
            [e.vr, e.vb, e.br, e.bb],
        )
    };
    let (i0, i1, t) = bracket(&scale, focal);
    let (poly_a, va) = at(scale[i0]);
    let (poly_b, vb) = at(scale[i1]);
    let mix = |a: f32, b: f32| a + (b - a) * t;
    Some(TcaParams {
        poly3: poly_a || poly_b,
        vr: mix(va[0], vb[0]),
        vb: mix(va[1], vb[1]),
        br: mix(va[2], vb[2]),
        bb: mix(va[3], vb[3]),
    })
}

/// 暗角插值结果（三维插值后的 pa 参数 + 两项「假定」标记）。
pub struct VignettingInterp {
    pub pa: [f32; 3],
    /// EXIF 无光圈 ⇒ 取了该焦距下任一可用光圈档（设计 5.9.3）。
    pub aperture_assumed: bool,
    /// EXIF 无对焦距离 ⇒ 取了最大距离档（设计 5.9.3）。
    pub distance_assumed: bool,
}

/// 暗角三维插值：先在每个包围焦距档内做 (光圈 log2, 距离 1/D) 双线性，
pub fn interpolate_vignetting(
    entries: &[VignettingEntry],
    focal: f32,
    aperture: Option<f32>,
    distance: Option<f32>,
) -> Option<VignettingInterp> {
    let usable: Vec<&VignettingEntry> = entries
        .iter()
        .filter(|e| e.model.eq_ignore_ascii_case("pa") && e.aperture > 0.0)
        .collect();
    if usable.is_empty() {
        return None;
    }
    let mut aperture_assumed = false;
    let mut distance_assumed = false;
    let target_ap = match aperture {
        Some(a) if a > 0.0 => a,
        _ => {
            aperture_assumed = true;
            usable
                .iter()
                .map(|e| e.aperture)
                .fold(f32::INFINITY, f32::min)
        }
    };
    let target_dist = match distance {
        Some(d) if d > 0.0 => d,
        _ => {
            distance_assumed = true;
            usable.iter().map(|e| e.distance).fold(0.0f32, f32::max)
        }
    };
    let at_focal = |f: f32| -> Option<[f32; 3]> {
        let points: Vec<&VignettingEntry> = usable
            .iter()
            .copied()
            .filter(|e| (e.focal - f).abs() < 1e-6)
            .collect();
        if points.is_empty() {
            return None;
        }
        let aps = sorted_unique(points.iter().map(|e| e.aperture));
        let dists_desc = {
            let mut v = sorted_unique(points.iter().map(|e| e.distance));
            v.reverse();
            v
        };
        let get = |ap: f32, d: f32| -> Option<[f32; 3]> {
            points
                .iter()
                .find(|e| (e.aperture - ap).abs() < 1e-6 && (e.distance - d).abs() < 1e-6)
                .map(|e| [e.k1, e.k2, e.k3])
        };
        let aps_log: Vec<f32> = aps.iter().map(|&a| libm::log2f(a)).collect();
        let dists_rec: Vec<f32> = dists_desc.iter().map(|&d| 1.0 / d).collect();
        let (a0, a1, ta) = bracket(&aps_log, libm::log2f(target_ap));
        let (d0, d1, td) = bracket(&dists_rec, 1.0 / target_dist);
        let corners = [
            get(aps[a0], dists_desc[d0]),
            get(aps[a0], dists_desc[d1]),
            get(aps[a1], dists_desc[d0]),
            get(aps[a1], dists_desc[d1]),
        ];
        if corners.iter().all(|c| c.is_some()) {
            let c: Vec<[f32; 3]> = corners.into_iter().map(|c| c.unwrap()).collect();
            let lo = lerp3(c[0], c[1], td);
            let hi = lerp3(c[2], c[3], td);
            return Some(lerp3(lo, hi, ta));
        }
        let tx = libm::log2f(target_ap);
        let ty = 1.0 / target_dist;
        let mut sum = [0.0f32; 3];
        let mut wsum = 0.0f32;
        for e in &points {
            let dx = libm::log2f(e.aperture) - tx;
            let dy = 1.0 / e.distance - ty;
            let dist2 = dx * dx + dy * dy;
            if dist2 < 1e-12 {
                return Some([e.k1, e.k2, e.k3]);
            }
            let w = 1.0 / dist2;
            for c in 0..3 {
                sum[c] += w * [e.k1, e.k2, e.k3][c];
            }
            wsum += w;
        }
        Some([sum[0] / wsum, sum[1] / wsum, sum[2] / wsum])
    };
    let scale = sorted_unique(usable.iter().map(|e| e.focal));
    let (f0, f1, tf) = bracket(&scale, focal);
    let pa = match (at_focal(scale[f0]), at_focal(scale[f1])) {
        (Some(a), Some(b)) => {
            if f0 == f1 {
                a
            } else {
                lerp3(a, b, tf)
            }
        }
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };
    Some(VignettingInterp {
        pa,
        aperture_assumed,
        distance_assumed,
    })
}

/// 一支镜头在本次拍摄参数下的解析结果（参数仍是库原样/标定口径，
pub struct LensfunResolution {
    pub distortion: Option<[f32; 3]>,
    pub distortion_skipped_non_ptlens: bool,
    pub tca: Option<TcaParams>,
    pub vignetting: Option<[f32; 3]>,
    pub aperture_assumed: bool,
    pub distance_assumed: bool,
    pub focal_mm_effective: f32,
}

/// 把库条目按拍摄参数解析成三项参数；焦距缺失 ⇒ `None`（无从插值，
pub fn resolve_lensfun(entry: &LensEntry, exif: &LensExif) -> Option<LensfunResolution> {
    let focal = exif.focal_mm?;
    if !focal.is_finite() || focal <= 0.0 {
        return None;
    }
    let distortion = interpolate_distortion(&entry.distortion, focal);
    let tca = interpolate_tca(&entry.tca, focal);
    let vig = interpolate_vignetting(
        &entry.vignetting,
        focal,
        exif.fnumber,
        exif.focus_distance_m,
    );
    Some(LensfunResolution {
        distortion: distortion.ptlens,
        distortion_skipped_non_ptlens: distortion.skipped_non_ptlens,
        tca,
        vignetting: vig.as_ref().map(|v| v.pa),
        aperture_assumed: vig.as_ref().map(|v| v.aperture_assumed).unwrap_or(false),
        distance_assumed: vig.as_ref().map(|v| v.distance_assumed).unwrap_or(false),
        focal_mm_effective: focal,
    })
}

/// pa 参数的画幅折算：V 的自变量 r 按 s 放大 ⇒ k1 按 s²、k2 按
pub fn pa_effective(k: [f32; 3], s: f32) -> [f32; 3] {
    let s2 = s * s;
    [k[0] * s2, k[1] * s2 * s2, k[2] * s2 * s2 * s2]
}

/// 由（三项参数 + 各项来源 + 文件校正参数）组装 plan 与落账 profile。
#[allow(clippy::too_many_arguments)]
pub fn build_plan_and_profile(
    distortion: Option<[f32; 3]>,
    tca: Option<TcaParams>,
    vignetting_pa: Option<[f32; 3]>,
    sources: serde_json::Value,
    file_warp: Option<(Vec<WarpRectilinearSet>, [f32; 2])>,
    file_vignette: Option<([f32; 5], [f32; 2])>,
    crop_ratio: f32,
    source_db: &str,
    db_version: &str,
    lens_id: &str,
    matched_via: &str,
    focal_mm_effective: Option<f32>,
) -> (LensCorrectionPlan, AppliedLensProfile) {
    let opcode_json = if file_warp.is_some() || file_vignette.is_some() {
        let mut obj = serde_json::Map::new();
        if let Some((sets, center)) = &file_warp {
            obj.insert(
                "warp_rectilinear".to_string(),
                serde_json::json!({
                    "sets": sets.iter().map(|s| {
                        serde_json::json!([s.kr[0], s.kr[1], s.kr[2], s.kr[3], s.kt[0], s.kt[1]])
                    }).collect::<Vec<_>>(),
                    "center": [center[0], center[1]],
                }),
            );
        }
        if let Some((k, center)) = &file_vignette {
            obj.insert(
                "fix_vignette_radial".to_string(),
                serde_json::json!({ "k": [k[0], k[1], k[2], k[3], k[4]], "center": [center[0], center[1]] }),
            );
        }
        Some(serde_json::Value::Object(obj))
    } else {
        None
    };
    let mut plan = LensCorrectionPlan::default();
    if let Some((k, center)) = file_vignette {
        plan.vignette = Some(VignetteModel::OpcodeGain { k, center });
    } else if let Some(pa) = vignetting_pa {
        plan.vignette = Some(VignetteModel::Pa(pa_effective(pa, crop_ratio)));
    }
    if let Some((sets, center)) = file_warp {
        plan.warp = Some(WarpModel::OpcodeWarp { sets, center });
    } else if distortion.is_some() || tca.is_some() {
        plan.warp = Some(WarpModel::PtlensTca {
            ptlens: distortion.unwrap_or([0.0, 0.0, 0.0]),
            tca,
            crop_ratio,
        });
    }
    let tca_json = tca.map(|t| {
        serde_json::json!({
            "model": if t.poly3 { "poly3" } else { "linear" },
            "vr": t.vr, "vb": t.vb, "br": t.br, "bb": t.bb,
        })
    });
    let profile = AppliedLensProfile {
        source_db: source_db.to_string(),
        db_version: db_version.to_string(),
        lens_id: lens_id.to_string(),
        matched_via: matched_via.to_string(),
        focal_mm_effective,
        sources,
        distortion_ptlens: distortion,
        vignetting_pa,
        tca: tca_json,
        crop_scale_applied: 1.0, // 调用方按帧尺寸算定后回填
        crop_ratio: Some(crop_ratio),
        opcode: opcode_json,
    };
    (plan, profile)
}

/// 取图期重建 ＋ **点名丢了哪几项**（第 1440 轮审计）。
pub fn plan_from_applied_report(
    profile: &AppliedLensProfile,
) -> (Option<LensCorrectionPlan>, Vec<&'static str>) {
    let s = profile.crop_ratio.unwrap_or(1.0);
    let src = |key: &str| -> String {
        profile
            .sources
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or("none")
            .to_string()
    };
    let file_warp = profile.opcode.as_ref().and_then(|op| {
        let warp = op.get("warp_rectilinear")?;
        let sets_json = warp.get("sets")?.as_array()?;
        let mut sets = Vec::new();
        for item in sets_json {
            let a = item.as_array()?;
            if a.len() != 6 {
                return None;
            }
            let num = |i: usize| a[i].as_f64().map(|v| v as f32);
            sets.push(WarpRectilinearSet {
                kr: [num(0)?, num(1)?, num(2)?, num(3)?],
                kt: [num(4)?, num(5)?],
            });
        }
        let center = warp.get("center")?.as_array()?;
        Some((
            sets,
            [
                center.first()?.as_f64()? as f32,
                center.get(1)?.as_f64()? as f32,
            ],
        ))
    });
    let file_vignette = profile.opcode.as_ref().and_then(|op| {
        let vig = op.get("fix_vignette_radial")?;
        let k = vig.get("k")?.as_array()?;
        if k.len() != 5 {
            return None;
        }
        let num = |i: usize| k[i].as_f64().map(|v| v as f32);
        let center = vig.get("center")?.as_array()?;
        Some((
            [num(0)?, num(1)?, num(2)?, num(3)?, num(4)?],
            [
                center.first()?.as_f64()? as f32,
                center.get(1)?.as_f64()? as f32,
            ],
        ))
    });
    let tca = profile.tca.as_ref().and_then(|t| {
        Some(TcaParams {
            poly3: t.get("model")?.as_str()? == "poly3",
            vr: t.get("vr")?.as_f64()? as f32,
            vb: t.get("vb")?.as_f64()? as f32,
            br: t.get("br")?.as_f64().unwrap_or(0.0) as f32,
            bb: t.get("bb")?.as_f64().unwrap_or(0.0) as f32,
        })
    });
    let mut plan = LensCorrectionPlan::default();
    if src("vignetting") == "file_opcode" {
        if let Some((k, center)) = file_vignette {
            plan.vignette = Some(VignetteModel::OpcodeGain { k, center });
        }
    } else if let Some(pa) = profile.vignetting_pa {
        plan.vignette = Some(VignetteModel::Pa(pa_effective(pa, s)));
    }
    if src("distortion") == "file_opcode" || src("tca") == "file_opcode" {
        if let Some((sets, center)) = file_warp {
            plan.warp = Some(WarpModel::OpcodeWarp { sets, center });
        }
    } else if profile.distortion_ptlens.is_some() || tca.is_some() {
        plan.warp = Some(WarpModel::PtlensTca {
            ptlens: profile.distortion_ptlens.unwrap_or([0.0, 0.0, 0.0]),
            tca,
            crop_ratio: s,
        });
    }
    let mut dropped: Vec<&'static str> = Vec::new();
    if src("vignetting") != "none" && plan.vignette.is_none() {
        dropped.push("vignetting");
    }
    if (src("distortion") != "none" || src("tca") != "none") && plan.warp.is_none() {
        dropped.push("distortion/tca");
    }
    if plan.vignette.is_none() && plan.warp.is_none() {
        (None, dropped)
    } else {
        (Some(plan), dropped)
    }
}

/// 取图期重建：凭落账 profile 还原 plan（与导入期同一套折算）。
pub fn plan_from_applied(profile: &AppliedLensProfile) -> Option<LensCorrectionPlan> {
    plan_from_applied_report(profile).0
}

pub(crate) fn frame_geometry(width: usize, height: usize) -> (f32, f32, f32) {
    let cx = (width as f32 - 1.0) / 2.0;
    let cy = (height as f32 - 1.0) / 2.0;
    (cx, cy, (cx * cx + cy * cy).sqrt())
}

/// 逐像素暗角增益场（与步骤 ② 施加的乘子同一份；同一份场还要喂
pub fn vignette_gain_field(model: &VignetteModel, width: usize, height: usize) -> Vec<f32> {
    let (cx, cy, half_diag) = frame_geometry(width, height);
    let mut field = vec![1.0f32; width * height];
    if width == 0 || height == 0 {
        return field;
    }
    let bands = crate::develop::grid_band_count(height);
    let rows_per_band = height.div_ceil(bands);
    let chunks: Vec<&mut [f32]> = field.chunks_mut(rows_per_band * width).collect();
    match *model {
        VignetteModel::Pa(k) => {
            crate::develop::run_row_bands(chunks, |band, band_idx| {
                let y_start = band_idx * rows_per_band;
                let band_rows = band.len() / width;
                for local_y in 0..band_rows {
                    let y = y_start + local_y;
                    let dy = y as f32 - cy;
                    let dy2 = dy * dy;
                    let row = &mut band[local_y * width..(local_y + 1) * width];
                    for (x, slot) in row.iter_mut().enumerate() {
                        let dx = x as f32 - cx;
                        let r = (dx * dx + dy2).sqrt() / half_diag;
                        let r2 = r * r;
                        let v = 1.0 + k[0] * r2 + k[1] * r2 * r2 + k[2] * r2 * r2 * r2;
                        *slot = 1.0 / v.max(0.05);
                    }
                }
            });
        }
        VignetteModel::OpcodeGain { k, center } => {
            let ox = center[0] * (width as f32 - 1.0);
            let oy = center[1] * (height as f32 - 1.0);
            let mut m = 0.0f32;
            for (px, py) in [
                (0.0, 0.0),
                (width as f32 - 1.0, 0.0),
                (0.0, height as f32 - 1.0),
                (width as f32 - 1.0, height as f32 - 1.0),
            ] {
                let d = ((px - ox) * (px - ox) + (py - oy) * (py - oy)).sqrt();
                m = m.max(d);
            }
            crate::develop::run_row_bands(chunks, |band, band_idx| {
                let y_start = band_idx * rows_per_band;
                let band_rows = band.len() / width;
                for local_y in 0..band_rows {
                    let y = y_start + local_y;
                    let dy = y as f32 - oy;
                    let dy2 = dy * dy;
                    let row = &mut band[local_y * width..(local_y + 1) * width];
                    for (x, slot) in row.iter_mut().enumerate() {
                        let dx = x as f32 - ox;
                        let r = if m > 0.0 {
                            (dx * dx + dy2).sqrt() / m
                        } else {
                            0.0
                        };
                        let r2 = r * r;
                        let g = 1.0
                            + k[0] * r2
                            + k[1] * r2 * r2
                            + k[2] * r2 * r2 * r2
                            + k[3] * r2 * r2 * r2 * r2
                            + k[4] * r2 * r2 * r2 * r2 * r2;
                        *slot = g.clamp(0.05, 100.0);
                    }
                }
            });
        }
    }
    field
}

/// warp 评估：输出像素 (x, y) 第 `channel` 通道应从源图哪个坐标采样
pub fn warp_source_coord(
    model: &WarpModel,
    channel: usize,
    x: f32,
    y: f32,
    width: usize,
    height: usize,
    crop_scale: f32,
) -> (f32, f32) {
    let (cx, cy, _half_diag) = frame_geometry(width, height);
    let half_short = ((width.min(height) as f32) * 0.5).max(1.0);
    let ox = cx + (x - cx) / crop_scale;
    let oy = cy + (y - cy) / crop_scale;
    match *model {
        WarpModel::PtlensTca {
            ptlens: [a, b, c],
            tca,
            crop_ratio: s,
        } => {
            // Lensfun PTLens / TCA coordinates normalize r = 1.0 at half the short side.
            let dx = (ox - cx) / half_short * s;
            let dy = (oy - cy) / half_short * s;
            let r = (dx * dx + dy * dy).sqrt();
            let poly = (1.0 - a - b - c) + c * r + b * r * r + a * r * r * r;
            let poly = poly.max(0.05);
            let mut sx = dx * poly;
            let mut sy = dy * poly;
            if let Some(t) = tca {
                let factor = match channel {
                    0 => {
                        if t.poly3 {
                            t.vr + t.br * (sx * sx + sy * sy)
                        } else {
                            t.vr
                        }
                    }
                    2 => {
                        if t.poly3 {
                            t.vb + t.bb * (sx * sx + sy * sy)
                        } else {
                            t.vb
                        }
                    }
                    _ => 1.0,
                };
                sx *= factor;
                sy *= factor;
            }
            (cx + sx / s * half_short, cy + sy / s * half_short)
        }
        WarpModel::OpcodeWarp { ref sets, center } => {
            let ocx = center[0] * (width as f32 - 1.0);
            let ocy = center[1] * (height as f32 - 1.0);
            let mut m = 0.0f32;
            for (px, py) in [
                (0.0, 0.0),
                (width as f32 - 1.0, 0.0),
                (0.0, height as f32 - 1.0),
                (width as f32 - 1.0, height as f32 - 1.0),
            ] {
                let d = ((px - ocx) * (px - ocx) + (py - ocy) * (py - ocy)).sqrt();
                m = m.max(d);
            }
            if m <= 0.0 {
                return (ox, oy);
            }
            let set = if sets.len() == 3 {
                &sets[channel.min(2)]
            } else {
                &sets[0]
            };
            let dx = (ox - ocx) / m;
            let dy = (oy - ocy) / m;
            let r2 = dx * dx + dy * dy;
            let f = set.kr[0] + set.kr[1] * r2 + set.kr[2] * r2 * r2 + set.kr[3] * r2 * r2 * r2;
            let dtx = set.kt[0] * (2.0 * dx * dy) + set.kt[1] * (r2 + 2.0 * dx * dx);
            let dty = set.kt[1] * (2.0 * dx * dy) + set.kt[0] * (r2 + 2.0 * dy * dy);
            (ocx + m * (f * dx + dtx), ocy + m * (f * dy + dty))
        }
    }
}

/// 自动裁剪 scale（语义对齐 render `geo_auto_crop_scale`：只放大
pub fn auto_crop_scale(model: &WarpModel, width: usize, height: usize) -> f32 {
    let in_bounds = |scale: f32| -> bool {
        let (w, h) = (width as f32 - 1.0, height as f32 - 1.0);
        let mut samples: Vec<(f32, f32)> = Vec::new();
        let step = 8.0f32;
        let mut t = 0.0;
        while t <= w {
            samples.push((t, 0.0));
            samples.push((t, h));
            t += step;
        }
        let mut t = 0.0;
        while t <= h {
            samples.push((0.0, t));
            samples.push((w, t));
            t += step;
        }
        for i in 0..=16 {
            let f = i as f32 / 16.0;
            samples.push((w * f, h * f));
            samples.push((w * (1.0 - f), h * f));
        }
        samples.iter().all(|&(x, y)| {
            (0..3).all(|channel| {
                let (sx, sy) = warp_source_coord(model, channel, x, y, width, height, scale);
                sx >= -0.5 && sx <= w + 0.5 && sy >= -0.5 && sy <= h + 0.5
            })
        })
    };
    if in_bounds(1.0) {
        return 1.0;
    }
    let (mut lo, mut hi) = (1.0f32, 4.0f32);
    if !in_bounds(hi) {
        return hi;
    }
    for _ in 0..32 {
        let mid = (lo + hi) / 2.0;
        if in_bounds(mid) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    hi
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lens_db::LensEntry;

    fn vig_grid() -> Vec<VignettingEntry> {
        let mut out = Vec::new();
        for &f in &[18.0f32, 35.0] {
            for &ap in &[4.0f32, 8.0] {
                for &d in &[1.0f32, 10.0] {
                    out.push(VignettingEntry {
                        focal: f,
                        aperture: ap,
                        distance: d,
                        model: "pa".to_string(),
                        k1: f / 100.0 + libm::log2f(ap) / 10.0 + 1.0 / d,
                        k2: 0.0,
                        k3: 0.0,
                    });
                }
            }
        }
        out
    }

    #[test]
    fn vignetting_trilinear_midpoint_matches_hand_computation() {
        let entries = vig_grid();
        let got =
            interpolate_vignetting(&entries, 26.5, Some(libm::powf(2.0, 2.5)), Some(1.0 / 0.55))
                .unwrap();
        let expected = 26.5 / 100.0 + 2.5 / 10.0 + 0.55;
        assert!(
            (got.pa[0] - expected).abs() < 1e-5,
            "三维插值中点应 {expected}，实得 {}",
            got.pa[0]
        );
        assert!(!got.aperture_assumed && !got.distance_assumed);
    }

    #[test]
    fn vignetting_missing_aperture_and_distance_set_assumed_flags() {
        let entries = vig_grid();
        let got = interpolate_vignetting(&entries, 18.0, None, None).unwrap();
        assert!(got.aperture_assumed && got.distance_assumed);
        assert!((got.pa[0] - 0.48).abs() < 1e-5, "实得 {}", got.pa[0]);
    }

    #[test]
    fn distortion_interpolates_and_clamps_and_skips_non_ptlens() {
        let entries = vec![
            DistortionEntry {
                focal: 18.0,
                model: "ptlens".into(),
                a: 0.02,
                b: -0.04,
                c: 0.01,
            },
            DistortionEntry {
                focal: 35.0,
                model: "ptlens".into(),
                a: 0.0,
                b: 0.0,
                c: 0.0,
            },
        ];
        let mid = interpolate_distortion(&entries, 26.5);
        assert_eq!(mid.ptlens, Some([0.01, -0.02, 0.005]));
        let clamped = interpolate_distortion(&entries, 100.0);
        assert_eq!(clamped.ptlens, Some([0.0, 0.0, 0.0]));
        let poly = vec![DistortionEntry {
            focal: 24.0,
            model: "poly3".into(),
            a: 1.0,
            b: 2.0,
            c: 3.0,
        }];
        let skipped = interpolate_distortion(&poly, 24.0);
        assert!(skipped.ptlens.is_none() && skipped.skipped_non_ptlens);
    }

    #[test]
    fn crop_conversion_scales_pa_coefficients_by_powers() {
        assert_eq!(pa_effective([0.1, 0.2, 0.3], 2.0), [0.4, 3.2, 19.2]);
        assert_eq!(pa_effective([0.1, 0.2, 0.3], 1.0), [0.1, 0.2, 0.3]);
    }

    #[test]
    fn identity_warp_has_unit_crop_scale_and_identity_coords() {
        let model = WarpModel::PtlensTca {
            ptlens: [0.0, 0.0, 0.0],
            tca: None,
            crop_ratio: 1.0,
        };
        assert_eq!(auto_crop_scale(&model, 101, 67), 1.0);
        let (sx, sy) = warp_source_coord(&model, 0, 100.0, 66.0, 101, 67, 1.0);
        assert!((sx - 100.0).abs() < 1e-4 && (sy - 66.0).abs() < 1e-4);
    }

    #[test]
    fn barrel_distortion_needs_crop_above_one() {
        // Under Lensfun half-short-side normalization, r = 1.0 on the inscribed circle:
        // positive PTLens terms sample beyond corners and require crop_scale > 1.0.
        let pincushion = WarpModel::PtlensTca {
            ptlens: [0.2, 0.0, 0.0],
            tca: None,
            crop_ratio: 1.0,
        };
        let scale = auto_crop_scale(&pincushion, 201, 201);
        assert!(scale > 1.0 && scale <= 4.0, "scale={scale}");

        // On a 3:2 frame (300x200), (cx, 0) lies at r = 1.0 (half-short-side), where poly == 1.0.
        let model = WarpModel::PtlensTca {
            ptlens: [-0.1, 0.05, 0.0],
            tca: None,
            crop_ratio: 1.0,
        };
        let (cx, cy, _) = frame_geometry(300, 200);
        let (sx, sy) = warp_source_coord(&model, 1, cx, cy - 100.0, 300, 200, 1.0);
        assert!((sx - cx).abs() < 1e-3 && (sy - (cy - 100.0)).abs() < 1e-3);
    }

    #[test]
    fn resolve_requires_focal() {
        let entry = LensEntry {
            maker: "M".into(),
            model: "M 24mm".into(),
            aliases: vec![],
            mount: None,
            cropfactor: Some(1.0),
            center: None,
            distortion: vec![],
            tca: vec![],
            vignetting: vec![],
        };
        let mut exif = LensExif::default();
        assert!(resolve_lensfun(&entry, &exif).is_none());
        exif.focal_mm = Some(24.0);
        assert!(resolve_lensfun(&entry, &exif).is_some());
    }
}
