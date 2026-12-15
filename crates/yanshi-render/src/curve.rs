//! 笔触曲线：`size_curve` / `opacity_curve` / `pressure_curve`（设计文档 11.1 / 810 行）。

use serde_json::Value;

const EPS: f32 = 1e-6;

fn normalize_unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        1.0
    }
}

/// 单条笔触曲线：一组按 `t` 升序排列的控制点。
#[derive(Debug, Clone)]
pub struct Curve {
    /// `(t, value)` 控制点，按 `t` 升序、`t` 相同者只保留第一个。
    points: Vec<(f32, f32)>,
    tangents: Vec<f32>,
}

impl PartialEq for Curve {
    /// 只比控制点：`tangents` 是 `points` 的纯函数导出量，不进相等语义。
    fn eq(&self, other: &Self) -> bool {
        self.points == other.points
    }
}

fn compute_tangents(points: &[(f32, f32)]) -> Vec<f32> {
    let n = points.len();
    if n < 2 {
        return vec![0.0; n];
    }
    let mut delta = Vec::with_capacity(n - 1);
    for window in points.windows(2) {
        let h = window[1].0 - window[0].0;
        let d = if h > 0.0 {
            (window[1].1 - window[0].1) / h
        } else {
            0.0
        };
        delta.push(d.clamp(-1.0e4, 1.0e4));
    }
    let mut tangents = vec![0.0f32; n];
    tangents[0] = delta[0];
    tangents[n - 1] = delta[n - 2];
    for k in 1..n - 1 {
        let d_prev = delta[k - 1];
        let d_next = delta[k];
        if d_prev * d_next <= 0.0 {
            tangents[k] = 0.0;
        } else {
            let h_prev = points[k].0 - points[k - 1].0;
            let h_next = points[k + 1].0 - points[k].0;
            let w1 = 2.0 * h_next + h_prev;
            let w2 = h_next + 2.0 * h_prev;
            tangents[k] = (w1 + w2) / (w1 / d_prev + w2 / d_next);
        }
    }
    tangents
}

impl Default for Curve {
    /// 默认即恒等曲线 `constant(1.0)`。
    fn default() -> Self {
        Self::constant(1.0)
    }
}

impl Curve {
    /// 构造恒等（常量）曲线：任何 `t` 都返回 `value`（clamp 到 `0..1`，非有限值取 `1.0`）。
    pub fn constant(value: f32) -> Self {
        Self {
            points: vec![(0.0, normalize_unit(value))],
            tangents: vec![0.0],
        }
    }

    /// 从 `serde_json::Value` 解析控制点数组。
    pub fn from_value(value: Option<&Value>) -> Self {
        match value.and_then(Self::parse_points) {
            Some(points) => {
                let tangents = compute_tangents(&points);
                Self { points, tangents }
            }
            None => Self::constant(1.0),
        }
    }

    /// 曲线是否「无形状」：只有一个控制点，或所有控制点取值相同（容差 `1e-6`）。
    pub fn is_identity_or_constant(&self) -> bool {
        let first = self.points[0].1;
        self.points
            .iter()
            .all(|point| (point.1 - first).abs() < EPS)
    }

    /// 求值：Fritsch–Carlson 单调三次插值（PCHIP）。
    pub fn eval(&self, t: f32) -> f32 {
        let first = self.points[0];
        let last = self.points[self.points.len() - 1];

        if !t.is_finite() || t <= first.0 {
            return first.1;
        }
        if t >= last.0 {
            return last.1;
        }

        if self.points.len() == 2 {
            let (t0, v0) = first;
            let (t1, v1) = last;
            let span = t1 - t0;
            if span <= EPS {
                return v1;
            }
            let k = (t - t0) / span;
            return normalize_unit(v0 + (v1 - v0) * k);
        }

        let k = self.points.partition_point(|point| point.0 <= t) - 1;
        let (t0, v0) = self.points[k];
        let (t1, v1) = self.points[k + 1];
        let h = t1 - t0;
        if h <= 0.0 {
            return normalize_unit(v1);
        }
        let u = (t - t0) / h;
        let u2 = u * u;
        let u3 = u2 * u;
        let value = (2.0 * u3 - 3.0 * u2 + 1.0) * v0
            + (u3 - 2.0 * u2 + u) * h * self.tangents[k]
            + (-2.0 * u3 + 3.0 * u2) * v1
            + (u3 - u2) * h * self.tangents[k + 1];
        normalize_unit(value.clamp(v0.min(v1), v0.max(v1)))
    }

    /// 解析控制点数组；任何非法输入返回 `None`（由调用方退化为恒等曲线）。
    fn parse_points(value: &Value) -> Option<Vec<(f32, f32)>> {
        let array = value.as_array()?;
        if array.is_empty() {
            return None;
        }

        let mut points = Vec::with_capacity(array.len());
        for item in array {
            let pair = item.as_array()?;
            if pair.len() != 2 {
                return None;
            }
            let t = pair[0].as_f64()?;
            let v = pair[1].as_f64()?;
            if !t.is_finite() || !v.is_finite() {
                return None;
            }
            let t = normalize_unit(t as f32);
            let v = normalize_unit(v as f32);
            points.push((t, v));
        }

        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        points.dedup_by(|a, b| (a.0 - b.0).abs() < EPS);
        if points.is_empty() {
            return None;
        }
        Some(points)
    }
}

/// 一次笔触的五条曲线，对应 `advanced.appearance` 的五个键。
#[derive(Debug, Clone, PartialEq)]
pub struct StrokeCurves {
    /// 大小曲线：控制半径缩放系数。
    pub size: Curve,
    /// 不透明度曲线：控制 alpha 缩放系数。
    pub opacity: Curve,
    /// 压力曲线：先把原始压力映射一次，再供上述两条曲线查询。
    pub pressure: Curve,
    /// 流量曲线（progress 驱动）：逐 stamp 调制 `BrushSpec::flow`（乘子）。
    pub flow: Curve,
    /// 间距曲线（progress 驱动）：逐 stamp 调制采样步长（乘子，1 = 原间距，
    pub spacing: Curve,
}

impl Default for StrokeCurves {
    /// 五条曲线全部为恒等曲线（即不改变任何输入）。
    fn default() -> Self {
        Self::from_appearance(&Value::Null)
    }
}

impl StrokeCurves {
    /// 从 `advanced.appearance` 对象解析 `size_curve` / `opacity_curve` / `pressure_curve`
    pub fn from_appearance(appearance: &Value) -> StrokeCurves {
        let get = |key: &str| appearance.get(key);
        StrokeCurves {
            size: Curve::from_value(get("size_curve")),
            opacity: Curve::from_value(get("opacity_curve")),
            pressure: Curve::from_value(get("pressure_curve")),
            flow: Curve::from_value(get("flow_curve")),
            spacing: Curve::from_value(get("spacing_curve")),
        }
    }

    /// 流量乘子（progress 采样口径与 [`Self::modulate_shape`] 一致）。
    pub fn flow_scale(&self, progress: f64) -> f32 {
        let t = if progress.is_finite() {
            progress.clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        self.flow.eval(t)
    }

    /// 间距乘子（progress 采样）：钳到 `0.05..=1.0` —— 0 会让采样步长为 0
    pub fn spacing_scale(&self, progress: f64) -> f64 {
        let t = if progress.is_finite() {
            progress.clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        (self.spacing.eval(t) as f64).clamp(0.05, 1.0)
    }

    /// 把**尺寸与不透明度曲线**作用到基础半径/alpha 上，采样参数是**笔迹进度** ✓。
    pub fn modulate_shape(&self, base_radius: f64, base_alpha: f32, progress: f64) -> (f64, f32) {
        let t = if progress.is_finite() {
            progress.clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let size_scale = self.size.eval(t) as f64;
        let opacity_scale = self.opacity.eval(t);

        let radius = base_radius * size_scale;
        let radius = if radius.is_finite() {
            radius.max(0.0)
        } else {
            0.0
        };
        let alpha = base_alpha * opacity_scale;
        let alpha = if alpha.is_finite() {
            alpha.clamp(0.0, 1.0)
        } else {
            0.0
        };
        (radius, alpha)
    }

    /// 把笔触曲线作用到基础半径与基础 alpha 上（内核接线入口）。
    pub fn modulate(&self, base_radius: f64, base_alpha: f32, pressure: f64) -> (f64, f32) {
        let normalized = if pressure.is_finite() {
            pressure.clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let mapped = self.pressure.eval(normalized);
        let size_scale = self.size.eval(mapped) as f64;
        let opacity_scale = self.opacity.eval(mapped);

        let radius = base_radius * size_scale;
        let radius = if radius.is_finite() {
            radius.max(0.0)
        } else {
            0.0
        };

        let alpha = base_alpha * opacity_scale;
        let alpha = if alpha.is_finite() {
            alpha.clamp(0.0, 1.0)
        } else {
            0.0
        };

        (radius, alpha)
    }
}

#[cfg(test)]
#[path = "curve_tests.rs"]
mod curve_tests;
