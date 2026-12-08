//! **写路径的阶段耗时** ✓（外部测试报告 P2）。

use serde_json::{json, Value};
use std::time::Duration;

/// 可单独计时的阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// 参数解析/准备（顶层调用在 `ToolRegistry::call` 里量 ✓）。
    Prep,
    /// 光栅化/合成。
    Raster,
    /// 脏区/tile 计算。
    Dirty,
    /// 增量折叠。
    Fold,
    /// 日志追加与落盘。
    Log,
    /// **预览/缩略图渲染**（本轮新增 ✓）。
    Preview,
    /// **导出路径的像素产出**（取像素 ＋ 缩放 ✓；只有 `export_png` 会填 ✓）。
    Render,
    /// **导出路径的 PNG 编码**（只有 `export_png` 会填 ✓）。
    Png,
}

/// 一次工具调用的阶段累计（微秒 ✓）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ToolTimings {
    prep_us: u64,
    raster_us: u64,
    dirty_us: u64,
    fold_us: u64,
    log_us: u64,
    preview_us: u64,
    render_us: u64,
    png_us: u64,
    /// **★ 预览阶段被**调用**了几次 ✗ ★**（**第 253 轮 ✓）
    preview_calls: usize,
    /// **数"向渲染层要了一块区域"的次数** ✓（**∴ 与墙钟无关 ✓**）。
    region_render_calls: usize,
    /// **`Phase::Raster` 被调用了几次** ✓（**∴ 与 `preview_calls` 对称 ✓**）。
    raster_calls: usize,
}

impl ToolTimings {
    /// 清零（每次顶层调用开始时调用 ✓）。
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// 记一次"向渲染层要区域" ✓（**∴ 计数是确定性的 ✗ 墙钟不是 ✓**）。
    pub fn count_region_render(&mut self) {
        self.region_render_calls = self.region_render_calls.saturating_add(1);
    }

    /// 累加一个阶段的耗时。
    pub fn add(&mut self, phase: Phase, elapsed: Duration) {
        self.add_micros(phase, elapsed.as_micros() as u64);
    }

    /// 累加一个阶段的耗时（微秒 ✓，给底层已经按微秒量的路径用 ✓）。
    pub fn add_micros(&mut self, phase: Phase, micros: u64) {
        if phase == Phase::Preview {
            self.preview_calls = self.preview_calls.saturating_add(1);
        }
        if phase == Phase::Raster {
            self.raster_calls = self.raster_calls.saturating_add(1);
        }
        let slot = match phase {
            Phase::Prep => &mut self.prep_us,
            Phase::Raster => &mut self.raster_us,
            Phase::Dirty => &mut self.dirty_us,
            Phase::Fold => &mut self.fold_us,
            Phase::Log => &mut self.log_us,
            Phase::Preview => &mut self.preview_us,
            Phase::Render => &mut self.render_us,
            Phase::Png => &mut self.png_us,
        };
        *slot = slot.saturating_add(micros);
    }

    /// 把提交时的分项耗时并进来 ✓（`Document`/`Workspace` 量的 ✓）。
    pub fn absorb_commit(&mut self, phases: &CommitPhases) {
        self.add_micros(Phase::Dirty, phases.dirty_us);
        self.add_micros(Phase::Fold, phases.fold_us);
        self.add_micros(Phase::Log, phases.log_us);
    }

    /// **相对某个基准点的差** ✓（`batch` 里的子调用用 ✓：每个子调用只报自己那一段 ✓）。
    pub fn since(&self, base: &ToolTimings) -> ToolTimings {
        ToolTimings {
            prep_us: self.prep_us.saturating_sub(base.prep_us),
            raster_us: self.raster_us.saturating_sub(base.raster_us),
            dirty_us: self.dirty_us.saturating_sub(base.dirty_us),
            fold_us: self.fold_us.saturating_sub(base.fold_us),
            log_us: self.log_us.saturating_sub(base.log_us),
            preview_us: self.preview_us.saturating_sub(base.preview_us),
            render_us: self.render_us.saturating_sub(base.render_us),
            png_us: self.png_us.saturating_sub(base.png_us),
            preview_calls: self.preview_calls.saturating_sub(base.preview_calls),
            region_render_calls: self
                .region_render_calls
                .saturating_sub(base.region_render_calls),
            raster_calls: self.raster_calls.saturating_sub(base.raster_calls),
        }
    }

    /// 已量到的阶段之和（微秒 ✓）。
    pub fn measured_us(&self) -> u64 {
        self.prep_us
            .saturating_add(self.raster_us)
            .saturating_add(self.dirty_us)
            .saturating_add(self.fold_us)
            .saturating_add(self.log_us)
            .saturating_add(self.preview_us)
            .saturating_add(self.render_us)
            .saturating_add(self.png_us)
    }

    /// **10.1 的 `timings` 对象** ✓（毫秒 ✓，3 位小数 ✓）。
    pub fn report(&self, total: Duration) -> Value {
        let total_us = total.as_micros() as u64;
        let other_us = total_us.saturating_sub(self.measured_us());
        json!({
            "total_ms": millis(total_us),
            "prep_ms": millis(self.prep_us),
            "raster_ms": millis(self.raster_us),
            "dirty_ms": millis(self.dirty_us),
            "fold_ms": millis(self.fold_us),
            "log_ms": millis(self.log_us),
            "preview_ms": millis(self.preview_us),
            "preview_calls": self.preview_calls,
            "raster_calls": self.raster_calls,
            "region_render_calls": self.region_render_calls,
            "render_ms": millis(self.render_us),
            "png_ms": millis(self.png_us),
            "other_ms": millis(other_us),
        })
    }
}

/// 毫秒（3 位小数 ✓）——避免 JSON 里出现 `0.12300000000000001` 这种二进制尾巴 ✓。
fn millis(micros: u64) -> f64 {
    (micros as f64 / 1000.0 * 1000.0).round() / 1000.0
}

/// **提交路径的分项耗时** ✓（由 `Document::commit_as_timed` 与 `Workspace::journal` 填写 ✓）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CommitPhases {
    /// 脏区/tile 计算（微秒 ✓）。
    pub dirty_us: u64,
    /// 增量折叠（微秒 ✓）。
    pub fold_us: u64,
    /// 日志追加与落盘（微秒 ✓）。
    pub log_us: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_is_internally_consistent() {
        let mut timings = ToolTimings::default();
        timings.add(Phase::Raster, Duration::from_millis(3));
        timings.add(Phase::Fold, Duration::from_micros(500));
        timings.add(Phase::Preview, Duration::from_millis(1));
        let report = timings.report(Duration::from_millis(10));
        let sum = report["prep_ms"].as_f64().unwrap()
            + report["raster_ms"].as_f64().unwrap()
            + report["dirty_ms"].as_f64().unwrap()
            + report["fold_ms"].as_f64().unwrap()
            + report["log_ms"].as_f64().unwrap()
            + report["preview_ms"].as_f64().unwrap()
            + report["render_ms"].as_f64().unwrap()
            + report["png_ms"].as_f64().unwrap()
            + report["other_ms"].as_f64().unwrap();
        assert!(
            (sum - report["total_ms"].as_f64().unwrap()).abs() < 1e-9,
            "各相（含残差）之和必须等于总时长：{report}"
        );
        assert_eq!(report["raster_ms"], json!(3.0));
        assert_eq!(report["preview_ms"], json!(1.0));
        assert_eq!(report["other_ms"], json!(5.5));
    }

    #[test]
    fn phases_never_exceed_the_total() {
        let mut timings = ToolTimings::default();
        timings.add(Phase::Raster, Duration::from_millis(20));
        let report = timings.report(Duration::from_millis(10));
        assert_eq!(report["other_ms"], json!(0.0));
        assert!(report["raster_ms"].as_f64().unwrap() > report["total_ms"].as_f64().unwrap());
    }

    #[test]
    fn since_reports_only_the_delta() {
        let mut timings = ToolTimings::default();
        timings.add(Phase::Raster, Duration::from_millis(1));
        let base = timings;
        timings.add(Phase::Raster, Duration::from_millis(2));
        let delta = timings.since(&base);
        assert_eq!(delta.raster_us, 2_000);
    }

    /// **导出两相进账目** ✓：`render_ms` / `png_ms` 被算进 `measured_us()` ✓
    #[test]
    fn export_phases_shrink_the_residual_instead_of_breaking_the_sum() {
        let mut timings = ToolTimings::default();
        timings.add(Phase::Render, Duration::from_millis(4));
        timings.add(Phase::Png, Duration::from_millis(1));
        let report = timings.report(Duration::from_millis(10));
        assert_eq!(report["render_ms"], json!(4.0));
        assert_eq!(report["png_ms"], json!(1.0));
        assert_eq!(report["other_ms"], json!(5.0));
        assert_eq!(timings.measured_us(), 5_000);
    }
}
