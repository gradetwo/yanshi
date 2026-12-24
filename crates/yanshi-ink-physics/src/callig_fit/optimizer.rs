//! 内环增量优化器：节点/宽度/非对称剖面/端头吸附/断笔桥接与真实物理 Top-K 精修。

use super::*;

/// 对单笔应用 7 节点光滑残差形变（`dx[7], dy[7], press_mul[7]`）。
#[allow(dead_code)]
pub(super) fn apply_stroke_knot7_delta(
    base: &PlannedStroke,
    dx: &[f32; 7],
    dy: &[f32; 7],
    pm: &[f32; 7],
    work_size: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    let n = st.points.len();
    if n < 2 {
        return st;
    }
    let denom = (n - 1) as f32;
    for (i, pt) in st.points.iter_mut().enumerate() {
        let u = (i as f32 / denom) * 6.0;
        let k0 = (u.floor() as usize).min(5);
        let k1 = k0 + 1;
        let f = (u - k0 as f32).clamp(0.0, 1.0);
        let sf = f * f * (3.0 - 2.0 * f);
        let d_x = dx[k0] * (1.0 - sf) + dx[k1] * sf;
        let d_y = dy[k0] * (1.0 - sf) + dy[k1] * sf;
        let p_m = pm[k0] * (1.0 - sf) + pm[k1] * sf;
        pt.x = (pt.x + d_x).clamp(1.0, work_size - 2.0);
        pt.y = (pt.y + d_y).clamp(1.0, work_size - 2.0);
        pt.pressure = (pt.pressure * p_m).clamp(0.10, 1.0);
        if let Some(ws) = pt.width_scale.as_mut() {
            *ws = (*ws * p_m.sqrt()).clamp(0.22, 2.2);
        } else if (p_m - 1.0).abs() > 1e-4 {
            pt.width_scale = Some(p_m.sqrt().clamp(0.22, 2.2));
        }
    }
    st
}

/// 零分配 7 节点单点局部形变（复用外部 `out` 缓冲区，仅更新第 `k` 节点的局部支撑点）。
pub(super) fn apply_stroke_knot7_single_into(
    base: &PlannedStroke,
    k: usize,
    dx_k: f32,
    dy_k: f32,
    pm_k: f32,
    work_size: f32,
    out: &mut PlannedStroke,
) {
    out.clone_from(base);
    let n = out.points.len();
    if n < 2 {
        return;
    }
    let denom = (n - 1) as f32;
    let kf = k as f32;
    let i_min = (((kf - 1.0).max(0.0) / 6.0) * denom).floor() as usize;
    let i_max = ((((kf + 1.0).min(6.0) / 6.0) * denom).ceil() as usize).min(n - 1);
    let max_c = work_size - 2.0;
    let has_xy = dx_k != 0.0 || dy_k != 0.0;
    let has_pm = (pm_k - 1.0).abs() > 1e-6;
    for (i, pt) in out
        .points
        .iter_mut()
        .enumerate()
        .take(i_max + 1)
        .skip(i_min)
    {
        let u = (i as f32 / denom) * 6.0;
        let dist = (u - kf).abs();
        if dist < 1.0 {
            let t = 1.0 - dist;
            let w = t * t * (3.0 - 2.0 * t);
            if has_xy {
                pt.x = (pt.x + dx_k * w).clamp(1.0, max_c);
                pt.y = (pt.y + dy_k * w).clamp(1.0, max_c);
            }
            if has_pm {
                let p_m = 1.0 + (pm_k - 1.0) * w;
                pt.pressure = (pt.pressure * p_m).clamp(0.10, 1.0);
                let p_sqrt = p_m.sqrt();
                if let Some(ws) = pt.width_scale.as_mut() {
                    *ws = (*ws * p_sqrt).clamp(0.22, 2.2);
                } else if (p_m - 1.0).abs() > 1e-4 {
                    pt.width_scale = Some(p_sqrt.clamp(0.22, 2.2));
                }
            }
        }
    }
}

/// 零分配 11 节点单点局部形变（复用外部 `out` 缓冲区）。
pub(super) fn apply_stroke_knot11_single_into(
    base: &PlannedStroke,
    k: usize,
    dx_k: f32,
    dy_k: f32,
    work_size: f32,
    out: &mut PlannedStroke,
) {
    out.clone_from(base);
    let n = out.points.len();
    if n < 2 {
        return;
    }
    let denom = (n - 1) as f32;
    let kf = k as f32;
    let i_min = (((kf - 1.0).max(0.0) / 10.0) * denom).floor() as usize;
    let i_max = ((((kf + 1.0).min(10.0) / 10.0) * denom).ceil() as usize).min(n - 1);
    let max_c = work_size - 2.0;
    for (i, pt) in out
        .points
        .iter_mut()
        .enumerate()
        .take(i_max + 1)
        .skip(i_min)
    {
        let u = (i as f32 / denom) * 10.0;
        let dist = (u - kf).abs();
        if dist < 1.0 {
            let t = 1.0 - dist;
            let w = t * t * (3.0 - 2.0 * t);
            pt.x = (pt.x + dx_k * w).clamp(1.0, max_c);
            pt.y = (pt.y + dy_k * w).clamp(1.0, max_c);
        }
    }
}

/// 11 节点单点局部精细样条形变：仅扰动第 `k` 个节点的局部支撑区 `[k-1, k+1]`，
/// 专用于长折笔（横折竖钩/竖折折钩）与草书大弧线，使挑钩尖端、折角、弧顶可独立贴合。
#[allow(dead_code)]
pub(super) fn apply_stroke_knot11_single(
    base: &PlannedStroke,
    k: usize,
    dx_k: f32,
    dy_k: f32,
    work_size: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    let n = st.points.len();
    if n < 2 {
        return st;
    }
    let denom = (n - 1) as f32;
    let kf = k as f32;
    let i_min = (((kf - 1.0).max(0.0) / 10.0) * denom).floor() as usize;
    let i_max = ((((kf + 1.0).min(10.0) / 10.0) * denom).ceil() as usize).min(n - 1);
    let max_c = work_size - 2.0;
    for (i, pt) in st.points.iter_mut().enumerate().take(i_max + 1).skip(i_min) {
        let u = (i as f32 / denom) * 10.0;
        let dist = (u - kf).abs();
        if dist < 1.0 {
            let t = 1.0 - dist;
            let w = t * t * (3.0 - 2.0 * t);
            pt.x = (pt.x + dx_k * w).clamp(1.0, max_c);
            pt.y = (pt.y + dy_k * w).clamp(1.0, max_c);
        }
    }
    st
}

/// 单笔绕自身质心微旋转。
pub(super) fn rotate_stroke_around_centroid(
    base: &PlannedStroke,
    angle_deg: f32,
    work_size: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    if st.points.len() < 2 {
        return st;
    }
    let inv_n = 1.0 / st.points.len() as f32;
    let cx: f32 = st.points.iter().map(|p| p.x).sum::<f32>() * inv_n;
    let cy: f32 = st.points.iter().map(|p| p.y).sum::<f32>() * inv_n;
    let rad = angle_deg.to_radians();
    let (s, c) = rad.sin_cos();
    for pt in &mut st.points {
        let rx = pt.x - cx;
        let ry = pt.y - cy;
        pt.x = (cx + rx * c - ry * s).clamp(1.0, work_size - 2.0);
        pt.y = (cy + rx * s + ry * c).clamp(1.0, work_size - 2.0);
    }
    st
}

/// 沿切线方向延伸或收缩笔画起笔或收笔端头（精准拟合蚕头燕尾、悬针垂露）。
pub(super) fn extend_stroke_end(
    base: &PlannedStroke,
    at_end: bool,
    delta_px: f32,
    work_size: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    let n = st.points.len();
    if n < 2 {
        return st;
    }
    // 检测端头急转弯（如竖钩/横折钩收尾）：若有急弯，只沿最末单段切线微调钩尖，避免把拐角拉直
    let is_sharp_hook = if n >= 3 {
        let (a0, a1, a2) = if at_end {
            (&st.points[n - 3], &st.points[n - 2], &st.points[n - 1])
        } else {
            (&st.points[2], &st.points[1], &st.points[0])
        };
        let v1x = a1.x - a0.x;
        let v1y = a1.y - a0.y;
        let v2x = a2.x - a1.x;
        let v2y = a2.y - a1.y;
        let l1 = v1x.hypot(v1y);
        let l2 = v2x.hypot(v2y);
        l1 > 1.0 && l2 > 1.0 && ((v1x * v2x + v1y * v2y) / (l1 * l2)) < 0.35
    } else {
        false
    };
    let k = if is_sharp_hook { 1 } else { 2.min(n - 1) };
    let (tx, ty) = if at_end {
        (
            st.points[n - 1].x - st.points[n - 1 - k].x,
            st.points[n - 1].y - st.points[n - 1 - k].y,
        )
    } else {
        (
            st.points[0].x - st.points[k].x,
            st.points[0].y - st.points[k].y,
        )
    };
    let len = (tx * tx + ty * ty).sqrt();
    if len < 1e-3 {
        return st;
    }
    let ux = tx / len;
    let uy = ty / len;
    let span = if is_sharp_hook { 0.18f32 } else { 0.35f32 };
    // 平滑衰减作用到靠近端头的局部采样点
    for (i, pt) in st.points.iter_mut().enumerate() {
        let u = i as f32 / (n - 1) as f32;
        let w = if at_end {
            ((u - (1.0 - span)) / span).clamp(0.0, 1.0)
        } else {
            ((span - u) / span).clamp(0.0, 1.0)
        };
        if w > 0.0 {
            let sw = w * w * (3.0 - 2.0 * w);
            pt.x = (pt.x + ux * delta_px * sw).clamp(1.0, work_size - 2.0);
            pt.y = (pt.y + uy * delta_px * sw).clamp(1.0, work_size - 2.0);
        }
    }
    st
}

/// 耦合书写动力学凸交替二次规划（Coupled Stroke Dynamics Alternating QP）：
/// 联合反演慢度 $u_i = 1/v_i$、物理压感 $p_i$、提按高度 $z_i = 1 - p_i^{0.85}$、顿笔驻留 $\tau_i$（$\tau_0 = 240$ ms）
/// 与严格单调物理时间戳 `time_ms`，满足曲率减速律、宽压耦合律与枯飞白提速律。
pub(super) fn refine_stroke_dynamics_from_target(
    strokes: &mut [PlannedStroke],
    target_ink: &[f32],
    size: usize,
) {
    solve_coupled_stroke_dynamics(strokes, target_ink, size, 0.0);
}

/// 公开入口：带载体退化度 $\gamma_{\text{rub}}$ 调制与 Washburn 渗晕测宽的耦合书写动力学凸交替 QP 求解器。
pub fn solve_coupled_stroke_dynamics(
    strokes: &mut [PlannedStroke],
    target_ink: &[f32],
    size: usize,
    gamma_rub: f32,
) {
    if size < 4 || target_ink.len() < size * size {
        return;
    }
    let sample_ink = |x: f32, y: f32| -> f32 {
        let ix = (x.round() as isize).clamp(0, size as isize - 1) as usize;
        let iy = (y.round() as isize).clamp(0, size as isize - 1) as usize;
        target_ink[iy * size + ix].clamp(0.0, 1.0)
    };
    const TAU0_MS: f32 = 240.0; // 与 bristle3d.rs effective_dwell() 严格一致
    let v_ref = (size as f32 * 2.2).clamp(120.0, 480.0);

    for st in strokes.iter_mut() {
        let n = st.points.len();
        if n == 0 {
            continue;
        }
        if n == 1 {
            let p = st.points[0].pressure.clamp(0.12, 1.0);
            st.points[0].z = (1.0 - p.powf(0.85)).clamp(0.04, 0.90);
            st.points[0].speed_px_s = v_ref * 0.4;
            st.points[0].dwell_ms = 24.0;
            st.points[0].time_ms = 0.0;
            st.duration_ms = 24.0;
            continue;
        }

        // 1. 预计算离散曲率 |kappa_i|、目标墨度、局部半宽比与局部飞白代理
        let mut curv = vec![0.0_f32; n];
        let mut ink_obs = vec![0.0_f32; n];
        let mut width_obs = vec![0.0_f32; n];
        let mut feibai_obs = vec![0.0_f32; n];
        let mut halo_obs = vec![0.0_f32; n];
        let mut max_w = st.brush_size_px.max(2.0);
        let mat_trust = (1.0 - 0.85 * gamma_rub.clamp(0.0, 1.0)).max(0.05);

        for i in 0..n {
            let pt = &st.points[i];
            let iv = sample_ink(pt.x, pt.y);
            ink_obs[i] = iv;
            let w = match (pt.width_left, pt.width_right) {
                (Some(wl), Some(wr)) => (wl + wr).max(1.0),
                _ => (st.brush_size_px * pt.pressure.clamp(0.15, 1.0)).max(1.0),
            };
            width_obs[i] = w;
            max_w = max_w.max(w);
            // 飞白代理：中心偏淡但邻域较深
            let nb = 0.25
                * (sample_ink(pt.x - 1.5, pt.y)
                    + sample_ink(pt.x + 1.5, pt.y)
                    + sample_ink(pt.x, pt.y - 1.5)
                    + sample_ink(pt.x, pt.y + 1.5));
            feibai_obs[i] = (((nb - iv) * 2.0 + (0.45 - iv).max(0.0)).clamp(0.0, 1.0)) * mat_trust;
            // Washburn 渗晕外环宽度代理（受载体退化度衰减，碑拓下归零防幻觉）
            let p_prev = &st.points[i.saturating_sub(1)];
            let p_next = &st.points[(i + 1).min(n - 1)];
            let tx = p_next.x - p_prev.x;
            let ty = p_next.y - p_prev.y;
            let tl = tx.hypot(ty).max(1e-4);
            let nx = -ty / tl;
            let ny = tx / tl;
            let hw = (w * 0.5).clamp(1.0, size as f32 * 0.18);
            let mut halo_hits = 0.0_f32;
            for sign in [-1.0_f32, 1.0_f32] {
                for ring in [1.15_f32, 1.45] {
                    let hv = sample_ink(pt.x + nx * sign * hw * ring, pt.y + ny * sign * hw * ring);
                    if (0.06..=0.42).contains(&hv) {
                        halo_hits += 0.25;
                    }
                }
            }
            halo_obs[i] = halo_hits * mat_trust;
        }
        for i in 1..(n - 1) {
            let v1x = st.points[i].x - st.points[i - 1].x;
            let v1y = st.points[i].y - st.points[i - 1].y;
            let v2x = st.points[i + 1].x - st.points[i].x;
            let v2y = st.points[i + 1].y - st.points[i].y;
            let l1 = v1x.hypot(v1y).max(1e-3);
            let l2 = v2x.hypot(v2y).max(1e-3);
            let cos = ((v1x * v2x + v1y * v2y) / (l1 * l2)).clamp(-1.0, 1.0);
            let turn = cos.acos();
            curv[i] = (turn / (0.5 * (l1 + l2)).max(1.0)).clamp(0.0, 1.5);
        }
        curv[0] = curv[1] * 0.5;
        curv[n - 1] = curv[n - 2] * 0.5;

        // 2. 初始化压力 p 与慢度 u = 1/v，执行 3 轮凸交替五对角 QP
        let mut p_vec: Vec<f32> = (0..n)
            .map(|i| {
                let wr = (width_obs[i] / max_w).clamp(0.12, 1.0);
                (0.60 * wr.powf(1.12) + 0.40 * st.points[i].pressure.clamp(0.12, 1.0))
                    .clamp(0.12, 1.0)
            })
            .collect();
        let u_min = 1.0 / (v_ref * 2.1);
        let u_max = 1.0 / (v_ref * 0.18);
        let mut u_vec = vec![1.0 / v_ref; n];
        let mut dwell_vec = vec![0.0_f32; n];

        let ones = vec![1.0_f32; n];
        for _iter in 0..3 {
            // 2a. 慢度目标观测 u_obs：大曲率/重按/浓墨处慢（u 大），飞白/轻提处快（u 小）
            let mut u_obs = Vec::with_capacity(n);
            for i in 0..n {
                let end_slow = if i == 0 || i + 1 == n { 1.38 } else { 1.0 };
                let curv_slow = 1.0 + 3.2 * curv[i];
                let press_slow = 0.72 + 0.58 * p_vec[i];
                let feibai_fast = (1.0 - 0.35 * feibai_obs[i]).clamp(0.55, 1.0);
                let halo_slow = 1.0 + 0.38 * halo_obs[i];
                let u_target = ((1.0 / v_ref) * end_slow * curv_slow * press_slow * halo_slow * feibai_fast)
                    .clamp(u_min, u_max);
                u_obs.push(u_target);
            }
            // 用 O(N) 五对角张力样条求解最小加加速度平滑慢度场
            let solved_u = crate::callig_fit::banded_linalg::solve_tension_spline_1d(
                &u_obs, &ones, 1.2, 2.4,
            );
            for i in 0..n {
                u_vec[i] = solved_u[i].clamp(u_min, u_max);
            }

            // 2b. 停顿时间 dwell_ms（起笔/收笔/大曲率折笔处触发，行笔巡航段归零）
            for i in 0..n {
                let is_end = i == 0 || i + 1 == n;
                let is_corner = curv[i] > 0.18;
                let raw_dwell = if is_end {
                    TAU0_MS * (0.08 + 0.16 * p_vec[i] * (0.5 + 0.5 * ink_obs[i]))
                } else if is_corner {
                    TAU0_MS * (0.12 * (curv[i] / 0.6).clamp(0.0, 1.0) * p_vec[i])
                } else {
                    0.0
                };
                dwell_vec[i] = raw_dwell.clamp(0.0, TAU0_MS * 0.45);
            }

            // 2c. 压力回代平滑（与实测宽度 + 速度微耦合）
            let mut p_obs = Vec::with_capacity(n);
            for i in 0..n {
                let wr = (width_obs[i] / max_w).clamp(0.10, 1.0);
                let speed_ratio = ((1.0 / u_vec[i]) / v_ref).clamp(0.2, 2.2);
                let p_t = (wr.powf(1.15) * (1.06 - 0.08 * (speed_ratio - 1.0))).clamp(0.10, 1.0);
                p_obs.push(p_t);
            }
            let solved_p = crate::callig_fit::banded_linalg::solve_tension_spline_1d(
                &p_obs, &ones, 0.8, 0.6,
            );
            for i in 0..n {
                p_vec[i] = solved_p[i].clamp(0.10, 1.0);
            }
        }

        // 3. 写回物理一致的 z, pressure, speed_px_s, dwell_ms, 严格单调 time_ms
        let mut t_ms = 0.0_f32;
        for i in 0..n {
            let speed = (1.0 / u_vec[i]).clamp(45.0, v_ref * 2.4);
            let dwell = dwell_vec[i];
            if i > 0 {
                let seg = (st.points[i].x - st.points[i - 1].x)
                    .hypot(st.points[i].y - st.points[i - 1].y);
                let v_mid = 0.5 * (speed + st.points[i - 1].speed_px_s).max(40.0);
                t_ms += (seg / v_mid) * 1000.0 + dwell;
            } else {
                t_ms += dwell * 0.5;
            }
            st.points[i].pressure = p_vec[i];
            st.points[i].z = (1.0 - p_vec[i].powf(0.85)).clamp(0.04, 0.90);
            st.points[i].speed_px_s = speed;
            st.points[i].dwell_ms = dwell;
            st.points[i].time_ms = t_ms;
        }
        st.duration_ms = t_ms.max(20.0);
    }
}

/// 双线性采样连续墨韵图（供法线亚像素测宽使用）。
#[inline]
pub(super) fn sample_ink_bilinear(ink: &[f32], size: usize, x: f32, y: f32) -> f32 {
    if x < 0.0 || y < 0.0 || x >= (size - 1) as f32 || y >= (size - 1) as f32 {
        return 0.0;
    }
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let r0 = y0 * size;
    let r1 = r0 + size;
    let v00 = ink[r0 + x0];
    let v10 = ink[r0 + x0 + 1];
    let v01 = ink[r1 + x0];
    let v11 = ink[r1 + x0 + 1];
    (v00 * (1.0 - fx) + v10 * fx) * (1.0 - fy) + (v01 * (1.0 - fx) + v11 * fx) * fy
}

/// 1D 3 点中值滤波（剔除笔画交叉口射线穿透产生的单点尖峰）。
pub(super) fn median3_smooth(vals: &[f32]) -> Vec<f32> {
    let n = vals.len();
    if n < 3 {
        return vals.to_vec();
    }
    let mut out = vals.to_vec();
    for i in 1..n - 1 {
        let mut t = [vals[i - 1], vals[i], vals[i + 1]];
        t.sort_by(|a, b| a.total_cmp(b));
        out[i] = t[1];
    }
    out
}

/// 按书体特征计算基于标准字库先验笔画数的合理上限：
/// - 规整书体（楷/隶/篆/魏碑）严格抑制破损/噪点导致的“多笔碎裂”（最多允许 +1 笔）；
/// - 行书/草书天然存在连笔减笔，允许笔数低于先验，但同样约束上限防止过度碎片化。
pub(super) fn max_strokes_for_script(script: &str, prior_count: usize) -> usize {
    if prior_count == 0 {
        return 22;
    }
    match script {
        "kaishu" | "lishu" | "zhuanshu" | "weibei" => (prior_count + 1).min(22),
        "caoshu" => (prior_count + 1).clamp(8, 22),
        _ => (prior_count + 2).min(22),
    }
}

/// 反转单根笔画的运笔方向（同步对调左右非对称半宽与起收笔风格）。
pub(super) fn reverse_stroke_direction(st: &mut PlannedStroke) {
    st.points.reverse();
    for pt in &mut st.points {
        std::mem::swap(&mut pt.width_left, &mut pt.width_right);
        pt.tilt_x = -pt.tilt_x;
        pt.tilt_y = -pt.tilt_y;
    }
    std::mem::swap(&mut st.entry_style, &mut st.exit_style);
}

/// 计算点 `(px, py)` 到折线 `pts` 的最近距离与归一化弧长参数 `t ∈ [0, 1]`。
pub(super) fn project_point_to_polyline(
    px: f32,
    py: f32,
    pts: &[PlannedStrokePoint],
) -> (f32, f32) {
    if pts.is_empty() {
        return (f32::MAX, 0.0);
    }
    if pts.len() == 1 {
        return ((px - pts[0].x).hypot(py - pts[0].y), 0.0);
    }
    let mut cum = Vec::with_capacity(pts.len());
    cum.push(0.0f32);
    for w in pts.windows(2) {
        let seg = (w[1].x - w[0].x).hypot(w[1].y - w[0].y);
        cum.push(cum.last().copied().unwrap_or(0.0) + seg);
    }
    let total_len = cum.last().copied().unwrap_or(0.0).max(1e-4);
    let mut best_d2 = f32::MAX;
    let mut best_s = 0.0f32;
    for i in 0..pts.len() - 1 {
        let ax = pts[i].x;
        let ay = pts[i].y;
        let vx = pts[i + 1].x - ax;
        let vy = pts[i + 1].y - ay;
        let l2 = vx * vx + vy * vy;
        let u = if l2 > 1e-6 {
            (((px - ax) * vx + (py - ay) * vy) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let cx = ax + vx * u;
        let cy = ay + vy * u;
        let d2 = (px - cx) * (px - cx) + (py - cy) * (py - cy);
        if d2 < best_d2 {
            best_d2 = d2;
            best_s = cum[i] + u * l2.sqrt();
        }
    }
    (best_d2.sqrt(), (best_s / total_len).clamp(0.0, 1.0))
}

/// 合并两段归属同一先验笔画的前后断笔，并在缺口处平滑插值过渡点。
pub(super) fn merge_two_broken_segments(
    first: &PlannedStroke,
    second: &PlannedStroke,
    prior: &PlannedStroke,
) -> PlannedStroke {
    let mut a = first.clone();
    let mut b = second.clone();
    // 统一将两段方向对齐到先验起止方向
    if prior.points.len() >= 2 {
        let p0 = &prior.points[0];
        let p1 = prior.points.last().unwrap();
        let pdx = p1.x - p0.x;
        let pdy = p1.y - p0.y;
        let plen = pdx.hypot(pdy).max(1e-4);
        for st in [&mut a, &mut b] {
            if st.points.len() >= 2 {
                let s0 = &st.points[0];
                let s1 = st.points.last().unwrap();
                let sdx = s1.x - s0.x;
                let sdy = s1.y - s0.y;
                let slen = sdx.hypot(sdy).max(1e-4);
                let cos_d = (sdx * pdx + sdy * pdy) / (slen * plen);
                if cos_d < -0.25 {
                    reverse_stroke_direction(st);
                }
            }
        }
    }
    let a_end = a.points.last().cloned();
    let b_start = b.points.first().cloned();
    let mut merged_pts = a.points.clone();
    if let (Some(ae), Some(bs)) = (a_end, b_start) {
        let gap = (bs.x - ae.x).hypot(bs.y - ae.y);
        if gap > 2.0 {
            let n_bridge = ((gap / 4.5).round() as usize).clamp(1, 4);
            for k in 1..=n_bridge {
                let t = k as f32 / (n_bridge + 1) as f32;
                let mut bp = ae.clone();
                bp.x = ae.x + (bs.x - ae.x) * t;
                bp.y = ae.y + (bs.y - ae.y) * t;
                bp.pressure = (0.5 * (ae.pressure + bs.pressure) * 0.88).clamp(0.18, 0.95);
                bp.width_scale = match (ae.width_scale, bs.width_scale) {
                    (Some(wa), Some(wb)) => Some(wa + (wb - wa) * t),
                    (Some(w), None) | (None, Some(w)) => Some(w),
                    (None, None) => None,
                };
                bp.width_left = None;
                bp.width_right = None;
                merged_pts.push(bp);
            }
        }
    }
    merged_pts.extend(b.points);
    let mut out = a;
    out.brush_size_px = 0.5 * (out.brush_size_px + b.brush_size_px);
    out.exit_style = b.exit_style;
    out.points = merged_pts;
    out
}

/// 先验引导断笔桥接：检测因碑刻风化/残缺被劈成多段、但共轨归属同一规范先验笔画的前后断段，
/// 在不重叠且缺口合理时合并为连续单笔，避免断笔浪费名额或导致笔画数虚高。
pub(super) fn bridge_broken_strokes_by_prior(
    strokes: &mut Vec<PlannedStroke>,
    prior_strokes: &[PlannedStroke],
    script: &str,
    work_size: f32,
) -> usize {
    if script == "caoshu" || prior_strokes.is_empty() || strokes.len() < 2 {
        return 0;
    }
    let dist_thresh = (work_size * 0.085).max(5.5);
    let max_gap = (work_size * 0.26).max(16.0);
    let mut merged_count = 0usize;

    loop {
        // 为当前每笔寻找强共轨先验归属: (prior_idx, t_min, t_max)
        let mut assigned: Vec<Option<(usize, f32, f32)>> = vec![None; strokes.len()];
        for (si, st) in strokes.iter().enumerate() {
            let n = st.points.len();
            if n < 2 {
                continue;
            }
            let sa = &st.points[0];
            let sm = &st.points[n / 2];
            let sb = &st.points[n - 1];
            let sdx = sb.x - sa.x;
            let sdy = sb.y - sa.y;
            let slen = sdx.hypot(sdy);
            if slen < 2.5 {
                continue;
            }
            let mut best: Option<(usize, f32, f32, f32)> = None;
            for (pi, pst) in prior_strokes.iter().enumerate() {
                if pst.points.len() < 2 {
                    continue;
                }
                let pa = &pst.points[0];
                let pb = pst.points.last().unwrap();
                let pdx = pb.x - pa.x;
                let pdy = pb.y - pa.y;
                let plen = pdx.hypot(pdy);
                if plen < 4.0 {
                    continue;
                }
                let cos_abs = ((sdx * pdx + sdy * pdy) / (slen * plen)).abs();
                if cos_abs < 0.78 {
                    continue;
                }
                let (da, ta) = project_point_to_polyline(sa.x, sa.y, &pst.points);
                let (dm, _tm) = project_point_to_polyline(sm.x, sm.y, &pst.points);
                let (db, tb) = project_point_to_polyline(sb.x, sb.y, &pst.points);
                let mean_d = (da + dm + db) / 3.0;
                if mean_d <= dist_thresh && best.is_none_or(|(_, bd, _, _)| mean_d < bd) {
                    best = Some((pi, mean_d, ta.min(tb), ta.max(tb)));
                }
            }
            if let Some((pi, _, t0, t1)) = best {
                assigned[si] = Some((pi, t0, t1));
            }
        }

        // 查找同一 prior_idx 上最适合桥接的一对前后断段
        let mut best_pair: Option<(usize, usize, usize, f32)> = None; // (first_si, second_si, pi, gap)
        for i in 0..strokes.len() {
            let Some((pi, a0, a1)) = assigned[i] else {
                continue;
            };
            for (j, slot_j) in assigned.iter().enumerate().skip(i + 1) {
                let Some((pj, b0, b1)) = *slot_j else {
                    continue;
                };
                if pi != pj {
                    continue;
                }
                let (first, second, f_end_t, s_start_t) = if a0 <= b0 {
                    (i, j, a1, b0)
                } else {
                    (j, i, b1, a0)
                };
                // 前后区间基本不重叠（排除两条平行相邻笔画误并）
                if s_start_t < f_end_t - 0.12 {
                    continue;
                }
                // 计算真实端点最小间距
                let p_f0 = &strokes[first].points[0];
                let p_f1 = strokes[first].points.last().unwrap();
                let p_s0 = &strokes[second].points[0];
                let p_s1 = strokes[second].points.last().unwrap();
                let gap = (p_f1.x - p_s0.x)
                    .hypot(p_f1.y - p_s0.y)
                    .min((p_f1.x - p_s1.x).hypot(p_f1.y - p_s1.y))
                    .min((p_f0.x - p_s0.x).hypot(p_f0.y - p_s0.y))
                    .min((p_f0.x - p_s1.x).hypot(p_f0.y - p_s1.y));
                if gap <= max_gap && best_pair.is_none_or(|(_, _, _, bg)| gap < bg) {
                    best_pair = Some((first, second, pi, gap));
                }
            }
        }

        if let Some((first, second, pi, _)) = best_pair {
            let merged =
                merge_two_broken_segments(&strokes[first], &strokes[second], &prior_strokes[pi]);
            let keep = first.min(second);
            let drop = first.max(second);
            strokes[keep] = merged;
            strokes.remove(drop);
            merged_count += 1;
        } else {
            break;
        }
    }
    merged_count
}

/// 利用标准骨架先验笔顺 + 汉字自然书写习惯（先上后下、先左后右；横左→右、竖上→下、撇捺下行）
/// 校准拟合笔画的书写方向与先后笔顺，并重排 `stroke_index` 与连续单调 `time_ms`。
pub(super) fn canonicalize_stroke_order_and_direction(
    strokes: &mut [PlannedStroke],
    prior_strokes: &[PlannedStroke],
    script: &str,
    work_size: f32,
) {
    if strokes.is_empty() {
        return;
    }
    let is_caoshu = script == "caoshu";
    let match_thresh = (work_size * 0.24).max(14.0);
    let prior_n = prior_strokes.len();

    type Pt2 = (f32, f32);
    let stroke_endpoints_mid = |st: &PlannedStroke| -> Option<(Pt2, Pt2, Pt2)> {
        let n = st.points.len();
        if n < 2 {
            return None;
        }
        let a = (st.points[0].x, st.points[0].y);
        let b = (st.points[n - 1].x, st.points[n - 1].y);
        let m = (st.points[n / 2].x, st.points[n / 2].y);
        Some((a, m, b))
    };

    let mut any_flipped = false;
    let mut sort_keys: Vec<(usize, f32, f32)> = Vec::with_capacity(strokes.len());
    for (idx, st) in strokes.iter_mut().enumerate() {
        let Some((sa, sm, sb)) = stroke_endpoints_mid(st) else {
            sort_keys.push((idx, prior_n as f32 + idx as f32, 0.0));
            continue;
        };

        let mut best_match: Option<(usize, f32, bool)> = None;
        if !prior_strokes.is_empty() && !is_caoshu {
            for (pi, pst) in prior_strokes.iter().enumerate() {
                let Some((pa, pm, pb)) = stroke_endpoints_mid(pst) else {
                    continue;
                };
                let d_mid = (sm.0 - pm.0).hypot(sm.1 - pm.1);
                let d_fwd =
                    (sa.0 - pa.0).hypot(sa.1 - pa.1) + (sb.0 - pb.0).hypot(sb.1 - pb.1) + d_mid;
                let d_rev =
                    (sa.0 - pb.0).hypot(sa.1 - pb.1) + (sb.0 - pa.0).hypot(sb.1 - pa.1) + d_mid;
                let (d_best, rev) = if d_fwd <= d_rev {
                    (d_fwd / 3.0, false)
                } else {
                    (d_rev / 3.0, true)
                };
                if best_match.is_none_or(|(_, bd, _)| d_best < bd) {
                    best_match = Some((pi, d_best, rev));
                }
            }
        }

        // 运笔方向校正：非草书强匹配先验时对齐先验方向；未匹配笔画按自然书写习惯（横左→右、竖上→下、撇捺下行，保留左下→右上提笔）
        let mut matched_prior: Option<usize> = None;
        if let Some((pi, dist, rev)) = best_match {
            if dist < match_thresh {
                matched_prior = Some(pi);
                if rev {
                    let sdx = sb.0 - sa.0;
                    let sdy = sb.1 - sa.1;
                    let slen = sdx.hypot(sdy);
                    if let Some((pa, _, pb)) = stroke_endpoints_mid(&prior_strokes[pi]) {
                        let pdx = pb.0 - pa.0;
                        let pdy = pb.1 - pa.1;
                        let plen = pdx.hypot(pdy);
                        if slen > 4.0 && plen > 4.0 {
                            let cos_dir = (sdx * pdx + sdy * pdy) / (slen * plen);
                            if cos_dir < -0.55 {
                                reverse_stroke_direction(st);
                                any_flipped = true;
                            }
                        }
                    }
                }
            }
        }
        if matched_prior.is_none() && !is_caoshu {
            let dx = sb.0 - sa.0;
            let dy = sb.1 - sa.1;
            let need_reverse = if dx.abs() > dy.abs() * 1.4 {
                dx < -2.0
            } else if dy.abs() > dx.abs() * 1.4 {
                dy < -2.0
            } else {
                let is_ti = dx > 2.0 && dy < -1.5 && dx > dy.abs() * 0.85;
                !is_ti && dy < -2.0
            };
            if need_reverse {
                reverse_stroke_direction(st);
                any_flipped = true;
            }
        }

        // 全局笔顺排序键（先验笔顺为主；无强匹配或草书中轴时按先上后下、先左后右书写习惯）
        let (sa2, sm2, _) = stroke_endpoints_mid(st).unwrap_or((sa, sm, sb));
        let spatial_norm =
            ((sa2.1 * 1.20 + sa2.0 * 0.80) / (work_size * 2.0).max(1.0)).clamp(0.0, 1.0);
        let (k1, k2) = if let Some(pi) = matched_prior {
            let proj = if let Some((pa, _, pb)) = stroke_endpoints_mid(&prior_strokes[pi]) {
                let pdx = pb.0 - pa.0;
                let pdy = pb.1 - pa.1;
                let plen = pdx.hypot(pdy).max(1.0);
                ((sm2.0 - pa.0) * pdx + (sm2.1 - pa.1) * pdy) / plen
            } else {
                sa2.1 * 1.2 + sa2.0 * 0.8
            };
            (pi as f32, proj)
        } else {
            let k_spatial = if prior_n > 0 && !is_caoshu {
                spatial_norm * (prior_n as f32)
            } else {
                sa2.1 * 1.20 + sa2.0 * 0.80
            };
            (k_spatial, sa2.0)
        };
        sort_keys.push((idx, k1, k2));
    }

    sort_keys.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.2.total_cmp(&b.2)));
    let order_changed = sort_keys
        .iter()
        .enumerate()
        .any(|(new_i, &(old_i, _, _))| new_i != old_i);
    if order_changed {
        let ordered: Vec<PlannedStroke> = sort_keys
            .into_iter()
            .map(|(old_idx, _, _)| strokes[old_idx].clone())
            .collect();
        strokes.clone_from_slice(&ordered);
    }

    for (si, st) in strokes.iter_mut().enumerate() {
        st.stroke_index = si;
    }
    if order_changed || any_flipped {
        // 仅平移每笔起始时间偏移，保持笔内原有步间 dt 速度曲线不变（避免扰动物理枯润/飞白）
        let mut cur_t = 0.0f32;
        for st in strokes.iter_mut() {
            if st.points.is_empty() {
                continue;
            }
            let dts: Vec<f32> = (1..st.points.len())
                .map(|j| {
                    let raw = (st.points[j].time_ms - st.points[j - 1].time_ms).abs();
                    if raw > 0.5 && raw < 250.0 {
                        raw
                    } else {
                        let seg = (st.points[j].x - st.points[j - 1].x)
                            .hypot(st.points[j].y - st.points[j - 1].y);
                        (seg * 3.2).clamp(6.0, 28.0)
                    }
                })
                .collect();
            st.points[0].time_ms = cur_t;
            for (j, dt) in dts.into_iter().enumerate() {
                cur_t += dt;
                st.points[j + 1].time_ms = cur_t;
            }
            cur_t += 36.0;
        }
    }
}

/// 9 射线自适应起收笔端帽扇（-72°..+72°）：
/// - 若端头落在墨外（过冲），沿切线回缩至真迹过零点边界，消除粗笔尖角过冲；
/// - 若前方仍有墨迹延伸（欠冲），沿中轴切线前探至边界，补齐针锋/出锋/燕尾；
/// - 用外侧射线与中心射线之比（扇面钝度）精细判定 cangfeng/huifeng（圆钝/方切）与 lufeng/chufeng（尖锋）。
pub(super) fn snap_stroke_tips_9ray(
    strokes: &mut [PlannedStroke],
    target_ink: &[f32],
    size: usize,
    mean_ink: f32,
    script: &str,
) {
    if size < 16 || target_ink.len() < size * size {
        return;
    }
    const ANGLES_DEG: [f32; 9] = [-72.0, -54.0, -36.0, -18.0, 0.0, 18.0, 36.0, 54.0, 72.0];
    let edge_thresh = (mean_ink * 0.40).clamp(0.10, 0.34);
    let max_coord = (size as f32) - 2.0;

    let cast_ray = |ox: f32, oy: f32, dx: f32, dy: f32, max_d: f32| -> f32 {
        let c0 = sample_ink_bilinear(target_ink, size, ox, oy);
        if c0 < edge_thresh {
            return 0.0;
        }
        let step = 0.25f32;
        let mut prev_v = c0;
        let mut d = step;
        while d <= max_d {
            let v = sample_ink_bilinear(target_ink, size, ox + dx * d, oy + dy * d);
            if v < edge_thresh {
                let frac = ((prev_v - edge_thresh) / (prev_v - v).max(1e-4)).clamp(0.0, 1.0);
                return (d - step + frac * step).max(0.0);
            }
            prev_v = v;
            d += step;
        }
        max_d
    };

    for st in strokes.iter_mut() {
        let n = st.points.len();
        if n < 2 {
            continue;
        }
        let max_probe = (st.brush_size_px * 0.85).clamp(2.5, 11.0);
        for is_start in [true, false] {
            let (i0, i1) = if is_start { (0, 1) } else { (n - 1, n - 2) };
            let ox = st.points[i0].x;
            let oy = st.points[i0].y;
            let tx_raw = ox - st.points[i1].x;
            let ty_raw = oy - st.points[i1].y;
            let tlen = (tx_raw * tx_raw + ty_raw * ty_raw).sqrt();
            if tlen < 0.75 {
                continue;
            }
            let (tx, ty) = (tx_raw / tlen, ty_raw / tlen);
            let is_hook_tip = !is_start && n >= 3 && tlen < 16.0 && {
                let p_prev = &st.points[n - 3];
                let p_mid = &st.points[n - 2];
                let v1x = p_mid.x - p_prev.x;
                let v1y = p_mid.y - p_prev.y;
                let l1 = v1x.hypot(v1y);
                l1 > 1.5 && ((v1x * tx_raw + v1y * ty_raw) / (l1 * tlen)) < 0.35
            };
            let cur_ink = sample_ink_bilinear(target_ink, size, ox, oy);
            let retract_thresh = if is_hook_tip {
                edge_thresh * 0.42
            } else {
                edge_thresh * 0.85
            };
            if cur_ink < retract_thresh {
                // 过冲：沿反切线向内回缩到墨内（细锋钩尖保守回缩，避免吃掉挑钩）
                let max_ret = (tlen * if is_hook_tip { 0.30 } else { 0.65 }).min(max_probe);
                let mut d = 0.35f32;
                while d <= max_ret {
                    let nx = ox - tx * d;
                    let ny = oy - ty * d;
                    if sample_ink_bilinear(target_ink, size, nx, ny) >= edge_thresh {
                        st.points[i0].x = nx.clamp(1.0, max_coord);
                        st.points[i0].y = ny.clamp(1.0, max_coord);
                        break;
                    }
                    d += 0.35;
                }
                continue;
            }

            let mut rays = [0.0f32; 9];
            for (k, &deg) in ANGLES_DEG.iter().enumerate() {
                let rad = deg.to_radians();
                let (sn, cs) = rad.sin_cos();
                let rx = tx * cs - ty * sn;
                let ry = tx * sn + ty * cs;
                rays[k] = cast_ray(ox, oy, rx, ry, max_probe);
            }
            let center_r = rays[4];
            let outer_avg = (rays[0] + rays[1] + rays[7] + rays[8]) * 0.25;
            let bluntness = if center_r > 0.25 {
                outer_avg / center_r
            } else {
                1.0
            };
            if script == "zhuanshu" {
                // 小篆藏锋圆起、玉筋圆收：禁止尖锋前推与出锋削尖
                if is_start {
                    st.entry_style = "cangfeng".into();
                } else {
                    st.exit_style = "zhuan_round".into();
                }
                continue;
            }
            // 若端头沿切线仍有明显尖锋延伸（且未撞进大块圆墨），轻推端头至过零点
            if center_r > 0.5 && center_r < max_probe * 0.88 && bluntness < 0.72 {
                let push = (center_r * 0.55).min(4.5);
                st.points[i0].x = (ox + tx * push).clamp(1.0, max_coord);
                st.points[i0].y = (oy + ty * push).clamp(1.0, max_coord);
            }
            let taper_cap = (bluntness / 0.62).clamp(0.42, 1.0);
            if is_start {
                if bluntness >= 0.62 {
                    st.entry_style = "cangfeng".into();
                } else {
                    st.entry_style = "lufeng".into();
                    let ws0 = st.points[i0].width_scale.unwrap_or(1.0);
                    st.points[i0].width_scale = Some(ws0.min(taper_cap));
                }
            } else if bluntness >= 0.60 {
                st.exit_style = "huifeng".into();
            } else {
                st.exit_style = "chufeng".into();
                let ws0 = st.points[i0].width_scale.unwrap_or(1.0);
                st.points[i0].width_scale = Some(ws0.min(taper_cap));
            }
        }
    }
}

/// 借鉴墨骨（Mogu）抗波浪单峰弓形先验：在真实折角（>= 42°）处拆分几何子臂，
/// 将非折角主干的 S 型高频波浪平滑拉向零拐点单峰弓形 d(t) = 4at(1-t)，
/// 完整保留扛肩倾角与单向覆仰弧度，按书体分层加权。
pub(super) fn smooth_stroke_axial_tautness(
    strokes: &mut [PlannedStroke],
    script: &str,
    work_size: f32,
) {
    let alpha = match script {
        "kaishu" | "weibei" | "lishu" => 0.58f32,
        "zhuanshu" => 0.48f32,
        "xingshu" => 0.22f32,
        _ => return,
    };
    let max_c = (work_size - 2.0).max(2.0);
    // 真实结构折角（横折/竖钩/撇点）需满足单步锐折 > 60°（cos < 0.50）或两步持续转向 > 45°（cos < 0.707），避免将 S 型微锯齿误判为折角
    const SHARP_CORNER_COS: f32 = 0.50;
    const SUSTAINED_CORNER_COS: f32 = std::f32::consts::FRAC_1_SQRT_2;

    for st in strokes.iter_mut() {
        let n = st.points.len();
        if n < 5 {
            continue;
        }
        let mut splits: Vec<usize> = Vec::with_capacity(6);
        splits.push(0);
        for i in 1..(n - 1) {
            let v0x = st.points[i].x - st.points[i - 1].x;
            let v0y = st.points[i].y - st.points[i - 1].y;
            let v1x = st.points[i + 1].x - st.points[i].x;
            let v1y = st.points[i + 1].y - st.points[i].y;
            let l0 = v0x.hypot(v0y);
            let l1 = v1x.hypot(v1y);
            if l0 > 1.2 && l1 > 1.2 {
                let cos1 = (v0x * v1x + v0y * v1y) / (l0 * l1);
                let is_sustained = if i >= 2 && i + 2 < n {
                    let b0x = st.points[i].x - st.points[i - 2].x;
                    let b0y = st.points[i].y - st.points[i - 2].y;
                    let b1x = st.points[i + 2].x - st.points[i].x;
                    let b1y = st.points[i + 2].y - st.points[i].y;
                    let bl0 = b0x.hypot(b0y);
                    let bl1 = b1x.hypot(b1y);
                    bl0 > 2.0
                        && bl1 > 2.0
                        && (b0x * b1x + b0y * b1y) / (bl0 * bl1) < SUSTAINED_CORNER_COS
                } else {
                    cos1 < SUSTAINED_CORNER_COS
                };
                // 末段 25% 放宽切角识别阈值，保护短促锐收锋（如王铎顿笔出锋）不被圆弧拉弯
                let near_exit = i * 4 >= n * 3;
                let corner_thr = if near_exit { 0.65 } else { SHARP_CORNER_COS };
                if cos1 < corner_thr || (cos1 < SUSTAINED_CORNER_COS && is_sustained) {
                    splits.push(i);
                }
            }
        }
        splits.push(n - 1);

        for win in splits.windows(2) {
            let (s, e) = (win[0], win[1]);
            if e < s + 3 {
                continue;
            }
            let p_s = (st.points[s].x, st.points[s].y);
            let p_e = (st.points[e].x, st.points[e].y);
            let cx = p_e.0 - p_s.0;
            let cy = p_e.1 - p_s.1;
            let chord = cx.hypot(cy);
            // 末段短促收锋（< 16% 格宽）直接保持原始锐利轨迹，不向内拉直或卷弯
            if chord < 8.0 || (e == n - 1 && chord < work_size * 0.16) {
                continue;
            }
            let mut arc = 0.0f32;
            for k in s..e {
                arc += (st.points[k + 1].x - st.points[k].x)
                    .hypot(st.points[k + 1].y - st.points[k].y);
            }
            if arc / chord > 1.26 {
                continue;
            }
            let (ux, uy) = (cx / chord, cy / chord);
            let (nx, ny) = (-uy, ux);

            let mut num = 0.0f32;
            let mut den = 0.0f32;
            let mut min_d = 0.0f32;
            let mut max_d = 0.0f32;
            let mut proj_buf: Vec<(usize, f32, f32)> = Vec::with_capacity(e - s - 1);
            for (k, pt) in st.points.iter().enumerate().take(e).skip(s + 1) {
                let dx = pt.x - p_s.0;
                let dy = pt.y - p_s.1;
                let u = ((dx * ux + dy * uy) / chord).clamp(0.0, 1.0);
                let d = dx * nx + dy * ny;
                let b = 4.0 * u * (1.0 - u);
                num += d * b;
                den += b * b;
                min_d = min_d.min(d);
                max_d = max_d.max(d);
                proj_buf.push((k, b, d));
            }
            if den < 1e-4 {
                continue;
            }
            let a = (num / den).clamp(-chord * 0.18, chord * 0.18);
            let has_s_wave = min_d < -0.40 && max_d > 0.40;
            let rms = (proj_buf
                .iter()
                .map(|&(_, b, d)| {
                    let r = d - a * b;
                    r * r
                })
                .sum::<f32>()
                / proj_buf.len().max(1) as f32)
                .sqrt();
            if !has_s_wave && rms < 0.35 {
                continue;
            }
            for (k, b, d) in proj_buf {
                let target_d = a * b;
                let delta_d = (target_d - d) * alpha;
                st.points[k].x = (st.points[k].x + nx * delta_d).clamp(1.0, max_c);
                st.points[k].y = (st.points[k].y + ny * delta_d).clamp(1.0, max_c);
            }
        }
    }
}

/// 借鉴墨骨（Mogu）T/L 交点封口吸附：若标准先验中某笔端点与邻笔相接（距离 <= 3.8px），
/// 而拟合后端点沿切线短缺 1.2–5.5px 且目标墨迹在缝隙处连续有墨，则平滑吸附封口消除框体微断缝。
pub(super) fn seal_prior_junction_gaps(
    strokes: &mut [PlannedStroke],
    prior_strokes: &[PlannedStroke],
    target_ink: &[f32],
    size: usize,
    mean_ink: f32,
) {
    let n_st = strokes.len();
    if n_st < 2 || prior_strokes.len() != n_st || size < 16 || target_ink.len() < size * size {
        return;
    }
    let bridge_thresh = (mean_ink * 0.34).clamp(0.09, 0.26);
    let max_c = (size as f32) - 2.0;

    let closest_pt_on_polyline =
        |px: f32, py: f32, pts: &[PlannedStrokePoint]| -> (f32, f32, f32) {
            let mut best_d2 = f32::MAX;
            let mut best_q = (px, py);
            for w in pts.windows(2) {
                let vx = w[1].x - w[0].x;
                let vy = w[1].y - w[0].y;
                let len2 = vx * vx + vy * vy;
                let t = if len2 > 1e-5 {
                    (((px - w[0].x) * vx + (py - w[0].y) * vy) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let qx = w[0].x + vx * t;
                let qy = w[0].y + vy * t;
                let d2 = (px - qx) * (px - qx) + (py - qy) * (py - qy);
                if d2 < best_d2 {
                    best_d2 = d2;
                    best_q = (qx, qy);
                }
            }
            (best_d2.sqrt(), best_q.0, best_q.1)
        };

    for i in 0..n_st {
        if strokes[i].points.len() < 3 || prior_strokes[i].points.len() < 2 {
            continue;
        }
        for is_start in [true, false] {
            let p_prior = if is_start {
                &prior_strokes[i].points[0]
            } else {
                prior_strokes[i].points.last().unwrap()
            };
            let mut touch_j: Option<usize> = None;
            let mut best_prior_d = 3.8f32;
            for (j, pj) in prior_strokes.iter().enumerate() {
                if j == i || pj.points.len() < 2 {
                    continue;
                }
                let (d, _, _) = closest_pt_on_polyline(p_prior.x, p_prior.y, &pj.points);
                if d < best_prior_d {
                    best_prior_d = d;
                    touch_j = Some(j);
                }
            }
            let Some(j) = touch_j else {
                continue;
            };
            if strokes[j].points.len() < 2 {
                continue;
            }
            let ni = strokes[i].points.len();
            let (i0, i1) = if is_start { (0, 1) } else { (ni - 1, ni - 2) };
            let p0 = (strokes[i].points[i0].x, strokes[i].points[i0].y);
            let p1 = (strokes[i].points[i1].x, strokes[i].points[i1].y);
            let (gap, qx, qy) = closest_pt_on_polyline(p0.0, p0.1, &strokes[j].points);
            if !(1.2..=5.5).contains(&gap) {
                continue;
            }
            let tx = p0.0 - p1.0;
            let ty = p0.1 - p1.1;
            let tlen = tx.hypot(ty);
            if tlen < 0.75 {
                continue;
            }
            let gx = qx - p0.0;
            let gy = qy - p0.1;
            let align = (tx * gx + ty * gy) / (tlen * gap);
            if align < 0.28 {
                continue;
            }
            let ink1 = sample_ink_bilinear(target_ink, size, p0.0 + gx * 0.35, p0.1 + gy * 0.35);
            let ink2 = sample_ink_bilinear(target_ink, size, p0.0 + gx * 0.70, p0.1 + gy * 0.70);
            if ink1 < bridge_thresh || ink2 < bridge_thresh {
                continue;
            }
            let sx = gx * 0.85;
            let sy = gy * 0.85;
            strokes[i].points[i0].x = (p0.0 + sx).clamp(1.0, max_c);
            strokes[i].points[i0].y = (p0.1 + sy).clamp(1.0, max_c);
            strokes[i].points[i1].x = (p1.0 + sx * 0.30).clamp(1.0, max_c);
            strokes[i].points[i1].y = (p1.1 + sy * 0.30).clamp(1.0, max_c);
        }
    }
}

/// 借鉴墨骨（Mogu）字内跨笔墨宽协同：抑制交叉口膨胀导致的单笔异常黑柱（> 2.15× 字内中位笔宽）。
pub(super) fn harmonize_intra_char_widths(strokes: &mut [PlannedStroke]) {
    if strokes.len() < 4 {
        return;
    }
    let mut stroke_meds: Vec<f32> = Vec::with_capacity(strokes.len());
    for st in strokes.iter() {
        let mut ws_vals: Vec<f32> = st
            .points
            .iter()
            .filter_map(|pt| match (pt.width_left, pt.width_right) {
                (Some(wl), Some(wr)) => Some(wl + wr),
                _ => None,
            })
            .collect();
        if ws_vals.is_empty() {
            stroke_meds.push(st.brush_size_px);
        } else {
            ws_vals.sort_by(|a, b| a.total_cmp(b));
            stroke_meds.push(ws_vals[ws_vals.len() / 2]);
        }
    }
    let mut sorted = stroke_meds.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let char_med = sorted[sorted.len() / 2].max(2.0);
    // 双向收敛（借鉴 Mogu v22）：抑制 >1.75× 的异常黑柱至 1.52×，同时托举非点画 <0.48× 的脆断细笔至 0.58×
    let max_allowed = char_med * 1.75;
    let target_cap = char_med * 1.52;
    let min_allowed = char_med * 0.42;
    let target_floor = char_med * 0.52;
    for (st, &sw) in strokes.iter_mut().zip(stroke_meds.iter()) {
        let scale = if sw > max_allowed {
            Some((target_cap / sw).clamp(0.55, 0.96))
        } else if sw < min_allowed && sw > 0.5 && st.kind != StrokeKind::Dian {
            Some((target_floor / sw).clamp(1.04, 1.45))
        } else {
            None
        };
        if let Some(sc) = scale {
            for pt in &mut st.points {
                if let Some(wl) = pt.width_left.as_mut() {
                    *wl = ((*wl * sc) * 10.0).round() / 10.0;
                }
                if let Some(wr) = pt.width_right.as_mut() {
                    *wr = ((*wr * sc) * 10.0).round() / 10.0;
                }
            }
        }
    }
}

/// 同字多横扛肩倾角协同（借鉴 Mogu v22）：
/// 仅针对规整书体（楷/瘦金/隶）中的真实横画，将偏离同字中位扛肩角超过 7.5° 的横画绕中点柔和拉齐 72%，
/// 行草保留自然笔势不做强制对齐。
pub(super) fn harmonize_intra_char_heng_tilts(strokes: &mut [PlannedStroke], script: &str) {
    let (min_deg, max_deg) = match script {
        "kaishu" | "shoujin" => (-2.0f32, 11.0f32),
        "lishu" => (-4.0f32, 4.0f32),
        _ => return,
    };
    let mut heng_angles: Vec<(usize, f32)> = Vec::new();
    for (idx, st) in strokes.iter().enumerate() {
        if st.kind != StrokeKind::Heng || st.points.len() < 2 {
            continue;
        }
        let p0 = &st.points[0];
        let p1 = &st.points[st.points.len() - 1];
        let dx = p1.x - p0.x;
        let dy = p1.y - p0.y;
        if dx > 6.0 {
            let deg = (-dy).atan2(dx).to_degrees();
            heng_angles.push((idx, deg));
        }
    }
    if heng_angles.len() < 2 {
        return;
    }
    let mut sorted: Vec<f32> = heng_angles.iter().map(|&(_, a)| a).collect();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let med_deg = sorted[sorted.len() / 2].clamp(min_deg, max_deg);
    for (idx, deg) in heng_angles {
        let diff = deg - med_deg;
        if diff.abs() <= 7.5 {
            continue;
        }
        // 屏幕坐标 Y 向下，正扛肩（右高左低）对应逆时针旋转（负角度）
        let delta_rad = (diff * 0.72).to_radians();
        let (sin_a, cos_a) = delta_rad.sin_cos();
        let pts = &mut strokes[idx].points;
        let mx = 0.5 * (pts[0].x + pts[pts.len() - 1].x);
        let my = 0.5 * (pts[0].y + pts[pts.len() - 1].y);
        for pt in pts.iter_mut() {
            let rx = pt.x - mx;
            let ry = pt.y - my;
            pt.x = mx + rx * cos_a - ry * sin_a;
            pt.y = my + rx * sin_a + ry * cos_a;
        }
    }
}

/// 跨留白墨迹测地最短路修复：对跨过空白纸面的线段在局部包围盒内运行墨量加权 Dijkstra，
/// 将偶然的“跨白飞线”拉回真实墨迹脊线上（懒加载局部建图，开销极小）。
pub(super) fn repair_white_gap_bridges(
    strokes: &mut [PlannedStroke],
    target_ink: &[f32],
    size: usize,
    mean_ink: f32,
) {
    if size < 16 || target_ink.len() < size * size {
        return;
    }
    let gap_thresh = (mean_ink * 0.22).clamp(0.06, 0.16);
    let max_coord = (size as f32) - 2.0;

    for st in strokes.iter_mut() {
        if st.points.len() < 2 {
            continue;
        }
        let mut changed = false;
        let mut new_pts = Vec::with_capacity(st.points.len() + 2);
        new_pts.push(st.points[0].clone());
        for w in st.points.windows(2) {
            let a = &w[0];
            let b = &w[1];
            let dx = b.x - a.x;
            let dy = b.y - a.y;
            let seg_len = (dx * dx + dy * dy).sqrt();
            if seg_len >= 5.0 {
                let samples = (seg_len / 1.5).ceil().clamp(3.0, 24.0) as usize;
                let mut blank_hits = 0usize;
                for s in 1..samples {
                    let t = s as f32 / samples as f32;
                    let v = sample_ink_bilinear(target_ink, size, a.x + dx * t, a.y + dy * t);
                    if v < gap_thresh {
                        blank_hits += 1;
                    }
                }
                if blank_hits * 3 >= samples {
                    if let Some(mid) = local_geodesic_midpoint(
                        target_ink,
                        size,
                        (a.x, a.y),
                        (b.x, b.y),
                        gap_thresh,
                    ) {
                        let mut mpt = a.clone();
                        mpt.x = mid.0.clamp(1.0, max_coord);
                        mpt.y = mid.1.clamp(1.0, max_coord);
                        mpt.pressure = 0.5 * (a.pressure + b.pressure);
                        mpt.time_ms = 0.5 * (a.time_ms + b.time_ms);
                        new_pts.push(mpt);
                        changed = true;
                    }
                }
            }
            new_pts.push(b.clone());
        }
        if changed && new_pts.len() <= 24 {
            st.points = new_pts;
        }
    }
}

/// 在起止点局部裁剪框内运行墨量加权 Dijkstra，返回连接两端的墨脊中点（若优于直线穿白）。
pub(super) fn local_geodesic_midpoint(
    target_ink: &[f32],
    size: usize,
    a: (f32, f32),
    b: (f32, f32),
    gap_thresh: f32,
) -> Option<(f32, f32)> {
    use std::cmp::Ordering;
    use std::collections::BinaryHeap;

    #[derive(Copy, Clone)]
    struct Node {
        cost: f32,
        idx: usize,
    }
    impl Eq for Node {}
    impl PartialEq for Node {
        fn eq(&self, other: &Self) -> bool {
            self.cost.to_bits() == other.cost.to_bits()
        }
    }
    impl Ord for Node {
        fn cmp(&self, other: &Self) -> Ordering {
            other
                .cost
                .partial_cmp(&self.cost)
                .unwrap_or(Ordering::Equal)
        }
    }
    impl PartialOrd for Node {
        fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
            Some(self.cmp(other))
        }
    }

    let pad = 12i32;
    let x0 = (a.0.min(b.0).floor() as i32 - pad).max(0) as usize;
    let y0 = (a.1.min(b.1).floor() as i32 - pad).max(0) as usize;
    let x1 = (a.0.max(b.0).ceil() as i32 + pad).min(size as i32 - 1) as usize;
    let y1 = (a.1.max(b.1).ceil() as i32 + pad).min(size as i32 - 1) as usize;
    let cw = x1 - x0 + 1;
    let ch = y1 - y0 + 1;
    if cw < 3 || ch < 3 || cw * ch > 4096 {
        return None;
    }

    let ax = (a.0.round() as i32).clamp(x0 as i32, x1 as i32) as usize - x0;
    let ay = (a.1.round() as i32).clamp(y0 as i32, y1 as i32) as usize - y0;
    let bx = (b.0.round() as i32).clamp(x0 as i32, x1 as i32) as usize - x0;
    let by = (b.1.round() as i32).clamp(y0 as i32, y1 as i32) as usize - y0;
    let start = ay * cw + ax;
    let goal = by * cw + bx;
    if start == goal {
        return None;
    }

    let n = cw * ch;
    let mut dist = vec![f32::INFINITY; n];
    let mut prev = vec![usize::MAX; n];
    let mut heap = BinaryHeap::new();
    dist[start] = 0.0;
    heap.push(Node {
        cost: 0.0,
        idx: start,
    });

    const DIRS: [(i32, i32, f32); 8] = [
        (-1, 0, 1.0),
        (1, 0, 1.0),
        (0, -1, 1.0),
        (0, 1, 1.0),
        (-1, -1, 1.414),
        (1, -1, 1.414),
        (-1, 1, 1.414),
        (1, 1, 1.414),
    ];

    while let Some(Node { cost, idx }) = heap.pop() {
        if cost > dist[idx] {
            continue;
        }
        if idx == goal {
            break;
        }
        let cx = (idx % cw) as i32;
        let cy = (idx / cw) as i32;
        for &(dx, dy, step_len) in &DIRS {
            let nx = cx + dx;
            let ny = cy + dy;
            if nx < 0 || ny < 0 || nx >= cw as i32 || ny >= ch as i32 {
                continue;
            }
            let nidx = ny as usize * cw + nx as usize;
            let ink_v = target_ink[(y0 + ny as usize) * size + (x0 + nx as usize)];
            let penalty = if ink_v >= gap_thresh {
                1.0 + (1.0 - ink_v.clamp(0.0, 1.0)) * 0.8
            } else {
                14.0
            };
            let nc = cost + step_len * penalty;
            if nc < dist[nidx] {
                dist[nidx] = nc;
                prev[nidx] = idx;
                heap.push(Node {
                    cost: nc,
                    idx: nidx,
                });
            }
        }
    }

    if !dist[goal].is_finite() {
        return None;
    }
    let mut path = Vec::new();
    let mut cur = goal;
    while cur != usize::MAX {
        path.push(cur);
        if cur == start {
            break;
        }
        cur = prev[cur];
    }
    if path.len() < 4 {
        return None;
    }
    // 检查测地路径中点确实落在墨上，且与直线中点有明显偏移
    let mid_idx = path[path.len() / 2];
    let mx = (x0 + mid_idx % cw) as f32;
    let my = (y0 + mid_idx / cw) as f32;
    if target_ink[my as usize * size + mx as usize] < gap_thresh {
        return None;
    }
    let lx = 0.5 * (a.0 + b.0);
    let ly = 0.5 * (a.1 + b.1);
    let shift = ((mx - lx).powi(2) + (my - ly).powi(2)).sqrt();
    if shift >= 1.5 {
        Some((mx, my))
    } else {
        None
    }
}

/// 法线方向亚像素解析测宽：沿每根笔画各采样点的左右法线直接扫描真迹墨迹边界，
/// 精确写入 `width_left` / `width_right` 以亚像素级贴合侧锋、方折、蚕头燕尾等非对称轮廓。
pub(super) fn profile_stroke_asymmetric_widths(
    strokes: &mut [PlannedStroke],
    target_ink: &[f32],
    size: usize,
    mean_ink: f32,
    script: &str,
) {
    if size < 16 || target_ink.len() < size * size {
        return;
    }
    let edge_thresh = (mean_ink * 0.42).clamp(0.11, 0.34);

    // 预提取所有笔画骨架点与参考半宽，用于 Voronoi 遮挡删失（防止射线穿透交叉笔画）
    let all_skeleta: Vec<Vec<(f32, f32, f32)>> = strokes
        .iter()
        .map(|s| {
            s.points
                .iter()
                .map(|pt| {
                    let r = (s.brush_size_px * pt.width_scale.unwrap_or(1.0) * 0.48).clamp(1.0, 16.0);
                    (pt.x, pt.y, r)
                })
                .collect()
        })
        .collect();

    for (si, st) in strokes.iter_mut().enumerate() {
        let n = st.points.len();
        if n < 2 {
            continue;
        }
        let mut raw_wl = vec![0.0f32; n];
        let mut raw_wr = vec![0.0f32; n];
        let mut wt_wl = vec![1.0f32; n];
        let mut wt_wr = vec![1.0f32; n];

        for i in 0..n {
            let p = &st.points[i];
            let (tx, ty) = if i == 0 {
                (st.points[1].x - p.x, st.points[1].y - p.y)
            } else if i + 1 == n {
                (p.x - st.points[i - 1].x, p.y - st.points[i - 1].y)
            } else {
                (
                    st.points[i + 1].x - st.points[i - 1].x,
                    st.points[i + 1].y - st.points[i - 1].y,
                )
            };
            let tlen = (tx * tx + ty * ty).sqrt();
            let base_r = {
                let wscl = p.width_scale.unwrap_or(1.0);
                (st.brush_size_px * wscl * 0.48).clamp(0.8, 16.0)
            };
            if tlen < 1e-3 {
                raw_wl[i] = base_r;
                raw_wr[i] = base_r;
                continue;
            }
            let nx_m = -ty / tlen;
            let ny_m = tx / tlen;
            let max_scan = if script == "lishu" {
                (base_r * 2.40).clamp(3.0, 22.0)
            } else {
                (base_r * 1.65).clamp(2.4, 15.0)
            };

            let scan_side_voronoi = |dir_x: f32, dir_y: f32| -> (f32, f32) {
                let c_ink = sample_ink_bilinear(target_ink, size, p.x, p.y);
                if c_ink < edge_thresh * 0.45 {
                    return ((base_r * 0.72).max(0.65), 0.35);
                }
                let step = 0.35f32;
                let mut prev_v = c_ink;
                let mut d = step;
                while d <= max_scan {
                    let qx = p.x + dir_x * d;
                    let qy = p.y + dir_y * d;
                    // Voronoi 抗穿刺判定：若采样点落入其它笔画骨架更近的领地内，标记遮挡删失
                    if d > base_r * 0.55 {
                        for (oj, other_pts) in all_skeleta.iter().enumerate() {
                            if oj == si {
                                continue;
                            }
                            for &(ox, oy, orad) in other_pts {
                                let d_other = (qx - ox).hypot(qy - oy);
                                if d_other < d * 0.92 && d_other < orad * 1.25 {
                                    return (base_r, 0.0);
                                }
                            }
                        }
                    }
                    let v = sample_ink_bilinear(target_ink, size, qx, qy);
                    if v < edge_thresh {
                        let frac =
                            ((prev_v - edge_thresh) / (prev_v - v).max(1e-4)).clamp(0.0, 1.0);
                        return ((d - step + frac * step).max(0.6), 1.0);
                    }
                    prev_v = v;
                    d += step;
                }
                ((base_r * 1.12).min(max_scan), 0.25)
            };

            let (vr, w_r) = scan_side_voronoi(nx_m, ny_m);
            let (vl, w_l) = scan_side_voronoi(-nx_m, -ny_m);
            raw_wr[i] = vr;
            wt_wr[i] = w_r;
            raw_wl[i] = vl;
            wt_wl[i] = w_l;
        }

        // 若存在 Voronoi 遮挡删失点，采用 IRLS Huber 张力样条平滑桥接交叉空洞
        let has_censored_l = wt_wl.iter().any(|&w| w < 0.05);
        let has_censored_r = wt_wr.iter().any(|&w| w < 0.05);
        let mut wl = if has_censored_l && n >= 4 {
            crate::callig_fit::banded_linalg::solve_huber_tension_spline_1d(
                &raw_wl, &wt_wl, 1.2, 1.6, 1.2, 3,
            )
            .into_iter()
            .map(|v| v.clamp(0.6, 22.0))
            .collect()
        } else {
            median3_smooth(&raw_wl)
        };
        let mut wr = if has_censored_r && n >= 4 {
            crate::callig_fit::banded_linalg::solve_huber_tension_spline_1d(
                &raw_wr, &wt_wr, 1.2, 1.6, 1.2, 3,
            )
            .into_iter()
            .map(|v| v.clamp(0.6, 22.0))
            .collect()
        } else {
            median3_smooth(&raw_wr)
        };
        if n >= 3 {
            // 保边双边半径滤波：仅在相邻半径差 < 1.8*(size/128) px 时平滑微抖动，保留顿笔/折肩/蚕头燕尾锋棱
            let edge_gap = 1.8 * (size as f32 / 128.0).max(0.5);
            let wl_c = wl.clone();
            let wr_c = wr.clone();
            for i in 1..n - 1 {
                let mut sum_l = wl_c[i] * 0.56;
                let mut w_l = 0.56f32;
                for &j in &[i - 1, i + 1] {
                    if (wl_c[j] - wl_c[i]).abs() < edge_gap {
                        sum_l += wl_c[j] * 0.22;
                        w_l += 0.22;
                    }
                }
                wl[i] = sum_l / w_l;

                let mut sum_r = wr_c[i] * 0.56;
                let mut w_r = 0.56f32;
                for &j in &[i - 1, i + 1] {
                    if (wr_c[j] - wr_c[i]).abs() < edge_gap {
                        sum_r += wr_c[j] * 0.22;
                        w_r += 0.22;
                    }
                }
                wr[i] = sum_r / w_r;
            }
        }

        // CaliSkel v6.6+v8.0：交叉口半径防膨胀限幅（中段 ≤ 1.85×中位半宽，起收笔保留至 2.25× 以护住顿笔/蚕头燕尾）
        // + 前后向 Lipschitz 相邻比值收敛（消除交叉口台阶突刺 r_jump）
        if n >= 3 {
            let mut all_r: Vec<f32> = Vec::with_capacity(n * 2);
            for i in 0..n {
                all_r.push(wl[i]);
                all_r.push(wr[i]);
            }
            all_r.sort_by(|a, b| a.total_cmp(b));
            let med_r = all_r[all_r.len() / 2].max(0.8);
            let denom_u = (n - 1) as f32;
            for i in 0..n {
                let u = i as f32 / denom_u;
                let cap = if script == "lishu" && (u <= 0.20 || u >= 0.65) {
                    (med_r * 2.85).max(2.2)
                } else if u > 0.14 && u < 0.86 {
                    (med_r * 1.85).max(1.5)
                } else {
                    (med_r * 2.25).max(1.8)
                };
                wl[i] = wl[i].min(cap);
                wr[i] = wr[i].min(cap);
            }
            for i in 1..n {
                let u = i as f32 / denom_u;
                let fwd_lim = if script == "lishu" && u >= 0.65 {
                    1.85
                } else {
                    1.52
                };
                wl[i] = wl[i].min(wl[i - 1] * fwd_lim);
                wr[i] = wr[i].min(wr[i - 1] * fwd_lim);
            }
            for i in (0..(n - 1)).rev() {
                let u = i as f32 / denom_u;
                // 汉隶雁尾收笔前段（u >= 0.65）允许厚腹后急收尖锋，防止末端细尖反向压扁雁尾笔腹
                if script == "lishu" && i + 2 >= n && wl[i + 1] + wr[i + 1] < (wl[i] + wr[i]) * 0.78
                {
                    continue;
                }
                let bwd_lim = if script == "lishu" && u >= 0.65 {
                    2.25
                } else {
                    1.52
                };
                wl[i] = wl[i].min(wl[i + 1] * bwd_lim);
                wr[i] = wr[i].min(wr[i + 1] * bwd_lim);
            }
            if script == "zhuanshu" {
                // 小篆玉筋圆起圆收：保护首尾端头半宽不塌缩为尖刺
                let end_floor = (med_r * 0.68).max(1.1);
                wl[0] = wl[0].max(end_floor);
                wr[0] = wr[0].max(end_floor);
                wl[n - 1] = wl[n - 1].max(end_floor);
                wr[n - 1] = wr[n - 1].max(end_floor);
            }
        }

        // 补偿 bristle3d 边缘羽化半像素内缩，并根据实测首尾宽度自动判定顿笔/藏锋/出锋，避免把厚重蚕头或顿笔强行削尖
        let mid_w = wl[n / 2] + wr[n / 2];
        let start_w = wl[0] + wr[0];
        let end_w = wl[n - 1] + wr[n - 1];
        if script == "zhuanshu" {
            st.entry_style = "cangfeng".into();
            st.exit_style = "zhuan_round".into();
        } else {
            st.entry_style = if start_w >= mid_w * 0.58 {
                "cangfeng".into()
            } else {
                "lufeng".into()
            };
            let lishu_flare = script == "lishu" && n >= 4 && {
                let tail_start = (n * 3) / 5;
                let tail_peak = (tail_start..n.saturating_sub(1))
                    .map(|k| wl[k] + wr[k])
                    .fold(0.0f32, f32::max);
                tail_peak >= mid_w * 1.10
            };
            st.exit_style = if end_w >= mid_w * 0.55 {
                "huifeng".into()
            } else if lishu_flare {
                // 汉隶雁尾波磔：实测非对称半宽已刻画尾腹膨大，用 default（u>0.82 轻收）替代 chufeng（u>0.70 过早削瘦）
                "default".into()
            } else {
                "chufeng".into()
            };
        }
        // 笔宽自适应羽化补偿：细笔（<3.6px）零偏置避免虚胖，粗重楷隶/拓本按笔宽平滑补偿外晕
        let feather_pad = if mean_ink < 0.45 {
            0.02
        } else if mid_w < 3.6 {
            0.0
        } else {
            ((mid_w - 3.6) * 0.045).clamp(0.04, 0.28)
        };
        for i in 0..n {
            let l_v = ((wl[i] + feather_pad) * 10.0).round() / 10.0;
            let r_v = ((wr[i] + feather_pad) * 10.0).round() / 10.0;
            st.points[i].width_left = Some(l_v.clamp(0.5, 24.0));
            st.points[i].width_right = Some(r_v.clamp(0.5, 24.0));
        }
    }
}

/// 沿笔画中段法线方向做平滑拱起/内凹微弯（用于真实物理精修贴合弧度与一波三折）。
pub(super) fn bend_stroke_midpoint_normal(
    base: &PlannedStroke,
    offset_px: f32,
    work_size: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    let n = st.points.len();
    if n < 3 {
        return st;
    }
    let dx = st.points[n - 1].x - st.points[0].x;
    let dy = st.points[n - 1].y - st.points[0].y;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 2.0 {
        return st;
    }
    let nx = -dy / len;
    let ny = dx / len;
    let max_c = work_size - 2.0;
    for (i, pt) in st.points.iter_mut().enumerate() {
        let u = i as f32 / (n - 1) as f32;
        let bell = (std::f32::consts::PI * u).sin();
        pt.x = (pt.x + nx * offset_px * bell).clamp(1.0, max_c);
        pt.y = (pt.y + ny * offset_px * bell).clamp(1.0, max_c);
    }
    st
}

/// 沿局部切线法向对 `[center_u - half_span, center_u + half_span]` 区间做平滑余弦鼓包微调，
/// 专用于横折钩/多折笔/大弧线的局部贴合（解决长折笔各段独立错位与弧线切弦内缩）。
pub(super) fn bend_stroke_local_normal(
    base: &PlannedStroke,
    center_u: f32,
    half_span: f32,
    offset_px: f32,
    work_size: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    let n = st.points.len();
    if n < 4 || half_span <= 1e-3 {
        return st;
    }
    let max_c = work_size - 2.0;
    let orig: Vec<(f32, f32)> = st.points.iter().map(|p| (p.x, p.y)).collect();
    for i in 1..(n - 1) {
        let u = i as f32 / (n - 1) as f32;
        let dist = (u - center_u).abs();
        if dist >= half_span {
            continue;
        }
        let w = 0.5 * (1.0 + (std::f32::consts::PI * dist / half_span).cos());
        let tx = orig[i + 1].0 - orig[i - 1].0;
        let ty = orig[i + 1].1 - orig[i - 1].1;
        let tlen = tx.hypot(ty);
        if tlen < 0.5 {
            continue;
        }
        let nx = -ty / tlen;
        let ny = tx / tlen;
        st.points[i].x = (orig[i].0 + nx * offset_px * w).clamp(1.0, max_c);
        st.points[i].y = (orig[i].1 + ny * offset_px * w).clamp(1.0, max_c);
    }
    st
}

/// 收笔末端局部法向摆锋（仅作用于最末 22% 采样点），专用于校正挑钩、出锋、捺脚的末端偏角。
pub(super) fn swing_stroke_tail_normal(
    base: &PlannedStroke,
    offset_px: f32,
    work_size: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    let n = st.points.len();
    if n < 3 {
        return st;
    }
    let tx = st.points[n - 1].x - st.points[n - 2].x;
    let ty = st.points[n - 1].y - st.points[n - 2].y;
    let tlen = tx.hypot(ty);
    if tlen < 0.8 {
        return st;
    }
    let nx = -ty / tlen;
    let ny = tx / tlen;
    let max_c = work_size - 2.0;
    for (i, pt) in st.points.iter_mut().enumerate() {
        let u = i as f32 / (n - 1) as f32;
        if u > 0.78 {
            let w = ((u - 0.78) / 0.22).clamp(0.0, 1.0);
            let sw = w * w * (3.0 - 2.0 * w);
            pt.x = (pt.x + nx * offset_px * sw).clamp(1.0, max_c);
            pt.y = (pt.y + ny * offset_px * sw).clamp(1.0, max_c);
        }
    }
    st
}

/// 检测笔画尾部（后 38% 区间）最锐利的挑钩转折点索引（cos < 0.52）。
pub(super) fn find_tail_hook_corner(pts: &[PlannedStrokePoint]) -> Option<usize> {
    let n = pts.len();
    if n < 4 {
        return None;
    }
    let start = ((n as f32 * 0.58).floor() as usize).max(1);
    let mut best: Option<(usize, f32)> = None;
    for i in start..(n - 1) {
        let v1x = pts[i].x - pts[i - 1].x;
        let v1y = pts[i].y - pts[i - 1].y;
        let v2x = pts[i + 1].x - pts[i].x;
        let v2y = pts[i + 1].y - pts[i].y;
        let l1 = v1x.hypot(v1y);
        let l2 = v2x.hypot(v2y);
        if l1 > 0.8 && l2 > 0.8 {
            let cos_a = (v1x * v2x + v1y * v2y) / (l1 * l2);
            if cos_a < 0.52 && best.is_none_or(|(_, bc)| cos_a < bc) {
                best = Some((i, cos_a));
            }
        }
    }
    best.map(|(idx, _)| idx)
}

/// 钩尖局部压感精调：独立调节钩跟顿笔（`corner_idx` 邻域）与出锋钩尖（`corner_idx` 之后）的压感及笔宽。
pub(super) fn modulate_hook_pressure(
    base: &PlannedStroke,
    corner_idx: usize,
    heel_mul: f32,
    tip_mul: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    let n = st.points.len();
    if n < 4 || corner_idx == 0 || corner_idx >= n - 1 {
        return st;
    }
    let tail_len = (n - 1 - corner_idx).max(1) as f32;
    for (i, pt) in st.points.iter_mut().enumerate() {
        let mul = if i + 1 == corner_idx || i == corner_idx {
            let w = if i == corner_idx { 1.0 } else { 0.55 };
            1.0 + (heel_mul - 1.0) * w
        } else if i > corner_idx {
            let frac = (i - corner_idx) as f32 / tail_len;
            1.0 + (tip_mul - 1.0) * frac
        } else {
            continue;
        };
        pt.pressure = (pt.pressure * mul).clamp(0.08, 1.0);
        let w_mul = mul.sqrt();
        if let Some(ws) = pt.width_scale.as_mut() {
            *ws = (*ws * w_mul).clamp(0.18, 2.2);
        } else if (w_mul - 1.0).abs() > 1e-3 {
            pt.width_scale = Some(w_mul.clamp(0.18, 2.2));
        }
        if let Some(wl) = pt.width_left.as_mut() {
            *wl = (*wl * w_mul).clamp(0.4, 24.0);
        }
        if let Some(wr) = pt.width_right.as_mut() {
            *wr = (*wr * w_mul).clamp(0.4, 24.0);
        }
    }
    st
}

/// 出锋挑钩延伸与微偏角校正：沿旋转后的钩尖切向延伸末端，并按 `tip_pressure_mul` 自然收细笔锋。
pub(super) fn extend_hook_tip_tapered(
    base: &PlannedStroke,
    extra_len: f32,
    angle_deg: f32,
    tip_pressure_mul: f32,
    work_size: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    let n = st.points.len();
    if n < 3 {
        return st;
    }
    let tx = st.points[n - 1].x - st.points[n - 2].x;
    let ty = st.points[n - 1].y - st.points[n - 2].y;
    let tlen = tx.hypot(ty);
    if tlen < 0.6 {
        return st;
    }
    let ux = tx / tlen;
    let uy = ty / tlen;
    let (sa, ca) = angle_deg.to_radians().sin_cos();
    let rx = ux * ca - uy * sa;
    let ry = ux * sa + uy * ca;
    let max_c = work_size - 2.0;
    let last = &mut st.points[n - 1];
    last.x = (last.x + rx * extra_len).clamp(1.0, max_c);
    last.y = (last.y + ry * extra_len).clamp(1.0, max_c);
    last.pressure = (last.pressure * tip_pressure_mul).clamp(0.08, 0.95);
    let wm = tip_pressure_mul.sqrt();
    if let Some(ws) = last.width_scale.as_mut() {
        *ws = (*ws * wm).clamp(0.16, 2.0);
    } else if (wm - 1.0).abs() > 1e-3 {
        last.width_scale = Some(wm.clamp(0.16, 2.0));
    }
    st
}

/// 查找笔画中段（`u ∈ [0.15, 0.85]`）曲率最尖锐的连笔转折位置 `u_bend`（要求转角余弦 `< 0.88`）。
pub(super) fn find_peak_bend_u(pts: &[PlannedStrokePoint]) -> Option<f32> {
    let n = pts.len();
    if n < 5 {
        return None;
    }
    let denom = (n - 1) as f32;
    let mut best: Option<(f32, f32)> = None;
    for i in 1..(n - 1) {
        let u = i as f32 / denom;
        if !(0.15..=0.85).contains(&u) {
            continue;
        }
        let v1x = pts[i].x - pts[i - 1].x;
        let v1y = pts[i].y - pts[i - 1].y;
        let v2x = pts[i + 1].x - pts[i].x;
        let v2y = pts[i + 1].y - pts[i].y;
        let l1 = v1x.hypot(v1y);
        let l2 = v2x.hypot(v2y);
        if l1 > 0.8 && l2 > 0.8 {
            let cos_a = (v1x * v2x + v1y * v2y) / (l1 * l2);
            if cos_a < 0.88 && best.is_none_or(|(_, bc)| cos_a < bc) {
                best = Some((u, cos_a));
            }
        }
    }
    best.map(|(u, _)| u)
}

/// 连笔转折处侧锋笔腹宽度与扁平度局部衰减/补偿：
/// 在曲率峰值 `center_u ± half_span` 窗口内以升余弦平滑调制局部压感、笔腹宽度与 `nib_aspect_ratio`，
/// 消除侧锋过弯时因笔毫切角旋转导致的外沿 1-2px 变薄缺墨或过宽溢墨。
pub(super) fn modulate_stroke_bend_belly(
    base: &PlannedStroke,
    center_u: f32,
    half_span: f32,
    width_mul: f32,
    ar_mul: f32,
) -> PlannedStroke {
    let mut st = base.clone();
    let n = st.points.len();
    if n < 4 || half_span <= 1e-3 {
        return st;
    }
    let denom = (n - 1) as f32;
    for (i, pt) in st.points.iter_mut().enumerate() {
        let u = i as f32 / denom;
        let dist = (u - center_u).abs();
        if dist >= half_span {
            continue;
        }
        let w = 0.5 * (1.0 + (std::f32::consts::PI * dist / half_span).cos());
        let wm = 1.0 + (width_mul - 1.0) * w;
        pt.pressure = (pt.pressure * wm).clamp(0.10, 1.0);
        let ws_m = wm.sqrt();
        if let Some(ws) = pt.width_scale.as_mut() {
            *ws = (*ws * ws_m).clamp(0.22, 2.2);
        } else if (ws_m - 1.0).abs() > 1e-3 {
            pt.width_scale = Some(ws_m.clamp(0.22, 2.2));
        }
        if let Some(wl) = pt.width_left.as_mut() {
            *wl = (*wl * ws_m).clamp(0.45, 24.0);
        }
        if let Some(wr) = pt.width_right.as_mut() {
            *wr = (*wr * ws_m).clamp(0.45, 24.0);
        }
        if (ar_mul - 1.0).abs() > 1e-3 {
            if let Some(base_ar) = pt.nib_ar {
                let target_ar = (base_ar * (1.0 + (ar_mul - 1.0) * w)).clamp(0.42, 1.0);
                pt.nib_ar = Some(target_ar);
            }
        }
    }
    st
}

/// 真实物理引擎单笔底图缓存精修（10x 提速）：
/// 对误差最高的 Top-12 笔画，先缓存其余 N-1 根笔画的真实物理渲染底图，每次仅物理渲染当前 1 根笔画，
/// 联合微调左右非对称半宽、端头延伸、中段弧度与亚像素平移，最后统一执行一次完整物理终渲。
/// 基于 2×2 局部梯度结构张量（Structure Tensor）解析估计目标墨迹在指定控制点邻域的主边缘刀口切角（度，0..180）与各向异性相干度（0..1）。
pub(super) fn estimate_local_chisel_angle_deg(
    target_ink: &[f32],
    ws: usize,
    pts: &[PlannedStrokePoint],
    radius: i32,
) -> Option<(f32, f32)> {
    if ws < 5 || pts.is_empty() {
        return None;
    }
    let mut j_xx = 0.0f64;
    let mut j_yy = 0.0f64;
    let mut j_xy = 0.0f64;
    let mut weight_sum = 0.0f64;
    let r2 = (radius * radius) as f64;
    let max_i = (ws as i32) - 2;

    for pt in pts {
        let cx = pt.x.round() as i32;
        let cy = pt.y.round() as i32;
        let y0 = (cy - radius).max(1);
        let y1 = (cy + radius).min(max_i);
        let x0 = (cx - radius).max(1);
        let x1 = (cx + radius).min(max_i);
        for y in y0..=y1 {
            let dy = (y - cy) as f64;
            let row_u = (y as usize - 1) * ws;
            let row_m = (y as usize) * ws;
            let row_d = (y as usize + 1) * ws;
            for x in x0..=x1 {
                let dx = (x - cx) as f64;
                let d2 = dx * dx + dy * dy;
                if d2 > r2 {
                    continue;
                }
                let xu = x as usize;
                // 3×3 Sobel 梯度
                let gx = (-target_ink[row_u + xu - 1] + target_ink[row_u + xu + 1]
                    - 2.0 * target_ink[row_m + xu - 1]
                    + 2.0 * target_ink[row_m + xu + 1]
                    - target_ink[row_d + xu - 1]
                    + target_ink[row_d + xu + 1]) as f64;
                let gy = (-target_ink[row_u + xu - 1]
                    - 2.0 * target_ink[row_u + xu]
                    - target_ink[row_u + xu + 1]
                    + target_ink[row_d + xu - 1]
                    + 2.0 * target_ink[row_d + xu]
                    + target_ink[row_d + xu + 1]) as f64;
                let g2 = gx * gx + gy * gy;
                if g2 < 1e-3 {
                    continue;
                }
                let w = (-d2 / (r2 * 0.65).max(1.0)).exp();
                j_xx += w * gx * gx;
                j_yy += w * gy * gy;
                j_xy += w * gx * gy;
                weight_sum += w * g2;
            }
        }
    }
    if weight_sum < 0.05 {
        return None;
    }
    let trace = j_xx + j_yy;
    if trace < 1e-6 {
        return None;
    }
    let diff = j_xx - j_yy;
    let aniso = (diff * diff + 4.0 * j_xy * j_xy).sqrt();
    let coherence = (aniso / trace).clamp(0.0, 1.0) as f32;
    if coherence < 0.22 {
        return None;
    }
    // 梯度主方向垂直于边缘切向，+90° 即为刀口切锋方向
    let grad_rad = 0.5 * (2.0 * j_xy).atan2(diff);
    let blade_deg = ((grad_rad + std::f64::consts::FRAC_PI_2)
        .to_degrees()
        .rem_euclid(180.0)) as f32;
    Some((blade_deg, coherence))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn real_physics_topk_polish(
    strokes: &mut [PlannedStroke],
    target_ink: &[f32],
    stats: InkImageStats,
    unit_mat: &FittedMaterialParams,
    work_size: u32,
    seed: u64,
    script: &str,
    cur_ink: &mut Vec<f32>,
    cur_metrics: &mut FitLossMetrics,
    iters: &mut usize,
) {
    let ws = work_size as usize;
    let n_st = strokes.len();
    if n_st == 0 {
        return;
    }
    let mut ranked: Vec<(usize, f32)> = strokes
        .iter()
        .enumerate()
        .map(|(si, st)| {
            let mut x0 = ws;
            let mut y0 = ws;
            let mut x1 = 0usize;
            let mut y1 = 0usize;
            let pad = (st.brush_size_px * 0.8 + 4.0) as usize;
            for pt in &st.points {
                let px = pt.x.clamp(0.0, (ws - 1) as f32) as usize;
                let py = pt.y.clamp(0.0, (ws - 1) as f32) as usize;
                x0 = x0.min(px.saturating_sub(pad));
                y0 = y0.min(py.saturating_sub(pad));
                x1 = x1.max((px + pad + 1).min(ws));
                y1 = y1.max((py + pad + 1).min(ws));
            }
            let mut err = 0.0f32;
            for y in y0..y1 {
                let row = y * ws;
                for x in x0..x1 {
                    err += (cur_ink[row + x] - target_ink[row + x]).abs();
                }
            }
            (si, err)
        })
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    let max_err = ranked.first().map(|x| x.1).unwrap_or(0.0);
    ranked.retain(|&(_, err)| err >= max_err * 0.18);
    ranked.truncate(7);

    let max_c = work_size as f32 - 2.0;
    let prev_strokes = strokes.to_vec();
    let mut any_changed = false;
    // 一次性并行渲染全部 N 根笔画的局部物理 patch，复用线程局部宣纸纤维缓存与 O(AABB) 增量损失评估
    #[cfg(feature = "parallel")]
    let mut patches: Vec<PhysStrokePatch> = {
        use rayon::prelude::*;
        strokes
            .par_iter()
            .map(|st| render_single_stroke_patch_tls(st, unit_mat, work_size, seed))
            .collect()
    };
    #[cfg(not(feature = "parallel"))]
    let mut patches: Vec<PhysStrokePatch> = strokes
        .iter()
        .map(|st| render_single_stroke_patch_tls(st, unit_mat, work_size, seed))
        .collect();

    let mut phys_bg = vec![0.0f32; ws * ws];
    let mut phys_bg_mask = vec![0.0f32; ws * ws];
    let inv_035 = 1.0f32 / 0.35;
    let target_mask: Vec<f32> = target_ink
        .iter()
        .map(|&t| ((t - 0.08) * inv_035).clamp(0.0, 1.0))
        .collect();
    let inv_n = 1.0 / (ws * ws) as f64;

    let apply_patch_max = |dst: &mut [f32], p: &PhysStrokePatch| {
        if p.is_empty() {
            return;
        }
        let pw = p.x1 - p.x0;
        for ry in 0..(p.y1 - p.y0) {
            let drow = (p.y0 + ry) * ws + p.x0;
            let srow = ry * pw;
            for rx in 0..pw {
                let v = p.data[srow + rx];
                if v > dst[drow + rx] {
                    dst[drow + rx] = v;
                }
            }
        }
    };

    for (rank_idx, (si, stroke_err)) in ranked.into_iter().enumerate() {
        // 用其余 N-1 个局部 patch 合成静态物理底图，并预计算全局 (bg_l1, bg_inter, bg_uni)
        phys_bg.fill(0.0);
        for (j, p) in patches.iter().enumerate() {
            if j != si {
                apply_patch_max(&mut phys_bg, p);
            }
        }
        let mut bg_l1 = 0.0f64;
        let mut bg_inter = 0.0f64;
        let mut bg_uni = 0.0f64;
        for i in 0..(ws * ws) {
            let p = phys_bg[i];
            let t = target_ink[i];
            bg_l1 += f64::from((p - t).abs());
            let pm = ((p - 0.08) * inv_035).clamp(0.0, 1.0);
            phys_bg_mask[i] = pm;
            let tm = target_mask[i];
            bg_inter += f64::from(pm.min(tm));
            bg_uni += f64::from(pm.max(tm));
        }

        let score_patch = |patch: &PhysStrokePatch| -> f32 {
            let mut l1 = bg_l1;
            let mut inter = bg_inter;
            let mut uni = bg_uni;
            if !patch.is_empty() {
                let pw = patch.x1 - patch.x0;
                for ry in 0..(patch.y1 - patch.y0) {
                    let row = (patch.y0 + ry) * ws + patch.x0;
                    let srow = ry * pw;
                    for rx in 0..pw {
                        let pv = patch.data[srow + rx];
                        let idx = row + rx;
                        let old_p = phys_bg[idx];
                        if pv > old_p {
                            let t = target_ink[idx];
                            l1 += f64::from((pv - t).abs() - (old_p - t).abs());
                            let old_m = phys_bg_mask[idx];
                            let new_m = ((pv - 0.08) * inv_035).clamp(0.0, 1.0);
                            let tm = target_mask[idx];
                            inter += f64::from(new_m.min(tm) - old_m.min(tm));
                            uni += f64::from(new_m.max(tm) - old_m.max(tm));
                        }
                    }
                }
            }
            let l1_fine = (l1 * inv_n) as f32;
            let soft_iou = if uni > 1e-3 {
                (inter / uni) as f32
            } else {
                0.0
            };
            l1_fine * 2.0 + (1.0 - soft_iou) * 0.42
        };

        let eval_cand = |cand: &PlannedStroke| -> (f32, PhysStrokePatch) {
            let patch = render_single_stroke_patch_tls(cand, unit_mat, work_size, seed);
            let sc = score_patch(&patch);
            (sc, patch)
        };

        // 对称双向候选对（parallel 模式下用 rayon::join 并行求值并择优，严格确定性）
        let try_pair = |c0: PlannedStroke,
                        c1: PlannedStroke,
                        cur_st: &mut PlannedStroke,
                        cur_patch: &mut PhysStrokePatch,
                        base_loss: &mut f32,
                        changed: &mut bool,
                        iters: &mut usize| {
            #[cfg(feature = "parallel")]
            {
                let ((l0, p0), (l1, p1)) = rayon::join(|| eval_cand(&c0), || eval_cand(&c1));
                *iters += 2;
                let (bl, bc, bp) = if l0 <= l1 { (l0, c0, p0) } else { (l1, c1, p1) };
                if bl + 1.5e-4 < *base_loss {
                    *cur_st = bc;
                    *cur_patch = bp;
                    *base_loss = bl;
                    *changed = true;
                }
            }
            #[cfg(not(feature = "parallel"))]
            {
                for cand in [c0, c1] {
                    let (cl, cp) = eval_cand(&cand);
                    *iters += 1;
                    if cl + 1.5e-4 < *base_loss {
                        *cur_st = cand;
                        *cur_patch = cp;
                        *base_loss = cl;
                        *changed = true;
                        break;
                    }
                }
            }
        };

        let mut base_loss = score_patch(&patches[si]);

        // 1) 左右非对称半宽粗+细两档独立精调；若当前笔画为对称模式（width_left/right 为 None），改为精调 brush_size_px（避免 8 次空转渲染）
        let has_asym_width = strokes[si]
            .points
            .iter()
            .any(|pt| pt.width_left.is_some() || pt.width_right.is_some());
        if has_asym_width {
            let make_width_cand = |base: &PlannedStroke, (l_mul, r_mul): (f32, f32)| {
                let mut cand = base.clone();
                for pt in &mut cand.points {
                    if let Some(wl) = pt.width_left.as_mut() {
                        *wl = (*wl * l_mul).clamp(0.5, 24.0);
                    }
                    if let Some(wr) = pt.width_right.as_mut() {
                        *wr = (*wr * r_mul).clamp(0.5, 24.0);
                    }
                }
                cand
            };
            let width_groups: &[[(f32, f32); 2]] = if rank_idx < 3 {
                &[
                    [(1.16f32, 1.0f32), (0.86, 1.0)],
                    [(1.0, 1.16), (1.0, 0.86)],
                    [(1.07, 1.0), (0.93, 1.0)],
                    [(1.0, 1.07), (1.0, 0.93)],
                ]
            } else {
                &[[(1.11f32, 1.0f32), (0.90, 1.0)], [(1.0, 1.11), (1.0, 0.90)]]
            };
            for &group in width_groups {
                let c0 = make_width_cand(&strokes[si], group[0]);
                let c1 = make_width_cand(&strokes[si], group[1]);
                try_pair(
                    c0,
                    c1,
                    &mut strokes[si],
                    &mut patches[si],
                    &mut base_loss,
                    &mut any_changed,
                    iters,
                );
            }
        } else {
            let make_size_cand = |base: &PlannedStroke, mul: f32| {
                let mut cand = base.clone();
                cand.brush_size_px = (cand.brush_size_px * mul).clamp(1.4, 64.0);
                cand
            };
            for &(up, dn) in &[(1.18f32, 0.84f32), (1.07, 0.93)] {
                let c0 = make_size_cand(&strokes[si], up);
                let c1 = make_size_cand(&strokes[si], dn);
                try_pair(
                    c0,
                    c1,
                    &mut strokes[si],
                    &mut patches[si],
                    &mut base_loss,
                    &mut any_changed,
                    iters,
                );
            }
        }
        // 2) 首尾端头延伸/收缩（对急转弯钩尖额外允许大幅前探以补齐锐利挑钩）
        for &at_end in &[false, true] {
            let c0 = extend_stroke_end(&strokes[si], at_end, 2.2, work_size as f32);
            let c1 = extend_stroke_end(&strokes[si], at_end, -1.8, work_size as f32);
            try_pair(
                c0,
                c1,
                &mut strokes[si],
                &mut patches[si],
                &mut base_loss,
                &mut any_changed,
                iters,
            );
            if at_end && strokes[si].points.len() >= 5 {
                // 收笔末端法向摆锋（校正挑钩、捺脚、收锋角度）
                let s0 = swing_stroke_tail_normal(&strokes[si], 3.2, work_size as f32);
                let s1 = swing_stroke_tail_normal(&strokes[si], -3.2, work_size as f32);
                try_pair(
                    s0,
                    s1,
                    &mut strokes[si],
                    &mut patches[si],
                    &mut base_loss,
                    &mut any_changed,
                    iters,
                );
                if script == "zhuanshu" {
                    // 小篆无挑钩出锋，跳过钩尖延伸与补钩
                } else if let Some(corner_idx) = find_tail_hook_corner(&strokes[si].points) {
                    // 1) 钩尖延伸与自然出锋收细（解决挑钩过短或末端发钝）
                    let h0 =
                        extend_hook_tip_tapered(&strokes[si], 4.6, 0.0, 0.72, work_size as f32);
                    let h1 =
                        extend_hook_tip_tapered(&strokes[si], 2.6, 0.0, 0.82, work_size as f32);
                    try_pair(
                        h0,
                        h1,
                        &mut strokes[si],
                        &mut patches[si],
                        &mut base_loss,
                        &mut any_changed,
                        iters,
                    );
                    // 2) 挑钩出锋偏角微调（±14° 同步延伸，贴合行书/楷书斜向上挑钩）
                    let a0 =
                        extend_hook_tip_tapered(&strokes[si], 2.8, 14.0, 0.78, work_size as f32);
                    let a1 =
                        extend_hook_tip_tapered(&strokes[si], 2.8, -14.0, 0.78, work_size as f32);
                    try_pair(
                        a0,
                        a1,
                        &mut strokes[si],
                        &mut patches[si],
                        &mut base_loss,
                        &mut any_changed,
                        iters,
                    );
                    // 3) 钩跟顿笔压感与钩尖提锋压感独立精调
                    let p0 = modulate_hook_pressure(&strokes[si], corner_idx, 1.26, 0.68);
                    let p1 = modulate_hook_pressure(&strokes[si], corner_idx, 0.82, 1.32);
                    try_pair(
                        p0,
                        p1,
                        &mut strokes[si],
                        &mut patches[si],
                        &mut base_loss,
                        &mut any_changed,
                        iters,
                    );
                } else {
                    // 若竖画末端因代理平滑丢失挑钩，沿末端真实下行弦向检测左上方漏墨质心并数据驱动恢复挑钩
                    let n = strokes[si].points.len();
                    let p_last = &strokes[si].points[n - 1];
                    let mut back = n - 2;
                    while back > 0
                        && (p_last.x - strokes[si].points[back].x)
                            .hypot(p_last.y - strokes[si].points[back].y)
                            < 4.0
                    {
                        back -= 1;
                    }
                    let dy_end = p_last.y - strokes[si].points[back].y;
                    let dx_end = p_last.x - strokes[si].points[back].x;
                    if dy_end > 1.8 && dy_end > dx_end.abs() * 0.75 {
                        let lx = p_last.x.round() as i32;
                        let ly = p_last.y.round() as i32;
                        let mut miss_ul = 0.0f32;
                        let mut sum_wx = 0.0f32;
                        let mut sum_wy = 0.0f32;
                        for oy in -7..=1 {
                            for ox in -10..=-1 {
                                let gx = lx + ox;
                                let gy = ly + oy;
                                if gx >= 0 && gx < ws as i32 && gy >= 0 && gy < ws as i32 {
                                    let idx = gy as usize * ws + gx as usize;
                                    let pred_v = phys_bg[idx].max(
                                        if !patches[si].is_empty()
                                            && gx >= patches[si].x0 as i32
                                            && gx < patches[si].x1 as i32
                                            && gy >= patches[si].y0 as i32
                                            && gy < patches[si].y1 as i32
                                        {
                                            let pw = patches[si].x1 - patches[si].x0;
                                            patches[si].data[(gy as usize - patches[si].y0) * pw
                                                + (gx as usize - patches[si].x0)]
                                        } else {
                                            0.0
                                        },
                                    );
                                    let m = (target_ink[idx] - pred_v - 0.12).max(0.0);
                                    if m > 0.0 {
                                        miss_ul += m;
                                        sum_wx += ox as f32 * m;
                                        sum_wy += oy as f32 * m;
                                    }
                                }
                            }
                        }
                        if miss_ul > 0.55 {
                            let cx = (sum_wx / miss_ul).clamp(-9.0, -2.0);
                            let cy = (sum_wy / miss_ul).clamp(-6.5, 0.5);
                            let make_hook = |base: &PlannedStroke, scale: f32| {
                                let mut cand = base.clone();
                                if let Some(last) = cand.points.last().cloned() {
                                    let mut tip = last;
                                    tip.x = (tip.x + cx * scale).clamp(1.0, max_c);
                                    tip.y = (tip.y + cy * scale).clamp(1.0, max_c);
                                    tip.pressure = (tip.pressure * 0.45).clamp(0.12, 0.55);
                                    tip.width_scale = Some(0.52);
                                    if let Some(wl) = tip.width_left.as_mut() {
                                        *wl = (*wl * 0.55).clamp(0.5, 24.0);
                                    }
                                    if let Some(wr) = tip.width_right.as_mut() {
                                        *wr = (*wr * 0.55).clamp(0.5, 24.0);
                                    }
                                    tip.time_ms += 18.0;
                                    cand.points.push(tip);
                                }
                                cand
                            };
                            let h0 = make_hook(&strokes[si], 1.15);
                            let h1 = make_hook(&strokes[si], 1.55);
                            try_pair(
                                h0,
                                h1,
                                &mut strokes[si],
                                &mut patches[si],
                                &mut base_loss,
                                &mut any_changed,
                                iters,
                            );
                        }
                    } else if dy_end < -1.8 && (-dy_end) > dx_end.abs() * 0.75 {
                        // 竖弯钩（乚）向上出锋末端补齐：探测末端正上方漏墨质心并渐细延伸
                        let lx = p_last.x.round() as i32;
                        let ly = p_last.y.round() as i32;
                        let mut miss_up = 0.0f32;
                        let mut sum_wx = 0.0f32;
                        let mut sum_wy = 0.0f32;
                        for oy in -9..=-1 {
                            for ox in -3..=3 {
                                let gx = lx + ox;
                                let gy = ly + oy;
                                if gx >= 0 && gx < ws as i32 && gy >= 0 && gy < ws as i32 {
                                    let idx = gy as usize * ws + gx as usize;
                                    let pred_v = phys_bg[idx].max(
                                        if !patches[si].is_empty()
                                            && gx >= patches[si].x0 as i32
                                            && gx < patches[si].x1 as i32
                                            && gy >= patches[si].y0 as i32
                                            && gy < patches[si].y1 as i32
                                        {
                                            let pw = patches[si].x1 - patches[si].x0;
                                            patches[si].data[(gy as usize - patches[si].y0) * pw
                                                + (gx as usize - patches[si].x0)]
                                        } else {
                                            0.0
                                        },
                                    );
                                    let m = (target_ink[idx] - pred_v - 0.12).max(0.0);
                                    if m > 0.0 {
                                        miss_up += m;
                                        sum_wx += ox as f32 * m;
                                        sum_wy += oy as f32 * m;
                                    }
                                }
                            }
                        }
                        if miss_up > 0.28 {
                            let cx = (sum_wx / miss_up).clamp(-3.0, 3.0);
                            let cy = (sum_wy / miss_up).clamp(-8.5, -1.8);
                            let make_up_hook = |base: &PlannedStroke, scale: f32| {
                                let mut cand = base.clone();
                                if let Some(last) = cand.points.last().cloned() {
                                    let mut tip = last;
                                    tip.x = (tip.x + cx * scale).clamp(1.0, max_c);
                                    tip.y = (tip.y + cy * scale).clamp(1.0, max_c);
                                    tip.pressure = (tip.pressure * 0.45).clamp(0.12, 0.52);
                                    tip.width_scale = Some(0.50);
                                    if let Some(wl) = tip.width_left.as_mut() {
                                        *wl = (*wl * 0.55).clamp(0.5, 24.0);
                                    }
                                    if let Some(wr) = tip.width_right.as_mut() {
                                        *wr = (*wr * 0.55).clamp(0.5, 24.0);
                                    }
                                    tip.time_ms += 16.0;
                                    cand.points.push(tip);
                                }
                                cand
                            };
                            let h0 = make_up_hook(&strokes[si], 1.15);
                            let h1 = make_up_hook(&strokes[si], 1.55);
                            try_pair(
                                h0,
                                h1,
                                &mut strokes[si],
                                &mut patches[si],
                                &mut base_loss,
                                &mut any_changed,
                                iters,
                            );
                        }
                    }
                }
            }
        }
        // 3) 中段及长折笔/大弧线局部法线微弯（贴合弧度/横折钩竖段/多折笔）
        {
            let c0 = bend_stroke_midpoint_normal(&strokes[si], 1.6, work_size as f32);
            let c1 = bend_stroke_midpoint_normal(&strokes[si], -1.6, work_size as f32);
            try_pair(
                c0,
                c1,
                &mut strokes[si],
                &mut patches[si],
                &mut base_loss,
                &mut any_changed,
                iters,
            );
            let arc_len: f32 = strokes[si]
                .points
                .windows(2)
                .map(|w| (w[1].x - w[0].x).hypot(w[1].y - w[0].y))
                .sum();
            if rank_idx < 5 && arc_len >= 46.0 && strokes[si].points.len() >= 6 {
                for &cu in &[0.26f32, 0.74f32] {
                    let b0 =
                        bend_stroke_local_normal(&strokes[si], cu, 0.28, 2.0, work_size as f32);
                    let b1 =
                        bend_stroke_local_normal(&strokes[si], cu, 0.28, -2.0, work_size as f32);
                    try_pair(
                        b0,
                        b1,
                        &mut strokes[si],
                        &mut patches[si],
                        &mut base_loss,
                        &mut any_changed,
                        iters,
                    );
                }
                // 连笔转折峰值处的法向外扩与侧锋笔腹宽度衰减/补偿
                if let Some(u_bend) = find_peak_bend_u(&strokes[si].points) {
                    let bn0 =
                        bend_stroke_local_normal(&strokes[si], u_bend, 0.24, 1.8, work_size as f32);
                    let bn1 = bend_stroke_local_normal(
                        &strokes[si],
                        u_bend,
                        0.24,
                        -1.8,
                        work_size as f32,
                    );
                    try_pair(
                        bn0,
                        bn1,
                        &mut strokes[si],
                        &mut patches[si],
                        &mut base_loss,
                        &mut any_changed,
                        iters,
                    );
                    let bw0 = modulate_stroke_bend_belly(&strokes[si], u_bend, 0.24, 1.24, 1.12);
                    let bw1 = modulate_stroke_bend_belly(&strokes[si], u_bend, 0.24, 0.78, 0.84);
                    try_pair(
                        bw0,
                        bw1,
                        &mut strokes[si],
                        &mut patches[si],
                        &mut base_loss,
                        &mut any_changed,
                        iters,
                    );
                }
            }
        }
        // 4) 亚像素平移：先用 O(AABB) ±1px 零开销位移预判下降方向，再单次并行精评 1.4px 与 0.65px 两档
        let score_shifted_1px = |patch: &PhysStrokePatch, dx: isize, dy: isize| -> f32 {
            let mut l1 = bg_l1;
            let mut inter = bg_inter;
            let mut uni = bg_uni;
            if !patch.is_empty() {
                let pw = patch.x1 - patch.x0;
                for ry in 0..(patch.y1 - patch.y0) {
                    let ny = (patch.y0 + ry) as isize + dy;
                    if ny < 0 || ny >= ws as isize {
                        continue;
                    }
                    let row = (ny as usize) * ws;
                    let srow = ry * pw;
                    for rx in 0..pw {
                        let nx = (patch.x0 + rx) as isize + dx;
                        if nx < 0 || nx >= ws as isize {
                            continue;
                        }
                        let pv = patch.data[srow + rx];
                        let idx = row + nx as usize;
                        let old_p = phys_bg[idx];
                        if pv > old_p {
                            let t = target_ink[idx];
                            l1 += f64::from((pv - t).abs() - (old_p - t).abs());
                            let old_m = ((old_p - 0.08) / 0.35).clamp(0.0, 1.0);
                            let new_m = ((pv - 0.08) / 0.35).clamp(0.0, 1.0);
                            let tm = target_mask[idx];
                            inter += f64::from(new_m.min(tm) - old_m.min(tm));
                            uni += f64::from(new_m.max(tm) - old_m.max(tm));
                        }
                    }
                }
            }
            let l1_fine = (l1 * inv_n) as f32;
            let soft_iou = if uni > 1e-3 {
                (inter / uni) as f32
            } else {
                0.0
            };
            l1_fine * 2.0 + (1.0 - soft_iou) * 0.42
        };
        let make_shift_cand = |base: &PlannedStroke, (sdx, sdy): (f32, f32)| {
            let mut cand = base.clone();
            for pt in &mut cand.points {
                pt.x = (pt.x + sdx).clamp(1.0, max_c);
                pt.y = (pt.y + sdy).clamp(1.0, max_c);
            }
            cand
        };
        for is_y in [false, true] {
            let (s_pos, s_neg) = if !is_y {
                (
                    score_shifted_1px(&patches[si], 1, 0),
                    score_shifted_1px(&patches[si], -1, 0),
                )
            } else {
                (
                    score_shifted_1px(&patches[si], 0, 1),
                    score_shifted_1px(&patches[si], 0, -1),
                )
            };
            // 若 ±1px 两方向均显著差于当前基线，说明该轴向已处于局部极小谷底，直接跳过物理渲染
            if s_pos.min(s_neg) > base_loss + 0.0025 {
                continue;
            }
            let dir = if s_pos <= s_neg { 1.0f32 } else { -1.0f32 };
            let (d0, d1) = if !is_y {
                ((1.4 * dir, 0.0), (0.65 * dir, 0.0))
            } else {
                ((0.0, 1.4 * dir), (0.0, 0.65 * dir))
            };
            let c0 = make_shift_cand(&strokes[si], d0);
            let c1 = make_shift_cand(&strokes[si], d1);
            try_pair(
                c0,
                c1,
                &mut strokes[si],
                &mut patches[si],
                &mut base_loss,
                &mut any_changed,
                iters,
            );
        }
        // 5) 基于局部结构张量解析连续切角（0..180°）的毛笔刀口切锋 + 扁平度精调 + 笔杆侧倾 + 单端切锋零回退择优
        // 小篆为中锋圆笔（无方切刀口），直接跳过切锋搜索；其余书体仅对主要误差笔画（前 4 笔或误差 >= 30%）执行切锋/侧倾精调
        if script == "zhuanshu" || (rank_idx >= 4 && stroke_err < max_err * 0.30) {
            continue;
        }
        let mut whole_chisel_adopted = false;
        let mut adopted_ang = 45.0f32;
        let mut body_angles: Vec<f32> = Vec::with_capacity(2);
        if let Some((est_ang, _coh)) =
            estimate_local_chisel_angle_deg(target_ink, ws, &strokes[si].points, 4)
        {
            body_angles.push(est_ang);
            body_angles.push((est_ang + 90.0).rem_euclid(180.0));
        } else {
            body_angles.push(45.0);
            body_angles.push(135.0);
        }
        // 椭圆扁锋法向投影宽度补偿：避免启用 nib_ar 后笔画法向投影变细导致误拒
        let stroke_tangent_rad = if strokes[si].points.len() >= 2 {
            let p0 = &strokes[si].points[0];
            let p1 = strokes[si].points.last().unwrap();
            (p1.y - p0.y).atan2(p1.x - p0.x)
        } else {
            0.0f32
        };
        let chisel_width_comp = |ang_deg: f32, ar: f32, tan_rad: f32| -> f32 {
            let normal_rad = tan_rad + std::f32::consts::FRAC_PI_2;
            let delta = ang_deg.to_radians() - normal_rad;
            let c = delta.cos();
            let s = delta.sin();
            let proj = (c * c + ar * ar * s * s).sqrt().max(0.28);
            (1.0 / proj).clamp(1.0, 1.38)
        };
        let mut adopted_comp = 1.0f32;
        let chisel_cands: Vec<(f32, f32, PlannedStroke)> = body_angles
            .iter()
            .map(|&ang| {
                let comp = chisel_width_comp(ang, 0.48, stroke_tangent_rad);
                let mut cand = strokes[si].clone();
                cand.brush_size_px = (cand.brush_size_px * comp).clamp(1.4, 64.0);
                for pt in &mut cand.points {
                    if let Some(wl) = pt.width_left.as_mut() {
                        *wl = (*wl * comp).clamp(0.5, 24.0);
                    }
                    if let Some(wr) = pt.width_right.as_mut() {
                        *wr = (*wr * comp).clamp(0.5, 24.0);
                    }
                    pt.nib_ar = Some(0.48);
                    pt.nib_angle_deg = Some(ang);
                }
                (ang, comp, cand)
            })
            .collect();
        #[cfg(feature = "parallel")]
        let chisel_evals: Vec<(f32, f32, PlannedStroke, f32, PhysStrokePatch)> = {
            use rayon::prelude::*;
            chisel_cands
                .into_par_iter()
                .map(|(ang, comp, cand)| {
                    let (cl, cp) = eval_cand(&cand);
                    (ang, comp, cand, cl, cp)
                })
                .collect()
        };
        #[cfg(not(feature = "parallel"))]
        let chisel_evals: Vec<(f32, f32, PlannedStroke, f32, PhysStrokePatch)> = chisel_cands
            .into_iter()
            .map(|(ang, comp, cand)| {
                let (cl, cp) = eval_cand(&cand);
                (ang, comp, cand, cl, cp)
            })
            .collect();
        *iters += chisel_evals.len();
        // 墨心镂空防护：若切锋候选在实心真迹墨区（target > 0.50）制造了明显的笔毫开叉露白，则拒绝
        let core_hollow_regression = |old_p: &PhysStrokePatch, new_p: &PhysStrokePatch| -> bool {
            if old_p.is_empty() || new_p.is_empty() {
                return false;
            }
            let ox0 = old_p.x0.max(new_p.x0);
            let oy0 = old_p.y0.max(new_p.y0);
            let ox1 = old_p.x1.min(new_p.x1);
            let oy1 = old_p.y1.min(new_p.y1);
            if ox0 >= ox1 || oy0 >= oy1 {
                return false;
            }
            let ow = old_p.x1 - old_p.x0;
            let nw = new_p.x1 - new_p.x0;
            let mut solid_cnt = 0usize;
            let mut hollow_drop = 0.0f32;
            for y in oy0..oy1 {
                let trow = y * ws;
                let orow = (y - old_p.y0) * ow;
                let nrow = (y - new_p.y0) * nw;
                for x in ox0..ox1 {
                    if target_ink[trow + x] > 0.50 {
                        let ov = old_p.data[orow + (x - old_p.x0)];
                        let nv = new_p.data[nrow + (x - new_p.x0)];
                        if ov > 0.45 {
                            solid_cnt += 1;
                            if ov - nv > 0.16 {
                                hollow_drop += ov - nv;
                            }
                        }
                    }
                }
            }
            solid_cnt >= 10 && (hollow_drop / solid_cnt as f32) > 0.032
        };
        if let Some((best_ang, best_comp, best_cand, best_cl, best_cp)) =
            chisel_evals.into_iter().min_by(|a, b| a.3.total_cmp(&b.3))
        {
            if best_cl + 1.5e-4 < base_loss && !core_hollow_regression(&patches[si], &best_cp) {
                strokes[si] = best_cand;
                patches[si] = best_cp;
                base_loss = best_cl;
                any_changed = true;
                whole_chisel_adopted = true;
                adopted_ang = best_ang;
                adopted_comp = best_comp;
            }
        }
        // 仅对已采纳整笔切锋的笔画做 1D 扁平度精调（0.38 锐刀口 vs 0.64 柔扁锋，同步重算投影宽度补偿）
        if whole_chisel_adopted {
            let make_ar_cand = |ar_try: f32| {
                let new_comp = chisel_width_comp(adopted_ang, ar_try, stroke_tangent_rad);
                let rel = (new_comp / adopted_comp.max(1e-3)).clamp(0.75, 1.32);
                let mut cand = strokes[si].clone();
                cand.brush_size_px = (cand.brush_size_px * rel).clamp(1.4, 64.0);
                for pt in &mut cand.points {
                    if let Some(wl) = pt.width_left.as_mut() {
                        *wl = (*wl * rel).clamp(0.5, 24.0);
                    }
                    if let Some(wr) = pt.width_right.as_mut() {
                        *wr = (*wr * rel).clamp(0.5, 24.0);
                    }
                    pt.nib_ar = Some(ar_try);
                    pt.nib_angle_deg = Some(adopted_ang);
                }
                cand
            };
            let c0 = make_ar_cand(0.38);
            let c1 = make_ar_cand(0.64);
            #[cfg(feature = "parallel")]
            let ((l0, p0), (l1, p1)) = rayon::join(|| eval_cand(&c0), || eval_cand(&c1));
            #[cfg(not(feature = "parallel"))]
            let ((l0, p0), (l1, p1)) = (eval_cand(&c0), eval_cand(&c1));
            *iters += 2;
            let best_ar = [(l0, c0, p0), (l1, c1, p1)]
                .into_iter()
                .filter(|(_, _, cp)| !core_hollow_regression(&patches[si], cp))
                .min_by(|x, y| x.0.total_cmp(&y.0));
            if let Some((bl, bc, bp)) = best_ar {
                if bl + 1.5e-4 < base_loss {
                    strokes[si] = bc;
                    patches[si] = bp;
                    base_loss = bl;
                    any_changed = true;
                }
            }
        }
        // 5b) 笔杆侧倾向量 (tilt_x, tilt_y) 沿笔画法向零回退择优（驱动真实侧锋笔毫弯折与枯润不对称）
        if strokes[si].points.len() >= 2 {
            let p0 = &strokes[si].points[0];
            let p1 = strokes[si].points.last().unwrap();
            let dx = p1.x - p0.x;
            let dy = p1.y - p0.y;
            let len = (dx * dx + dy * dy).sqrt();
            if len > 2.0 {
                let nx = -dy / len;
                let ny = dx / len;
                let make_tilt_cand = |sign: f32| {
                    let mut cand = strokes[si].clone();
                    for pt in &mut cand.points {
                        pt.tilt_x = (pt.tilt_x + nx * sign * 0.30).clamp(-0.65, 0.65);
                        pt.tilt_y = (pt.tilt_y + ny * sign * 0.30).clamp(-0.65, 0.65);
                    }
                    cand
                };
                let c0 = make_tilt_cand(1.0);
                let c1 = make_tilt_cand(-1.0);
                try_pair(
                    c0,
                    c1,
                    &mut strokes[si],
                    &mut patches[si],
                    &mut base_loss,
                    &mut any_changed,
                    iters,
                );
            }
        }
        // 5c) 若整笔未采用固定切锋，用端面梯度主方向直接反推起笔/收笔单端切锋（1 次/端，提速且连续角度）
        if !whole_chisel_adopted && strokes[si].points.len() >= 3 {
            let n_pts = strokes[si].points.len();
            for idxs in [[0usize, 1usize], [n_pts - 2, n_pts - 1]] {
                let end_ang = estimate_local_chisel_angle_deg(
                    target_ink,
                    ws,
                    &strokes[si].points[idxs[0]..=idxs[1]],
                    4,
                )
                .map(|(a, _)| a)
                .unwrap_or(45.0);
                let ep0 = &strokes[si].points[idxs[0]];
                let ep1 = &strokes[si].points[idxs[1]];
                let end_tan = (ep1.y - ep0.y).atan2(ep1.x - ep0.x);
                let end_comp = chisel_width_comp(end_ang, 0.44, end_tan).min(1.28);
                let mut cand = strokes[si].clone();
                for idx in idxs {
                    if let Some(wl) = cand.points[idx].width_left.as_mut() {
                        *wl = (*wl * end_comp).clamp(0.5, 24.0);
                    }
                    if let Some(wr) = cand.points[idx].width_right.as_mut() {
                        *wr = (*wr * end_comp).clamp(0.5, 24.0);
                    }
                    cand.points[idx].nib_ar = Some(0.44);
                    cand.points[idx].nib_angle_deg = Some(end_ang);
                }
                let (cl, cp) = eval_cand(&cand);
                *iters += 1;
                if cl + 1.5e-4 < base_loss {
                    strokes[si] = cand;
                    patches[si] = cp;
                    base_loss = cl;
                    any_changed = true;
                }
            }
        }
    }

    if any_changed {
        let full_ink = render_strokes_to_ink_map(strokes, unit_mat, work_size, seed);
        let full_m = evaluate_fit_loss(&full_ink, target_ink, stats, ws, 0.0);
        if full_m.total_loss + 1e-5 < cur_metrics.total_loss {
            *cur_ink = full_ink;
            *cur_metrics = full_m;
        } else {
            strokes.clone_from_slice(&prev_strokes);
        }
    }
}

/// 将单字骨架按目标墨迹包围盒做解析仿射对齐。
pub(super) fn align_strokes_to_target_ink_bbox(
    strokes: &mut [PlannedStroke],
    target_ink: &[f32],
    size: usize,
) {
    if strokes.is_empty() || target_ink.len() < size * size || size < 8 {
        return;
    }
    // 8-邻域连通域过滤：屏蔽碑刻边角石花/孤立小噪点，避免拉偏骨架先验包围盒对齐
    let mut visited = vec![false; size * size];
    let mut comps: Vec<(usize, usize, usize, usize, usize, f32, f32)> = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut total_ink_px = 0usize;
    let mut sum_x = 0.0f64;
    let mut sum_y = 0.0f64;
    for y in 0..size {
        for x in 0..size {
            let idx = y * size + x;
            if target_ink[idx] <= 0.14 || visited[idx] {
                continue;
            }
            visited[idx] = true;
            stack.clear();
            stack.push((x, y));
            let (mut cx0, mut cy0, mut cx1, mut cy1) = (x, y, x, y);
            let mut area = 0usize;
            let mut csx = 0.0f32;
            let mut csy = 0.0f32;
            while let Some((qx, qy)) = stack.pop() {
                area += 1;
                csx += qx as f32;
                csy += qy as f32;
                cx0 = cx0.min(qx);
                cy0 = cy0.min(qy);
                cx1 = cx1.max(qx);
                cy1 = cy1.max(qy);
                let y_lo = qy.saturating_sub(1);
                let y_hi = (qy + 1).min(size - 1);
                let x_lo = qx.saturating_sub(1);
                let x_hi = (qx + 1).min(size - 1);
                for ny in y_lo..=y_hi {
                    let row = ny * size;
                    for nx in x_lo..=x_hi {
                        let nidx = row + nx;
                        if !visited[nidx] && target_ink[nidx] > 0.14 {
                            visited[nidx] = true;
                            stack.push((nx, ny));
                        }
                    }
                }
            }
            total_ink_px += area;
            sum_x += f64::from(csx);
            sum_y += f64::from(csy);
            comps.push((
                area,
                cx0,
                cy0,
                cx1,
                cy1,
                csx / area as f32,
                csy / area as f32,
            ));
        }
    }
    let mut tx0 = size as f32;
    let mut ty0 = size as f32;
    let mut tx1 = 0.0f32;
    let mut ty1 = 0.0f32;
    if total_ink_px > 0 {
        let gcx = (sum_x / total_ink_px as f64) as f32;
        let gcy = (sum_y / total_ink_px as f64) as f32;
        let small_thresh = (total_ink_px / 50).clamp(14, 36);
        let border = (size / 20).max(4);
        let far_dist = size as f32 * 0.34;
        for &(area, cx0, cy0, cx1, cy1, mx, my) in &comps {
            let near_border =
                cx0 <= border || cy0 <= border || cx1 + border >= size || cy1 + border >= size;
            let is_far_speck =
                area <= small_thresh && (near_border || (mx - gcx).hypot(my - gcy) > far_dist);
            if !is_far_speck {
                tx0 = tx0.min(cx0 as f32);
                ty0 = ty0.min(cy0 as f32);
                tx1 = tx1.max(cx1 as f32);
                ty1 = ty1.max(cy1 as f32);
            }
        }
        // 若全部被过滤（极端小字），回退全量连通域
        if tx1 <= tx0 + 4.0 || ty1 <= ty0 + 4.0 {
            for &(_, cx0, cy0, cx1, cy1, _, _) in &comps {
                tx0 = tx0.min(cx0 as f32);
                ty0 = ty0.min(cy0 as f32);
                tx1 = tx1.max(cx1 as f32);
                ty1 = ty1.max(cy1 as f32);
            }
        }
    }
    if tx1 <= tx0 + 4.0 || ty1 <= ty0 + 4.0 {
        return;
    }
    let mut sx0 = f32::MAX;
    let mut sy0 = f32::MAX;
    let mut sx1 = f32::MIN;
    let mut sy1 = f32::MIN;
    let mut avg_r = 0.0f32;
    let mut cnt = 0usize;
    for st in strokes.iter() {
        avg_r += st.brush_size_px * 0.42;
        cnt += 1;
        for pt in &st.points {
            sx0 = sx0.min(pt.x);
            sy0 = sy0.min(pt.y);
            sx1 = sx1.max(pt.x);
            sy1 = sy1.max(pt.y);
        }
    }
    if sx1 <= sx0 + 2.0 || sy1 <= sy0 + 2.0 || cnt == 0 {
        return;
    }
    let pad = (avg_r / cnt as f32).clamp(2.0, size as f32 * 0.09);
    let tw = ((tx1 - tx0) - pad * 1.4).max(8.0);
    let th = ((ty1 - ty0) - pad * 1.4).max(8.0);
    let sw = (sx1 - sx0).max(6.0);
    let sh = (sy1 - sy0).max(6.0);
    let scale_x = (tw / sw).clamp(0.72, 1.48);
    let scale_y = (th / sh).clamp(0.72, 1.48);
    let t_cx = 0.5 * (tx0 + tx1);
    let t_cy = 0.5 * (ty0 + ty1);
    let s_cx = 0.5 * (sx0 + sx1);
    let s_cy = 0.5 * (sy0 + sy1);
    let max_coord = (size as f32) - 2.0;
    for st in strokes.iter_mut() {
        for pt in &mut st.points {
            pt.x = (t_cx + (pt.x - s_cx) * scale_x).clamp(1.0, max_coord);
            pt.y = (t_cy + (pt.y - s_cy) * scale_y).clamp(1.0, max_coord);
        }
    }
}

/// 多尺度相干非刚性预对齐：沿 3 阶高斯速度场将偏离的偏旁/部件平滑拉入真迹墨迹盆地（保持笔画连通）。
pub(super) fn coherent_nonrigid_prealign(
    strokes: &mut [PlannedStroke],
    field: &TargetField,
    target_ink: &[f32],
    size: usize,
) {
    if strokes.is_empty() || size < 16 || target_ink.len() < size * size {
        return;
    }
    let s_f = size as f32;
    let max_coord = s_f - 2.0;
    // 每笔最多取 5 个控制点作为位移源
    let mut knots: Vec<[f32; 2]> = Vec::new();
    for st in strokes.iter() {
        let n = st.points.len();
        if n == 0 {
            continue;
        }
        let samples = n.min(5);
        for k in 0..samples {
            let idx = if samples == 1 {
                0
            } else {
                (k * (n - 1)) / (samples - 1)
            };
            knots.push([st.points[idx].x, st.points[idx].y]);
        }
    }
    if knots.len() < 4 {
        return;
    }
    let scales = [
        (s_f * 0.24, s_f * 0.14, 0.55f32),
        (s_f * 0.13, s_f * 0.08, 0.45f32),
        (s_f * 0.07, s_f * 0.05, 0.30f32),
    ];
    for &(sigma, search_r, damping) in &scales {
        let inv_2s2 = 0.5 / (sigma * sigma).max(1.0);
        let max_disp = sigma * 0.55;
        let mut disp: Vec<[f32; 2]> = Vec::with_capacity(knots.len());
        let sr_i = search_r.round().clamp(2.0, 22.0) as i32;
        for &[kx, ky] in &knots {
            let kxi = kx.round().clamp(0.0, (size - 1) as f32) as usize;
            let kyi = ky.round().clamp(0.0, (size - 1) as f32) as usize;
            let cur_dist = field.out_dist[kyi * size + kxi] * 24.0;
            let cur_ink = sample_ink_bilinear(target_ink, size, kx, ky);
            if cur_dist <= 0.4 && cur_ink >= 0.45 {
                disp.push([0.0, 0.0]);
                continue;
            }
            let cx = kx.round() as i32;
            let cy = ky.round() as i32;
            let mut best_score = cur_ink - cur_dist * 0.18;
            let mut bx = kx;
            let mut by = ky;
            let step = (sr_i / 5).max(1);
            let mut dy = -sr_i;
            while dy <= sr_i {
                let ny = cy + dy;
                if ny >= 1 && ny < size as i32 - 1 {
                    let mut dx = -sr_i;
                    while dx <= sr_i {
                        let nx = cx + dx;
                        if nx >= 1 && nx < size as i32 - 1 {
                            let d2 = (dx * dx + dy * dy) as f32;
                            if d2 <= search_r * search_r {
                                let ink_v = target_ink[ny as usize * size + nx as usize];
                                if ink_v > 0.25 {
                                    let score = ink_v - d2.sqrt() * 0.032;
                                    if score > best_score {
                                        best_score = score;
                                        bx = nx as f32;
                                        by = ny as f32;
                                    }
                                }
                            }
                        }
                        dx += step;
                    }
                }
                dy += step;
            }
            let ux = (bx - kx).clamp(-max_disp, max_disp);
            let uy = (by - ky).clamp(-max_disp, max_disp);
            disp.push([ux, uy]);
        }
        // 高斯相干核插值并平滑应用到所有节点与笔画点
        let eval_v = |px: f32, py: f32| -> (f32, f32) {
            let mut sx = 0.0f32;
            let mut sy = 0.0f32;
            let mut sw = 1e-4f32;
            for (i, &[kx, ky]) in knots.iter().enumerate() {
                let dx = px - kx;
                let dy = py - ky;
                let w = (-(dx * dx + dy * dy) * inv_2s2).exp();
                sx += disp[i][0] * w;
                sy += disp[i][1] * w;
                sw += w;
            }
            ((sx / sw) * damping, (sy / sw) * damping)
        };
        for st in strokes.iter_mut() {
            for p in &mut st.points {
                let (vx, vy) = eval_v(p.x, p.y);
                p.x = (p.x + vx).clamp(1.0, max_coord);
                p.y = (p.y + vy).clamp(1.0, max_coord);
            }
        }
        let knot_deltas: Vec<(f32, f32)> = knots.iter().map(|k| eval_v(k[0], k[1])).collect();
        for (k, (vx, vy)) in knots.iter_mut().zip(knot_deltas) {
            k[0] = (k[0] + vx).clamp(1.0, max_coord);
            k[1] = (k[1] + vy).clamp(1.0, max_coord);
        }
    }
}

/// 仿射微调单字整体偏移、缩放与微旋转。
pub(super) fn apply_char_affine_rot(
    base: &[PlannedStroke],
    tx: f32,
    ty: f32,
    sx: f32,
    sy: f32,
    rot_deg: f32,
    work_size: f32,
) -> Vec<PlannedStroke> {
    let mid = work_size * 0.5;
    let (sin_r, cos_r) = rot_deg.to_radians().sin_cos();
    base.iter()
        .map(|st| {
            let mut s = st.clone();
            s.brush_size_px = (s.brush_size_px * ((sx + sy) * 0.5)).clamp(1.4, 64.0);
            for pt in &mut s.points {
                let rx = (pt.x - mid) * sx;
                let ry = (pt.y - mid) * sy;
                let nx = rx * cos_r - ry * sin_r;
                let ny = rx * sin_r + ry * cos_r;
                pt.x = (mid + nx + tx).clamp(1.0, work_size - 2.0);
                pt.y = (mid + ny + ty).clamp(1.0, work_size - 2.0);
            }
            s
        })
        .collect()
}

/// 在增量代理画布上对单根笔画 `si` 执行全方位精修（刚性平移 + 旋转 + 笔宽 + 端头 + 7 节点样条）。
pub(super) fn optimize_single_stroke_incremental(
    cur_strokes: &mut [PlannedStroke],
    surr: &mut IncrementalSurrogate<'_>,
    si: usize,
    passes: usize,
    work_size: f32,
    do_rigid: bool,
    allow_large_jump: bool,
) -> usize {
    let mut iters = 0usize;
    let ws = surr.field.size;
    surr.prepare_bg_excluding(si);

    let mut patch_scratch = StrokePatch::default();
    let mut cand_scratch = cur_strokes[si].clone();
    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn eval_and_commit_cand(
        cand: &mut PlannedStroke,
        reg: f32,
        min_improve: f32,
        cur_st: &mut PlannedStroke,
        surr: &mut IncrementalSurrogate<'_>,
        si: usize,
        ws: usize,
        patch_scratch: &mut StrokePatch,
        iters: &mut usize,
    ) -> bool {
        rasterize_stroke_surrogate_into(cand, surr.size_scale, surr.ink_density, ws, patch_scratch);
        let cur_l = surr.current_loss();
        let (nl, l1, inter, uni, dpen) = surr.eval_patch_delta(si, patch_scratch, reg);
        *iters += 1;
        if nl + min_improve < cur_l {
            std::mem::swap(cur_st, cand);
            std::mem::swap(&mut surr.patches[si], patch_scratch);
            surr.l1_sum = l1;
            surr.inter_sum = inter;
            surr.uni_sum = uni;
            surr.dist_pen_sum = dpen;
            true
        } else {
            false
        }
    }

    if do_rigid {
        // 1) 刚性平移（大步滑入墨脊，先验拓扑限制最大单步以防跨缝跳到相邻平行横画）
        let shifts: &[f32] = if allow_large_jump {
            &[8.5f32, 3.8, 1.5]
        } else {
            &[3.8f32, 1.5]
        };
        for &shift in shifts {
            for axis in 0..2 {
                let mut improved_pos = false;
                for &sign in &[1.0f32, -1.0] {
                    if sign < 0.0 && improved_pos {
                        continue;
                    }
                    let (sdx, sdy) = if axis == 0 {
                        (shift * sign, 0.0)
                    } else {
                        (0.0, shift * sign)
                    };
                    cand_scratch.clone_from(&cur_strokes[si]);
                    for pt in &mut cand_scratch.points {
                        pt.x = (pt.x + sdx).clamp(1.0, work_size - 2.0);
                        pt.y = (pt.y + sdy).clamp(1.0, work_size - 2.0);
                    }
                    if eval_and_commit_cand(
                        &mut cand_scratch,
                        0.0002,
                        1.5e-4,
                        &mut cur_strokes[si],
                        surr,
                        si,
                        ws,
                        &mut patch_scratch,
                        &mut iters,
                    ) && sign > 0.0
                    {
                        improved_pos = true;
                    }
                }
            }
        }
        // 2) 单笔微旋转
        for &ang in &[9.0f32, 3.5] {
            let mut improved_pos = false;
            for &sign in &[1.0f32, -1.0] {
                if sign < 0.0 && improved_pos {
                    continue;
                }
                let mut cand =
                    rotate_stroke_around_centroid(&cur_strokes[si], ang * sign, work_size);
                if eval_and_commit_cand(
                    &mut cand,
                    0.0002,
                    1.5e-4,
                    &mut cur_strokes[si],
                    surr,
                    si,
                    ws,
                    &mut patch_scratch,
                    &mut iters,
                ) && sign > 0.0
                {
                    improved_pos = true;
                }
            }
        }
        // 3) 单笔基础笔宽倍率
        for &(up, dn) in &[(1.28f32, 0.78f32), (1.12, 0.89)] {
            cand_scratch.clone_from(&cur_strokes[si]);
            cand_scratch.brush_size_px = (cand_scratch.brush_size_px * up).clamp(1.4, 52.0);
            if !eval_and_commit_cand(
                &mut cand_scratch,
                0.0002,
                1.5e-4,
                &mut cur_strokes[si],
                surr,
                si,
                ws,
                &mut patch_scratch,
                &mut iters,
            ) {
                cand_scratch.clone_from(&cur_strokes[si]);
                cand_scratch.brush_size_px = (cand_scratch.brush_size_px * dn).clamp(1.4, 52.0);
                eval_and_commit_cand(
                    &mut cand_scratch,
                    0.0002,
                    1.5e-4,
                    &mut cur_strokes[si],
                    surr,
                    si,
                    ws,
                    &mut patch_scratch,
                    &mut iters,
                );
            }
        }
    }

    // 4) 端头切线延伸/收缩 + 7 节点光滑样条（位置 + 逐点压感粗细）
    for pass in 0..passes {
        let decay = 0.54f32.powi(pass as i32);
        let step_xy = (5.0 * decay).max(0.75);
        let step_p = (0.24 * decay).max(0.06);
        let step_ext = (4.2 * decay).max(0.8);

        // 起笔与收笔端头延伸/收缩
        for &at_end in &[false, true] {
            let mut improved_pos = false;
            for &sign in &[1.0f32, -1.0] {
                if sign < 0.0 && improved_pos {
                    continue;
                }
                let mut cand =
                    extend_stroke_end(&cur_strokes[si], at_end, step_ext * sign, work_size);
                if eval_and_commit_cand(
                    &mut cand,
                    0.0002,
                    1.2e-4,
                    &mut cur_strokes[si],
                    surr,
                    si,
                    ws,
                    &mut patch_scratch,
                    &mut iters,
                ) && sign > 0.0
                {
                    improved_pos = true;
                }
            }
        }

        let knots: &[usize] = if pass == 0 {
            &[0, 3, 6]
        } else {
            &[0, 1, 2, 3, 4, 5, 6]
        };
        for &k in knots {
            // X 轴（带反向跳过，零堆分配原地复用）
            let mut imp_x = false;
            for &sign in &[1.0f32, -1.0] {
                if sign < 0.0 && imp_x {
                    continue;
                }
                apply_stroke_knot7_single_into(
                    &cur_strokes[si],
                    k,
                    step_xy * sign,
                    0.0,
                    1.0,
                    work_size,
                    &mut cand_scratch,
                );
                let reg = step_xy * 0.00025;
                if eval_and_commit_cand(
                    &mut cand_scratch,
                    reg,
                    1.0e-4,
                    &mut cur_strokes[si],
                    surr,
                    si,
                    ws,
                    &mut patch_scratch,
                    &mut iters,
                ) && sign > 0.0
                {
                    imp_x = true;
                }
            }
            // Y 轴（带反向跳过，零堆分配原地复用）
            let mut imp_y = false;
            for &sign in &[1.0f32, -1.0] {
                if sign < 0.0 && imp_y {
                    continue;
                }
                apply_stroke_knot7_single_into(
                    &cur_strokes[si],
                    k,
                    0.0,
                    step_xy * sign,
                    1.0,
                    work_size,
                    &mut cand_scratch,
                );
                let reg = step_xy * 0.00025;
                if eval_and_commit_cand(
                    &mut cand_scratch,
                    reg,
                    1.0e-4,
                    &mut cur_strokes[si],
                    surr,
                    si,
                    ws,
                    &mut patch_scratch,
                    &mut iters,
                ) && sign > 0.0
                {
                    imp_y = true;
                }
            }
            // 局部压感/粗细（带反向跳过，零堆分配原地复用）
            let mut imp_p = false;
            for &pm_v in &[1.0 + step_p, (1.0 - step_p).max(0.50)] {
                if pm_v < 1.0 && imp_p {
                    continue;
                }
                apply_stroke_knot7_single_into(
                    &cur_strokes[si],
                    k,
                    0.0,
                    0.0,
                    pm_v,
                    work_size,
                    &mut cand_scratch,
                );
                let reg = (pm_v - 1.0).abs() * 0.0005;
                if eval_and_commit_cand(
                    &mut cand_scratch,
                    reg,
                    1.0e-4,
                    &mut cur_strokes[si],
                    surr,
                    si,
                    ws,
                    &mut patch_scratch,
                    &mut iters,
                ) && pm_v > 1.0
                {
                    imp_p = true;
                }
            }
        }
    }
    // 5) 长折笔/大弧线自适应 11 节点局部精修（仅对弯曲/转折长笔启用 + 活跃节点二次聚焦，避免直笔无效评估）
    if !do_rigid && cur_strokes[si].points.len() >= 9 {
        let pts = &cur_strokes[si].points;
        let arc_len: f32 = pts
            .windows(2)
            .map(|w| (w[1].x - w[0].x).hypot(w[1].y - w[0].y))
            .sum();
        if arc_len >= 62.0 {
            let chord = (pts[pts.len() - 1].x - pts[0].x).hypot(pts[pts.len() - 1].y - pts[0].y);
            let mut has_bend = chord < 1.0 || (arc_len / chord) >= 1.07;
            if !has_bend {
                for w in pts.windows(3) {
                    let v0x = w[1].x - w[0].x;
                    let v0y = w[1].y - w[0].y;
                    let v1x = w[2].x - w[1].x;
                    let v1y = w[2].y - w[1].y;
                    let l0 = v0x.hypot(v0y);
                    let l1 = v1x.hypot(v1y);
                    if l0 > 1e-3 && l1 > 1e-3 && (v0x * v1x + v0y * v1y) / (l0 * l1) < 0.86 {
                        has_bend = true;
                        break;
                    }
                }
            }
            if has_bend {
                let mut active = [false; 11];
                for (pass_idx, &step_xy) in [2.5f32, 1.15f32].iter().enumerate() {
                    let reg = step_xy * 0.0002;
                    for k in 1..11usize {
                        if pass_idx > 0 && !active[k] {
                            continue;
                        }
                        let mut moved = false;
                        let mut imp_x = false;
                        for &sign in &[1.0f32, -1.0] {
                            if sign < 0.0 && imp_x {
                                continue;
                            }
                            apply_stroke_knot11_single_into(
                                &cur_strokes[si],
                                k,
                                step_xy * sign,
                                0.0,
                                work_size,
                                &mut cand_scratch,
                            );
                            if eval_and_commit_cand(
                                &mut cand_scratch,
                                reg,
                                9.0e-5,
                                &mut cur_strokes[si],
                                surr,
                                si,
                                ws,
                                &mut patch_scratch,
                                &mut iters,
                            ) {
                                moved = true;
                                if sign > 0.0 {
                                    imp_x = true;
                                }
                            }
                        }
                        let mut imp_y = false;
                        for &sign in &[1.0f32, -1.0] {
                            if sign < 0.0 && imp_y {
                                continue;
                            }
                            apply_stroke_knot11_single_into(
                                &cur_strokes[si],
                                k,
                                0.0,
                                step_xy * sign,
                                work_size,
                                &mut cand_scratch,
                            );
                            if eval_and_commit_cand(
                                &mut cand_scratch,
                                reg,
                                9.0e-5,
                                &mut cur_strokes[si],
                                surr,
                                si,
                                ws,
                                &mut patch_scratch,
                                &mut iters,
                            ) {
                                moved = true;
                                if sign > 0.0 {
                                    imp_y = true;
                                }
                            }
                        }
                        if pass_idx == 0 && moved {
                            active[k] = true;
                            if k > 1 {
                                active[k - 1] = true;
                            }
                            if k + 1 < 11 {
                                active[k + 1] = true;
                            }
                        }
                    }
                }
            }
        }
    }
    iters
}

/// 直接法线截宽校准（EDT 几何上限 + 核心墨迹阈值，防止单笔膨胀与字肚留白糊死）：
/// 1. 在 `target_ink >= 0.38` 上计算前景欧氏距离变换（EDT），以局部 EDT 与全字中位 EDT 双重封顶单笔半宽；
/// 2. 沿法线扫描核心墨迹边界（`target_ink >= 0.40`，避免将物理渲染自带渗晕二次计入笔宽）；
/// 3. 限制单轮膨胀幅度（≤ 1.35×）与最大单笔宽度（≤ min(ws*0.17, 3.9*median_edt)）。
pub(super) fn calibrate_stroke_normal_widths(
    strokes: &mut [PlannedStroke],
    target_ink: &[f32],
    ws: usize,
) {
    if ws < 16 || target_ink.len() < ws * ws {
        return;
    }
    let edt = compute_foreground_edt(target_ink, ws, 0.38);
    let mut fg_edts: Vec<f32> = edt.iter().copied().filter(|&d| d > 0.5).collect();
    let median_edt = if fg_edts.is_empty() {
        (ws as f32 * 0.04).max(2.0)
    } else {
        let mid = fg_edts.len() / 2;
        let (_, med, _) = fg_edts.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
        med.max(1.2)
    };
    // 严格单笔半宽上限：相对于字框短边 ≤ 0.085（全宽 ≤ 0.17），且 ≤ 1.95 * median_edt
    let max_global_half = (ws as f32 * 0.085)
        .min((median_edt * 1.95).max(3.0))
        .clamp(2.5, 20.0);

    for st in strokes.iter_mut() {
        let m = st.points.len();
        if m < 2 {
            continue;
        }
        let max_scan = (max_global_half * 1.15).ceil().clamp(3.0, 24.0) as usize;
        let mut raw_l = vec![0.0f32; m];
        let mut raw_r = vec![0.0f32; m];
        for pi in 0..m {
            let pt = &st.points[pi];
            let p_prev = &st.points[pi.saturating_sub(1)];
            let p_next = &st.points[(pi + 1).min(m - 1)];
            let tx = p_next.x - p_prev.x;
            let ty = p_next.y - p_prev.y;
            let tl = tx.hypot(ty).max(1e-4);
            let nx = -ty / tl;
            let ny = tx / tl;

            let cur_half = (st.brush_size_px * 0.5 * pt.pressure.clamp(0.15, 1.0)).max(0.6);
            let cur_l = pt.width_left.unwrap_or(cur_half).max(0.5);
            let cur_r = pt.width_right.unwrap_or(cur_half).max(0.5);

            let cx = (pt.x.round() as isize).clamp(0, ws as isize - 1) as usize;
            let cy = (pt.y.round() as isize).clamp(0, ws as isize - 1) as usize;
            if target_ink[cy * ws + cx] < 0.28 {
                raw_l[pi] = cur_l.min(max_global_half);
                raw_r[pi] = cur_r.min(max_global_half);
                continue;
            }
            // 局部 EDT 上限：取 3x3 邻域最大 EDT * 1.18，杜绝法线穿过相邻笔画或交叉口爆冲
            let mut local_edt = edt[cy * ws + cx];
            for dy in -1isize..=1 {
                for dx in -1isize..=1 {
                    let ux = (cx as isize + dx).clamp(0, ws as isize - 1) as usize;
                    let uy = (cy as isize + dy).clamp(0, ws as isize - 1) as usize;
                    local_edt = local_edt.max(edt[uy * ws + ux]);
                }
            }
            let local_cap = (local_edt * 1.18).max(1.2).min(max_global_half);

            let scan_side = |sign: f32| -> f32 {
                let mut dist = 0.5f32;
                for step in 1..=max_scan {
                    let sx = (pt.x + nx * sign * step as f32).round() as isize;
                    let sy = (pt.y + ny * sign * step as f32).round() as isize;
                    if sx < 0 || sy < 0 || sx >= ws as isize || sy >= ws as isize {
                        break;
                    }
                    // 使用核心墨迹阈值 0.40，避免把渲染器自带的淡墨毛细边二次叠成笔宽
                    if target_ink[sy as usize * ws + sx as usize] < 0.40 {
                        break;
                    }
                    dist = step as f32 + 0.35;
                }
                dist
            };
            let ml = scan_side(-1.0).min(local_cap);
            let mr = scan_side(1.0).min(local_cap);
            // 抑制交叉口单侧爆冲，同时以局部 EDT 几何上限 local_cap 严格封顶（防止糊死留白且允许过细初值收敛）
            let capped_l = ml.min((mr * 2.0).max(cur_l * 1.35)).min(local_cap);
            let capped_r = mr.min((ml * 2.0).max(cur_r * 1.35)).min(local_cap);
            raw_l[pi] = capped_l;
            raw_r[pi] = capped_r;
        }

        // 3 点中值滤波（平滑交叉口毛刺）
        let mut sm_l = raw_l.clone();
        let mut sm_r = raw_r.clone();
        if m >= 3 {
            for i in 1..(m - 1) {
                let mut al = [raw_l[i - 1], raw_l[i], raw_l[i + 1]];
                let mut ar = [raw_r[i - 1], raw_r[i], raw_r[i + 1]];
                al.sort_by(|a, b| a.total_cmp(b));
                ar.sort_by(|a, b| a.total_cmp(b));
                sm_l[i] = al[1];
                sm_r[i] = ar[1];
            }
        }

        let mut max_w = 1.5f32;
        for (pi, pt) in st.points.iter_mut().enumerate() {
            let cur_half = (st.brush_size_px * 0.5 * pt.pressure.clamp(0.15, 1.0)).max(0.6);
            let cur_l = pt.width_left.unwrap_or(cur_half).max(0.5);
            let cur_r = pt.width_right.unwrap_or(cur_half).max(0.5);
            let nl = (0.72 * sm_l[pi] + 0.28 * cur_l).clamp(0.5, max_global_half);
            let nr = (0.72 * sm_r[pi] + 0.28 * cur_r).clamp(0.5, max_global_half);
            pt.width_left = Some(nl);
            pt.width_right = Some(nr);
            max_w = max_w.max(nl + nr);
        }
        st.brush_size_px = max_w.clamp(1.6, (2.0 * max_global_half).max(2.0));
        let inv_bs = 1.0 / st.brush_size_px.max(1.0);
        for pt in &mut st.points {
            let w = pt.width_left.unwrap_or(1.0) + pt.width_right.unwrap_or(1.0);
            pt.pressure = (w * inv_bs).clamp(0.15, 1.0);
            pt.z = (1.0 - pt.pressure).clamp(0.05, 0.88);
        }
    }
}

/// 导出前总墨量比（`total_ink_mass_ratio`）与内部留白孔隙守卫：
/// 若拟合总墨量偏离目标超过 ±13%，或内部封闭留白被糊死超过 22%，自动搜索全局宽幅缩放系数修正，
/// 在不牺牲结构 IoU 的前提下将墨量拉回目标 `±15%` 内并恢复字肚留白。
#[allow(clippy::too_many_arguments)]
pub(super) fn enforce_ink_mass_and_counter_guard(
    strokes: &mut Vec<PlannedStroke>,
    final_ink: &mut Vec<f32>,
    final_metrics: &mut FitLossMetrics,
    target_ink: &[f32],
    target_stats: InkImageStats,
    unit_mat: &FittedMaterialParams,
    work_size: u32,
    seed: u64,
) {
    let ws = work_size as usize;
    if strokes.is_empty() || ws < 16 || target_ink.len() < ws * ws || final_ink.len() < ws * ws {
        return;
    }
    let (counter_mask, internal_holes) = compute_internal_white_counter_mask(target_ink, ws);
    let base_mass_ratio = compute_ink_mass_ratio(final_ink, target_ink);
    let base_clog = if internal_holes > 0 {
        compute_counter_clog_ratio(final_ink, &counter_mask)
    } else {
        0.0
    };
    let need_guard =
        !(0.87..=1.13).contains(&base_mass_ratio) || (internal_holes > 0 && base_clog > 0.22);
    if !need_guard {
        return;
    }

    let obj_of = |m: FitLossMetrics, mass_r: f32, clog: f32| -> f32 {
        let mass_excess = ((mass_r - 1.0).abs() - 0.08).max(0.0);
        m.total_loss + 0.22 * clog + 0.18 * mass_excess
    };
    let mut best_obj = obj_of(*final_metrics, base_mass_ratio, base_clog);
    let mut best_bundle: Option<(Vec<PlannedStroke>, Vec<f32>, FitLossMetrics)> = None;

    let mut scales: Vec<f32> = Vec::with_capacity(5);
    let target_s = libm::sqrtf(1.0 / base_mass_ratio.clamp(0.45, 2.5)).clamp(0.62, 1.22);
    scales.push(target_s);
    if base_mass_ratio > 1.10 || base_clog > 0.22 {
        scales.extend_from_slice(&[0.88, 0.80, 0.72]);
    } else if base_mass_ratio < 0.87 {
        scales.extend_from_slice(&[1.08, 1.15]);
    }

    for mul in scales {
        if (mul - 1.0).abs() < 0.025 {
            continue;
        }
        let mut cand = strokes.clone();
        for st in &mut cand {
            st.brush_size_px = ((st.brush_size_px * mul).max(1.4) * 10.0).round() / 10.0;
            for pt in &mut st.points {
                if let Some(wl) = pt.width_left.as_mut() {
                    *wl = ((*wl * mul).max(0.45) * 10.0).round() / 10.0;
                }
                if let Some(wr) = pt.width_right.as_mut() {
                    *wr = ((*wr * mul).max(0.45) * 10.0).round() / 10.0;
                }
            }
        }
        let cand_ink = render_strokes_to_ink_map(&cand, unit_mat, work_size, seed);
        let cand_m = evaluate_fit_loss(&cand_ink, target_ink, target_stats, ws, 0.0);
        let cand_mass = compute_ink_mass_ratio(&cand_ink, target_ink);
        let cand_clog = if internal_holes > 0 {
            compute_counter_clog_ratio(&cand_ink, &counter_mask)
        } else {
            0.0
        };
        let cand_obj = obj_of(cand_m, cand_mass, cand_clog);
        if cand_obj + 1e-4 < best_obj && cand_m.soft_iou >= final_metrics.soft_iou - 0.012 {
            best_obj = cand_obj;
            best_bundle = Some((cand, cand_ink, cand_m));
        }
    }

    if let Some((b_st, b_ink, b_m)) = best_bundle {
        *strokes = b_st;
        *final_ink = b_ink;
        *final_metrics = b_m;
    }
}

#[derive(Clone, Copy, Debug)]
struct WidthBiasSample {
    stroke_idx: usize,
    on_ink: bool,
    target_w: f32,
    tip_weight: f32,
    brush_size_px: f32,
    pressure: f32,
    width_left: Option<f32>,
    width_right: Option<f32>,
}

fn collect_width_bias_samples(
    strokes: &[PlannedStroke],
    target_ink: &[f32],
    ws: usize,
) -> Vec<WidthBiasSample> {
    if ws < 8 || target_ink.len() < ws * ws || strokes.is_empty() {
        return Vec::new();
    }
    let mut samples = Vec::new();
    for (si, st) in strokes.iter().enumerate() {
        let m = st.points.len();
        if m < 2 {
            continue;
        }
        for (pi, pt) in st.points.iter().enumerate() {
            let p_prev = &st.points[pi.saturating_sub(1)];
            let p_next = &st.points[(pi + 1).min(m - 1)];
            let tx = p_next.x - p_prev.x;
            let ty = p_next.y - p_prev.y;
            let tl = libm::hypotf(tx, ty).max(1e-4);
            let nx = -ty / tl;
            let ny = tx / tl;
            let pred_w = match (pt.width_left, pt.width_right) {
                (Some(wl), Some(wr)) => (wl + wr).max(1.0),
                _ => (st.brush_size_px * pt.pressure.clamp(0.15, 1.0)).max(1.0),
            };
            let ix = (pt.x.round() as isize).clamp(0, ws as isize - 1) as usize;
            let iy = (pt.y.round() as isize).clamp(0, ws as isize - 1) as usize;
            let on_ink = target_ink[iy * ws + ix] >= 0.25;
            let max_scan = (pred_w * 1.5).ceil().clamp(2.0, 48.0) as usize;
            let mut target_w = 0.0f32;
            for sign in [-1.0f32, 1.0f32] {
                for step in 1..=max_scan {
                    let sx = (pt.x + nx * sign * step as f32).round() as isize;
                    let sy = (pt.y + ny * sign * step as f32).round() as isize;
                    if sx < 0 || sy < 0 || sx >= ws as isize || sy >= ws as isize {
                        break;
                    }
                    if target_ink[sy as usize * ws + sx as usize] < 0.25 {
                        break;
                    }
                    target_w += 1.0;
                }
            }
            samples.push(WidthBiasSample {
                stroke_idx: si,
                on_ink,
                target_w: (target_w + 1.0).max(1.0),
                tip_weight: if pi == 0 || pi + 1 == m { 1.5 } else { 1.0 },
                brush_size_px: st.brush_size_px,
                pressure: pt.pressure.clamp(0.15, 1.0),
                width_left: pt.width_left,
                width_right: pt.width_right,
            });
        }
    }
    samples
}

/// 按与 `callig_fit_ir::compute_extended_metrics_with_cache` 完全一致的逐笔平均口径计算 width_rel_err。
fn eval_per_stroke_scaled_width_err(
    samples: &[WidthBiasSample],
    stroke_muls: &[f32],
    strokes: &[PlannedStroke],
) -> f32 {
    if samples.is_empty() || strokes.is_empty() {
        return 0.0;
    }
    let mut per_stroke_err = vec![0.0f32; strokes.len()];
    let mut per_stroke_cnt = vec![0usize; strokes.len()];
    for sm in samples {
        let mul = stroke_muls.get(sm.stroke_idx).copied().unwrap_or(1.0);
        let pred_w = match (sm.width_left, sm.width_right) {
            (Some(wl), Some(wr)) => {
                if (mul - 1.0).abs() <= 1e-5 {
                    (wl + wr).max(1.0)
                } else {
                    let swl = ((wl * mul).max(0.45) * 10.0).round() / 10.0;
                    let swr = ((wr * mul).max(0.45) * 10.0).round() / 10.0;
                    (swl + swr).max(1.0)
                }
            }
            _ => {
                let sbs = if (mul - 1.0).abs() <= 1e-5 {
                    sm.brush_size_px
                } else {
                    ((sm.brush_size_px * mul).max(1.4) * 10.0).round() / 10.0
                };
                (sbs * sm.pressure).max(1.0)
            }
        };
        per_stroke_err[sm.stroke_idx] +=
            sm.tip_weight * ((pred_w - sm.target_w).abs() / sm.target_w.max(1.0)).min(2.0);
        per_stroke_cnt[sm.stroke_idx] += 1;
    }
    let mut width_err_sum = 0.0f32;
    let mut valid_strokes = 0usize;
    for (si, st) in strokes.iter().enumerate() {
        let m = st.points.len();
        if m < 2 || per_stroke_cnt[si] == 0 {
            continue;
        }
        width_err_sum += per_stroke_err[si] / (m as f32 + 1.0);
        valid_strokes += 1;
    }
    if valid_strokes == 0 {
        0.0
    } else {
        width_err_sum / valid_strokes as f32
    }
}

/// 估计当前笔画宽度相对目标墨迹法向宽度的逐笔平均相对误差与有符号膨胀比（pred/target 中位数）。
/// 与 `callig_fit_ir::compute_extended_metrics` 的 width_rel_err 口径完全一致。
#[cfg(test)]
pub(super) fn estimate_width_bias(
    strokes: &[PlannedStroke],
    target_ink: &[f32],
    ws: usize,
) -> (f32, f32) {
    let samples = collect_width_bias_samples(strokes, target_ink, ws);
    if samples.is_empty() {
        return (0.0, 1.0);
    }
    let unit_muls = vec![1.0f32; strokes.len()];
    let werr = eval_per_stroke_scaled_width_err(&samples, &unit_muls, strokes);
    let mut ratios: Vec<f32> = samples
        .iter()
        .filter(|sm| sm.on_ink)
        .map(|sm| {
            let pred_w = match (sm.width_left, sm.width_right) {
                (Some(wl), Some(wr)) => (wl + wr).max(1.0),
                _ => (sm.brush_size_px * sm.pressure).max(1.0),
            };
            pred_w / sm.target_w
        })
        .collect();
    if ratios.is_empty() {
        return (werr, 1.0);
    }
    ratios.sort_by(|a, b| a.total_cmp(b));
    (werr, ratios[ratios.len() / 2])
}

/// 导出前逐笔系统性笔画膨胀校正：
/// 1. 使用与导出 IR 完全一致的逐笔平均 `width_rel_err` 口径；
/// 2. 对自身中位膨胀比 > 1.08 的过粗笔画定向收细，对 < 0.80 的明显欠拟合（偏细）
///    笔画定向加粗；接近准确（0.80..=1.08）的笔画绝不误伤；
/// 3. 严格守护 `soft_iou`（允许回撤 <= 0.005）、`total_loss`（<= +0.005）与内部留白孔隙不恶化。
#[allow(clippy::too_many_arguments)]
pub(super) fn correct_systematic_width_bias(
    strokes: &mut Vec<PlannedStroke>,
    final_ink: &mut Vec<f32>,
    final_metrics: &mut FitLossMetrics,
    target_ink: &[f32],
    target_stats: InkImageStats,
    unit_mat: &FittedMaterialParams,
    work_size: u32,
    seed: u64,
) {
    let ws = work_size as usize;
    let samples = collect_width_bias_samples(strokes, target_ink, ws);
    if samples.is_empty() {
        return;
    }

    let n_strokes = strokes.len();
    let mut per_stroke_ratios: Vec<Vec<f32>> = vec![Vec::new(); n_strokes];
    for sm in &samples {
        if !sm.on_ink {
            continue;
        }
        let pred_w = match (sm.width_left, sm.width_right) {
            (Some(wl), Some(wr)) => (wl + wr).max(1.0),
            _ => (sm.brush_size_px * sm.pressure).max(1.0),
        };
        per_stroke_ratios[sm.stroke_idx].push(pred_w / sm.target_w);
    }

    let mut stroke_biases = vec![1.0f32; n_strokes];
    let mut any_biased = false;
    for si in 0..n_strokes {
        let rs = &mut per_stroke_ratios[si];
        if rs.is_empty() {
            continue;
        }
        rs.sort_by(|a, b| a.total_cmp(b));
        let med = rs[rs.len() / 2];
        stroke_biases[si] = med;
        // Bidirectional correction: trim clearly bloated strokes and lift clearly under-fit
        // (thin) strokes.  Real plates frequently produce width_rel_err ~0.4 with thin fits;
        // previous logic only ever shrank bloated strokes and could not recover this bias.
        if med > 1.08 || med < 0.80 {
            any_biased = true;
        }
    }
    if !any_biased {
        return;
    }

    let unit_muls = vec![1.0f32; n_strokes];
    let base_werr = eval_per_stroke_scaled_width_err(&samples, &unit_muls, strokes);
    if base_werr <= 0.10 {
        return;
    }

    let (cmask, holes) = compute_internal_white_counter_mask(target_ink, ws);
    let base_clog = if holes > 0 {
        compute_counter_clog_ratio(final_ink, &cmask)
    } else {
        0.0
    };

    let mut best_obj = final_metrics.total_loss + 0.25 * base_werr;
    let mut best_bundle: Option<(Vec<PlannedStroke>, Vec<f32>, FitLossMetrics)> = None;

    for alpha in [0.45f32, 0.75, 1.0] {
        let stroke_muls: Vec<f32> = stroke_biases
            .iter()
            .map(|&bias| {
                if bias > 1.08 {
                    let target_mul = (1.0 / bias).clamp(0.70, 0.94);
                    (1.0 + (target_mul - 1.0) * alpha).clamp(0.70, 0.97)
                } else if bias < 0.80 {
                    let target_mul = (1.0 / bias).clamp(1.08, 1.38);
                    (1.0 + (target_mul - 1.0) * alpha).clamp(1.03, 1.38)
                } else {
                    1.0
                }
            })
            .collect();

        let cand_werr = eval_per_stroke_scaled_width_err(&samples, &stroke_muls, strokes);
        if cand_werr + 0.01 >= base_werr {
            continue;
        }

        let mut cand = strokes.clone();
        for (si, st) in cand.iter_mut().enumerate() {
            let mul = stroke_muls[si];
            if (mul - 1.0).abs() <= 1e-4 {
                continue;
            }
            st.brush_size_px = ((st.brush_size_px * mul).max(1.4) * 10.0).round() / 10.0;
            for pt in &mut st.points {
                if let Some(wl) = pt.width_left.as_mut() {
                    *wl = ((*wl * mul).max(0.45) * 10.0).round() / 10.0;
                }
                if let Some(wr) = pt.width_right.as_mut() {
                    *wr = ((*wr * mul).max(0.45) * 10.0).round() / 10.0;
                }
            }
        }
        let cand_ink = render_strokes_to_ink_map(&cand, unit_mat, work_size, seed);
        let cand_m = evaluate_fit_loss(&cand_ink, target_ink, target_stats, ws, 0.0);
        // 严格防回归：不允许牺牲超过 0.5pp 的 soft_iou 或 0.005 的 total_loss
        if cand_m.soft_iou + 0.005 < final_metrics.soft_iou {
            continue;
        }
        if cand_m.total_loss > final_metrics.total_loss + 0.005 {
            continue;
        }
        if holes > 0 {
            let cand_clog = compute_counter_clog_ratio(&cand_ink, &cmask);
            if cand_clog > base_clog + 0.02 {
                continue;
            }
        }
        let obj = cand_m.total_loss + 0.25 * cand_werr;
        if obj + 1e-4 < best_obj {
            best_obj = obj;
            best_bundle = Some((cand, cand_ink, cand_m));
        }
    }

    if let Some((cand, cand_ink, cand_m)) = best_bundle {
        *strokes = cand;
        *final_ink = cand_ink;
        *final_metrics = cand_m;
    }
}


/// 检测复合笔画（`zhe` / `gou` / `wan`）的曲率极大值折点并提取 4 参数折笔物理微动作算子（提-顿-折-行）。
pub fn detect_compound_stroke_corners(
    stroke: &crate::hanzi_skeleton::PlannedStroke,
    min_turn_deg: f32,
) -> Vec<crate::callig_fit_ir::CornerPivotMicroAction> {
    let pts = &stroke.points;
    let n = pts.len();
    if n < 3 {
        return Vec::new();
    }
    let mut cum = vec![0.0f32; n];
    for i in 1..n {
        cum[i] = cum[i - 1] + libm::hypotf(pts[i].x - pts[i - 1].x, pts[i].y - pts[i - 1].y);
    }
    let total = cum[n - 1];
    if total < 6.0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for i in 1..(n - 1) {
        let ax = pts[i].x - pts[i - 1].x;
        let ay = pts[i].y - pts[i - 1].y;
        let bx = pts[i + 1].x - pts[i].x;
        let by = pts[i + 1].y - pts[i].y;
        let la = libm::hypotf(ax, ay);
        let lb = libm::hypotf(bx, by);
        if la < 1e-3 || lb < 1e-3 {
            continue;
        }
        let cos_a = ((ax * bx + ay * by) / (la * lb)).clamp(-1.0, 1.0);
        let turn_deg = cos_a.acos().to_degrees();
        let s_norm = cum[i] / total;
        if turn_deg >= min_turn_deg && (0.10..=0.90).contains(&s_norm) {
            let p_prev = pts[i - 1].pressure;
            let p_cur = pts[i].pressure;
            let lift_dz = (p_prev - p_cur).max(0.0).min(0.35);
            let press_dz = (p_cur - p_prev * 0.85).max(0.05).min(0.45);
            let cross = ax * by - ay * bx;
            let az_delta = if cross >= 0.0 { turn_deg * 0.6 } else { -turn_deg * 0.6 };
            let dwell_s = (0.015 + (turn_deg / 180.0) * 0.045).clamp(0.015, 0.08);
            out.push(crate::callig_fit_ir::CornerPivotMicroAction {
                s_norm,
                lift_dz,
                press_dz,
                brush_azimuth_delta_deg: az_delta,
                dwell_s,
                ..Default::default()
            });
        }
    }
    out
}

/// Stage 3 冲突图分块信赖域精修（Conflict-Graph Block Trust-Region）：
/// 1. 基于笔画包围盒重叠构建冲突图连通块（互不交叉的笔画独立，交叉/围合中宫的笔画成块）
/// 2. 结合 `PrecomputedSdfTarget`（SDF Chamfer + 外法向对齐 + 封闭留白防堵）与 1D Tip-Lag ODE 校准
/// 3. 对存在留白堵死或边界偏移的冲突块执行小步长位置/笔宽联合阻尼微调，严格零回退提交。
pub(super) fn optimize_conflict_block_trust_region(
    strokes: &mut [PlannedStroke],
    target_ink: &[f32],
    sdf_target: &crate::callig_fit::sdf_target::PrecomputedSdfTarget,
    stone_flower_mask: Option<&[bool]>,
    mat: &FittedMaterialParams,
    ws: usize,
    seed: u64,
) -> bool {
    let k = strokes.len();
    if k == 0 || ws < 16 || target_ink.len() < ws * ws {
        return false;
    }

    // 仅在存在封闭留白或边界误差时触发，避免浪费 CPU 预算
    let base_ink = render_strokes_to_ink_map(strokes, mat, ws as u32, seed);
    let mut best_loss = eval_composite_fidelity_loss(
        &base_ink,
        target_ink,
        sdf_target,
        stone_flower_mask,
        ws,
    );
    best_loss.total += 0.18 * eval_tip_corner_roi_loss(&base_ink, target_ink, sdf_target, strokes, ws);
    if best_loss.counter_clog < 0.02 && best_loss.sdf_chamfer < 0.16 {
        return false;
    }

    // 构建笔画 AABB 冲突图（重叠即连边）
    let mut boxes: Vec<[f32; 4]> = Vec::with_capacity(k);
    for st in strokes.iter() {
        let mut x0 = f32::INFINITY;
        let mut y0 = f32::INFINITY;
        let mut x1 = f32::NEG_INFINITY;
        let mut y1 = f32::NEG_INFINITY;
        let pad = (st.brush_size_px * 0.85).clamp(2.0, 12.0);
        for pt in &st.points {
            x0 = x0.min(pt.x - pad);
            y0 = y0.min(pt.y - pad);
            x1 = x1.max(pt.x + pad);
            y1 = y1.max(pt.y + pad);
        }
        boxes.push([x0, y0, x1, y1]);
    }
    let mut visited = vec![false; k];
    let mut blocks: Vec<Vec<usize>> = Vec::new();
    for i in 0..k {
        if visited[i] {
            continue;
        }
        visited[i] = true;
        let mut stack = vec![i];
        let mut comp = Vec::new();
        while let Some(u) = stack.pop() {
            comp.push(u);
            let bu = boxes[u];
            for v in 0..k {
                if !visited[v] {
                    let bv = boxes[v];
                    let overlap = bu[0] <= bv[2] && bu[2] >= bv[0] && bu[1] <= bv[3] && bu[3] >= bv[1];
                    if overlap {
                        visited[v] = true;
                        stack.push(v);
                    }
                }
            }
        }
        blocks.push(comp);
    }

    let stiff = mat.stiffness.unwrap_or(0.58);
    let reb = mat.rebound_speed.unwrap_or(0.64);
    let mut improved = false;

    // 对每个冲突块尝试最多 2 种阻尼方向：
    // (1) 若存在留白堵死，整体微量收细（0.93x）释放中宫呼吸空间；
    // (2) 沿 SDF 梯度 + Tip-Lag 补偿微量牵引骨架中心线。
    for block in blocks.iter().take(4) {
        if best_loss.counter_clog >= 0.03 {
            let mut cand = strokes.to_vec();
            for &si in block {
                cand[si].brush_size_px = (cand[si].brush_size_px * 0.93).max(1.5);
                for pt in &mut cand[si].points {
                    if let Some(wl) = pt.width_left.as_mut() {
                        *wl = (*wl * 0.93).max(0.6);
                    }
                    if let Some(wr) = pt.width_right.as_mut() {
                        *wr = (*wr * 0.93).max(0.6);
                    }
                }
            }
            let c_ink = render_strokes_to_ink_map(&cand, mat, ws as u32, seed);
            let mut c_loss = eval_composite_fidelity_loss(
                &c_ink,
                target_ink,
                sdf_target,
                stone_flower_mask,
                ws,
            );
            c_loss.total += 0.18 * eval_tip_corner_roi_loss(&c_ink, target_ink, sdf_target, &cand, ws);
            if c_loss.total + 1e-4 < best_loss.total {
                strokes.clone_from_slice(&cand);
                best_loss = c_loss;
                improved = true;
            }
        }

        // SDF + Tip-Lag 一阶残差矫正步（单步阻尼 alpha = 0.28，保持单字 < 20ms）
        let mut cand = strokes.to_vec();
        let mut moved = false;
        for &si in block {
            let lag_pts = integrate_tip_lag_ode(&cand[si].points, stiff, reb);
            for (pi, pt) in cand[si].points.iter_mut().enumerate() {
                let (lx, ly) = lag_pts.get(pi).copied().unwrap_or((pt.x, pt.y));
                let (s_val, nx, ny) = sdf_target.sample_sdf_and_normal(lx, ly);
                // 若滞后笔锋落到目标墨外（s_val > 0.35），沿 -n 方向轻拉回墨内
                if s_val > 0.35 && (nx * nx + ny * ny) > 0.25 {
                    let step = (s_val * 0.32).min(1.6);
                    pt.x = (pt.x - nx * step).clamp(1.0, (ws - 2) as f32);
                    pt.y = (pt.y - ny * step).clamp(1.0, (ws - 2) as f32);
                    moved = true;
                }
            }
        }
        if moved {
            let c_ink = render_strokes_to_ink_map(&cand, mat, ws as u32, seed);
            let mut c_loss = eval_composite_fidelity_loss(
                &c_ink,
                target_ink,
                sdf_target,
                stone_flower_mask,
                ws,
            );
            c_loss.total += 0.18 * eval_tip_corner_roi_loss(&c_ink, target_ink, sdf_target, &cand, ws);
            if c_loss.total + 1e-4 < best_loss.total {
                strokes.clone_from_slice(&cand);
                best_loss = c_loss;
                improved = true;
            }
        }
    }
    improved
}
