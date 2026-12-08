//! 湿笔、载墨量与混色（设计文档 10.3 `advanced.appearance` 与 11.1）。

use crate::color::LinearRgba;
use serde_json::Value;

/// 每个印章的基础耗墨量（占满墨量的比例，`0.02` 即 50 个印章耗尽）。
pub const STAMP_DRAIN: f32 = 0.02;

/// 每像素拖动距离的基础耗墨量（还要乘以 `wetness`，`0.01` 即每 100px 耗完满墨）。
pub const DISTANCE_DRAIN: f32 = 0.01;

/// 墨量耗尽后的不透明度乘数下限，保证乘数恒 `> 0`、永不为负或 `NaN`。
pub const MIN_MULTIPLIER: f32 = 0.05;

/// 把标量清洗为合法的 `0..1`：`NaN` → `0`，`±∞` 与越界值 clamp 到边界。
fn clamp_unit(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    }
}

/// 把直通线性颜色逐分量清洗到 `0..1`（含 alpha），保证输出不含 `NaN`。
fn clamp_color(color: LinearRgba) -> LinearRgba {
    [
        clamp_unit(color[0]),
        clamp_unit(color[1]),
        clamp_unit(color[2]),
        clamp_unit(color[3]),
    ]
}

/// 笔刷外观里的湿笔参数（设计文档 10.3 `advanced.appearance`）。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PaintSettings {
    /// 载墨量：`0` 表示无限墨（不受墨量限制），越大携带的墨越多、越晚见底。
    pub paint_load: f32,
    /// 湿度：越大则连续拖动耗墨越快、混色越强；`0` 为干笔。
    pub wetness: f32,
    /// 混色强度：越大则落笔颜色越靠近画布已有颜色；`0` 表示不混色。
    pub mixing: f32,
}

impl PaintSettings {
    /// 从 `advanced.appearance` 对象解析（键：`paint_load` / `wetness` / `mixing`）。
    pub fn from_appearance(appearance: &Value) -> Self {
        let mut settings = Self::default();
        if let Some(value) = appearance.get("paint_load").and_then(Value::as_f64) {
            settings.paint_load = clamp_unit(value as f32);
        }
        if let Some(value) = appearance.get("wetness").and_then(Value::as_f64) {
            settings.wetness = clamp_unit(value as f32);
        }
        if let Some(value) = appearance.get("mixing").and_then(Value::as_f64) {
            settings.mixing = clamp_unit(value as f32);
        }
        settings
    }
}

/// 湿笔落笔状态机：墨量、湿度与混色（设计文档 11.1）。
#[derive(Debug, Clone, PartialEq)]
pub struct PaintReservoir {
    /// 清洗后的湿笔参数。
    settings: PaintSettings,
    /// 剩余墨量比例（`0..1`）；无限墨模式恒为 `1.0`。
    load: f32,
    /// 累计落笔距离（像素），用于可观测性与测试。
    distance: f64,
    /// 已落印章数，用于可观测性与测试。
    stamps: u64,
}

impl PaintReservoir {
    /// 以给定参数创建蓄墨池：满墨（`paint_load = 1`）时首个 [`Self::consume`] 返回 `1.0`。
    pub fn new(settings: PaintSettings) -> Self {
        let settings = PaintSettings {
            paint_load: clamp_unit(settings.paint_load),
            wetness: clamp_unit(settings.wetness),
            mixing: clamp_unit(settings.mixing),
        };
        let load = if settings.paint_load <= 0.0 {
            1.0
        } else {
            settings.paint_load
        };
        Self {
            settings,
            load,
            distance: 0.0,
            stamps: 0,
        }
    }

    /// 是否为无限墨（`paint_load = 0`）：[`Self::consume`] 恒返回 `1.0`，墨量不衰减。
    pub fn is_unlimited(&self) -> bool {
        self.settings.paint_load <= 0.0
    }

    /// 每落一个印章调用一次，返回本印章的**不透明度乘数**（`0..1`）。
    pub fn consume(&mut self) -> f32 {
        self.stamps += 1;
        if self.is_unlimited() {
            return 1.0;
        }
        let multiplier = if self.load >= 1.0 {
            1.0
        } else {
            MIN_MULTIPLIER + (1.0 - MIN_MULTIPLIER) * self.load
        };
        self.load = (self.load - STAMP_DRAIN).max(0.0);
        clamp_unit(multiplier)
    }

    /// 累计落笔"距离"（像素）：湿笔在连续拖动中比点按更耗墨。
    pub fn advance(&mut self, distance: f64) {
        if !distance.is_finite() || distance <= 0.0 {
            return;
        }
        self.distance += distance;
        if self.is_unlimited() {
            return;
        }
        let drain =
            (f64::from(DISTANCE_DRAIN) * f64::from(self.settings.wetness) * distance) as f32;
        self.load = (self.load - drain).max(0.0);
    }

    /// 混色：把目标（画布已有）颜色按 `mixing × 当前湿度` 混进笔尖颜色，返回实际落笔颜色。
    pub fn mix(&mut self, brush_color: LinearRgba, dest_color: LinearRgba) -> LinearRgba {
        let brush = clamp_color(brush_color);
        let dest = clamp_color(dest_color);
        let weight = clamp_unit(self.settings.mixing * self.current_wetness());
        if weight <= 0.0 {
            return brush;
        }
        if weight >= 1.0 {
            return dest;
        }
        let mut mixed = [0.0_f32; 4];
        for (channel, out) in mixed.iter_mut().enumerate() {
            *out = clamp_unit(brush[channel] + (dest[channel] - brush[channel]) * weight);
        }
        mixed
    }

    /// 当前湿度：`wetness × 剩余墨量`（无限墨时恒为 `wetness`）。
    pub fn current_wetness(&self) -> f32 {
        clamp_unit(self.settings.wetness * self.load)
    }

    /// 剩余墨量比例（`0..1`）：无限墨恒为 `1.0`，墨尽后为 `0.0`。
    pub fn remaining(&self) -> f32 {
        clamp_unit(self.load)
    }

    /// 累计落笔距离（像素），只统计合法（有限且为正）的 [`Self::advance`] 输入。
    pub fn distance(&self) -> f64 {
        self.distance
    }

    /// 已落印章数（[`Self::consume`] 的调用次数，包含无限墨模式）。
    pub fn stamps(&self) -> u64 {
        self.stamps
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 湿笔/载墨量测试用容差（设计文档要求 `1e-6` 量级）。
    const EPS: f32 = 1e-6;

    fn approx(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < EPS,
            "期望 {expected}，实得 {actual}"
        );
    }

    fn settings(paint_load: f32, wetness: f32, mixing: f32) -> PaintSettings {
        PaintSettings {
            paint_load,
            wetness,
            mixing,
        }
    }

    #[test]
    fn unlimited_load_always_returns_one() {
        let mut reservoir = PaintReservoir::new(settings(0.0, 1.0, 0.0));
        assert!(reservoir.is_unlimited());
        for stamp in 0..10_000 {
            approx(reservoir.consume(), 1.0);
            assert_eq!(reservoir.stamps(), stamp + 1);
        }
        for _ in 0..100 {
            reservoir.advance(100.0);
        }
        approx(reservoir.remaining(), 1.0);
        approx(reservoir.consume(), 1.0);
        approx(reservoir.current_wetness(), 1.0);
        approx(reservoir.distance() as f32, 10_000.0);
    }

    #[test]
    fn full_load_first_stamp_is_one_then_decays() {
        let mut reservoir = PaintReservoir::new(settings(1.0, 0.0, 0.0));
        assert!(!reservoir.is_unlimited());

        let first = reservoir.consume();
        approx(first, 1.0);
        approx(reservoir.remaining(), 0.98);

        let mut previous = first;
        for stamp in 1..20 {
            let current = reservoir.consume();
            assert!(
                current < previous,
                "第 {stamp} 个后续印章应严格递减：{current} 不小于 {previous}"
            );
            previous = current;
        }
        approx(reservoir.remaining(), 0.60);

        for _ in 0..2_000 {
            let current = reservoir.consume();
            assert!(
                current.is_finite() && current > 0.0 && current <= 1.0,
                "乘数越界：{current}"
            );
        }
        approx(reservoir.remaining(), 0.0);
        approx(reservoir.consume(), MIN_MULTIPLIER);
    }

    #[test]
    fn wet_brush_drains_faster_while_dragging() {
        let mut dry = PaintReservoir::new(settings(1.0, 0.0, 0.0));
        let mut wet = PaintReservoir::new(settings(1.0, 1.0, 0.0));

        for _ in 0..5 {
            dry.advance(10.0);
            wet.advance(10.0);
        }

        approx(dry.remaining(), 1.0);
        approx(wet.remaining(), 0.5);
        assert!(wet.remaining() < dry.remaining(), "湿笔耗墨必须更快");

        approx(dry.consume(), 1.0);
        approx(wet.consume(), 0.525);

        let before = wet.remaining();
        wet.advance(-10.0);
        wet.advance(f64::NAN);
        wet.advance(f64::INFINITY);
        approx(wet.remaining(), before);
    }

    #[test]
    fn mixing_blends_toward_destination() {
        let brush = [1.0_f32, 0.0, 0.0, 1.0];
        let dest = [0.0_f32, 0.0, 1.0, 0.5];

        let mut half = PaintReservoir::new(settings(1.0, 1.0, 0.5));
        let mixed = half.mix(brush, dest);
        approx(mixed[0], 0.5);
        approx(mixed[1], 0.0);
        approx(mixed[2], 0.5);
        approx(mixed[3], 0.75);

        let before: f32 = (0..4).map(|i| (brush[i] - dest[i]).abs()).sum();
        let after: f32 = (0..4).map(|i| (mixed[i] - dest[i]).abs()).sum();
        assert!(after < before, "混色后应更靠近目标色：{after} !< {before}");

        let mut full = PaintReservoir::new(settings(1.0, 1.0, 1.0));
        assert_eq!(full.mix(brush, dest), dest);

        let mut dry = PaintReservoir::new(settings(1.0, 0.0, 1.0));
        assert_eq!(dry.mix(brush, dest), brush);
    }

    #[test]
    fn mixing_zero_returns_brush_color_verbatim() {
        let brush = [0.125_f32, 0.25, 0.5, 0.75];
        let dest = [1.0_f32, 1.0, 0.0, 0.0];
        let mut reservoir = PaintReservoir::new(settings(1.0, 1.0, 0.0));
        reservoir.consume();
        reservoir.advance(250.0);
        assert_eq!(reservoir.mix(brush, dest), brush);
    }

    #[test]
    fn extreme_inputs_are_clamped_without_panic() {
        let mut reservoir = PaintReservoir::new(PaintSettings {
            paint_load: f32::NAN,
            wetness: f32::INFINITY,
            mixing: -1.0,
        });
        assert!(reservoir.is_unlimited());
        approx(reservoir.current_wetness(), 1.0);
        approx(reservoir.consume(), 1.0);

        let mixed = reservoir.mix(
            [f32::NAN, 2.0, -1.0, 0.5],
            [1.0, 1.0, 1.0, f32::NEG_INFINITY],
        );
        for channel in mixed {
            assert!(
                channel.is_finite() && (0.0..=1.0).contains(&channel),
                "颜色分量越界：{channel}"
            );
        }
        approx(mixed[3], 0.5);

        let mut limited = PaintReservoir::new(settings(5.0, 1.0, 9.0));
        assert!(!limited.is_unlimited());
        approx(limited.remaining(), 1.0);
        approx(limited.current_wetness(), 1.0);
        limited.advance(f64::NAN);
        approx(limited.remaining(), 1.0);

        let saturated = limited.mix([f32::MAX, f32::MIN, 0.5, 1.0], [0.0, 0.0, 0.0, 0.0]);
        assert_eq!(saturated, [0.0, 0.0, 0.0, 0.0]);

        let mut half = PaintReservoir::new(settings(0.0, 1.0, 0.5));
        let clamped = half.mix([f32::MAX, f32::MIN, 0.5, 1.0], [0.0, 0.0, 0.0, 0.0]);
        approx(clamped[0], 0.5);
        approx(clamped[1], 0.0);
        approx(clamped[2], 0.25);
        approx(clamped[3], 0.5);
    }

    #[test]
    fn from_appearance_defaults_keep_static_brush_behaviour() {
        assert_eq!(
            PaintSettings::from_appearance(&json!({})),
            PaintSettings::default()
        );
        assert_eq!(
            PaintSettings::from_appearance(&json!({"size": 12.0})),
            settings(0.0, 0.0, 0.0)
        );

        let parsed = PaintSettings::from_appearance(
            &json!({"paint_load": 0.75, "wetness": 0.5, "mixing": 0.25}),
        );
        assert_eq!(parsed, settings(0.75, 0.5, 0.25));

        let clamped = PaintSettings::from_appearance(
            &json!({"paint_load": -2.0, "wetness": 3.0, "mixing": "强"}),
        );
        assert_eq!(clamped, settings(0.0, 1.0, 0.0));

        assert_eq!(
            PaintSettings::from_appearance(&json!([1, 2, 3])),
            PaintSettings::default()
        );
        assert_eq!(
            PaintSettings::from_appearance(&json!(null)),
            PaintSettings::default()
        );
    }
}
