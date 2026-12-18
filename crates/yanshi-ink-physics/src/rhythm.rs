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

/// V5.0 P1-2：整篇书法智能章法规划请求。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CalligraphySheetRequest {
    pub canvas_w: f32,
    pub canvas_h: f32,
    /// 各列文字（传统竖排自右向左排列：索引 0 为最右列）。
    pub columns_text: Vec<String>,
    /// 书体风格：`erwang` / `yanti` / `outi` / `kuangcao` / `zheng_banqiao`。
    pub style: String,
    /// 四周边距（px，默认按画幅自适应）。
    pub margin: Option<f32>,
    /// 随机种子（确定性章法生成）。
    pub seed: u64,
}

/// V5.0 P1-2：单字章法包围盒与行气/蘸墨节奏建议。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CalligraphyCharBox {
    pub char: String,
    pub col: usize,
    pub row: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub scale: f32,
    pub x_sway_px: f32,
    pub zhuang_ku_phase: String,
    pub dip_before: bool,
}

/// V5.0 P1-2：整篇书法章法规划输出。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CalligraphySheetLayout {
    pub style: String,
    pub column_count: usize,
    pub total_chars: usize,
    pub base_char_size_px: f32,
    pub column_centers_x: Vec<f32>,
    pub chars: Vec<CalligraphyCharBox>,
}

/// V5.0 P1-2：确定性生成传统竖排书法章法布局（右→左列排、自然行气摆动、字号错落、涨枯蘸墨节拍、零重叠包围盒）。
pub fn layout_calligraphy_sheet(req: &CalligraphySheetRequest) -> CalligraphySheetLayout {
    let cw = req.canvas_w.max(128.0);
    let ch = req.canvas_h.max(128.0);
    let margin = req
        .margin
        .unwrap_or_else(|| (cw.min(ch) * 0.08).clamp(24.0, 120.0))
        .clamp(8.0, cw.min(ch) * 0.35);

    let lower = req.style.trim().to_ascii_lowercase();
    let style_norm = match lower.as_str() {
        "yanti" | "颜体" | "颜真卿" => "yanti",
        "outi" | "欧体" | "欧阳询" => "outi",
        "kuangcao" | "caoshu" | "狂草" | "草书" => "kuangcao",
        "zheng_banqiao" | "banqiao" | "郑板桥" | "六分半书" => "zheng_banqiao",
        _ => "erwang",
    };

    let (sway_min, sway_max, scale_amp, dip_cycle) = match style_norm {
        "kuangcao" => (6.0f32, 12.0f32, 0.16f32, 7usize),
        "zheng_banqiao" => (4.5, 10.5, 0.15, 6),
        "erwang" => (4.0, 9.5, 0.13, 8),
        "yanti" => (3.0, 6.0, 0.09, 9),
        _ => (3.0, 5.5, 0.08, 10),
    };

    let col_chars: Vec<Vec<char>> = req
        .columns_text
        .iter()
        .map(|s| s.chars().filter(|c| !c.is_whitespace()).collect())
        .filter(|v: &Vec<char>| !v.is_empty())
        .collect();
    let col_count = col_chars.len();
    if col_count == 0 {
        return CalligraphySheetLayout {
            style: style_norm.to_string(),
            column_count: 0,
            total_chars: 0,
            base_char_size_px: 0.0,
            column_centers_x: Vec::new(),
            chars: Vec::new(),
        };
    }

    let max_rows = col_chars.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let usable_w = (cw - margin * 2.0).max(40.0);
    let usable_h = (ch - margin * 2.0).max(40.0);
    let col_pitch = usable_w / col_count as f32;
    let row_pitch = usable_h / max_rows as f32;
    let base_size = (col_pitch * 0.68).min(row_pitch * 0.78).clamp(16.0, 180.0);
    let max_safe_sway = ((col_pitch - base_size * 1.18) * 0.42).max(sway_min);
    let sway_amp = sway_max.min(max_safe_sway).max(sway_min * 0.85);

    let mut column_centers_x = Vec::with_capacity(col_count);
    let mut chars_out = Vec::new();
    let mut global_idx = 0usize;

    for (col_idx, glyphs) in col_chars.iter().enumerate() {
        let col_cx = cw - margin - col_pitch * (col_idx as f32 + 0.5);
        column_centers_x.push((col_cx * 100.0).round() / 100.0);

        let n = glyphs.len();
        let col_row_pitch = (usable_h / n.max(1) as f32).min(row_pitch * 1.15);
        let mut scales = Vec::with_capacity(n);
        let mut sways = Vec::with_capacity(n);
        let phase_col = ((req
            .seed
            .wrapping_add((col_idx as u64).wrapping_mul(0x9E37_79B9)))
            & 0xFFFF) as f32
            * 0.001;

        for r in 0..n {
            let t = r as f32;
            let raw_wave = libm::sinf(t * 0.92 + phase_col) * 0.68
                + libm::cosf(t * 1.71 + phase_col * 1.37) * 0.32;
            let raw_scale = libm::sinf(t * 1.27 + phase_col * 0.83) * 0.65
                + libm::cosf(t * 2.13 + (col_idx as f32) * 0.9) * 0.35;
            let cycle_pos = global_idx % dip_cycle;
            let cadence_bias = if cycle_pos == 0 {
                0.08
            } else if cycle_pos + 1 == dip_cycle {
                -0.07
            } else {
                0.0
            };
            let sc = (1.0 + raw_scale * scale_amp + cadence_bias).clamp(0.84, 1.16);
            scales.push(sc);
            sways.push(raw_wave * sway_amp);
            global_idx += 1;
        }

        let start_global = global_idx - n;
        let min_gap = (base_size * 0.08).max(2.0);
        let sum_h: f32 = scales.iter().map(|&s| base_size * s).sum::<f32>()
            + min_gap * (n.saturating_sub(1) as f32);
        let fit_mul = if sum_h > usable_h {
            (usable_h - min_gap * (n.saturating_sub(1) as f32)).max(12.0)
                / scales.iter().map(|&s| base_size * s).sum::<f32>().max(1.0)
        } else {
            1.0
        };
        let extra_space = (usable_h - sum_h * fit_mul).max(0.0);
        let gap = min_gap + if n > 1 { extra_space / (n as f32) } else { 0.0 };
        let mut cursor_y = margin
            + if n > 1 {
                (extra_space / (n as f32)) * 0.35
            } else {
                0.0
            };

        for (r, &ch_char) in glyphs.iter().enumerate() {
            let g_idx = start_global + r;
            let cycle_pos = g_idx % dip_cycle;
            let dip_before = cycle_pos == 0;
            let phase_str = if cycle_pos == 0 {
                "saturated"
            } else if cycle_pos * 3 < dip_cycle {
                "moist"
            } else if cycle_pos * 3 < dip_cycle * 2 {
                "semi_dry"
            } else {
                "dry_feibai"
            };
            let sc = scales[r];
            let w = (base_size * sc * fit_mul).min(col_pitch - 4.0).max(8.0);
            let h = (base_size * sc * fit_mul).min(col_row_pitch - 2.0).max(8.0);
            let sway = sways[r];
            let half_col_min = col_cx - col_pitch * 0.5 + 2.0;
            let half_col_max = col_cx + col_pitch * 0.5 - 2.0 - w;
            let x = (col_cx + sway - w * 0.5).clamp(half_col_min, half_col_max.max(half_col_min));
            let y = cursor_y.min((ch - margin - h).max(margin));
            cursor_y = y + h + gap;

            chars_out.push(CalligraphyCharBox {
                char: ch_char.to_string(),
                col: col_idx,
                row: r,
                x: (x * 100.0).round() / 100.0,
                y: (y * 100.0).round() / 100.0,
                w: (w * 100.0).round() / 100.0,
                h: (h * 100.0).round() / 100.0,
                scale: (sc * 1000.0).round() / 1000.0,
                x_sway_px: (sway * 100.0).round() / 100.0,
                zhuang_ku_phase: phase_str.to_string(),
                dip_before,
            });
        }
    }

    CalligraphySheetLayout {
        style: style_norm.to_string(),
        column_count: col_count,
        total_chars: chars_out.len(),
        base_char_size_px: (base_size * 100.0).round() / 100.0,
        column_centers_x,
        chars: chars_out,
    }
}
