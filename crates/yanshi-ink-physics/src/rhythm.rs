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
