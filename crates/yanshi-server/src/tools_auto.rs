//! 期 4 D3：自动模式 `auto_retouch`（Retouch 层工具）。

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{json, Value};
use yanshi_core::{Bbox, ErrorCode, ErrorContext, ObjectType, Result, YanshiError};
use yanshi_render::stats::{image_stats_rgba8, noise_sigma_rgba8, ImageStats, NOISE_KAPPA};

use super::presets::{box_downsample, land_expanded_ops, ExpandedOp, LandedOps};
use super::tools_bitmap::{
    DEFAULT_RAW_EXPOSURE_EV, RAW_DEFAULT_EXPOSURE_NAME, RAW_DEFAULT_WB_NAME,
};
use super::tools_effect::validate_effect;
use super::{document_state, optional_str, write_update_effect, EffectKind, ToolContext};
use crate::timings::Phase;

const EXPOSURE_T_MID: f32 = 0.09;
const EXPOSURE_T_CLIP: f32 = 0.95;
const EXPOSURE_ANCHOR_SATURATED: f32 = 0.98;
const EXPOSURE_ANCHOR_PATCH_RATIO: f32 = 0.90;
const EXPOSURE_ANCHOR_TAIL_MIN: f32 = 0.75;
const EXPOSURE_EV_RANGE: (f32, f32) = (-1.5, 2.0);
const EXPOSURE_EV_NIGHT_MAX: f32 = 1.2;
const EXPOSURE_CLIP_LOW_CONF: f32 = 0.08;

const LEVELS_BLACK_RANGE: (f32, f32) = (0.0, 0.06);
const LEVELS_WHITE_RANGE: (f32, f32) = (0.72, 1.0);

const TONE_SHADOW_TRIGGER: f32 = 0.16;
const TONE_BUDGET: f32 = 0.3;

const WB_RANGE: (f32, f32) = (-0.85, 0.85);
const WB_MIN_CANDIDATES: usize = 100;
const WB_SATURATION_EDGE: f32 = 0.84;
const WB_ANCHOR_MIN_INLIER_RATIO: f32 = 0.5;
const WB_ANCHOR_MAX_SPREAD: f32 = 0.15;

const COLOR_VIBRANCE_TRIGGER: f32 = 0.34;
const COLOR_SATURATION_TRIGGER: f32 = 0.50;
const COLOR_WARM_EXEMPT: f32 = 0.5;
const COLOR_VIBRANCE_COEF: f32 = 1.6;
const COLOR_VIBRANCE_MAX: f32 = 0.5;
const COLOR_VIBRANCE_SKIN_MAX: f32 = 0.3;
const COLOR_SKIN_VIBRANCE: f32 = 0.18;
const DETAIL_SKIN_PORTRAIT: f32 = 0.25;

const DETAIL_E_TARGET: f32 = 0.04;
const DETAIL_R_TARGET: f32 = 0.5;
const DETAIL_CLARITY_RANGE: (f32, f32) = (-0.10, 0.30);
const DETAIL_CLARITY_PORTRAIT_MAX: f32 = 0.08;
const DETAIL_TEXTURE_RANGE: (f32, f32) = (-0.15, 0.25);
const DETAIL_FLAT_E: f32 = 0.001;

const DEHAZE_TRIGGER: f32 = 0.04;
const DEHAZE_COEF: f32 = 1.2;
const DEHAZE_MAX: f32 = 0.15;

const DENOISE_SIGMA_COEF: f32 = 20.0;
const DENOISE_MAX: f32 = 0.8;
const DENOISE_COLOR_COEF: f32 = 1.5;
const DENOISE_DETAIL: f32 = 0.6;
const SHARPEN_BASE: f32 = 0.9;
const SHARPEN_SIGMA_COEF: f32 = 2.2;
const SHARPEN_RANGE: (f32, f32) = (0.25, 0.8);
const SHARPEN_SKIP_SIGMA: f32 = 0.28;
const SHARPEN_NO_SIGMA: f32 = 0.4;

const SCENE_MONOCHROME_S: f32 = 0.045;
const SCENE_STAGE_HUE: f32 = 0.45;
const SCENE_STAGE_P50: f32 = 0.25;
const SCENE_SNOW_P50: f32 = 0.78;
const SCENE_SNOW_CLIP: f32 = 0.03;
const SCENE_NIGHT_P50: f32 = 0.07;
const SCENE_BACKLIT_P5: f32 = 0.05;
const SCENE_BACKLIT_P95: f32 = 0.90;
const SCENE_BACKLIT_P50: (f32, f32) = (0.3, 0.6);

pub(super) const PROXY_MAX_EDGE: u32 = 1024;

const GROUPS: [&str; 8] = [
    "exposure", "levels", "tone", "wb", "curves", "color", "detail", "noise",
];

const LEVELS_BLACK_NEUTRAL: f32 = 0.001;

const TONE_HIGHLIGHT_AESTHETIC_BASE: f32 = 0.25;
const TONE_HIGHLIGHT_CLIP_HIGH: f32 = 0.20;
const TONE_HIGHLIGHT_CLIP_MID: f32 = 0.05;

const CURVES_LIFT_COEF: f32 = 0.40;
const CURVES_LIFT_MAX: f32 = 0.05;
const CURVES_TOP_BASE: f32 = 0.045;
const CURVES_TOP_CLIP_COEF: f32 = 0.40;
const CURVES_TOP_MAX: f32 = 0.20;
const CURVES_CHANNEL_CLIP_GATE: f32 = 0.02;
const CURVES_CHANNEL_TOP_COEF: f32 = 1.1;
const CURVES_CHANNEL_TOP_MAX: f32 = 0.12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Confidence {
    /// 高置信。
    High,
    /// 低置信。
    Low,
}

impl Confidence {
    /// 收缩权重。
    const fn weight(self) -> f32 {
        match self {
            Confidence::High => 1.0,
            Confidence::Low => 0.5,
        }
    }

    /// 响应里的字符串。
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Confidence::High => "high",
            Confidence::Low => "low",
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct SceneFlags {
    /// 单色（S̄ < 0.045）：wb/color 硬跳过的唯一保留情形。
    monochrome: bool,
    /// 舞台（单色相桶 > 0.45 且 p50 < 0.25）。
    stage: bool,
    /// 雪景（p50 > 0.78 且 clip_hi < 3%）。
    snow: bool,
    /// 夜景（p50 < 0.07）。
    night: bool,
    /// 逆光（p5 < 0.05 且 p95 > 0.90 且 p50 ∈ [0.3, 0.6]）。
    backlit: bool,
}

impl SceneFlags {
    /// 响应里的旗标名表（按固定顺序，确定性输出）。
    fn names(&self) -> Vec<&'static str> {
        let mut names = Vec::new();
        if self.monochrome {
            names.push("monochrome");
        }
        if self.stage {
            names.push("stage");
        }
        if self.snow {
            names.push("snow");
        }
        if self.night {
            names.push("night");
        }
        if self.backlit {
            names.push("backlit");
        }
        names
    }
}

struct EstimateInputs<'a> {
    /// 代理图统计。
    stats: &'a ImageStats,
    /// 全分辨率噪声 σ̂（0–1）；图像过小 ⇒ None。
    noise_sigma: Option<f32>,
    /// RAW ISO 先验（非 RAW 或无记录 ⇒ None）。
    iso: Option<u32>,
}

struct PlannedObject {
    /// 组名（8 组之一）。
    group: &'static str,
    /// 确定性对象 id（`auto_<group>` 或多对象组的 `auto_<type>`）。
    object_id: String,
    /// 对象中文名（落成时的 `name`）。
    label: String,
    /// `"adjustment"` 或 `"filter"`（`ExpandedOp.kind` 用）。
    kind: &'static str,
    /// 内核类型名。
    type_name: &'static str,
    /// 参数（收缩后、强度缩放前）。
    params: Value,
    /// 置信。
    confidence: Confidence,
    /// 估计依据（必须点名数字与收缩/跳过原因，不许空话）。
    rationale: String,
}

struct SkippedEntry {
    /// 组名。
    group: &'static str,
    /// 本会用的对象 id（确定性 id，纵使未落成也点名）。
    object_id: String,
    /// 跳过原因（非空）。
    reason: String,
}

struct AutoPlan {
    /// 计划对象（按落成顺序：曝光→色阶→影调→白平衡→色彩→细节→降噪）。
    objects: Vec<PlannedObject>,
    /// 跳过项。
    skipped: Vec<SkippedEntry>,
    /// 场景旗标。
    scene: SceneFlags,
}

fn dominant_hue(stats: &ImageStats) -> (usize, f32) {
    stats.hue_histogram.iter().enumerate().fold(
        (0usize, 0.0f32),
        |(best_bucket, best), (bucket, share)| {
            if *share > best {
                (bucket, *share)
            } else {
                (best_bucket, best)
            }
        },
    )
}

pub(super) fn classify_scene(stats: &ImageStats) -> SceneFlags {
    let p50 = stats.luma_p50 as f32 / 255.0;
    let p5 = stats.luma_p5 as f32 / 255.0;
    let p95 = stats.luma_p95 as f32 / 255.0;
    let (_, max_hue_share) = dominant_hue(stats);
    SceneFlags {
        monochrome: stats.mean_saturation < SCENE_MONOCHROME_S,
        stage: max_hue_share > SCENE_STAGE_HUE && p50 < SCENE_STAGE_P50,
        snow: p50 > SCENE_SNOW_P50 && stats.clip_high_ratio < SCENE_SNOW_CLIP,
        night: p50 < SCENE_NIGHT_P50,
        backlit: p5 < SCENE_BACKLIT_P5
            && p95 > SCENE_BACKLIT_P95
            && p50 >= SCENE_BACKLIT_P50.0
            && p50 <= SCENE_BACKLIT_P50.1,
    }
}

fn clamp(value: f32, range: (f32, f32)) -> f32 {
    value.clamp(range.0, range.1)
}

fn shrink(estimate: f32, neutral: f32, weight: f32) -> f32 {
    weight * estimate + (1.0 - weight) * neutral
}

fn estimate_exposure(stats: &ImageStats, scene: &SceneFlags) -> (f32, Confidence, String, f32) {
    let mut t_mid = EXPOSURE_T_MID;
    let mut target_note = String::new();
    if scene.night {
        t_mid = 0.08;
        target_note = "夜景目标 0.08".to_owned();
    } else if scene.snow {
        t_mid = 0.18;
        target_note = "雪景目标 0.18".to_owned();
    } else if scene.stage {
        t_mid = EXPOSURE_T_MID * 0.9;
        target_note = "舞台目标 ×0.9 保守".to_owned();
    }
    let p50 = stats.linear_p50;
    let p995 = stats.linear_p995;
    let (anchor, anchor_name) = if p995 >= EXPOSURE_ANCHOR_SATURATED {
        if stats.linear_p99 < EXPOSURE_ANCHOR_SATURATED {
            (stats.linear_p99, "P99（P99.5 已触顶回退）")
        } else {
            (stats.linear_p95, "P95（P99.5/P99 皆触顶回退）")
        }
    } else if stats.linear_p99 < EXPOSURE_ANCHOR_PATCH_RATIO * p995
        && stats.linear_p99 >= EXPOSURE_ANCHOR_TAIL_MIN * p995
    {
        (stats.linear_p99, "P99（顶部亮斑孤立，P99.5 失代表性）")
    } else {
        (p995, "P99.5")
    };
    let mid_ratio = if p50 > 0.0 {
        t_mid / p50
    } else {
        f32::INFINITY
    };
    let clip_ratio = if anchor > 0.0 {
        EXPOSURE_T_CLIP / anchor
    } else {
        f32::INFINITY
    };
    let binding = if mid_ratio <= clip_ratio {
        "中位分支"
    } else {
        "高光护栏分支"
    };
    let mut ev = clamp(mid_ratio.min(clip_ratio).log2(), EXPOSURE_EV_RANGE);
    if scene.night {
        ev = ev.min(EXPOSURE_EV_NIGHT_MAX);
    }
    let confidence = if stats.clip_high_ratio > EXPOSURE_CLIP_LOW_CONF || p50 <= 0.0 || p995 <= 0.0
    {
        Confidence::Low
    } else {
        Confidence::High
    };
    let mut transfer = 0.0f32;
    if scene.backlit {
        let halved = ev * 0.5;
        transfer = (ev - halved) / 3.0;
        ev = halved;
    }
    let shrunk = shrink(ev, 0.0, confidence.weight());
    let rationale = format!(
        "线性 P50={p50:.4}、P99.5={p995:.4}（护栏锚 {anchor_name}={anchor:.4}），目标中位 {t_mid}（{target_note}）\
         + 高光护栏 {}，取小者（{}）⇒ ΔEV={ev:.3}；置信 {}（clip_hi={:.3}）\
         ⇒ 权重 {} 收缩后 {shrunk:.3}{}",
        EXPOSURE_T_CLIP,
        binding,
        confidence.as_str(),
        stats.clip_high_ratio,
        confidence.weight(),
        if scene.backlit {
            format!("；逆光：曝光减半，差额 1/3 转影调（+{transfer:.3}）")
        } else {
            String::new()
        },
    );
    (shrunk, confidence, rationale, transfer)
}

fn estimate_levels(
    stats: &ImageStats,
    ev: f32,
    confidence: Confidence,
) -> Option<(f32, f32, bool, String)> {
    use yanshi_render::color::srgb_encode_extended;
    let scale = 2.0f32.powf(ev);
    let black_raw = scale * stats.linear_p01;
    let white_raw = scale * stats.linear_p998;
    let black = clamp(black_raw, LEVELS_BLACK_RANGE);
    let white = clamp(white_raw, LEVELS_WHITE_RANGE);
    let white_pinned = white_raw >= 0.995;
    let black_neutral = black_raw <= LEVELS_BLACK_NEUTRAL;
    if black_neutral && white_pinned {
        return None;
    }
    let black_final = if black_neutral { 0.0 } else { black };
    let white_final = if white_pinned { 1.0 } else { white };
    let shrunk_black = shrink(black_final, 0.0, confidence.weight());
    let shrunk_white = shrink(white_final, 1.0, confidence.weight());
    let black_out = srgb_encode_extended(shrunk_black);
    let white_out = srgb_encode_extended(shrunk_white);
    let rationale = format!(
        "曝光缩放 ×{scale:.3} 后线性 p0.1={black_raw:.4}、p99.8={white_raw:.4}，\
         钳制黑 [{:.2}, {:.2}]、白 [{:.2}, {:.2}] ⇒ 线性黑 {black_final:.4}、白 {white_final:.4}\
         （白点 ≥0.995 时钉 1.0、黑点 ≤0.001 时钉 0；置信 {} 权重 {}）⇒ 发显示黑 {black_out:.4}、白 {white_out:.4}",
        LEVELS_BLACK_RANGE.0,
        LEVELS_BLACK_RANGE.1,
        LEVELS_WHITE_RANGE.0,
        LEVELS_WHITE_RANGE.1,
        confidence.as_str(),
        confidence.weight(),
    );
    Some((black_out, white_out, white_pinned, rationale))
}

struct CurvesEstimate {
    /// RGB S 曲线 5 个控制点（[x, y]）。
    rgb_points: [[f32; 2]; 5],
    /// 逐通道顶端曲线：(通道名，顶端下拉 D)。
    channel_curves: Vec<(&'static str, f32)>,
    /// 估值说明（点名 L/C 的统计来源与数值）。
    rationale: String,
}

fn estimate_curves(stats: &ImageStats) -> CurvesEstimate {
    use yanshi_render::color::srgb_encode_extended;
    let p25_pre = srgb_encode_extended(stats.linear_p25);
    let lift = clamp(CURVES_LIFT_COEF * p25_pre, (0.0, CURVES_LIFT_MAX));
    let top = clamp(
        CURVES_TOP_BASE + CURVES_TOP_CLIP_COEF * stats.clip_high_ratio.sqrt(),
        (0.0, CURVES_TOP_MAX),
    );
    let rgb_points = [
        [0.0, 0.0],
        [0.25, 0.25 + lift],
        [0.5, 0.5 + 0.5 * lift - 0.1 * top],
        [0.75, 0.75 - 0.4 * top],
        [1.0, 1.0 - top],
    ];
    let mut channel_curves = Vec::new();
    for (channel, clip_c) in [
        ("r", stats.channel_clip_high[0]),
        ("b", stats.channel_clip_high[2]),
    ] {
        if clip_c > CURVES_CHANNEL_CLIP_GATE {
            channel_curves.push((
                channel,
                (CURVES_CHANNEL_TOP_COEF * clip_c).min(CURVES_CHANNEL_TOP_MAX),
            ));
        }
    }
    let channel_note = if channel_curves.is_empty() {
        "逐通道顶端：各通道 clip ≤ 0.02，不发".to_owned()
    } else {
        channel_curves
            .iter()
            .map(|(ch, d)| format!("{ch} 顶 −{d:.3}"))
            .collect::<Vec<_>>()
            .join("、")
    };
    let rationale = format!(
        "曝光前显示 p25={p25_pre:.3} ⇒ 暗 lift L={lift:.3}；clip_hi={:.3} ⇒ 顶压 C={top:.3}；{channel_note}",
        stats.clip_high_ratio,
    );
    CurvesEstimate {
        rgb_points,
        channel_curves,
        rationale,
    }
}

fn estimate_tone(
    stats: &ImageStats,
    ev: f32,
    backlit_transfer: f32,
    scene: &SceneFlags,
    confidence: Confidence,
) -> (f32, f32, String) {
    use yanshi_render::color::srgb_encode_extended;
    let p25_pre = srgb_encode_extended(stats.linear_p25);
    let mut shadows = clamp(
        (TONE_SHADOW_TRIGGER - p25_pre) / TONE_SHADOW_TRIGGER,
        (0.0, 1.0),
    ) * TONE_BUDGET;
    shadows = (shadows + backlit_transfer).min(TONE_BUDGET);
    let highlights = if scene.night {
        0.0
    } else {
        let clip_extra = if stats.clip_high_ratio > 0.02 {
            TONE_HIGHLIGHT_CLIP_HIGH
        } else if stats.clip_high_ratio > 0.005 {
            TONE_HIGHLIGHT_CLIP_MID
        } else {
            0.0
        };
        -TONE_HIGHLIGHT_AESTHETIC_BASE - clip_extra
    };
    let shrunk_shadows = shrink(shadows, 0.0, confidence.weight());
    let shrunk_highlights = shrink(highlights, 0.0, confidence.weight());
    let rationale = format!(
        "曝光前显示 p25={p25_pre:.3}（触发点 {}；曝光 ev={ev:.2} 不参与触发，p3b-2 解耦）⇒ shadows={shadows:.3}\
         （逆光转移 +{backlit_transfer:.3}，预算 ±{}）；审美压基底 −{} + clip_hi={:.3} 附加 ⇒ highlights={highlights:.3}\
         （夜景归零）；置信 {} 权重 {}",
        TONE_SHADOW_TRIGGER,
        TONE_BUDGET,
        TONE_HIGHLIGHT_AESTHETIC_BASE,
        stats.clip_high_ratio,
        confidence.as_str(),
        confidence.weight(),
    );
    (shrunk_shadows, shrunk_highlights, rationale)
}

fn invert_wb_gains(target: [f32; 3]) -> (f32, f32) {
    let (gr, gg, gb) = (target[0], target[1], target[2]);
    let rho = gr / gb;
    let temperature = (rho - 1.0) / (0.35 * (rho + 1.0));
    let s = gg / (gr * gb).sqrt();
    let tint = (1.0 - s) / (0.15 * (1.0 + s));
    (clamp(temperature, WB_RANGE), clamp(tint, WB_RANGE))
}

pub(super) enum WbOutcome {
    /// 落成：(temperature, tint, confidence, rationale)。
    Applied(f32, f32, Confidence, String),
    /// 跳过整组：reason 点名门编号与事实数值。
    Skipped(String),
}

fn wb_gains_from_anchor_chroma(chroma_median: [f32; 2]) -> [f32; 3] {
    let (u, v) = (chroma_median[0], chroma_median[1]);
    [
        ((v - 2.0 * u) / 3.0).exp(),
        ((u + v) / 3.0).exp(),
        ((u - 2.0 * v) / 3.0).exp(),
    ]
}

pub(super) fn estimate_wb(stats: &ImageStats, scene: &SceneFlags) -> WbOutcome {
    if scene.monochrome {
        return WbOutcome::Skipped("单色画面，白平衡无物理意义".to_owned());
    }
    if stats.wb_anchor_count == 0 {
        return WbOutcome::Skipped(format!(
            "wb_no_neutral_anchor：信号带 [{:.2}, {:.2}] 内 {} 像素、过 Planck 门者 0，锚点集为空，白平衡整组跳过",
            stats.wb_anchor_luma_band.0,
            stats.wb_anchor_luma_band.1,
            stats.wb_anchor_band_count
        ));
    }
    let gains = wb_gains_from_anchor_chroma(stats.wb_anchor_chroma_median);
    let (temperature, tint) = invert_wb_gains(gains);
    let t_saturated = temperature.abs() >= WB_SATURATION_EDGE;
    let ti_saturated = tint.abs() >= WB_SATURATION_EDGE;
    let saturated = t_saturated || ti_saturated;
    let small = stats.wb_anchor_count < WB_MIN_CANDIDATES;
    let low_inlier = stats.wb_anchor_inlier_ratio < WB_ANCHOR_MIN_INLIER_RATIO;
    let wide_spread = stats.wb_anchor_chroma_spread > WB_ANCHOR_MAX_SPREAD;
    let quality_low = small || low_inlier || wide_spread;
    if saturated && quality_low {
        let saturated_axes = match (t_saturated, ti_saturated) {
            (true, true) => "T 轴与 Ti 轴均",
            (true, false) => "T 轴",
            (false, true) => "Ti 轴",
            (false, false) => unreachable!(),
        };
        return WbOutcome::Skipped(format!(
            "锚点质量低（锚点数 {}（门 {}）、召回率 {:.3}（门 {}）、散布 {:.3}（门 {}））且反解 (T, Ti)=({:.3}, {:.3}) {saturated_axes}顶到钳制边（G2），白平衡整组跳过",
            stats.wb_anchor_count,
            WB_MIN_CANDIDATES,
            stats.wb_anchor_inlier_ratio,
            WB_ANCHOR_MIN_INLIER_RATIO,
            stats.wb_anchor_chroma_spread,
            WB_ANCHOR_MAX_SPREAD,
            temperature,
            tint
        ));
    }
    let confidence = if quality_low || saturated {
        Confidence::Low
    } else {
        Confidence::High
    };
    let mut weight_t = 1.0f32;
    let mut weight_ti = 1.0f32;
    if t_saturated {
        weight_t = weight_t.min(0.25);
    }
    if ti_saturated {
        weight_ti = weight_ti.min(0.25);
    }
    if quality_low {
        weight_t = weight_t.min(0.5);
        weight_ti = weight_ti.min(0.5);
    }
    let mut guard_note = String::new();
    if saturated {
        let saturated_desc = match (t_saturated, ti_saturated) {
            (true, true) => "T 轴与 Ti 轴均顶到钳制边，强制 low、权重 0.25（两轴各）",
            (true, false) => "T 轴顶到钳制边，强制 low、T 轴权重 0.25，Ti 轴不受影响",
            (false, true) => "Ti 轴顶到钳制边，强制 low、Ti 轴权重 0.25，T 轴不受影响",
            (false, false) => unreachable!(),
        };
        guard_note = format!(
            "；G2：反解 (T, Ti)=({:.3}, {:.3}) {saturated_desc}",
            temperature, tint
        );
    } else if quality_low {
        guard_note = format!(
            "；锚点质量低（锚点数 {}、召回率 {:.3}、散布 {:.3}），强制 low、权重 0.5",
            stats.wb_anchor_count, stats.wb_anchor_inlier_ratio, stats.wb_anchor_chroma_spread
        );
    }
    let mut scene_note = String::new();
    if scene.stage {
        let stage_weight = if quality_low { 0.2 } else { 0.5 };
        weight_t = weight_t.min(stage_weight);
        weight_ti = weight_ti.min(stage_weight);
        scene_note = if guard_note.is_empty() {
            format!("；舞台场景收缩权重 {weight_t}")
        } else if (weight_t - weight_ti).abs() < f32::EPSILON {
            format!("；舞台场景收缩权重 {stage_weight}，与护栏取更小者 ⇒ {weight_t}")
        } else {
            format!(
                "；舞台场景收缩权重 {stage_weight}，与护栏取更小者 ⇒ T {weight_t} / Ti {weight_ti}"
            )
        };
    }
    let shrunk_t = shrink(temperature, 0.0, weight_t);
    let shrunk_ti = shrink(tint, 0.0, weight_ti);
    let rationale = format!(
        "显影后残余色偏：信号带 [{:.2}, {:.2}] 内 {} 像素，过 Planck 门锚点 {} 像素（召回率 {:.3}），锚点色度中位 (u, v)=({:.3}, {:.3})、散布 {:.3} ⇒ 目标增益 [{:.3}, {:.3}, {:.3}] ⇒ (T, Ti)=({temperature:.3}, {tint:.3})（分轴反解：T 由 R/B 比、Ti 由 G/√(RB) 比，各轴独立）；置信 {} ⇒ 权重 T {weight_t} / Ti {weight_ti} 收缩后 ({shrunk_t:.3}, {shrunk_ti:.3}){guard_note}{scene_note}；RAW 机内白平衡已在显影时施加，本组只纠残余偏色",
        stats.wb_anchor_luma_band.0,
        stats.wb_anchor_luma_band.1,
        stats.wb_anchor_band_count,
        stats.wb_anchor_count,
        stats.wb_anchor_inlier_ratio,
        stats.wb_anchor_chroma_median[0],
        stats.wb_anchor_chroma_median[1],
        stats.wb_anchor_chroma_spread,
        gains[0],
        gains[1],
        gains[2],
        confidence.as_str(),
    );
    WbOutcome::Applied(shrunk_t, shrunk_ti, confidence, rationale)
}

fn estimate_color(stats: &ImageStats, scene: &SceneFlags) -> (f32, f32, String) {
    let mean_s = stats.mean_saturation;
    let mut vibrance = 0.0f32;
    let mut saturation = 1.0f32;
    let mut branch = "甜点带 [0.34, 0.50]，不动";
    if mean_s < COLOR_VIBRANCE_TRIGGER {
        let max = if stats.skin_proxy_ratio > COLOR_SKIN_VIBRANCE {
            COLOR_VIBRANCE_SKIN_MAX
        } else {
            COLOR_VIBRANCE_MAX
        };
        vibrance = clamp(
            (COLOR_VIBRANCE_TRIGGER - mean_s) * COLOR_VIBRANCE_COEF,
            (0.0, max),
        );
        branch = "S̄ < 0.34 ⇒ vibrance 优先";
    } else if mean_s > COLOR_SATURATION_TRIGGER {
        let warm_share: f32 =
            stats.hue_histogram[0..6].iter().sum::<f32>() + stats.hue_histogram[35];
        if warm_share > COLOR_WARM_EXEMPT {
            branch = "S̄ > 0.50 但暖调占多数 ⇒ 暖调豁免，saturation 不动";
        } else {
            saturation = 1.0 + clamp((0.46 - mean_s) * 0.8, (-0.3, 0.0));
            branch = "S̄ > 0.50 ⇒ saturation 回落（乘子口径，1.0 = 恒等）";
        }
    }
    let weight = if scene.stage { 0.5 } else { 1.0 };
    let shrunk_v = shrink(vibrance, 0.0, weight);
    let shrunk_s = shrink(saturation, 1.0, weight);
    let rationale = format!(
        "S̄={mean_s:.3}（{branch}；肤色代理 {:.3}）⇒ vibrance={vibrance:.3}、\
         saturation={saturation:.3}；舞台收缩权重 {weight} ⇒ \
         ({shrunk_v:.3}, {shrunk_s:.3})",
        stats.skin_proxy_ratio,
    );
    (shrunk_v, shrunk_s, rationale)
}

fn estimate_detail(
    stats: &ImageStats,
    scene: &SceneFlags,
) -> (Option<f32>, Option<f32>, f32, String) {
    let flat = stats.micro_contrast < DETAIL_FLAT_E;
    let mut clarity = None;
    let mut texture = None;
    if !flat {
        let mut clarity_raw = clamp(
            (DETAIL_E_TARGET - stats.micro_contrast) / DETAIL_E_TARGET * 0.5,
            DETAIL_CLARITY_RANGE,
        );
        let mut texture_raw = clamp(
            (DETAIL_R_TARGET - stats.hf_ratio) / DETAIL_R_TARGET * 0.5,
            DETAIL_TEXTURE_RANGE,
        );
        if stats.skin_proxy_ratio > DETAIL_SKIN_PORTRAIT {
            clarity_raw = clarity_raw.min(DETAIL_CLARITY_PORTRAIT_MAX);
            texture_raw = texture_raw.min(0.0);
        }
        clarity = Some(shrink(clarity_raw, 0.0, Confidence::Low.weight()));
        texture = Some(shrink(texture_raw, 0.0, Confidence::Low.weight()));
    }
    let _ = scene;
    let dehaze = if stats.dark_mean <= DEHAZE_TRIGGER {
        0.0
    } else {
        clamp(
            (stats.dark_mean - DEHAZE_TRIGGER) * DEHAZE_COEF,
            (0.0, DEHAZE_MAX),
        )
    };
    let rationale = format!(
        "微对比 E={:.4}（目标 E*={}，未标定初值）⇒ clarity={}；高频比 R={:.3}\
         （目标 R*={}，未标定初值）⇒ texture={}；细节置信恒低 ⇒ 权重 0.5；\
         暗通道均值 {:.3}（p10 {:.3}）⇒ dehaze={:.3}（触发点 {}，上限 {}）{}",
        stats.micro_contrast,
        DETAIL_E_TARGET,
        clarity.map_or("跳过（画面近乎平坦）".to_owned(), |value| format!(
            "{value:.3}"
        )),
        stats.hf_ratio,
        DETAIL_R_TARGET,
        texture.map_or("跳过（画面近乎平坦）".to_owned(), |value| format!(
            "{value:.3}"
        )),
        stats.dark_mean,
        stats.dark_p10,
        dehaze,
        DEHAZE_TRIGGER,
        DEHAZE_MAX,
        if flat {
            "；画面近乎平坦，clarity/texture 跳过"
        } else {
            ""
        },
    );
    (clarity, texture, dehaze, rationale)
}

struct DenoiseEstimate {
    /// 主量。
    luminance: f32,
    /// 模式常数（不随强度缩放）。
    detail: f32,
    /// 派生量（luminance × 系数）。
    color: f32,
}

struct SharpenEstimate {
    /// 锐化量。
    amount: f32,
    /// 半径（模式常数，不随强度缩放）。
    radius: i64,
}

fn estimate_noise(
    inputs: &EstimateInputs,
    scene: &SceneFlags,
) -> (Option<DenoiseEstimate>, Option<SharpenEstimate>, String) {
    let sigma = inputs.noise_sigma;
    let mut iso = inputs.iso;
    if scene.night {
        iso = iso.map(|value| value.saturating_mul(2));
    }
    let mut confidence_note = String::new();
    let luminance: Option<f32> = match sigma {
        Some(value) => {
            let mut base = clamp(value * DENOISE_SIGMA_COEF, (0.0, DENOISE_MAX));
            if let Some(iso_value) = iso {
                if iso_value >= 3200 {
                    base = base.max(0.45);
                } else if iso_value >= 1600 {
                    base = base.max(0.32);
                } else if iso_value <= 400 {
                    base = base.min(0.25);
                }
            }
            Some(base)
        }
        None => {
            confidence_note = "（σ̂ 缺失，ISO 先验估计，置信低）".to_owned();
            match iso {
                Some(value) if value >= 3200 => Some(0.45),
                Some(value) if value >= 1600 => Some(0.32),
                Some(value) if value <= 400 => Some(0.10),
                Some(_) => Some(0.20),
                None => None,
            }
        }
    };
    let denoise = luminance.map(|lum| DenoiseEstimate {
        luminance: lum,
        detail: DENOISE_DETAIL,
        color: (lum * DENOISE_COLOR_COEF).min(1.0),
    });
    let sharpen = match sigma {
        Some(value) if value > SHARPEN_SKIP_SIGMA => None,
        Some(value) => Some(SharpenEstimate {
            amount: clamp(SHARPEN_BASE - value * SHARPEN_SIGMA_COEF, SHARPEN_RANGE),
            radius: 1,
        }),
        None => Some(SharpenEstimate {
            amount: SHARPEN_NO_SIGMA,
            radius: 1,
        }),
    };
    let night_clause = if scene.night {
        "（夜景档位 ×2）"
    } else {
        ""
    };
    let rationale = format!(
        "σ̂={}、ISO={}{}⇒ 降噪 luminance={}、color=×{}、detail={}（模式常数）；\
         锐化={}{}",
        sigma.map_or("缺失".to_owned(), |value| format!("{value:.4}")),
        iso.map_or("未知".to_owned(), |value| value.to_string()),
        night_clause,
        denoise
            .as_ref()
            .map_or("跳过".to_owned(), |d| format!("{:.3}", d.luminance)),
        DENOISE_COLOR_COEF,
        DENOISE_DETAIL,
        sharpen
            .as_ref()
            .map_or("跳过（σ̂ > 0.28）".to_owned(), |s| format!(
                "amount {:.3}、radius {}",
                s.amount, s.radius
            )),
        confidence_note,
    );
    (denoise, sharpen, rationale)
}

fn scale_params(type_name: &str, params: &mut Value, strength: f32) {
    let Some(map) = params.as_object_mut() else {
        return;
    };
    if type_name == "curves" {
        if let Some(Value::Array(points)) = map.get_mut("points") {
            for point in points.iter_mut() {
                if let Value::Array(pair) = point {
                    if pair.len() == 2 {
                        if let (Some(x), Some(y)) = (pair[0].as_f64(), pair[1].as_f64()) {
                            pair[1] = json!(x + (y - x) * (strength as f64));
                        }
                    }
                }
            }
        }
        return;
    }
    let neutral = |key: &str| -> f32 {
        match (type_name, key) {
            ("levels", "white") | ("levels", "gamma") | ("saturation", "amount") => 1.0,
            ("denoise", "detail") | ("sharpen", "radius") => f32::NAN,
            _ => 0.0,
        }
    };
    for (key, value) in map.iter_mut() {
        let Some(number) = value.as_f64() else {
            continue;
        };
        let base = neutral(key);
        if base.is_nan() {
            continue;
        }
        *value = json!((base as f64) + (number - (base as f64)) * (strength as f64));
    }
}

fn plan_auto(inputs: &EstimateInputs, requested: &[String]) -> AutoPlan {
    let stats = inputs.stats;
    let scene = classify_scene(stats);
    let mut objects: Vec<PlannedObject> = Vec::new();
    let mut skipped: Vec<SkippedEntry> = Vec::new();
    let want = |group: &str| requested.iter().any(|name| name == group);
    let skip_unrequested =
        |group: &'static str, object_id: &str, skipped: &mut Vec<SkippedEntry>| {
            skipped.push(SkippedEntry {
                group,
                object_id: object_id.to_owned(),
                reason: "未请求（不在 groups 白名单内）".to_owned(),
            });
        };

    let (ev, ev_confidence, ev_rationale, transfer) = estimate_exposure(stats, &scene);
    if want("exposure") {
        if ev == 0.0 {
            skipped.push(SkippedEntry {
                group: "exposure",
                object_id: "auto_exposure".to_owned(),
                reason: "曝光估计为 0，已在目标中位".to_owned(),
            });
        } else {
            objects.push(PlannedObject {
                group: "exposure",
                object_id: "auto_exposure".to_owned(),
                label: "自动基线 · 曝光".to_owned(),
                kind: "adjustment",
                type_name: "exposure",
                params: json!({"ev": ev}),
                confidence: ev_confidence,
                rationale: ev_rationale,
            });
        }
    } else {
        skip_unrequested("exposure", "auto_exposure", &mut skipped);
    }

    if want("levels") {
        match estimate_levels(stats, ev, ev_confidence) {
            Some((black, white, _, rationale)) => objects.push(PlannedObject {
                group: "levels",
                object_id: "auto_levels".to_owned(),
                label: "自动基线 · 色阶".to_owned(),
                kind: "adjustment",
                type_name: "levels",
                params: json!({"black": black, "white": white, "gamma": 1.0}),
                confidence: ev_confidence,
                rationale,
            }),
            None => skipped.push(SkippedEntry {
                group: "levels",
                object_id: "auto_levels".to_owned(),
                reason: "黑点 ≤0.001 且白点 ≥0.995，色阶已在中性位".to_owned(),
            }),
        }
    } else {
        skip_unrequested("levels", "auto_levels", &mut skipped);
    }

    let (shadows, highlights, tone_rationale) =
        estimate_tone(stats, ev, transfer, &scene, ev_confidence);
    if want("tone") {
        if shadows == 0.0 && highlights == 0.0 {
            skipped.push(SkippedEntry {
                group: "tone",
                object_id: "auto_tone".to_owned(),
                reason: "shadows 与 highlights 估计皆为 0，影调已在中性位".to_owned(),
            });
        } else {
            objects.push(PlannedObject {
                group: "tone",
                object_id: "auto_tone".to_owned(),
                label: "自动基线 · 影调".to_owned(),
                kind: "adjustment",
                type_name: "shadows_highlights",
                params: json!({"shadows": shadows, "highlights": highlights}),
                confidence: ev_confidence,
                rationale: tone_rationale,
            });
        }
    } else {
        skip_unrequested("tone", "auto_tone", &mut skipped);
    }

    if want("wb") {
        match estimate_wb(stats, &scene) {
            WbOutcome::Applied(temperature, tint, confidence, rationale)
                if temperature != 0.0 || tint != 0.0 =>
            {
                objects.push(PlannedObject {
                    group: "wb",
                    object_id: "auto_white_balance".to_owned(),
                    label: "自动基线 · 白平衡".to_owned(),
                    kind: "adjustment",
                    type_name: "white_balance",
                    params: json!({"temperature": temperature, "tint": tint}),
                    confidence,
                    rationale,
                })
            }
            WbOutcome::Applied(_, _, _, _) => skipped.push(SkippedEntry {
                group: "wb",
                object_id: "auto_white_balance".to_owned(),
                reason: "白平衡估计为 (0, 0)，已无残余偏色".to_owned(),
            }),
            WbOutcome::Skipped(reason) => skipped.push(SkippedEntry {
                group: "wb",
                object_id: "auto_white_balance".to_owned(),
                reason,
            }),
        }
    } else {
        skip_unrequested("wb", "auto_white_balance", &mut skipped);
    }

    if want("curves") {
        let curves = estimate_curves(stats);
        objects.push(PlannedObject {
            group: "curves",
            object_id: "auto_curves".to_owned(),
            label: "自动基线 · 曲线".to_owned(),
            kind: "adjustment",
            type_name: "curves",
            params: json!({"channel": "rgb", "points": curves.rgb_points}),
            confidence: ev_confidence,
            rationale: curves.rationale.clone(),
        });
        for (channel, top) in curves.channel_curves {
            objects.push(PlannedObject {
                group: "curves",
                object_id: format!("auto_curves_{channel}"),
                label: format!("自动基线 · 曲线 · {channel} 通道"),
                kind: "adjustment",
                type_name: "curves",
                params: json!({"channel": channel, "points": [[0.0, 0.0], [0.75, 0.75], [1.0, 1.0 - top]]}),
                confidence: ev_confidence,
                rationale: curves.rationale.clone(),
            });
        }
    } else {
        skip_unrequested("curves", "auto_curves", &mut skipped);
    }

    if want("color") {
        if scene.monochrome {
            for (object_id, _) in [
                ("auto_vibrance", "vibrance"),
                ("auto_saturation", "saturation"),
            ] {
                skipped.push(SkippedEntry {
                    group: "color",
                    object_id: object_id.to_owned(),
                    reason: "单色画面，色彩调整无物理意义".to_owned(),
                });
            }
        } else {
            let (vibrance, saturation, rationale) = estimate_color(stats, &scene);
            if vibrance != 0.0 {
                objects.push(PlannedObject {
                    group: "color",
                    object_id: "auto_vibrance".to_owned(),
                    label: "自动基线 · 色彩 · vibrance".to_owned(),
                    kind: "adjustment",
                    type_name: "vibrance",
                    params: json!({"amount": vibrance}),
                    confidence: Confidence::High,
                    rationale: rationale.clone(),
                });
            } else {
                skipped.push(SkippedEntry {
                    group: "color",
                    object_id: "auto_vibrance".to_owned(),
                    reason: "vibrance 估计为 0（甜点带或已达目标）".to_owned(),
                });
            }
            if saturation != 1.0 {
                objects.push(PlannedObject {
                    group: "color",
                    object_id: "auto_saturation".to_owned(),
                    label: "自动基线 · 色彩 · saturation".to_owned(),
                    kind: "adjustment",
                    type_name: "saturation",
                    params: json!({"amount": saturation}),
                    confidence: Confidence::High,
                    rationale,
                });
            } else {
                skipped.push(SkippedEntry {
                    group: "color",
                    object_id: "auto_saturation".to_owned(),
                    reason: "saturation 已在恒等位 1.0".to_owned(),
                });
            }
        }
    } else {
        skip_unrequested("color", "auto_vibrance", &mut skipped);
        skip_unrequested("color", "auto_saturation", &mut skipped);
    }

    if want("detail") {
        let (clarity, texture, dehaze, rationale) = estimate_detail(stats, &scene);
        match clarity {
            Some(value) if value != 0.0 => objects.push(PlannedObject {
                group: "detail",
                object_id: "auto_clarity".to_owned(),
                label: "自动基线 · 细节 · clarity".to_owned(),
                kind: "adjustment",
                type_name: "clarity",
                params: json!({"amount": value}),
                confidence: Confidence::Low,
                rationale: rationale.clone(),
            }),
            Some(_) => skipped.push(SkippedEntry {
                group: "detail",
                object_id: "auto_clarity".to_owned(),
                reason: "clarity 估计为 0（微对比量恰在目标）".to_owned(),
            }),
            None => skipped.push(SkippedEntry {
                group: "detail",
                object_id: "auto_clarity".to_owned(),
                reason: "微对比量近零，画面近乎平坦".to_owned(),
            }),
        }
        match texture {
            Some(value) if value != 0.0 => objects.push(PlannedObject {
                group: "detail",
                object_id: "auto_texture".to_owned(),
                label: "自动基线 · 细节 · texture".to_owned(),
                kind: "adjustment",
                type_name: "texture",
                params: json!({"amount": value}),
                confidence: Confidence::Low,
                rationale: rationale.clone(),
            }),
            Some(_) => skipped.push(SkippedEntry {
                group: "detail",
                object_id: "auto_texture".to_owned(),
                reason: "texture 估计为 0（高频比恰在目标）".to_owned(),
            }),
            None => skipped.push(SkippedEntry {
                group: "detail",
                object_id: "auto_texture".to_owned(),
                reason: "微对比量近零，画面近乎平坦".to_owned(),
            }),
        }
        if dehaze > 0.0 {
            objects.push(PlannedObject {
                group: "detail",
                object_id: "auto_dehaze".to_owned(),
                label: "自动基线 · 细节 · dehaze".to_owned(),
                kind: "adjustment",
                type_name: "dehaze",
                params: json!({"amount": dehaze}),
                confidence: Confidence::High,
                rationale,
            });
        } else {
            skipped.push(SkippedEntry {
                group: "detail",
                object_id: "auto_dehaze".to_owned(),
                reason: "暗通道均值 ≤ 0.04，无雾可去".to_owned(),
            });
        }
    } else {
        skip_unrequested("detail", "auto_clarity", &mut skipped);
        skip_unrequested("detail", "auto_texture", &mut skipped);
        skip_unrequested("detail", "auto_dehaze", &mut skipped);
    }

    if want("noise") {
        let (denoise, sharpen, rationale) = estimate_noise(inputs, &scene);
        match denoise {
            Some(estimate) if estimate.luminance != 0.0 => objects.push(PlannedObject {
                group: "noise",
                object_id: "auto_denoise".to_owned(),
                label: "自动基线 · 降噪 · denoise".to_owned(),
                kind: "adjustment",
                type_name: "denoise",
                params: json!({"luminance": estimate.luminance, "detail": estimate.detail, "color": estimate.color}),
                confidence: Confidence::Low,
                rationale: rationale.clone(),
            }),
            Some(_) => skipped.push(SkippedEntry {
                group: "noise",
                object_id: "auto_denoise".to_owned(),
                reason: "降噪量估计为 0（测得无噪声）".to_owned(),
            }),
            None => skipped.push(SkippedEntry {
                group: "noise",
                object_id: "auto_denoise".to_owned(),
                reason: "σ̂ 与 ISO 先验皆无，无法估计降噪量".to_owned(),
            }),
        }
        match sharpen {
            Some(estimate) => objects.push(PlannedObject {
                group: "noise",
                object_id: "auto_sharpen".to_owned(),
                label: "自动基线 · 降噪 · sharpen".to_owned(),
                kind: "filter",
                type_name: "sharpen",
                params: json!({"amount": estimate.amount, "radius": estimate.radius}),
                confidence: Confidence::Low,
                rationale,
            }),
            None => skipped.push(SkippedEntry {
                group: "noise",
                object_id: "auto_sharpen".to_owned(),
                reason: "σ̂ > 0.28，锐化只会放大噪声".to_owned(),
            }),
        }
    } else {
        skip_unrequested("noise", "auto_denoise", &mut skipped);
        skip_unrequested("noise", "auto_sharpen", &mut skipped);
    }

    AutoPlan {
        objects,
        skipped,
        scene,
    }
}

fn auto_err(code: ErrorCode, detail: String) -> YanshiError {
    YanshiError::new(code, ErrorContext::detail(detail))
}

fn resolve_default_layer(state: &yanshi_core::DocumentState) -> Result<String> {
    let mut layers: Vec<_> = state.layers.values().collect();
    layers.sort_by_key(|layer| layer.z_index);
    let alive = state.alive_objects();
    for layer in layers {
        let has_bitmap = alive.iter().any(|object| {
            object.layer_id == layer.id && object.object_type == ObjectType::RasterPatch
        });
        if has_bitmap {
            return Ok(layer.id.clone());
        }
    }
    Err(auto_err(
        ErrorCode::PreconditionFailed,
        "文档里没有含位图/RAW 对象的图层，自动模式无源可估".to_owned(),
    ))
}

fn resolve_iso(state: &yanshi_core::DocumentState, layer_id: &str) -> Option<u32> {
    for object in state.alive_objects() {
        if object.layer_id != layer_id || object.object_type != ObjectType::RasterPatch {
            continue;
        }
        let iso = object
            .data
            .get("raw_meta")
            .and_then(|meta| meta.get("iso"))
            .and_then(Value::as_u64)?;
        if iso > 0 && iso <= u32::MAX as u64 {
            return Some(iso as u32);
        }
    }
    None
}

fn is_raw_default_exposure(object_type: ObjectType, data: &Value) -> bool {
    object_type == ObjectType::Adjustment
        && data.get("adjustment_type").and_then(Value::as_str) == Some("exposure")
        && data.get("name").and_then(Value::as_str) == Some(RAW_DEFAULT_EXPOSURE_NAME)
        && matches!(
            data.get("params").and_then(|params| params.get("ev")).and_then(Value::as_f64),
            Some(ev) if ev == DEFAULT_RAW_EXPOSURE_EV || ev == 0.0
        )
}

type WbPair = (Option<f64>, Option<f64>);

struct RawDefaultWbValues {
    current: WbPair,
    landed: WbPair,
}

fn raw_default_wb_values(data: &Value) -> RawDefaultWbValues {
    let params = data.get("params");
    let current = (
        params
            .and_then(|params| params.get("temperature"))
            .and_then(Value::as_f64),
        params
            .and_then(|params| params.get("tint"))
            .and_then(Value::as_f64),
    );
    let stored = data.get("raw_default_wb");
    let landed = (
        stored
            .and_then(|marker| marker.get("temperature"))
            .and_then(Value::as_f64),
        stored
            .and_then(|marker| marker.get("tint"))
            .and_then(Value::as_f64),
    );
    RawDefaultWbValues { current, landed }
}

fn is_raw_default_white_balance(object_type: ObjectType, data: &Value) -> bool {
    if object_type != ObjectType::Adjustment
        || data.get("adjustment_type").and_then(Value::as_str) != Some("white_balance")
        || data.get("name").and_then(Value::as_str) != Some(RAW_DEFAULT_WB_NAME)
    {
        return false;
    }
    let values = raw_default_wb_values(data);
    let (current, landed) = (values.current, values.landed);
    if current == (Some(0.0), Some(0.0)) {
        return true;
    }
    matches!(landed, (Some(_), Some(_))) && current == landed
}

pub(super) fn write_auto_retouch(ctx: &mut ToolContext<'_>, args: &Value) -> Result<Value> {
    let layer_arg = optional_str(args, "layer_id");
    let strength = args.get("strength").and_then(Value::as_f64).unwrap_or(1.0);
    if !(0.0..=1.0).contains(&strength) {
        return Err(auto_err(
            ErrorCode::InvalidArgument,
            format!("strength 必须在 [0, 1] 内，实得 {strength}"),
        ));
    }
    let groups: Vec<String> = match args.get("groups") {
        None => GROUPS.iter().map(|name| name.to_string()).collect(),
        Some(Value::Array(items)) => {
            let mut names = Vec::new();
            for item in items {
                let Some(name) = item.as_str() else {
                    return Err(auto_err(
                        ErrorCode::InvalidArgument,
                        "groups 必须是字符串数组".to_owned(),
                    ));
                };
                if !GROUPS.contains(&name) {
                    return Err(auto_err(
                        ErrorCode::InvalidArgument,
                        format!("groups 含未知组「{name}」，只认 {}", GROUPS.join(" / ")),
                    ));
                }
                if !names.contains(&name.to_owned()) {
                    names.push(name.to_owned());
                }
            }
            names
        }
        Some(_) => {
            return Err(auto_err(
                ErrorCode::InvalidArgument,
                "groups 必须是字符串数组".to_owned(),
            ));
        }
    };
    let dry_run = args
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);

    let state = document_state(ctx)?;
    let layer_id = match &layer_arg {
        Some(id) => {
            if !state.layers.contains_key(id) {
                return Err(auto_err(
                    ErrorCode::ReferenceNotFound,
                    format!("图层 {id} 不存在"),
                ));
            }
            id.clone()
        }
        None => resolve_default_layer(&state)?,
    };
    let layer = state.layers.get(&layer_id).expect("图层已验存在");
    let layer_name = layer.name.clone();
    let alive = state.alive_objects();
    let stale_auto: HashSet<String> = alive
        .iter()
        .filter(|object| object.layer_id == layer_id && object.id.starts_with("auto_"))
        .map(|object| object.id.clone())
        .collect();
    let (raw_defaults, raw_default_wb, manual): (Vec<String>, Vec<String>, Vec<String>) = alive
        .iter()
        .filter(|object| {
            object.layer_id == layer_id
                && matches!(
                    object.object_type,
                    ObjectType::Adjustment | ObjectType::Filter
                )
                && !object.id.starts_with("auto_")
        })
        .map(|object| {
            if is_raw_default_exposure(object.object_type, &object.data) {
                (Some(object.id.clone()), None, None)
            } else if is_raw_default_white_balance(object.object_type, &object.data) {
                (None, Some(object.id.clone()), None)
            } else {
                (None, None, Some(object.id.clone()))
            }
        })
        .fold(
            (Vec::new(), Vec::new(), Vec::new()),
            |(mut defaults, mut defaults_wb, mut manual), (default, default_wb, manual_one)| {
                if let Some(id) = default {
                    defaults.push(id);
                }
                if let Some(id) = default_wb {
                    defaults_wb.push(id);
                }
                if let Some(id) = manual_one {
                    manual.push(id);
                }
                (defaults, defaults_wb, manual)
            },
        );
    if !manual.is_empty() && !force {
        return Err(auto_err(
            ErrorCode::PreconditionFailed,
            format!(
                "图层「{layer_name}」已有非自动调整/滤镜对象（{}），自动模式不会 \
                 在人工调过的基础上叠加；确认要覆盖请传 force=true",
                manual.join("、")
            ),
        ));
    }
    let iso = resolve_iso(&state, &layer_id);
    let (doc_width, doc_height) = (state.width, state.height);
    let keep: std::collections::BTreeSet<String> = alive
        .iter()
        .filter(|object| {
            object.layer_id == layer_id && object.object_type == ObjectType::RasterPatch
        })
        .map(|object| object.id.clone())
        .collect();
    if keep.is_empty() {
        return Err(auto_err(
            ErrorCode::PreconditionFailed,
            format!("图层「{layer_name}」没有位图/RAW 源对象，自动模式无源可估"),
        ));
    }
    drop(state);

    let bbox = Bbox::new(0.0, 0.0, doc_width as f64, doc_height as f64);
    let (src_width, src_height, full_pixels) = ctx
        .workspace
        .render_layer_objects_subset(&ctx.doc_id, bbox, &layer_id, &keep)
        .map_err(|_| {
            auto_err(
                ErrorCode::PreconditionFailed,
                format!("图层「{layer_name}」源对象渲染失败，自动模式无源可估"),
            )
        })?;
    if src_width == 0 || src_height == 0 || full_pixels.is_empty() {
        return Err(auto_err(
            ErrorCode::PreconditionFailed,
            "源图层渲染尺寸为零，自动模式无源可估".to_owned(),
        ));
    }
    let noise_sigma = noise_sigma_rgba8(&full_pixels, src_width, src_height, NOISE_KAPPA);
    let (proxy_pixels, proxy_width, proxy_height) =
        box_downsample(&full_pixels, src_width, src_height, PROXY_MAX_EDGE);
    let stats = image_stats_rgba8(&proxy_pixels, proxy_width, proxy_height);
    if stats.count == 0 {
        return Err(auto_err(
            ErrorCode::PreconditionFailed,
            "代理图无不透明像素，自动模式无源可估".to_owned(),
        ));
    }

    let inputs = EstimateInputs {
        stats: &stats,
        noise_sigma,
        iso,
    };
    let plan = plan_auto(&inputs, &groups);

    let entry_of = |object: &PlannedObject, params: &Value| {
        json!({
            "group": object.group,
            "object_id": object.object_id,
            "type": object.type_name,
            "params": params,
            "confidence": object.confidence.as_str(),
            "rationale": object.rationale,
        })
    };
    let skipped_json: Vec<Value> = plan
        .skipped
        .iter()
        .map(|entry| {
            let mut item = json!({
                "group": entry.group,
                "object_id": entry.object_id,
                "reason": entry.reason,
            });
            if stale_auto.contains(&entry.object_id) {
                item["stale_object_id"] = json!(entry.object_id);
                item["reason"] = json!(format!(
                    "{}；注意：层上旧对象 {} 仍存活并继续参与渲染，请手动删除（delete_object）",
                    entry.reason, entry.object_id
                ));
            }
            item
        })
        .collect();
    let scene_json: Vec<Value> = plan.scene.names().iter().map(|name| json!(name)).collect();
    let (hue_max_bucket, hue_max_share) = dominant_hue(&stats);
    let stats_json = json!({
        "luma_p50": stats.luma_p50,
        "linear_p01": stats.linear_p01,
        "linear_p02": stats.linear_p02,
        "linear_p5": stats.linear_p5,
        "linear_p25": stats.linear_p25,
        "linear_p50": stats.linear_p50,
        "linear_p95": stats.linear_p95,
        "linear_p99": stats.linear_p99,
        "linear_p995": stats.linear_p995,
        "linear_p998": stats.linear_p998,
        "clip_high_ratio": stats.clip_high_ratio,
        "channel_clip_high": stats.channel_clip_high,
        "mean_saturation": stats.mean_saturation,
        "saturation_p90": stats.saturation_p90,
        "skin_proxy_ratio": stats.skin_proxy_ratio,
        "dark_mean": stats.dark_mean,
        "dark_p10": stats.dark_p10,
        "hue_max_bucket": hue_max_bucket,
        "hue_max_share": hue_max_share,
        "micro_contrast": stats.micro_contrast,
        "hf_ratio": stats.hf_ratio,
        "noise_sigma": noise_sigma,
        "iso": iso,
        "wb_anchor_count": stats.wb_anchor_count,
        "wb_anchor_band_count": stats.wb_anchor_band_count,
        "wb_anchor_inlier_ratio": stats.wb_anchor_inlier_ratio,
        "wb_anchor_chroma_median": stats.wb_anchor_chroma_median,
        "wb_anchor_chroma_spread": stats.wb_anchor_chroma_spread,
        "wb_anchor_luma_band": stats.wb_anchor_luma_band,
    });

    if dry_run || strength == 0.0 {
        let planned: Vec<Value> = plan
            .objects
            .iter()
            .map(|object| entry_of(object, &object.params))
            .collect();
        let mut note = if dry_run {
            "dry_run：只报告，不落成".to_owned()
        } else {
            "strength=0：只报告，不落成".to_owned()
        };
        if !raw_defaults.is_empty() {
            note.push_str("；目标层有导入缺省曝光（ev 0.5），落成时若自动曝光落成会先置零");
        }
        if !raw_default_wb.is_empty() {
            note.push_str("；目标层有导入缺省白平衡，落成时若自动白平衡落成会先置零");
        }
        return Ok(json!({
            "layer_id": layer_id,
            "layer_name": layer_name,
            "applied": [],
            "planned": planned,
            "skipped": skipped_json,
            "scene_flags": scene_json,
            "stats": stats_json,
            "neutralized_default_exposure": [],
            "neutralized_default_white_balance": [],
            "note": note,
        }));
    }

    let state = document_state(ctx)?;
    let alive_map: BTreeMap<String, &yanshi_core::Object> = state
        .alive_objects()
        .iter()
        .filter(|object| object.layer_id == layer_id)
        .map(|object| (object.id.clone(), *object))
        .collect();
    let mut ops: Vec<ExpandedOp> = Vec::new();
    let mut labels: HashMap<String, String> = HashMap::new();
    for (index, object) in plan.objects.iter().enumerate() {
        let mut params = object.params.clone();
        scale_params(object.type_name, &mut params, strength as f32);
        let kind = match object.kind {
            "adjustment" => EffectKind::Adjustment,
            "filter" => EffectKind::Filter,
            other => {
                return Err(auto_err(
                    ErrorCode::InvalidArgument,
                    format!("内部错误：未知 kind「{other}」"),
                ));
            }
        };
        validate_effect(kind, object.type_name, &params).map_err(|error| {
            auto_err(
                ErrorCode::InvalidArgument,
                format!(
                    "自动估计值未通过校验（{} {}）：{}",
                    object.group, object.type_name, error
                ),
            )
        })?;
        if let Some(existing) = alive_map.get(&object.object_id) {
            let expected = match kind {
                EffectKind::Adjustment => ObjectType::Adjustment,
                EffectKind::Filter => ObjectType::Filter,
            };
            if existing.object_type != expected {
                return Err(auto_err(
                    ErrorCode::InvalidArgument,
                    format!(
                        "对象 {} 已存在但类型不是 {}，自动模式不覆盖异类对象",
                        object.object_id, object.kind
                    ),
                ));
            }
        }
        labels.insert(object.object_id.clone(), object.label.clone());
        ops.push(ExpandedOp {
            segment: "auto".to_owned(),
            index,
            kind: object.kind.to_owned(),
            type_name: object.type_name.to_owned(),
            params,
            object_id: object.object_id.clone(),
        });
    }
    drop(state);

    let exposure_lands = ops.iter().any(|op| op.object_id == "auto_exposure");
    let wb_lands = ops.iter().any(|op| op.object_id == "auto_white_balance");
    let opened_here = ctx
        .workspace
        .begin_changeset(&ctx.doc_id, &ctx.session)
        .is_some();
    let prev_silent = ctx.silent;
    let prev_wait_for_render = ctx.wait_for_render;
    ctx.silent = true;
    ctx.wait_for_render = false;
    let landed: Result<(LandedOps, Vec<String>, Vec<String>)> = (|| {
        let mut neutralized: Vec<String> = Vec::new();
        if exposure_lands {
            for default_id in &raw_defaults {
                let state_now = document_state(ctx)?;
                let current_ev = state_now
                    .alive_objects()
                    .iter()
                    .find(|object| object.id == *default_id)
                    .and_then(|object| {
                        object
                            .data
                            .get("params")
                            .and_then(|params| params.get("ev"))
                            .and_then(Value::as_f64)
                    });
                drop(state_now);
                if current_ev == Some(DEFAULT_RAW_EXPOSURE_EV) {
                    write_update_effect(
                        ctx,
                        &json!({"object_id": default_id, "params": {"ev": 0.0}}),
                        EffectKind::Adjustment,
                    )?;
                    neutralized.push(default_id.clone());
                }
            }
        }
        let mut neutralized_wb: Vec<String> = Vec::new();
        if wb_lands {
            for default_id in &raw_default_wb {
                let state_now = document_state(ctx)?;
                let values = state_now
                    .alive_objects()
                    .iter()
                    .find(|object| object.id == *default_id)
                    .map(|object| raw_default_wb_values(&object.data))
                    .unwrap_or(RawDefaultWbValues {
                        current: (None, None),
                        landed: (None, None),
                    });
                let (current, landed) = (values.current, values.landed);
                drop(state_now);
                if matches!(landed, (Some(_), Some(_))) && current == landed {
                    write_update_effect(
                        ctx,
                        &json!({"object_id": default_id, "params": {"temperature": 0.0, "tint": 0.0}}),
                        EffectKind::Adjustment,
                    )?;
                    neutralized_wb.push(default_id.clone());
                }
            }
        }
        let state_now = document_state(ctx)?;
        let alive_refs: BTreeMap<String, &yanshi_core::Object> = state_now
            .alive_objects()
            .iter()
            .filter(|object| object.layer_id == layer_id)
            .map(|object| (object.id.clone(), *object))
            .collect();
        let result = land_expanded_ops(ctx, &layer_id, &ops, &alive_refs, &|op| {
            labels.get(&op.object_id).cloned().unwrap_or_default()
        });
        drop(state_now);
        result.map(|landed| (landed, neutralized, neutralized_wb))
    })();
    ctx.silent = prev_silent;
    ctx.wait_for_render = prev_wait_for_render;
    let (landed, neutralized, neutralized_wb) = match landed {
        Ok(landed) => {
            if opened_here {
                ctx.workspace.close_changeset(&ctx.doc_id, &ctx.session);
            }
            landed
        }
        Err(error) => {
            if opened_here {
                ctx.workspace.close_changeset(&ctx.doc_id, &ctx.session);
            }
            return Err(error);
        }
    };

    if !ops.is_empty() && ctx.wait_for_render {
        let preview_started = std::time::Instant::now();
        let region = Bbox::new(0.0, 0.0, doc_width as f64, doc_height as f64);
        if ctx.preview && !ctx.silent {
            ctx.workspace.render_region_preview(&ctx.doc_id, region)?;
        } else {
            ctx.workspace
                .render_region_complete_jobs(&ctx.doc_id, region)?;
        }
        ctx.time(Phase::Preview, preview_started);
    }

    let mut applied: Vec<Value> = Vec::new();
    for object in &plan.objects {
        let mut params = object.params.clone();
        scale_params(object.type_name, &mut params, strength as f32);
        let mut entry = entry_of(object, &params);
        if landed.updated.contains(&object.object_id) {
            entry["updated"] = json!(true);
        }
        if landed.revived.contains(&object.object_id) {
            entry["revived"] = json!(true);
        }
        if object.object_id == "auto_exposure" && !neutralized.is_empty() {
            let rationale = entry["rationale"].as_str().unwrap_or_default().to_owned();
            entry["rationale"] = json!(format!(
                "{rationale}；已将导入缺省曝光对象（{}，ev 0.5）置零，避免与本估计叠加",
                neutralized.join("、")
            ));
        }
        if object.object_id == "auto_white_balance" && !neutralized_wb.is_empty() {
            let rationale = entry["rationale"].as_str().unwrap_or_default().to_owned();
            entry["rationale"] = json!(format!(
                "{rationale}；已将导入缺省白平衡对象（{}）置零，避免与本估计叠加",
                neutralized_wb.join("、")
            ));
        }
        applied.push(entry);
    }
    let mut note =
        "自动基线已落成：每组一笔确定性对象（细节/降噪组多对象），同层重跑原地更新；收缩与强度缩放依据见各 applied 项 rationale"
            .to_owned();
    if !neutralized.is_empty() {
        note.push_str(&format!(
            "；已将导入缺省曝光对象（{}，ev 0.5）置零，避免与自动曝光叠加",
            neutralized.join("、")
        ));
    } else if !raw_defaults.is_empty() && !exposure_lands {
        note.push_str("；导入缺省曝光（ev 0.5）保持原状（自动曝光未落成）");
    }
    if !neutralized_wb.is_empty() {
        note.push_str(&format!(
            "；已将导入缺省白平衡对象（{}）置零，避免与自动白平衡叠加",
            neutralized_wb.join("、")
        ));
    } else if !raw_default_wb.is_empty() && !wb_lands {
        note.push_str("；导入缺省白平衡保持原状（自动白平衡未落成）");
    }
    Ok(json!({
        "layer_id": layer_id,
        "layer_name": layer_name,
        "applied": applied,
        "created": landed.created,
        "updated": landed.updated,
        "revived": landed.revived,
        "skipped": skipped_json,
        "scene_flags": scene_json,
        "stats": stats_json,
        "neutralized_default_exposure": neutralized,
        "neutralized_default_white_balance": neutralized_wb,
        "note": note,
    }))
}

#[cfg(test)]
#[path = "tools_auto_tests.rs"]
mod tests;
