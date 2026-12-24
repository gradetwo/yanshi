//! O(N) 带状线性代数求解器与平滑样条工具（零外部依赖，栈/小缓冲分配）。
//!
//! 用于：
//! 1. 耦合书写动力学凸 QP（五对角对称正定系统 $LDL^\top$ 求解）
//! 2. 抗穿刺非对称笔宽 IRLS Huber 张力样条（遮挡删失点自动平滑桥接）
//! 3. 逐点墨量/含水/飞白曲线软单调二次规划（Soft-Monotonic QP）

/// 对称正定五对角线性系统求解：$A x = b$。
///
/// 其中 $A$ 由主对角 `diag`（长 $n$）、次对角 `off1`（长 $n-1$）和次次对角 `off2`（长 $n-2$）定义。
/// 采用带自适应对角正则化保护的 $LDL^\top$ 分解，时间复杂度 $O(n)$。
pub fn solve_pentadiagonal_regularized(
    diag: &[f32],
    off1: &[f32],
    off2: &[f32],
    rhs: &[f32],
) -> Vec<f32> {
    let n = diag.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        let d = diag[0].abs().max(1e-6);
        return vec![rhs[0] / d];
    }

    // 尝试 LDL^T 分解，若遇到非正主元自动增大微正则项（最多 4 轮）
    let mut jitter = 0.0_f64;
    for attempt in 0..4 {
        let mut d = vec![0.0_f64; n];
        let mut l1 = vec![0.0_f64; n.saturating_sub(1)];
        let mut l2 = vec![0.0_f64; n.saturating_sub(2)];
        let mut ok = true;

        for i in 0..n {
            let mut sum = diag[i] as f64 + jitter;
            if i >= 1 {
                sum -= l1[i - 1] * l1[i - 1] * d[i - 1];
            }
            if i >= 2 {
                sum -= l2[i - 2] * l2[i - 2] * d[i - 2];
            }
            if sum <= 1e-10 {
                ok = false;
                break;
            }
            d[i] = sum;

            if i + 1 < n {
                let mut v1 = off1.get(i).copied().unwrap_or(0.0) as f64;
                if i >= 1 {
                    v1 -= l1[i - 1] * l2[i - 1] * d[i - 1];
                }
                l1[i] = v1 / d[i];
            }
            if i + 2 < n {
                let v2 = off2.get(i).copied().unwrap_or(0.0) as f64;
                l2[i] = v2 / d[i];
            }
        }

        if ok {
            // 前向代换 L y = b
            let mut y = vec![0.0_f64; n];
            for i in 0..n {
                let mut val = rhs[i] as f64;
                if i >= 1 {
                    val -= l1[i - 1] * y[i - 1];
                }
                if i >= 2 {
                    val -= l2[i - 2] * y[i - 2];
                }
                y[i] = val;
            }
            // 对角缩放 z = D^{-1} y
            let mut z = vec![0.0_f64; n];
            for i in 0..n {
                z[i] = y[i] / d[i];
            }
            // 后向代换 L^T x = z
            let mut x = vec![0.0_f64; n];
            for i in (0..n).rev() {
                let mut val = z[i];
                if i + 1 < n {
                    val -= l1[i] * x[i + 1];
                }
                if i + 2 < n {
                    val -= l2[i] * x[i + 2];
                }
                x[i] = val;
            }
            return x.into_iter().map(|v| v as f32).collect();
        }

        jitter = if attempt == 0 { 1e-4 } else { jitter * 10.0 };
    }

    // 极端退化兜底：对角预处理解
    diag.iter()
        .zip(rhs.iter())
        .map(|(&di, &bi)| bi / di.abs().max(1e-4))
        .collect()
}

/// 1D 张力样条平滑（支持非均匀采样观测权重，缺失/遮挡删失点权重为 0）：
///
/// 最小化：
/// $$\sum_i w_i (x_i - y_i)^2 + \lambda_1 \sum_i (x_{i+1} - x_i)^2 + \lambda_2 \sum_i (x_{i+1} - 2 x_i + x_{i-1})^2$$
pub fn solve_tension_spline_1d(
    obs: &[f32],
    weights: &[f32],
    lambda_smooth: f32,
    lambda_curv: f32,
) -> Vec<f32> {
    let n = obs.len();
    if n <= 1 {
        return obs.to_vec();
    }
    let mut diag = vec![1e-5_f32; n];
    let mut off1 = vec![0.0_f32; n - 1];
    let mut off2 = vec![0.0_f32; n.saturating_sub(2)];
    let mut rhs = vec![0.0_f32; n];

    // 数据项
    for i in 0..n {
        let w = weights.get(i).copied().unwrap_or(1.0).max(0.0);
        diag[i] += w;
        rhs[i] += w * obs[i];
    }

    // 一阶差分平滑项: lam1 * (x_{i+1} - x_i)^2
    if lambda_smooth > 0.0 {
        for i in 0..(n - 1) {
            diag[i] += lambda_smooth;
            diag[i + 1] += lambda_smooth;
            off1[i] -= lambda_smooth;
        }
    }

    // 二阶差分曲率项: lam2 * (x_{i-1} - 2 x_i + x_{i+1})^2
    if lambda_curv > 0.0 && n >= 3 {
        for i in 1..(n - 1) {
            diag[i - 1] += lambda_curv;
            diag[i] += 4.0 * lambda_curv;
            diag[i + 1] += lambda_curv;
            off1[i - 1] -= 2.0 * lambda_curv;
            off1[i] -= 2.0 * lambda_curv;
            off2[i - 1] += lambda_curv;
        }
    }

    solve_pentadiagonal_regularized(&diag, &off1, &off2, &rhs)
}

/// IRLS Huber 鲁棒张力样条：自动抑制交汇处/噪点离群测量，桥接遮挡删失区间（`weights[i] == 0`）。
pub fn solve_huber_tension_spline_1d(
    obs: &[f32],
    base_weights: &[f32],
    lambda_smooth: f32,
    lambda_curv: f32,
    huber_delta: f32,
    iters: usize,
) -> Vec<f32> {
    let n = obs.len();
    if n <= 2 {
        return obs.to_vec();
    }
    let delta = huber_delta.max(1e-3);
    let mut w = base_weights.to_vec();
    let mut est = solve_tension_spline_1d(obs, &w, lambda_smooth, lambda_curv);
    for _ in 0..iters.max(1) {
        for i in 0..n {
            let bw = base_weights[i].max(0.0);
            if bw <= 1e-6 {
                w[i] = 0.0;
            } else {
                let r = (obs[i] - est[i]).abs();
                let huber_w = if r <= delta { 1.0 } else { delta / r };
                w[i] = bw * huber_w;
            }
        }
        est = solve_tension_spline_1d(obs, &w, lambda_smooth, lambda_curv);
    }
    est
}

/// 带软单调非增先验的 1D 二次规划（用于沿笔画弧长的墨量/含水曲线反演）。
///
/// 最小化：
/// $$\sum_i w_i (x_i - y_i)^2 + \lambda_s \sum_i (x_{i+1} - x_i)^2 + \lambda_{\text{inc}} \sum_i \max(0, x_{i+1} - x_i)^2$$
/// 通过 3 轮迭代活动集重加权（Active-Set IRLS）快速收敛。
pub fn solve_soft_nonincreasing_qp(
    obs: &[f32],
    weights: &[f32],
    lambda_smooth: f32,
    lambda_inc: f32,
    lo: f32,
    hi: f32,
) -> Vec<f32> {
    let n = obs.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![obs[0].clamp(lo, hi)];
    }

    let mut x = solve_tension_spline_1d(obs, weights, lambda_smooth, 0.0);
    for v in &mut x {
        *v = v.clamp(lo, hi);
    }

    if lambda_inc <= 0.0 {
        return x;
    }

    let off2 = vec![0.0_f32; n.saturating_sub(2)];
    for _ in 0..4 {
        let mut diag = vec![1e-5_f32; n];
        let mut off1 = vec![0.0_f32; n - 1];
        let mut rhs = vec![0.0_f32; n];

        for i in 0..n {
            let w = weights.get(i).copied().unwrap_or(1.0).max(0.0);
            diag[i] += w;
            rhs[i] += w * obs[i];
        }
        for i in 0..(n - 1) {
            let inc_pen = if x[i + 1] > x[i] + 1e-4 {
                lambda_inc
            } else {
                0.0
            };
            let lam = lambda_smooth + inc_pen;
            diag[i] += lam;
            diag[i + 1] += lam;
            off1[i] -= lam;
        }
        x = solve_pentadiagonal_regularized(&diag, &off1, &off2, &rhs);
        for v in &mut x {
            *v = v.clamp(lo, hi);
        }
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pentadiagonal_solver_matches_known_solution() {
        // 构造对称正定五对角系统 A x_true = b
        let x_true = vec![1.0_f32, -0.5, 2.0, 0.75, -1.25, 0.5, 1.5];
        let n = x_true.len();
        let diag = vec![6.0_f32; n];
        let off1 = vec![-1.5_f32; n - 1];
        let off2 = vec![0.35_f32; n - 2];
        let mut rhs = vec![0.0_f32; n];
        for i in 0..n {
            let mut s = diag[i] * x_true[i];
            if i >= 1 {
                s += off1[i - 1] * x_true[i - 1];
            }
            if i + 1 < n {
                s += off1[i] * x_true[i + 1];
            }
            if i >= 2 {
                s += off2[i - 2] * x_true[i - 2];
            }
            if i + 2 < n {
                s += off2[i] * x_true[i + 2];
            }
            rhs[i] = s;
        }
        let x_sol = solve_pentadiagonal_regularized(&diag, &off1, &off2, &rhs);
        for i in 0..n {
            assert!(
                (x_sol[i] - x_true[i]).abs() < 1e-4,
                "idx {i}: got {} expected {}",
                x_sol[i],
                x_true[i]
            );
        }
    }

    #[test]
    fn huber_tension_spline_bridges_censored_occlusion_gap() {
        // 真实笔宽恒定 8.0，中间 2 点被交叉笔画遮挡（权为 0 且观测被污染为 24.0）
        let obs = vec![8.0, 8.1, 7.9, 24.0, 26.0, 8.0, 8.1, 7.9];
        let weights = vec![1.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        let est = solve_huber_tension_spline_1d(&obs, &weights, 1.5, 2.0, 1.0, 3);
        assert!((est[3] - 8.0).abs() < 0.3, "censored gap 3: {}", est[3]);
        assert!((est[4] - 8.0).abs() < 0.3, "censored gap 4: {}", est[4]);
    }

    #[test]
    fn soft_nonincreasing_qp_suppresses_spurious_upward_spike() {
        let obs = vec![0.92, 0.85, 0.80, 0.95, 0.68, 0.60, 0.52];
        let w = vec![1.0; obs.len()];
        let est = solve_soft_nonincreasing_qp(&obs, &w, 0.4, 8.0, 0.0, 1.0);
        assert!(est[3] < 0.86, "upward spike should be damped: {:?}", est);
        assert!(est[0] > est[6], "overall decreasing trend preserved");
    }
}
