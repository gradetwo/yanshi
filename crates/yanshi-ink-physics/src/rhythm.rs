//! 延时视频实时湿墨晕染配置与人类执笔节奏模型（BUG-5 / ENH-5）。
//!
//! 供 `yanshi-server::tools_timelapse` 与 `yanshi-timelapse` 共用，避免循环依赖。

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 延时视频实时湿墨晕染与执笔节奏配置。
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimelapseBloomConfig {
    /// 是否启用帧间湿墨持续晕染（默认对 `xuan_raw` 图层为 `true`）。
    pub live_wet_bloom: bool,
    /// 每视频帧（1/30s）推进的双相流体步数（默认 `2`）。
    pub bloom_substeps_per_frame: u8,
    /// 最后一笔结束后继续演化收干的尾帧时长（秒，默认 `1.2`）。
    pub drying_tail_sec: f32,
}

impl Default for TimelapseBloomConfig {
    fn default() -> Self {
        Self {
            live_wet_bloom: true,
            bloom_substeps_per_frame: 2,
            drying_tail_sec: 1.2,
        }
    }
}

/// 人类执笔节奏模型（ENH-5）：根据原子类型与笔触物理属性返回自然停留/演进帧数权重。
///
/// - `dip_ink`：自动插入 `0.45s` 自然蘸墨停顿；
/// - 宽大羊毫泼墨/渲染：稳而慢（额外停留 1–2 帧）；
/// - 细长甩锋（`chu_feng` / `gouxian` / `yemao`）：疾如电（0 额外停顿）；
/// - 书法题跋（`shufa`）：句间自然微顿（+1 帧）。
pub fn human_rhythm_extra_frames(atom_kind: &str, payload: &Value, fps: u32) -> usize {
    let fps_f = fps.clamp(1, 60) as f32;
    if atom_kind == "dip_ink" {
        return (fps_f * 0.45).round().clamp(1.0, 24.0) as usize;
    }
    if atom_kind == "apply_alum" {
        return 0;
    }
    // 尝试从 V4 source 或标准 brush_stroke object 中读取笔刷与字号
    let src = payload
        .get("source")
        .and_then(|s| s.get("v4_physics_stroke"));
    let brush = src
        .and_then(|s| s.get("brush"))
        .and_then(Value::as_str)
        .or_else(|| {
            payload
                .get("object")
                .and_then(|o| o.get("data"))
                .and_then(|d| d.get("brush"))
                .and_then(Value::as_str)
        })
        .unwrap_or("");
    let size = src
        .and_then(|s| s.get("size"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let exit_style = src
        .and_then(|s| s.get("exit_style"))
        .and_then(Value::as_str)
        .unwrap_or("");

    let lower = brush.to_ascii_lowercase();
    if exit_style == "chu_feng"
        || lower.contains("gouxian")
        || lower.contains("yemao")
        || lower.contains("hair")
        || (size > 0.0 && size <= 8.0)
    {
        return 0;
    }
    if lower.contains("yanghao") || lower.contains("wash") || size >= 36.0 {
        return ((fps_f / 20.0).round() as usize).clamp(1, 3);
    }
    if lower.contains("shufa") {
        return 1;
    }
    0
}

/// V4.6 书法行气与映带节奏助手：为竖排/行草多字提供自然轴线微摆、疏密字距与隐性牵丝提示。
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalligraphyColumnRhythm {
    /// 第 `char_idx` 字的水平行气微摆偏移（px）。
    pub x_sway_px: f32,
    /// 相对基准字距的疏密缩放因子（`0.84..=1.18`）。
    pub spacing_scale: f32,
    /// 相对基准字号的自然大小起伏（`0.90..=1.12`）。
    pub size_scale: f32,
}

impl CalligraphyColumnRhythm {
    /// 基于书体风格与字序确定性生成自然行气微摆与疏密起伏（告别死板等距网格）。
    pub fn sample(char_idx: usize, style: &str, base_size_px: f32, seed: u64) -> Self {
        let lower = style.trim().to_ascii_lowercase();
        let (sway_amp, space_amp, size_amp) = match lower.as_str() {
            "caoshu" | "kuangcao" => (0.14, 0.16, 0.12),
            "xingshu" | "erwang" => (0.08, 0.11, 0.08),
            "weibei" | "yanti" | "outi" | "kaishu" => (0.025, 0.04, 0.03),
            _ => (0.04, 0.06, 0.04),
        };
        let t = char_idx as f32;
        let phase = ((seed & 0xFFFF) as f32) * 0.001;
        let sway_wave =
            libm::sinf(t * 0.85 + phase) * 0.65 + libm::cosf(t * 1.63 + phase * 1.7) * 0.35;
        let space_wave = libm::cosf(t * 1.12 + phase * 0.7);
        let size_wave = libm::sinf(t * 1.37 + phase * 1.3);
        Self {
            x_sway_px: sway_wave * sway_amp * base_size_px,
            spacing_scale: (1.0 + space_wave * space_amp).clamp(0.84, 1.18),
            size_scale: (1.0 + size_wave * size_amp).clamp(0.88, 1.14),
        }
    }
}
