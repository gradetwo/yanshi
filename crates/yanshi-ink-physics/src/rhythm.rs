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

/// V5.0 / V6.0：整篇书法智能章法规划请求（支持立轴/斗方/横披/折扇/册页、落款与印位）。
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
    /// V6.0 传统形制：`scroll`（立轴/中堂，默认）/ `doufang`（斗方）/ `hengpi`（横披）/ `fan`（折扇扇面）/ `album`（册页）。
    #[serde(default)]
    pub format: Option<String>,
    /// V6.0 落款文字（可选）：自动在最左侧生成缩小约 0.58x 的穷款/长款列并下留印位。
    #[serde(default)]
    pub colophon_text: Option<String>,
    /// V6.0 行草字组聚散开关（true 时自动形成 2–3 字紧连字组与组间呼吸留白）。
    #[serde(default)]
    pub enable_grouping: bool,
}

/// V5.0 / V6.0：单字章法包围盒与行气/蘸墨节奏建议。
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
    /// V6.0 扇面辐射排布时的字框倾角（度，常规形制为 0.0）。
    #[serde(default)]
    pub angle_deg: f32,
    /// V6.0 所属行草字组索引（未启用分组时等于 row）。
    #[serde(default)]
    pub group_id: usize,
}

/// V6.0 传统印章推荐落位（引首章 / 名章白文 / 字章朱文 / 压角章）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalligraphySealSlot {
    /// `yinshou` | `mingzhang` | `zizhang` | `yajiao`
    pub role: String,
    /// 推荐印风：`zhuwen`（朱文）或 `baiwen`（白文）
    pub style: String,
    pub center_x: f32,
    pub center_y: f32,
    pub size_px: f32,
}

/// V5.0 / V6.0：整篇书法章法规划输出。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CalligraphySheetLayout {
    pub style: String,
    #[serde(default = "default_scroll_format")]
    pub format: String,
    pub column_count: usize,
    pub total_chars: usize,
    pub base_char_size_px: f32,
    pub column_centers_x: Vec<f32>,
    pub chars: Vec<CalligraphyCharBox>,
    /// V6.0 落款列单字包围盒列表（未提供 `colophon_text` 时为空）。
    #[serde(default)]
    pub colophon_chars: Vec<CalligraphyCharBox>,
    /// V6.0 自动避让正文与落款的传统印章落位建议。
    #[serde(default)]
    pub seal_slots: Vec<CalligraphySealSlot>,
    /// V6.0 折扇形制圆心坐标 `[cx, cy]`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan_center: Option<[f32; 2]>,
    /// V6.0 折扇形制外弧半径（px）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan_outer_radius: Option<f32>,
    /// V6.0 折扇形制内弧半径（px）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan_inner_radius: Option<f32>,
    /// V6.1 书体配套笔毫/墨性/曲线/运笔动力学推荐预设。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_brush_params: Option<CalligraphyPreset>,
    /// V6.6 一蘸多字“涨—润—渴—枯”自动蘸墨节奏规划表（与 `chars` 一一对应）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dip_schedule: Vec<CalligraphyDipPlan>,
    /// V7.3 传统句读朱点/墨点推荐落位坐标列表 `[[x, y], ...]`（置于标点前字的右下偏外侧）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub punctuation_dots: Vec<[f32; 2]>,
}

/// V6.6 整篇书法单字级蘸墨节奏计划（驱动一蘸多字的涨润渴枯自然呼吸感）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalligraphyDipPlan {
    pub char_index: usize,
    pub column: usize,
    pub row: usize,
    pub glyph: String,
    /// 是否在本字落笔前重新蘸墨
    pub dip_before: bool,
    /// 预期墨色干湿阶段：`saturated_run` | `rich_nong` | `thirsty_ke` | `dry_feibai`
    pub phase: String,
    /// 推荐本次蘸墨含水量（仅 `dip_before == true` 时用于 `dip_ink`）
    pub water_load: f32,
    /// 推荐笔尖浓墨量
    pub tip_ink: f32,
    /// 推荐笔肚淡墨量
    pub belly_ink: f32,
    /// 蘸墨时是否掭笔理锋（楷隶篆常理锋，狂草/涨墨行中可保留散锋）
    pub reshape_tip: bool,
}

/// V6.6 根据书体预设与毫性蓄水容量生成整篇“一蘸多字”涨润渴枯节奏表。
pub fn plan_calligraphy_dip_schedule(
    chars: &[CalligraphyCharBox],
    preset: &CalligraphyPreset,
    base_size_px: f32,
    seed: u64,
) -> Vec<CalligraphyDipPlan> {
    if chars.is_empty() {
        return Vec::new();
    }
    let profile = crate::bristle3d::BristleProfile::for_brush(&preset.brush_name, base_size_px);
    let cap_mul = profile.water_capacity_mul.clamp(0.55, 1.9);
    let is_expressive = matches!(
        preset.style.as_str(),
        "kuangcao" | "wangduo" | "erwang" | "zheng_banqiao"
    );
    let is_zhangmo = preset.ink_glue == "zhangmo";
    // V7.3 依据毫性蓄水量与书体决定每蘸续航字数（每 2~4 字补蘸，避免实测第 3~5 字过淡失形）
    let is_formal_script = matches!(
        preset.style.as_str(),
        "shoujin"
            | "yanti"
            | "outi"
            | "liuti"
            | "zhaoti"
            | "chu_suiliang"
            | "lishu"
            | "cao_quan"
            | "zhuanshu"
            | "deng_shiru"
            | "kaishu"
            | "wu_changshuo"
    );
    let base_cycle: usize = match preset.style.as_str() {
        "shoujin" | "yanti" | "outi" | "liuti" | "zhaoti" | "chu_suiliang" | "lishu"
        | "cao_quan" | "zhuanshu" | "deng_shiru" | "kaishu" => 2,
        "erwang" | "mi_fu" | "su_shi" | "huang_tingjian" | "zheng_banqiao" | "qi_baishi"
        | "bada_shanren" | "wu_changshuo" => 3,
        "wangduo" | "kuangcao" => 4,
        _ => ((2.4 * cap_mul).round() as usize).clamp(2, 4),
    };

    let mut out = Vec::with_capacity(chars.len());
    let mut since_dip: usize = 0;
    let mut cur_cycle = base_cycle;
    let mut dip_count: usize = 0;

    for (idx, ch) in chars.iter().enumerate() {
        let is_first = idx == 0;
        let col_changed = idx > 0 && ch.col != chars[idx - 1].col;
        // 避免在整篇最后 1 字前突兀重新蘸墨（除非本来就只剩 1 字或刚满周期且为工整楷书）
        let remaining = chars.len() - idx;
        let dip_before = is_first
            || (since_dip >= cur_cycle && (remaining > 1 || !is_expressive))
            || (col_changed && since_dip + 1 >= cur_cycle && remaining > 1);

        if dip_before {
            since_dip = 0;
            dip_count += 1;
            // 在基准周期上叠加 ±1 确定性微抖动，避免机械等距蘸墨
            let jitter = if is_expressive {
                let h = crate::tile_field::splitmix64(
                    seed ^ (dip_count as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15),
                );
                ((h % 3) as isize) - 1
            } else {
                0
            };
            cur_cycle = ((base_cycle as isize + jitter).clamp(2, 9)) as usize;
        }

        let frac = since_dip as f32 / cur_cycle.max(1) as f32;
        // V7.5 P0-1：楷/隶/篆等工整正书不触发极端 dry_feibai，最高至 thirsty_ke 保持苍润清晰
        let phase = if frac < 0.22 {
            "saturated_run"
        } else if frac < 0.56 {
            "rich_nong"
        } else if frac < 0.82 || is_formal_script {
            "thirsty_ke"
        } else {
            "dry_feibai"
        };

        let (water_load, tip_ink, belly_ink) = if is_zhangmo {
            (0.84, 0.98, 0.86)
        } else if preset.style == "kuangcao" {
            (0.66, 0.96, 0.78)
        } else if preset.style == "shoujin" {
            (0.46, 0.96, 0.74)
        } else {
            (
                (0.52 + 0.14 * (cap_mul - 0.7)).clamp(0.44, 0.74),
                0.95,
                0.78,
            )
        };
        let reshape_tip = !is_expressive || is_first || (dip_count % 2 == 1);

        out.push(CalligraphyDipPlan {
            char_index: idx,
            column: ch.col,
            row: ch.row,
            glyph: ch.char.clone(),
            dip_before,
            phase: phase.to_string(),
            water_load: (water_load * 100.0).round() / 100.0,
            tip_ink,
            belly_ink,
            reshape_tip,
        });
        since_dip += 1;
    }
    out
}

/// V6.1 传统书法名家/书体一站式笔墨物理预设（毛笔毫性 + 墨胶 + 起收折锋 + 力度/速度曲线 + 运笔动力学）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalligraphyPreset {
    pub style: String,
    pub brush_name: String,
    pub ink_glue: String,
    pub paper_type: String,
    pub entry_style: String,
    pub exit_style: String,
    pub corner_style: String,
    pub edge_mode: String,
    pub pressure_curve: String,
    pub speed_curve: String,
    pub speed_dynamics: f32,
    pub centrifugal_splay: f32,
    pub stroke_carryover: bool,
    pub micro_reverse_hook: bool,
    pub qiansi_connect: bool,
}

impl CalligraphyPreset {
    /// 根据书体或名家风格名返回对应的传统笔墨物理配方。
    pub fn for_style(style: &str) -> Self {
        let lower = style.trim().to_ascii_lowercase();
        match lower.as_str() {
            "yanti" | "颜体" | "颜真卿" => Self {
                style: "yanti".into(),
                brush_name: "shufa_yanghao".into(),
                ink_glue: "songyan".into(),
                paper_type: "xuan_half".into(),
                entry_style: "cang_feng".into(),
                exit_style: "hui_feng".into(),
                corner_style: "round".into(),
                edge_mode: "zhong_feng".into(),
                pressure_curve: "press_lift_press".into(),
                speed_curve: "hesitant_heavy".into(),
                speed_dynamics: 0.45,
                centrifugal_splay: 0.08,
                stroke_carryover: true,
                micro_reverse_hook: true,
                qiansi_connect: false,
            },
            "outi" | "欧体" | "欧阳询" => Self {
                style: "outi".into(),
                brush_name: "shufa_langhao".into(),
                ink_glue: "songyan".into(),
                paper_type: "xuan_ripe".into(),
                entry_style: "qie_feng".into(),
                exit_style: "hui_feng".into(),
                corner_style: "square_chisel".into(),
                edge_mode: "zhong_feng".into(),
                pressure_curve: "press_lift_press".into(),
                speed_curve: "uniform".into(),
                speed_dynamics: 0.30,
                centrifugal_splay: 0.0,
                stroke_carryover: false,
                micro_reverse_hook: true,
                qiansi_connect: false,
            },
            "shoujin" | "瘦金" | "瘦金体" => Self {
                style: "shoujin".into(),
                brush_name: "shufa_zihao".into(),
                ink_glue: "songyan".into(),
                paper_type: "xuan_ripe".into(),
                entry_style: "qie_feng".into(),
                exit_style: "xuan_zhen".into(),
                corner_style: "square_chisel".into(),
                edge_mode: "ce_feng".into(),
                pressure_curve: "taper_out".into(),
                speed_curve: "fast_flick".into(),
                speed_dynamics: 0.55,
                centrifugal_splay: 0.05,
                stroke_carryover: true,
                micro_reverse_hook: false,
                qiansi_connect: false,
            },
            "kuangcao" | "caoshu" | "狂草" | "草书" => Self {
                style: "kuangcao".into(),
                brush_name: "shufa_jihao".into(),
                ink_glue: "youyan".into(),
                paper_type: "xuan_raw".into(),
                entry_style: "lu_feng".into(),
                exit_style: "chu_feng".into(),
                corner_style: "round".into(),
                edge_mode: "jiao_feng".into(),
                pressure_curve: "wave_three_turns".into(),
                speed_curve: "fast_flick".into(),
                speed_dynamics: 0.82,
                centrifugal_splay: 0.58,
                stroke_carryover: true,
                micro_reverse_hook: false,
                qiansi_connect: true,
            },
            "wangduo" | "王铎" | "涨墨" => Self {
                style: "wangduo".into(),
                brush_name: "shufa_yanghao".into(),
                ink_glue: "zhangmo".into(),
                paper_type: "xuan_raw".into(),
                entry_style: "cang_feng".into(),
                exit_style: "chu_feng".into(),
                corner_style: "auto".into(),
                edge_mode: "jiao_feng".into(),
                pressure_curve: "wave_three_turns".into(),
                speed_curve: "slow_fast_slow".into(),
                speed_dynamics: 0.72,
                centrifugal_splay: 0.42,
                stroke_carryover: true,
                micro_reverse_hook: false,
                qiansi_connect: true,
            },
            "lishu" | "隶书" => Self {
                style: "lishu".into(),
                brush_name: "shufa_jianhao".into(),
                ink_glue: "songyan".into(),
                paper_type: "xuan_half".into(),
                entry_style: "can_tou".into(),
                exit_style: "yan_wei".into(),
                corner_style: "round".into(),
                edge_mode: "zhong_feng".into(),
                pressure_curve: "wave_three_turns".into(),
                speed_curve: "slow_fast_slow".into(),
                speed_dynamics: 0.40,
                centrifugal_splay: 0.0,
                stroke_carryover: false,
                micro_reverse_hook: true,
                qiansi_connect: false,
            },
            "zhuanshu" | "篆书" => Self {
                style: "zhuanshu".into(),
                brush_name: "shufa_yanghao".into(),
                ink_glue: "songyan".into(),
                paper_type: "xuan_half".into(),
                entry_style: "cang_feng".into(),
                exit_style: "zhuan_round".into(),
                corner_style: "zhuan_uniform".into(),
                edge_mode: "zhong_feng".into(),
                pressure_curve: "uniform".into(),
                speed_curve: "hesitant_heavy".into(),
                speed_dynamics: 0.35,
                centrifugal_splay: 0.0,
                stroke_carryover: false,
                micro_reverse_hook: true,
                qiansi_connect: false,
            },
            "zheng_banqiao" | "banqiao" | "郑板桥" | "六分半书" => Self {
                style: "zheng_banqiao".into(),
                brush_name: "shufa_langhao".into(),
                ink_glue: "youyan".into(),
                paper_type: "xuan_raw".into(),
                entry_style: "qie_feng".into(),
                exit_style: "chu_feng".into(),
                corner_style: "auto".into(),
                edge_mode: "ce_feng".into(),
                pressure_curve: "wave_three_turns".into(),
                speed_curve: "slow_fast_slow".into(),
                speed_dynamics: 0.62,
                centrifugal_splay: 0.25,
                stroke_carryover: true,
                micro_reverse_hook: false,
                qiansi_connect: false,
            },
            "qi_baishi" | "qibaishi" | "齐白石" => Self {
                style: "qi_baishi".into(),
                brush_name: "maobi-jianhao".into(),
                ink_glue: "songyan".into(),
                paper_type: "xuan_raw".into(),
                entry_style: "cang_feng".into(),
                exit_style: "hui_feng".into(),
                corner_style: "square_chisel".into(),
                edge_mode: "zhong_feng".into(),
                pressure_curve: "press_lift_press".into(),
                speed_curve: "hesitant_heavy".into(),
                speed_dynamics: 0.58,
                centrifugal_splay: 0.18,
                stroke_carryover: true,
                micro_reverse_hook: true,
                qiansi_connect: false,
            },
            "bada_shanren" | "badashanren" | "bada" | "八大山人" | "朱耷" => Self {
                style: "bada_shanren".into(),
                brush_name: "maobi-yanghao-wash".into(),
                ink_glue: "songyan".into(),
                paper_type: "xuan_raw".into(),
                entry_style: "cang_feng".into(),
                exit_style: "hui_feng".into(),
                corner_style: "round".into(),
                edge_mode: "zhong_feng".into(),
                pressure_curve: "uniform".into(),
                speed_curve: "slow_fast_slow".into(),
                speed_dynamics: 0.36,
                centrifugal_splay: 0.06,
                stroke_carryover: true,
                micro_reverse_hook: true,
                qiansi_connect: false,
            },
            "wu_changshuo" | "wuchangshuo" | "吴昌硕" => Self {
                style: "wu_changshuo".into(),
                brush_name: "maobi-yanghao-wash".into(),
                ink_glue: "songyan".into(),
                paper_type: "xuan_raw".into(),
                entry_style: "cang_feng".into(),
                exit_style: "hui_feng".into(),
                corner_style: "round".into(),
                edge_mode: "zhong_feng".into(),
                pressure_curve: "press_lift_press".into(),
                speed_curve: "hesitant_heavy".into(),
                speed_dynamics: 0.52,
                centrifugal_splay: 0.14,
                stroke_carryover: true,
                micro_reverse_hook: true,
                qiansi_connect: false,
            },
            "su_shi" | "sushi" | "苏轼" | "苏东坡" => Self {
                style: "su_shi".into(),
                brush_name: "maobi-yanghao-wash".into(),
                ink_glue: "songyan".into(),
                paper_type: "xuan_raw".into(),
                entry_style: "cang_feng".into(),
                exit_style: "hui_feng".into(),
                corner_style: "round".into(),
                edge_mode: "ce_feng".into(),
                pressure_curve: "press_lift_press".into(),
                speed_curve: "slow_fast_slow".into(),
                speed_dynamics: 0.54,
                centrifugal_splay: 0.16,
                stroke_carryover: true,
                micro_reverse_hook: false,
                qiansi_connect: false,
            },
            "mi_fu" | "mifu" | "米芾" => Self {
                style: "mi_fu".into(),
                brush_name: "maobi-langhao".into(),
                ink_glue: "youyan".into(),
                paper_type: "xuan_semi".into(),
                entry_style: "qie_feng".into(),
                exit_style: "chu_feng".into(),
                corner_style: "auto".into(),
                edge_mode: "ce_feng".into(),
                pressure_curve: "wave_three_turns".into(),
                speed_curve: "fast_flick".into(),
                speed_dynamics: 0.68,
                centrifugal_splay: 0.24,
                stroke_carryover: true,
                micro_reverse_hook: false,
                qiansi_connect: false,
            },
            "huang_tingjian" | "huangtingjian" | "黄庭坚" => Self {
                style: "huang_tingjian".into(),
                brush_name: "maobi-jianhao".into(),
                ink_glue: "songyan".into(),
                paper_type: "xuan_semi".into(),
                entry_style: "cang_feng".into(),
                exit_style: "chu_feng".into(),
                corner_style: "round".into(),
                edge_mode: "zhong_feng".into(),
                pressure_curve: "wave_three_turns".into(),
                speed_curve: "hesitant_heavy".into(),
                speed_dynamics: 0.56,
                centrifugal_splay: 0.20,
                stroke_carryover: true,
                micro_reverse_hook: false,
                qiansi_connect: false,
            },
            _ => Self {
                style: "erwang".into(),
                brush_name: "shufa_jianhao".into(),
                ink_glue: "youyan".into(),
                paper_type: "xuan_half".into(),
                entry_style: "qie_feng".into(),
                exit_style: "chu_feng".into(),
                corner_style: "auto".into(),
                edge_mode: "default".into(),
                pressure_curve: "press_lift_press".into(),
                speed_curve: "slow_fast_slow".into(),
                speed_dynamics: 0.58,
                centrifugal_splay: 0.18,
                stroke_carryover: true,
                micro_reverse_hook: false,
                qiansi_connect: true,
            },
        }
    }
}

fn default_scroll_format() -> String {
    "scroll".to_string()
}

fn normalize_format(fmt: Option<&str>) -> &'static str {
    match fmt.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("doufang" | "square" | "斗方") => "doufang",
        Some("hengpi" | "horizontal" | "手卷" | "横披") => "hengpi",
        Some("fan" | "folding_fan" | "扇面" | "折扇") => "fan",
        Some("album" | "ceye" | "册页") => "album",
        _ => "scroll",
    }
}

/// V5.0 / V6.0：确定性生成传统书法章法布局（支持 5 种形制、右→左列排、字组聚散、落款、自动印位、零重叠包围盒）。
/// 判断字符是否为中文/英文句读标点（在书法章法中作为轻度气口停顿而非缺失字）。
pub fn is_chinese_punctuation(ch: char) -> bool {
    matches!(
        ch,
        '，' | '。'
            | '、'
            | '；'
            | '：'
            | '！'
            | '？'
            | '《'
            | '》'
            | '「'
            | '」'
            | '『'
            | '』'
            | ','
            | '.'
            | ';'
            | ':'
            | '!'
            | '?'
    )
}

pub fn layout_calligraphy_sheet(req: &CalligraphySheetRequest) -> CalligraphySheetLayout {
    let cw = req.canvas_w.max(128.0);
    let ch = req.canvas_h.max(128.0);
    let fmt = normalize_format(req.format.as_deref());
    let margin = req
        .margin
        .unwrap_or_else(|| {
            let ratio = match fmt {
                "doufang" => 0.09,
                "hengpi" => 0.10,
                "album" => 0.085,
                "fan" => 0.06,
                _ => 0.08,
            };
            (cw.min(ch) * ratio).clamp(20.0, 120.0)
        })
        .clamp(8.0, cw.min(ch) * 0.35);

    let lower = req.style.trim().to_ascii_lowercase();
    let style_norm = match lower.as_str() {
        "yanti" | "颜体" | "颜真卿" => "yanti",
        "outi" | "欧体" | "欧阳询" => "outi",
        "liuti" | "柳体" | "柳公权" => "liuti",
        "zhaoti" | "赵体" | "赵孟頫" => "zhaoti",
        "chu_suiliang" | "chuti" | "褚体" | "褚遂良" => "chu_suiliang",
        "kuangcao" | "caoshu" | "狂草" | "草书" => "kuangcao",
        "zheng_banqiao" | "banqiao" | "郑板桥" | "六分半书" => "zheng_banqiao",
        "lishu" | "隶书" => "lishu",
        "cao_quan" | "caoquan" | "曹全碑" | "曹全" => "cao_quan",
        "zhuanshu" | "篆书" => "zhuanshu",
        "deng_shiru" | "dengshiru" | "邓石如" => "deng_shiru",
        "wangduo" | "王铎" | "涨墨" => "wangduo",
        "su_shi" | "sushi" | "苏轼" | "苏东坡" => "su_shi",
        "mi_fu" | "mifu" | "米芾" => "mi_fu",
        "huang_tingjian" | "huangtingjian" | "黄庭坚" => "huang_tingjian",
        "qi_baishi" | "qibaishi" | "齐白石" => "qi_baishi",
        "bada_shanren" | "badashanren" | "bada" | "八大山人" | "朱耷" => "bada_shanren",
        "wu_changshuo" | "wuchangshuo" | "吴昌硕" => "wu_changshuo",
        "shoujin" | "瘦金" | "瘦金体" => "shoujin",
        _ => "erwang",
    };

    // V7.5 P1-2 & P2-1：强化王铎(±25%)/苏轼(±22%)大小错落与纵轴摇曳，并补齐画款三大家节奏
    let (sway_min, sway_max, scale_amp, dip_cycle) = match style_norm {
        "wangduo" => (6.0f32, 14.0f32, 0.25f32, 4usize),
        "kuangcao" => (6.0, 12.5, 0.20, 4),
        "su_shi" => (4.5, 11.0, 0.22, 3),
        "qi_baishi" => (5.0, 11.5, 0.18, 3),
        "huang_tingjian" => (4.5, 10.5, 0.17, 3),
        "mi_fu" => (4.5, 10.5, 0.16, 3),
        "zheng_banqiao" => (4.5, 10.5, 0.15, 3),
        "bada_shanren" => (3.5, 8.5, 0.15, 3),
        "erwang" => (4.0, 9.5, 0.13, 3),
        "wu_changshuo" => (3.0, 7.0, 0.12, 3),
        "yanti" | "liuti" | "zhaoti" | "chu_suiliang" => (2.5, 5.5, 0.08, 2),
        "lishu" | "cao_quan" => (1.5, 3.5, 0.05, 2),
        "zhuanshu" | "deng_shiru" => (1.0, 2.5, 0.03, 2),
        _ => (2.5, 5.0, 0.07, 2),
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
            format: fmt.to_string(),
            column_count: 0,
            total_chars: 0,
            base_char_size_px: 0.0,
            column_centers_x: Vec::new(),
            chars: Vec::new(),
            colophon_chars: Vec::new(),
            seal_slots: Vec::new(),
            fan_center: None,
            fan_outer_radius: None,
            fan_inner_radius: None,
            recommended_brush_params: Some(CalligraphyPreset::for_style(style_norm)),
            dip_schedule: Vec::new(),
            punctuation_dots: Vec::new(),
        };
    }

    let colophon_glyphs: Vec<char> = req
        .colophon_text
        .as_deref()
        .map(|s| s.chars().filter(|c| !c.is_whitespace()).collect())
        .unwrap_or_default();
    let has_colophon = !colophon_glyphs.is_empty();

    // 折扇扇面特殊辐射章法
    if fmt == "fan" {
        let fan_cx = cw * 0.5;
        let fan_cy = ch * 1.18;
        let outer_r = (cw * 0.54).min(ch * 1.06).max(80.0);
        let inner_r = outer_r * 0.44;
        let total_cols = col_count + usize::from(has_colophon);
        // V7.5 P2-2：折扇少列时自动收窄扇角并围绕 -90° 居中，避免 2~4 列散落到扇面两角
        let span_deg = ((total_cols as f32 * 18.0) + 16.0).clamp(48.0, 112.0);
        let start_deg = -90.0 + span_deg * 0.5; // 最右侧列起
        let step_deg = span_deg / total_cols.max(1) as f32;
        let max_rows = col_chars
            .iter()
            .map(|g| g.iter().filter(|&&c| !is_chinese_punctuation(c)).count())
            .max()
            .unwrap_or(1)
            .max(1);
        let radial_span = (outer_r - inner_r) * 0.76;
        let arc_pitch = ((outer_r + inner_r) * 0.5) * step_deg.to_radians();
        let base_size = (arc_pitch * 0.76)
            .min(radial_span / max_rows as f32 * 0.84)
            .clamp(18.0, 142.0);

        let mut column_centers_x = Vec::with_capacity(col_count);
        let mut chars_out: Vec<CalligraphyCharBox> = Vec::new();
        let mut punctuation_dots: Vec<[f32; 2]> = Vec::new();
        let mut global_idx = 0usize;
        for (col_idx, glyphs) in col_chars.iter().enumerate() {
            let deg = start_deg - step_deg * (col_idx as f32 + 0.5);
            let rad = deg.to_radians();
            let mid_r = (outer_r + inner_r) * 0.5;
            column_centers_x.push(((fan_cx + mid_r * libm::cosf(rad)) * 100.0).round() / 100.0);
            let eff_units: f32 = glyphs
                .iter()
                .map(|&c| if is_chinese_punctuation(c) { 0.35 } else { 1.0 })
                .sum();
            let r_top = outer_r - base_size * 0.72;
            let r_bot = inner_r + base_size * 1.05;
            let r_step = if eff_units > 1.0 {
                ((r_top - r_bot).max(0.0) / (eff_units - 1.0).max(0.5)).min(base_size * 1.20)
            } else {
                0.0
            };
            let mut cursor_u = 0.0f32;
            let mut row_idx = 0usize;
            for &ch_char in glyphs {
                if is_chinese_punctuation(ch_char) {
                    if let Some(prev) = chars_out.last() {
                        let px = prev.x + prev.w * 0.92;
                        let py = prev.y + prev.h * 0.92;
                        punctuation_dots
                            .push([(px * 100.0).round() / 100.0, (py * 100.0).round() / 100.0]);
                    }
                    cursor_u += 0.35;
                    continue;
                }
                let rad_cur = (r_top - r_step * cursor_u).max(inner_r + base_size * 0.96);
                let radial_frac =
                    ((rad_cur - inner_r) / (outer_r - inner_r).max(1.0)).clamp(0.0, 1.0);
                let radial_scale = 0.86 + 0.24 * radial_frac;
                let cx = fan_cx + rad_cur * libm::cosf(rad);
                let cy = fan_cy + rad_cur * libm::sinf(rad);
                let cycle_pos = global_idx % dip_cycle;
                let phase_str = phase_name(cycle_pos, dip_cycle);
                let w = base_size * radial_scale;
                let h = base_size * radial_scale;
                chars_out.push(CalligraphyCharBox {
                    char: ch_char.to_string(),
                    col: col_idx,
                    row: row_idx,
                    x: ((cx - w * 0.5) * 100.0).round() / 100.0,
                    y: ((cy - h * 0.5) * 100.0).round() / 100.0,
                    w: (w * 100.0).round() / 100.0,
                    h: (h * 100.0).round() / 100.0,
                    scale: (radial_scale * 1000.0).round() / 1000.0,
                    x_sway_px: 0.0,
                    zhuang_ku_phase: phase_str.to_string(),
                    dip_before: cycle_pos == 0,
                    angle_deg: ((deg + 90.0) * 100.0).round() / 100.0,
                    group_id: row_idx,
                });
                cursor_u += 1.0;
                row_idx += 1;
                global_idx += 1;
            }
        }
        let mut colophon_chars = Vec::new();
        let mut last_colo_xy = (fan_cx - outer_r * 0.55, fan_cy - outer_r * 0.55);
        if has_colophon {
            let deg = start_deg - step_deg * (col_count as f32 + 0.5);
            let rad = deg.to_radians();
            let c_size = (base_size * 0.58).clamp(10.0, 64.0);
            let r_top = outer_r - base_size * 1.32;
            let r_bot_colo = inner_r + c_size * 1.18;
            let r_step = (c_size * 1.10)
                .min(((r_top - r_bot_colo).max(0.0)) / colophon_glyphs.len().max(1) as f32);
            for (r, &ch_char) in colophon_glyphs.iter().enumerate() {
                let rad_cur = (r_top - r_step * r as f32).max(inner_r + c_size * 1.05);
                let cx = fan_cx + rad_cur * libm::cosf(rad);
                let cy = fan_cy + rad_cur * libm::sinf(rad);
                last_colo_xy = (cx, cy + c_size * 1.15);
                colophon_chars.push(CalligraphyCharBox {
                    char: ch_char.to_string(),
                    col: col_count,
                    row: r,
                    x: ((cx - c_size * 0.5) * 100.0).round() / 100.0,
                    y: ((cy - c_size * 0.5) * 100.0).round() / 100.0,
                    w: (c_size * 100.0).round() / 100.0,
                    h: (c_size * 100.0).round() / 100.0,
                    scale: 0.58,
                    x_sway_px: 0.0,
                    zhuang_ku_phase: "moist".to_string(),
                    dip_before: r == 0,
                    angle_deg: ((deg + 90.0) * 100.0).round() / 100.0,
                    group_id: r,
                });
            }
        }
        let seal_sz = (base_size * 0.56).clamp(16.0, 56.0);
        let seal_slots = vec![CalligraphySealSlot {
            role: "mingzhang".to_string(),
            style: "baiwen".to_string(),
            center_x: (last_colo_xy.0 * 100.0).round() / 100.0,
            center_y: (last_colo_xy.1 * 100.0).round() / 100.0,
            size_px: (seal_sz * 100.0).round() / 100.0,
        }];
        let preset = CalligraphyPreset::for_style(style_norm);
        let dip_schedule = plan_calligraphy_dip_schedule(&chars_out, &preset, base_size, req.seed);
        return CalligraphySheetLayout {
            style: style_norm.to_string(),
            format: fmt.to_string(),
            column_count: col_count,
            total_chars: chars_out.len(),
            base_char_size_px: (base_size * 100.0).round() / 100.0,
            column_centers_x,
            chars: chars_out,
            colophon_chars,
            seal_slots,
            fan_center: Some([
                (fan_cx * 100.0).round() / 100.0,
                (fan_cy * 100.0).round() / 100.0,
            ]),
            fan_outer_radius: Some((outer_r * 100.0).round() / 100.0),
            fan_inner_radius: Some((inner_r * 100.0).round() / 100.0),
            dip_schedule,
            recommended_brush_params: Some(preset),
            punctuation_dots,
        };
    }

    // 常规竖排形制（scroll / doufang / hengpi / album）
    let max_rows = col_chars.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let usable_w = (cw - margin * 2.0).max(40.0);
    let usable_h = (ch - margin * 2.0).max(40.0);
    let effective_cols = col_count as f32 + if has_colophon { 0.82 } else { 0.0 };
    let col_pitch = usable_w / effective_cols;
    let row_pitch = usable_h / max_rows as f32;
    let base_size = (col_pitch * 0.68).min(row_pitch * 0.78).clamp(16.0, 180.0);
    let max_safe_sway = ((col_pitch - base_size * 1.18) * 0.42).max(sway_min);
    let sway_amp = sway_max.min(max_safe_sway).max(sway_min * 0.85);

    let mut column_centers_x = Vec::with_capacity(col_count);
    let mut chars_out: Vec<CalligraphyCharBox> = Vec::new();
    let mut punctuation_dots: Vec<[f32; 2]> = Vec::new();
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
            // V12.3 寒食帖式情绪递进曲线：苏轼/王铎/狂草多列长幅由首列收敛渐放至后列高潮
            let crescendo =
                if col_count >= 2 && matches!(style_norm, "su_shi" | "wangduo" | "kuangcao") {
                    let prog = col_idx as f32 / (col_count - 1).max(1) as f32;
                    -0.06 + 0.16 * prog
                } else {
                    0.0
                };
            let sc = (1.0 + raw_scale * scale_amp + cadence_bias + crescendo).clamp(0.84, 1.18);
            scales.push(sc);
            sways.push(raw_wave * sway_amp);
            global_idx += 1;
        }

        // V6.0 字组聚散：为每对相邻字计算权重（组内紧密 0.65，组间疏朗 1.48）
        let mut group_ids = Vec::with_capacity(n);
        let mut gap_weights = Vec::with_capacity(n.saturating_sub(1));
        if req.enable_grouping && n >= 3 {
            let mut gid = 0usize;
            let mut in_group = 0usize;
            let mut cur_group_len = 2 + ((req.seed.wrapping_add(col_idx as u64) & 1) as usize);
            for r in 0..n {
                group_ids.push(gid);
                in_group += 1;
                if r + 1 < n {
                    if in_group >= cur_group_len {
                        gap_weights.push(1.48f32);
                        gid += 1;
                        in_group = 0;
                        cur_group_len =
                            2 + (((req.seed.wrapping_add((gid + col_idx) as u64)) & 1) as usize);
                    } else {
                        gap_weights.push(0.62f32);
                    }
                }
            }
        } else {
            for r in 0..n {
                group_ids.push(if req.enable_grouping && n == 2 { 0 } else { r });
                if r + 1 < n {
                    gap_weights.push(1.0f32);
                }
            }
        }

        let start_global = global_idx - n;
        let min_gap = (base_size * 0.08).max(2.0);
        let sum_char_h: f32 = scales.iter().map(|&s| base_size * s).sum::<f32>();
        let sum_gap_w: f32 = gap_weights.iter().sum::<f32>().max(1.0);
        let base_gaps_total = min_gap * sum_gap_w;
        let sum_h = sum_char_h + base_gaps_total;
        let fit_mul = if sum_h > usable_h {
            (usable_h - base_gaps_total).max(12.0) / sum_char_h.max(1.0)
        } else {
            1.0
        };
        let extra_space = (usable_h - (sum_char_h * fit_mul + base_gaps_total)).max(0.0);
        // V12.2 传统立轴“字距紧、行距宽、天头地脚留白”：限制单步字距上限，杜绝少字长轴拉出百像素大空洞
        let mut capped_gaps_total = 0.0f32;
        for &gw in &gap_weights {
            let raw_g = min_gap * gw + (extra_space * 0.65) * (gw / sum_gap_w);
            let max_g = (base_size * fit_mul * 0.44 * gw).max(min_gap * gw);
            capped_gaps_total += raw_g.min(max_g);
        }
        let col_actual_h = sum_char_h * fit_mul + capped_gaps_total;
        let top_air = (usable_h - col_actual_h).max(0.0) * 0.18;
        let mut cursor_y = margin + top_air;

        for (r, &ch_char) in glyphs.iter().enumerate() {
            if is_chinese_punctuation(ch_char) {
                if let Some(prev) = chars_out.last() {
                    let px = (prev.x + prev.w * 0.94).min(cw - 4.0);
                    let py = (prev.y + prev.h * 0.96).min(ch - 4.0);
                    punctuation_dots
                        .push([(px * 100.0).round() / 100.0, (py * 100.0).round() / 100.0]);
                }
                cursor_y += (base_size * fit_mul * 0.35).max(6.0);
                continue;
            }
            let g_idx = start_global + r;
            let cycle_pos = g_idx % dip_cycle;
            let dip_before = cycle_pos == 0;
            let phase_str = phase_name(cycle_pos, dip_cycle);
            let sc = scales[r];
            let w = (base_size * sc * fit_mul).min(col_pitch - 4.0).max(8.0);
            let h = (base_size * sc * fit_mul).min(col_row_pitch - 2.0).max(8.0);
            let sway = sways[r];
            let half_col_min = col_cx - col_pitch * 0.5 + 2.0;
            let half_col_max = col_cx + col_pitch * 0.5 - 2.0 - w;
            let x = (col_cx + sway - w * 0.5).clamp(half_col_min, half_col_max.max(half_col_min));
            let y = cursor_y.min((ch - margin - h).max(margin));
            let step_gap = if r < gap_weights.len() {
                let gw = gap_weights[r];
                let raw_g = min_gap * gw + (extra_space * 0.65) * (gw / sum_gap_w);
                let max_g = (base_size * fit_mul * 0.44 * gw).max(min_gap * gw);
                raw_g.min(max_g)
            } else {
                0.0
            };
            cursor_y = y + h + step_gap;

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
                angle_deg: 0.0,
                group_id: group_ids[r],
            });
        }
    }

    // V6.0 落款列布局（置于最左侧，字号约 0.58x，顶部低头下沉）
    let mut colophon_chars = Vec::new();
    let colo_cx = margin + col_pitch * 0.41;
    let mut seal_anchor_x = colo_cx;
    let mut seal_anchor_y = ch - margin - base_size * 1.4;
    if has_colophon {
        let c_size = (base_size * 0.58).clamp((base_size * 0.44).max(14.0), 96.0);
        let c_gap = (c_size * 0.16).max(2.0);
        let raw_needed = colophon_glyphs.len() as f32 * (c_size + c_gap);
        // 竖排立轴落款锚定在末列中下部黄金留白区（预留底部名章/字章空间）
        let seal_reserve = c_size * 2.5;
        let bottom_limit = (ch - margin - seal_reserve).max(margin + c_size * 1.5);
        let desired_start = (bottom_limit - raw_needed).max(margin + usable_h * 0.34);
        let start_y =
            desired_start.min((ch - margin - seal_reserve - c_size).max(margin + usable_h * 0.22));
        let max_colo_h = (bottom_limit - start_y).max(c_size * 1.5);
        let c_fit = if raw_needed > max_colo_h {
            (max_colo_h / raw_needed).clamp(0.76, 1.0)
        } else {
            1.0
        };
        let eff_c = (c_size * c_fit).max(10.0);
        let eff_g = c_gap * c_fit;
        let mut cy = start_y;
        for (r, &ch_char) in colophon_glyphs.iter().enumerate() {
            let x = (colo_cx - eff_c * 0.5).clamp(margin * 0.5, cw - margin - eff_c);
            colophon_chars.push(CalligraphyCharBox {
                char: ch_char.to_string(),
                col: col_count,
                row: r,
                x: (x * 100.0).round() / 100.0,
                y: (cy * 100.0).round() / 100.0,
                w: (eff_c * 100.0).round() / 100.0,
                h: (eff_c * 100.0).round() / 100.0,
                scale: 0.58,
                x_sway_px: 0.0,
                zhuang_ku_phase: if r == 0 { "saturated" } else { "moist" }.to_string(),
                dip_before: r == 0,
                angle_deg: 0.0,
                group_id: r,
            });
            cy += eff_c + eff_g;
        }
        seal_anchor_x = colo_cx;
        seal_anchor_y = (cy + eff_c * 0.55).min(ch - margin - c_size * 1.4);
    } else if let Some(&last_cx) = column_centers_x.last() {
        seal_anchor_x = (last_cx - col_pitch * 0.68).max(margin + base_size * 0.35);
    }

    // V6.0 自动计算引首章 + 名章/字章 + 压角章落位
    let seal_sz = (base_size * 0.56).clamp(18.0, 64.0);
    let mut seal_slots = Vec::with_capacity(4);
    if let Some(&first_cx) = column_centers_x.first() {
        let yinshou_x = (first_cx + col_pitch * 0.44).min(cw - seal_sz * 0.65);
        let yinshou_y = (margin + base_size * 0.65).clamp(seal_sz * 0.7, ch * 0.35);
        seal_slots.push(CalligraphySealSlot {
            role: "yinshou".to_string(),
            style: "zhuwen".to_string(),
            center_x: (yinshou_x * 100.0).round() / 100.0,
            center_y: (yinshou_y * 100.0).round() / 100.0,
            size_px: (seal_sz * 0.92 * 100.0).round() / 100.0,
        });
    }
    let ming_y = seal_anchor_y.clamp(margin + seal_sz, ch - margin - seal_sz * 1.8);
    let zi_y = (ming_y + seal_sz * 1.35).min(ch - margin - seal_sz * 0.55);
    seal_slots.push(CalligraphySealSlot {
        role: "mingzhang".to_string(),
        style: "baiwen".to_string(),
        center_x: (seal_anchor_x * 100.0).round() / 100.0,
        center_y: (ming_y * 100.0).round() / 100.0,
        size_px: (seal_sz * 100.0).round() / 100.0,
    });
    seal_slots.push(CalligraphySealSlot {
        role: "zizhang".to_string(),
        style: "zhuwen".to_string(),
        center_x: (seal_anchor_x * 100.0).round() / 100.0,
        center_y: (zi_y * 100.0).round() / 100.0,
        size_px: (seal_sz * 100.0).round() / 100.0,
    });
    seal_slots.push(CalligraphySealSlot {
        role: "yajiao".to_string(),
        style: "zhuwen".to_string(),
        center_x: ((cw - margin * 0.65).min(cw - seal_sz * 0.65) * 100.0).round() / 100.0,
        center_y: ((ch - margin * 0.65).min(ch - seal_sz * 0.65) * 100.0).round() / 100.0,
        size_px: (seal_sz * 0.95 * 100.0).round() / 100.0,
    });

    let preset = CalligraphyPreset::for_style(style_norm);
    let dip_schedule = plan_calligraphy_dip_schedule(&chars_out, &preset, base_size, req.seed);
    CalligraphySheetLayout {
        style: style_norm.to_string(),
        format: fmt.to_string(),
        column_count: col_count,
        total_chars: chars_out.len(),
        base_char_size_px: (base_size * 100.0).round() / 100.0,
        column_centers_x,
        chars: chars_out,
        colophon_chars,
        seal_slots,
        fan_center: None,
        fan_outer_radius: None,
        fan_inner_radius: None,
        dip_schedule,
        recommended_brush_params: Some(preset),
        punctuation_dots,
    }
}

#[inline]
fn phase_name(cycle_pos: usize, dip_cycle: usize) -> &'static str {
    if cycle_pos == 0 {
        "saturated"
    } else if cycle_pos * 3 < dip_cycle {
        "moist"
    } else if cycle_pos * 3 < dip_cycle * 2 {
        "semi_dry"
    } else {
        "dry_feibai"
    }
}

/// V6.0 古法书画界格样式（朱丝栏 / 乌丝栏 / 折扇扇骨界格）。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalligraphyGridStyle {
    /// 朱丝栏（宫廷写经/信笺朱砂细界格）
    ZhuSiLan,
    /// 乌丝栏（唐人写经/宋版淡墨细界格）
    WuSiLan,
    /// 折扇扇面弧线与扇骨辐射界格
    FanGrid,
}

impl CalligraphyGridStyle {
    pub fn parse(s: Option<&str>) -> Option<Self> {
        match s.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("zhusilan" | "zhu_si_lan" | "vermilion_grid" | "朱丝栏") => {
                Some(Self::ZhuSiLan)
            }
            Some("wusilan" | "wu_si_lan" | "ink_grid" | "乌丝栏") => Some(Self::WuSiLan),
            Some("fan_grid" | "fangrid" | "扇面格" | "扇骨") => Some(Self::FanGrid),
            _ => None,
        }
    }
}

/// V6.0 渲染古法朱丝栏/乌丝栏/折扇界格为透明底 RGBA 缓冲，可直接叠合至宣纸图层。
pub fn render_calligraphy_grid_rgba(
    canvas_w: u32,
    canvas_h: u32,
    layout: &CalligraphySheetLayout,
    style: CalligraphyGridStyle,
    line_alpha: f32,
) -> Vec<u8> {
    let w = canvas_w as usize;
    let h = canvas_h as usize;
    let mut rgba = vec![0u8; w.saturating_mul(h).saturating_mul(4)];
    if w == 0 || h == 0 {
        return rgba;
    }
    let a_u8 = (line_alpha.clamp(0.05, 1.0) * 255.0).round() as u8;
    let (cr, cg, cb) = match style {
        CalligraphyGridStyle::ZhuSiLan => (186u8, 56u8, 44u8),
        CalligraphyGridStyle::WuSiLan => (52u8, 50u8, 46u8),
        CalligraphyGridStyle::FanGrid => (154u8, 126u8, 92u8),
    };
    let mut put = |x: i32, y: i32, alpha: u8| {
        if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
            let i = ((y as usize) * w + (x as usize)) * 4;
            if alpha > rgba[i + 3] {
                rgba[i] = cr;
                rgba[i + 1] = cg;
                rgba[i + 2] = cb;
                rgba[i + 3] = alpha;
            }
        }
    };

    if style == CalligraphyGridStyle::FanGrid {
        let [fcx, fcy] = layout
            .fan_center
            .unwrap_or([canvas_w as f32 * 0.5, canvas_h as f32 * 1.18]);
        let outer_r = layout
            .fan_outer_radius
            .unwrap_or((canvas_w as f32 * 0.54).min(canvas_h as f32 * 1.06));
        let inner_r = layout.fan_inner_radius.unwrap_or(outer_r * 0.44);
        let span = 112.0f32;
        let deg_start = -90.0 - span * 0.5;
        // 外弧与内弧
        let steps = ((outer_r * span.to_radians()).ceil() as usize).max(120);
        for s in 0..=steps {
            let deg = deg_start + span * (s as f32 / steps as f32);
            let rad = deg.to_radians();
            for &r in &[outer_r, inner_r] {
                let px = (fcx + r * libm::cosf(rad)).round() as i32;
                let py = (fcy + r * libm::sinf(rad)).round() as i32;
                put(px, py, a_u8);
                put(px, py + 1, (a_u8 as f32 * 0.6) as u8);
            }
        }
        // 扇骨辐射线：与正文列+落款列严格对齐，确保每列字居中落在两根扇骨正中
        let ribs = (layout.column_count.max(1) + usize::from(!layout.colophon_chars.is_empty()))
            .clamp(2, 24);
        for k in 0..=ribs {
            let deg = deg_start + span * (k as f32 / ribs as f32);
            let rad = deg.to_radians();
            let (ca, sa) = (libm::cosf(rad), libm::sinf(rad));
            let r_steps = ((outer_r - inner_r).ceil() as usize).max(32);
            let rib_a = if k == 0 || k == ribs {
                a_u8
            } else {
                (a_u8 as f32 * 0.55) as u8
            };
            for s in 0..=r_steps {
                let r = inner_r + (outer_r - inner_r) * (s as f32 / r_steps as f32);
                put(
                    (fcx + r * ca).round() as i32,
                    (fcy + r * sa).round() as i32,
                    rib_a,
                );
            }
        }
        return rgba;
    }

    // 朱丝栏 / 乌丝栏：双层外框 + 列间细丝栏线
    let margin = (canvas_w.min(canvas_h) as f32 * 0.075).clamp(16.0, 96.0);
    let x0 = margin.round() as i32;
    let y0 = margin.round() as i32;
    let x1 = (canvas_w as f32 - margin).round() as i32;
    let y1 = (canvas_h as f32 - margin).round() as i32;
    // 外框（粗）+ 内框（细，内缩 4px）
    for &(bx0, by0, bx1, by1, thick, alpha) in &[
        (x0, y0, x1, y1, 2i32, a_u8),
        (
            x0 + 4,
            y0 + 4,
            x1 - 4,
            y1 - 4,
            1i32,
            (a_u8 as f32 * 0.85) as u8,
        ),
    ] {
        for t in 0..thick {
            for x in bx0..=bx1 {
                put(x, by0 + t, alpha);
                put(x, by1 - t, alpha);
            }
            for y in by0..=by1 {
                put(bx0 + t, y, alpha);
                put(bx1 - t, y, alpha);
            }
        }
    }
    // 栏线：根据 layout.column_centers_x 相邻中点绘制竖向界格丝线
    let inner_a = (a_u8 as f32 * 0.72) as u8;
    if layout.column_centers_x.len() >= 2 {
        for pair in layout.column_centers_x.windows(2) {
            let mid_x = ((pair[0] + pair[1]) * 0.5).round() as i32;
            for y in (y0 + 4)..=(y1 - 4) {
                put(mid_x, y, inner_a);
            }
        }
    }
    rgba
}

/// V6.0 整篇书法延时挥毫节奏帧节点。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CalligraphyTimelapseFrame {
    pub seq: usize,
    pub char: String,
    pub is_colophon: bool,
    pub col: usize,
    pub row: usize,
    pub start_ms: u32,
    pub duration_ms: u32,
    pub dip_pause_ms: u32,
    pub zhuang_ku_phase: String,
}

/// V6.0 基于整篇章法规划生成自然书写延时时间轴（含蘸墨停顿、列间换气、狂草快慢起伏）。
pub fn build_calligraphy_timelapse_schedule(
    layout: &CalligraphySheetLayout,
    total_duration_ms: u32,
) -> Vec<CalligraphyTimelapseFrame> {
    let all_count = layout.chars.len() + layout.colophon_chars.len();
    if all_count == 0 {
        return Vec::new();
    }
    let total_ms = total_duration_ms.max(1000) as f32;
    let mut raw_weights = Vec::with_capacity(all_count);
    let mut prev_col: Option<usize> = None;

    for c in &layout.chars {
        let phase_w = match c.zhuang_ku_phase.as_str() {
            "saturated" => 1.18f32,
            "dry_feibai" => 0.82f32,
            _ => 1.0f32,
        };
        let dip_w = if c.dip_before { 0.42f32 } else { 0.0 };
        let col_gap_w = if prev_col.is_some_and(|pc| pc != c.col) {
            0.30f32
        } else {
            0.0
        };
        raw_weights.push((phase_w, dip_w + col_gap_w));
        prev_col = Some(c.col);
    }
    for (idx, _) in layout.colophon_chars.iter().enumerate() {
        raw_weights.push((0.72f32, if idx == 0 { 0.55f32 } else { 0.0 }));
    }

    let sum_w: f32 = raw_weights.iter().map(|(d, p)| d + p).sum::<f32>().max(1.0);
    let scale = total_ms / sum_w;
    let mut cursor = 0.0f32;
    let mut out = Vec::with_capacity(all_count);

    for (i, c) in layout.chars.iter().enumerate() {
        let (dw, pw) = raw_weights[i];
        let pause_ms = (pw * scale).round() as u32;
        cursor += pause_ms as f32;
        let dur_ms = (dw * scale).round().max(40.0) as u32;
        out.push(CalligraphyTimelapseFrame {
            seq: i,
            char: c.char.clone(),
            is_colophon: false,
            col: c.col,
            row: c.row,
            start_ms: cursor.round() as u32,
            duration_ms: dur_ms,
            dip_pause_ms: pause_ms,
            zhuang_ku_phase: c.zhuang_ku_phase.clone(),
        });
        cursor += dur_ms as f32;
    }
    let base_seq = layout.chars.len();
    for (j, c) in layout.colophon_chars.iter().enumerate() {
        let (dw, pw) = raw_weights[base_seq + j];
        let pause_ms = (pw * scale).round() as u32;
        cursor += pause_ms as f32;
        let dur_ms = (dw * scale).round().max(35.0) as u32;
        out.push(CalligraphyTimelapseFrame {
            seq: base_seq + j,
            char: c.char.clone(),
            is_colophon: true,
            col: c.col,
            row: c.row,
            start_ms: cursor.round() as u32,
            duration_ms: dur_ms,
            dip_pause_ms: pause_ms,
            zhuang_ku_phase: c.zhuang_ku_phase.clone(),
        });
        cursor += dur_ms as f32;
    }
    out
}
