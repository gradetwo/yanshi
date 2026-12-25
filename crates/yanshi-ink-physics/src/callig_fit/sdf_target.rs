//! 目标墨迹场几何预处理：
//! 1. Felzenszwalb-Huttenlocher $O(WH)$ 精确有向距离场（SDF）与最近边界法向延拓
//! 2. 封闭与半封闭中宫留白（Counter）自动提取（防黏连堵死）
//! 3. 载体退化度诊断 $\gamma_{\text{rub}} \in [0, 1]$ 与石花噪点掩膜（真迹 vs 半退化 vs 碑拓防护）

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// 单个目标留白区域规格（封闭中宫如“口/日/目/田”或半封闭怀抱腔）。
#[derive(Clone, Debug)]
pub struct TargetCounterSpec {
    pub centroid: [f32; 2],
    pub area_px: usize,
    pub min_clear_radius: f32,
    pub enclosed: bool,
    /// 代表性采样像素索引（`y * width + x`），用于快速 O(1) 留白堵死惩罚评估
    pub sample_pixels: Vec<usize>,
}

/// 预计算的目标墨迹有向距离场、边界法向延拓场与留白规格。
#[derive(Clone, Debug)]
pub struct PrecomputedSdfTarget {
    pub width: usize,
    pub height: usize,
    /// 有向距离场（像素单位）：墨内为负，墨外为正，边界约为 0
    pub sdf: Vec<f32>,
    /// 延拓到全图的最近边界外法向 X（指向墨外）
    pub boundary_nx: Vec<f32>,
    /// 延拓到全图的最近边界外法向 Y（指向墨外）
    pub boundary_ny: Vec<f32>,
    /// 提取的封闭/半封闭留白区域列表
    pub counters: Vec<TargetCounterSpec>,
}

/// Felzenszwalb-Huttenlocher 2012 精确 1D 平方欧氏距离变换（$O(N)$），同时返回最近源点下标。
pub fn edt_1d_with_arg(f: &[f32], out_d: &mut [f32], out_arg: &mut [usize]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut v = vec![0usize; n];
    let mut z = vec![0.0_f32; n + 1];
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;

    for q in 1..n {
        let fq = f[q];
        if fq >= 1e18 {
            continue;
        }
        loop {
            let vk = v[k];
            let fvk = f[vk];
            let s = if fvk >= 1e18 {
                f32::NEG_INFINITY
            } else {
                ((fq + (q * q) as f32) - (fvk + (vk * vk) as f32)) / (2.0 * (q as f32 - vk as f32))
            };
            if s <= z[k] {
                if k == 0 {
                    v[0] = q;
                    z[0] = f32::NEG_INFINITY;
                    z[1] = f32::INFINITY;
                    break;
                }
                k -= 1;
            } else {
                k += 1;
                v[k] = q;
                z[k] = s;
                z[k + 1] = f32::INFINITY;
                break;
            }
        }
    }

    let mut idx = 0usize;
    for q in 0..n {
        while z[idx + 1] < q as f32 {
            idx += 1;
        }
        let nearest = v[idx];
        let diff = q as f32 - nearest as f32;
        out_d[q] = (diff * diff + f[nearest]).min(1e20);
        out_arg[q] = nearest;
    }
}

/// 2D 精确欧氏距离变换：返回每个像素到最近 `mask[i] == true` 像素的距离及最近源像素索引。
pub fn compute_edt_2d_with_nearest(mask: &[bool], w: usize, h: usize) -> (Vec<f32>, Vec<usize>) {
    let n = w * h;
    if n == 0 {
        return (Vec::new(), Vec::new());
    }
    const INF: f32 = 1e20;
    let mut tmp_d = vec![INF; n];
    let mut tmp_row = vec![0usize; n];

    // 沿列做 1D EDT
    let mut col_f = vec![0.0_f32; h];
    let mut col_d = vec![0.0_f32; h];
    let mut col_arg = vec![0usize; h];
    for x in 0..w {
        for y in 0..h {
            col_f[y] = if mask[y * w + x] { 0.0 } else { INF };
        }
        edt_1d_with_arg(&col_f, &mut col_d, &mut col_arg);
        for y in 0..h {
            tmp_d[y * w + x] = col_d[y];
            tmp_row[y * w + x] = col_arg[y];
        }
    }

    // 沿行做 1D EDT
    let mut dist = vec![0.0_f32; n];
    let mut nearest = vec![0usize; n];
    let mut row_d = vec![0.0_f32; w];
    let mut row_arg = vec![0usize; w];
    for y in 0..h {
        let base = y * w;
        edt_1d_with_arg(&tmp_d[base..base + w], &mut row_d, &mut row_arg);
        for x in 0..w {
            let nx = row_arg[x];
            let ny = tmp_row[base + nx];
            dist[base + x] = if row_d[x] >= 1e18 {
                (w + h) as f32
            } else {
                row_d[x].max(0.0).sqrt()
            };
            nearest[base + x] = ny * w + nx;
        }
    }
    (dist, nearest)
}

impl PrecomputedSdfTarget {
    /// 从目标连续墨度图构造精确 SDF、延拓边界法向与封闭留白规格。
    pub fn from_ink_map(target_ink: &[f32], w: usize, h: usize, threshold: f32) -> Self {
        let n = w * h;
        if n == 0 || target_ink.len() < n {
            return Self {
                width: w,
                height: h,
                sdf: Vec::new(),
                boundary_nx: Vec::new(),
                boundary_ny: Vec::new(),
                counters: Vec::new(),
            };
        }
        let thr = threshold.clamp(0.05, 0.90);
        let mut inside = vec![false; n];
        let mut outside = vec![false; n];
        let mut any_in = false;
        let mut any_out = false;
        for i in 0..n {
            if target_ink[i] >= thr {
                inside[i] = true;
                any_in = true;
            } else {
                outside[i] = true;
                any_out = true;
            }
        }

        if !any_in || !any_out {
            let val = if any_in {
                -(w.min(h) as f32)
            } else {
                (w + h) as f32
            };
            return Self {
                width: w,
                height: h,
                sdf: vec![val; n],
                boundary_nx: vec![0.0; n],
                boundary_ny: vec![0.0; n],
                counters: Vec::new(),
            };
        }

        let (d_to_in, near_in) = compute_edt_2d_with_nearest(&inside, w, h);
        let (d_to_out, near_out) = compute_edt_2d_with_nearest(&outside, w, h);

        // 连续有向距离场：墨外为正，墨内为负
        let mut sdf = vec![0.0_f32; n];
        for i in 0..n {
            sdf[i] = if inside[i] { -d_to_out[i] } else { d_to_in[i] };
        }

        // 在边界像素计算 Sobel 梯度指向墨外（即 -grad(ink)），并按最近边界点延拓
        let mut raw_nx = vec![0.0_f32; n];
        let mut raw_ny = vec![0.0_f32; n];
        for y in 0..h {
            let ym = y.saturating_sub(1);
            let yp = (y + 1).min(h - 1);
            for x in 0..w {
                let xm = x.saturating_sub(1);
                let xp = (x + 1).min(w - 1);
                // grad(sdf) 指向墨外（sdf 从负变正）
                let gx = (sdf[ym * w + xp] + 2.0 * sdf[y * w + xp] + sdf[yp * w + xp])
                    - (sdf[ym * w + xm] + 2.0 * sdf[y * w + xm] + sdf[yp * w + xm]);
                let gy = (sdf[yp * w + xm] + 2.0 * sdf[yp * w + x] + sdf[yp * w + xp])
                    - (sdf[ym * w + xm] + 2.0 * sdf[ym * w + x] + sdf[ym * w + xp]);
                let len = gx.hypot(gy);
                if len > 1e-5 {
                    raw_nx[y * w + x] = gx / len;
                    raw_ny[y * w + x] = gy / len;
                }
            }
        }

        let mut boundary_nx = vec![0.0_f32; n];
        let mut boundary_ny = vec![0.0_f32; n];
        for i in 0..n {
            let src = if inside[i] { near_out[i] } else { near_in[i] };
            let nx = raw_nx[src];
            let ny = raw_ny[src];
            if nx * nx + ny * ny > 0.25 {
                boundary_nx[i] = nx;
                boundary_ny[i] = ny;
            } else {
                boundary_nx[i] = raw_nx[i];
                boundary_ny[i] = raw_ny[i];
            }
        }

        let counters = extract_target_counters(&inside, &d_to_in, w, h);

        Self {
            width: w,
            height: h,
            sdf,
            boundary_nx,
            boundary_ny,
            counters,
        }
    }

    /// 双线性采样任意亚像素坐标处的 `(sdf, nx, ny)`。
    #[inline]
    pub fn sample_sdf_and_normal(&self, x: f32, y: f32) -> (f32, f32, f32) {
        if self.width == 0 || self.height == 0 || self.sdf.is_empty() {
            return (0.0, 0.0, 0.0);
        }
        let fx = x.clamp(0.0, (self.width - 1) as f32);
        let fy = y.clamp(0.0, (self.height - 1) as f32);
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let x1 = (x0 + 1).min(self.width - 1);
        let y1 = (y0 + 1).min(self.height - 1);
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;

        let i00 = y0 * self.width + x0;
        let i10 = y0 * self.width + x1;
        let i01 = y1 * self.width + x0;
        let i11 = y1 * self.width + x1;

        let w00 = (1.0 - tx) * (1.0 - ty);
        let w10 = tx * (1.0 - ty);
        let w01 = (1.0 - tx) * ty;
        let w11 = tx * ty;

        let s =
            w00 * self.sdf[i00] + w10 * self.sdf[i10] + w01 * self.sdf[i01] + w11 * self.sdf[i11];
        let nx = w00 * self.boundary_nx[i00]
            + w10 * self.boundary_nx[i10]
            + w01 * self.boundary_nx[i01]
            + w11 * self.boundary_nx[i11];
        let ny = w00 * self.boundary_ny[i00]
            + w10 * self.boundary_ny[i10]
            + w01 * self.boundary_ny[i01]
            + w11 * self.boundary_ny[i11];
        let nl = nx.hypot(ny);
        if nl > 1e-4 {
            (s, nx / nl, ny / nl)
        } else {
            (s, 0.0, 0.0)
        }
    }
}

/// 提取封闭中宫留白区域（4-连通背景泛洪剔除外部背景，过滤过小纸纹噪点）。
fn extract_target_counters(
    inside: &[bool],
    d_to_ink: &[f32],
    w: usize,
    h: usize,
) -> Vec<TargetCounterSpec> {
    let n = w * h;
    if w < 8 || h < 8 {
        return Vec::new();
    }
    let mut visited = vec![false; n];
    let mut queue = VecDeque::new();

    // 从四条画布边界启动 4-连通泛洪，标记外部背景
    for x in 0..w {
        let top = x;
        if !inside[top] && !visited[top] {
            visited[top] = true;
            queue.push_back(top);
        }
        let bot = (h - 1) * w + x;
        if !inside[bot] && !visited[bot] {
            visited[bot] = true;
            queue.push_back(bot);
        }
    }
    for y in 0..h {
        let left = y * w;
        if !inside[left] && !visited[left] {
            visited[left] = true;
            queue.push_back(left);
        }
        let right = y * w + (w - 1);
        if !inside[right] && !visited[right] {
            visited[right] = true;
            queue.push_back(right);
        }
    }
    while let Some(idx) = queue.pop_front() {
        let x = idx % w;
        let y = idx / w;
        let neighbors = [
            if x > 0 { Some(idx - 1) } else { None },
            if x + 1 < w { Some(idx + 1) } else { None },
            if y > 0 { Some(idx - w) } else { None },
            if y + 1 < h { Some(idx + w) } else { None },
        ];
        for nb in neighbors.into_iter().flatten() {
            if !inside[nb] && !visited[nb] {
                visited[nb] = true;
                queue.push_back(nb);
            }
        }
    }

    // 剩余未访问的背景连通域即为封闭留白（Counters）
    let min_area = ((w * h) as f32 * 0.00055).max(6.0) as usize;
    let mut counters = Vec::new();
    for start in 0..n {
        if inside[start] || visited[start] {
            continue;
        }
        visited[start] = true;
        queue.push_back(start);
        let mut pixels = Vec::new();
        let mut sx = 0.0_f32;
        let mut sy = 0.0_f32;
        let mut max_r = 0.0_f32;

        while let Some(idx) = queue.pop_front() {
            let x = idx % w;
            let y = idx / w;
            pixels.push(idx);
            sx += x as f32;
            sy += y as f32;
            max_r = max_r.max(d_to_ink[idx]);

            let neighbors = [
                if x > 0 { Some(idx - 1) } else { None },
                if x + 1 < w { Some(idx + 1) } else { None },
                if y > 0 { Some(idx - w) } else { None },
                if y + 1 < h { Some(idx + w) } else { None },
            ];
            for nb in neighbors.into_iter().flatten() {
                if !inside[nb] && !visited[nb] {
                    visited[nb] = true;
                    queue.push_back(nb);
                }
            }
        }

        if pixels.len() >= min_area && max_r >= 1.2 {
            let area = pixels.len();
            // 选取核心区域内最多 24 个均匀采样像素，加速留白堵死惩罚计算
            let stride = (area / 24).max(1);
            let sample_pixels: Vec<usize> =
                pixels.iter().step_by(stride).copied().take(24).collect();
            counters.push(TargetCounterSpec {
                centroid: [sx / area as f32, sy / area as f32],
                area_px: area,
                min_clear_radius: max_r,
                enclosed: true,
                sample_pixels,
            });
        }
    }
    counters
}

/// Stage 0 载体退化度诊断结果（真迹纸本 vs 半退化 vs 碑拓）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CarrierDegradationDiagnosis {
    /// `"authentic_ink"` | `"semi_degraded"` | `"stone_rubbing"`
    pub carrier_kind: String,
    /// 载体退化度 $\gamma_{\text{rub}} \in [0, 1]$（0 = 纯净纸本真迹，1 = 强二值碑拓）
    pub degradation_score: f32,
    /// 墨内灰度信息熵（归一化到 `[0, 1]`）
    pub tone_entropy: f32,
    /// 边界阶跃陡峭率（二值截断比例）
    pub boundary_step_ratio: f32,
    /// 孤立石花/剥蚀噪点密度
    pub stone_noise_ratio: f32,
    /// 石花噪点像素掩膜（在损失函数与墨色估计中置零权重）
    #[serde(skip)]
    pub stone_flower_mask: Vec<bool>,
}

impl Default for CarrierDegradationDiagnosis {
    fn default() -> Self {
        Self {
            carrier_kind: "authentic_ink".into(),
            degradation_score: 0.0,
            tone_entropy: 0.85,
            boundary_step_ratio: 0.15,
            stone_noise_ratio: 0.0,
            stone_flower_mask: Vec::new(),
        }
    }
}

/// 零 DL 载体退化度诊断与石花噪点掩膜提取。
///
/// 依据：
/// $$\gamma_{\text{rub}} = \text{clamp}\big(0.45(1 - H_{\text{tone}}) + 0.35 S_{\text{step}} + 0.20 R_{\text{stone}}, 0, 1\big)$$
/// 若预处理阶段已触发黑底白字碑拓反相，给 $\gamma_{\text{rub}}$ 施加保底下限 0.72。
pub fn diagnose_carrier_degradation(
    ink_map: &[f32],
    w: usize,
    h: usize,
    is_rubbing_inverted: bool,
) -> CarrierDegradationDiagnosis {
    let n = w * h;
    if n == 0 || ink_map.len() < n {
        return CarrierDegradationDiagnosis::default();
    }

    // 1. 墨内灰度 16-bin 信息熵 H_tone（统计 ink > 0.12 区域）
    let mut hist = [0usize; 16];
    let mut fg_count = 0usize;
    let mut binary_fg = vec![false; n];
    for i in 0..n {
        let v = ink_map[i].clamp(0.0, 1.0);
        if v > 0.12 {
            fg_count += 1;
            let bin = (((v - 0.12) / 0.88) * 15.999).clamp(0.0, 15.0) as usize;
            hist[bin] += 1;
        }
        if v >= 0.35 {
            binary_fg[i] = true;
        }
    }

    let tone_entropy = if fg_count >= 16 {
        let mut h_sum = 0.0_f32;
        let inv_n = 1.0 / fg_count as f32;
        for &c in &hist {
            if c > 0 {
                let p = c as f32 * inv_n;
                h_sum -= p * p.ln();
            }
        }
        (h_sum / (16.0_f32.ln())).clamp(0.0, 1.0)
    } else {
        0.5
    };

    // 2. 边界阶跃陡峭率 S_step：边界像素中缺少 0.15..0.75 渐变过渡（即相邻梯度 > 0.62）的占比
    let mut edge_total = 0usize;
    let mut edge_step = 0usize;
    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            let idx = y * w + x;
            let v = ink_map[idx];
            let l = ink_map[idx - 1];
            let r = ink_map[idx + 1];
            let u = ink_map[idx - w];
            let d = ink_map[idx + w];
            let max_nb = l.max(r).max(u).max(d);
            let min_nb = l.min(r).min(u).min(d);
            if max_nb - min_nb > 0.25 {
                edge_total += 1;
                let gx = (r - l) * 0.5;
                let gy = (d - u) * 0.5;
                let grad = gx.hypot(gy);
                let is_mid_transition = v > 0.18 && v < 0.72;
                if grad > 0.42 || (!is_mid_transition && max_nb - min_nb > 0.65) {
                    edge_step += 1;
                }
            }
        }
    }
    let boundary_step_ratio = if edge_total > 0 {
        (edge_step as f32 / edge_total as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };

    // 3. 石花/剥蚀噪点识别：连通域面积 <= max(4, 0.0004*W*H) 的孤立小碎点
    let max_speck_area = ((n as f32 * 0.0004).round() as usize).clamp(3, 18);
    let mut visited = vec![false; n];
    let mut stone_flower_mask = vec![false; n];
    let mut speck_pixels = 0usize;
    let mut queue = VecDeque::new();
    let mut comp = Vec::new();

    for start in 0..n {
        if !binary_fg[start] || visited[start] {
            continue;
        }
        visited[start] = true;
        queue.push_back(start);
        comp.clear();
        while let Some(idx) = queue.pop_front() {
            comp.push(idx);
            let x = idx % w;
            let y = idx / w;
            let neighbors = [
                if x > 0 { Some(idx - 1) } else { None },
                if x + 1 < w { Some(idx + 1) } else { None },
                if y > 0 { Some(idx - w) } else { None },
                if y + 1 < h { Some(idx + w) } else { None },
            ];
            for nb in neighbors.into_iter().flatten() {
                if binary_fg[nb] && !visited[nb] {
                    visited[nb] = true;
                    queue.push_back(nb);
                }
            }
        }
        if comp.len() <= max_speck_area {
            speck_pixels += comp.len();
            for &p in &comp {
                stone_flower_mask[p] = true;
            }
        }
    }

    // 相对总前景的石花密度（放大到 0..1 区间）
    let stone_noise_ratio = if fg_count > 0 {
        ((speck_pixels as f32 / fg_count as f32) * 4.5).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let mut gamma =
        (0.45 * (1.0 - tone_entropy) + 0.35 * boundary_step_ratio + 0.20 * stone_noise_ratio)
            .clamp(0.0, 1.0);
    if is_rubbing_inverted {
        gamma = gamma.max(0.74);
    }

    let carrier_kind = if gamma >= 0.68 {
        "stone_rubbing"
    } else if gamma >= 0.35 {
        "semi_degraded"
    } else {
        "authentic_ink"
    }
    .to_string();

    CarrierDegradationDiagnosis {
        carrier_kind,
        degradation_score: gamma,
        tone_entropy,
        boundary_step_ratio,
        stone_noise_ratio,
        stone_flower_mask,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdf_and_counter_extraction_detects_kou_box() {
        // 32x32 画布上画一个空心“口”字（外框 6..26，线宽 4）
        let w = 32usize;
        let h = 32usize;
        let mut ink = vec![0.0_f32; w * h];
        for y in 6..26 {
            for x in 6..26 {
                let on_border = !(10..22).contains(&x) || !(10..22).contains(&y);
                if on_border {
                    ink[y * w + x] = 0.9;
                }
            }
        }
        let target = PrecomputedSdfTarget::from_ink_map(&ink, w, h, 0.4);
        // 中心点 (16, 16) 在内部留白，SDF 应为正（距离内壁约 6 像素）
        let (s_center, _, _) = target.sample_sdf_and_normal(16.0, 16.0);
        assert!(s_center > 4.5 && s_center < 7.5, "center sdf={s_center}");
        // 笔画中心 (8, 16) 在墨内，SDF 应为负
        let (s_ink, _, _) = target.sample_sdf_and_normal(8.0, 16.0);
        assert!(s_ink < -1.0, "ink sdf={s_ink}");
        // 应检测到 1 个封闭留白，面积约 12x12 = 144
        assert_eq!(target.counters.len(), 1);
        assert!((target.counters[0].area_px as i32 - 144).abs() <= 4);
    }

    #[test]
    fn carrier_diagnosis_separates_authentic_ink_and_rubbing() {
        let w = 64usize;
        let h = 64usize;
        // 1. 模拟纸本真迹：带柔和墨韵渐变（高斯过渡）
        let mut authentic = vec![0.0_f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let dy = (y as f32 - 32.0).abs();
                let dx = (x as f32 - 32.0).abs();
                if dx < 22.0 {
                    let v = (-((dy / 6.5).powi(2))).exp() * (0.45 + 0.50 * (1.0 - dx / 24.0));
                    authentic[y * w + x] = v.clamp(0.0, 1.0);
                }
            }
        }
        let diag_auth = diagnose_carrier_degradation(&authentic, w, h, false);

        // 2. 模拟二值碑拓 + 石花噪点
        let mut rubbing = vec![0.0_f32; w * h];
        for y in 26..38 {
            for x in 10..54 {
                rubbing[y * w + x] = 0.98;
            }
        }
        // 加入若干孤立石花噪点
        for &(sx, sy) in &[(5, 5), (12, 8), (50, 12), (8, 52), (48, 54), (25, 10)] {
            rubbing[sy * w + sx] = 0.95;
            rubbing[sy * w + sx + 1] = 0.95;
        }
        let diag_rub = diagnose_carrier_degradation(&rubbing, w, h, true);

        assert!(
            diag_auth.degradation_score < 0.45,
            "authentic ink gamma too high: {:?}",
            diag_auth
        );
        assert_eq!(diag_rub.carrier_kind, "stone_rubbing");
        assert!(diag_rub.degradation_score >= 0.72);
        assert!(diag_rub.stone_flower_mask[5 * w + 5]);
    }
}
