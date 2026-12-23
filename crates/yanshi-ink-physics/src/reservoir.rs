//! 模块 4：有状态笔肚蓄墨—耗墨—蘸墨状态机。
//!
//! 模拟画师“蘸一次墨 → 连续挥毫 4–6 笔（焦 → 浓 → 淡 → 枯）→ 再蘸水/墨”的自然行笔节奏。

use serde::{Deserialize, Serialize};

/// `dip_ink` 蘸墨操作参数（对应 `AtomKind::DipInk` 载荷）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DipInkParams {
    /// 笔槽标识（默认 `"primary"`）。
    #[serde(default = "default_brush_slot")]
    pub brush_slot: String,
    /// 笔肚清水储备 `0.0..=1.0`。
    #[serde(default = "default_water_load")]
    pub water_load: f32,
    /// 笔肚淡墨储备 `0.0..=1.0`。
    #[serde(default = "default_belly_ink")]
    pub belly_ink: f32,
    /// 笔尖浓墨储备 `0.0..=1.0`。
    #[serde(default = "default_tip_ink")]
    pub tip_ink: f32,
    /// 笔尖主色 RGB。
    #[serde(default = "default_ink_rgb")]
    pub tip_rgb: [u8; 3],
    /// 笔肚底色 RGB（可同色不同浓淡，或色墨同蘸如花青+墨）。
    #[serde(default = "default_ink_rgb")]
    pub belly_rgb: [u8; 3],
    /// 关联模块 5 颜料物理类型（如 `"pine_soot"`, `"shi_qing"`）。
    #[serde(default = "default_pigment_type")]
    pub pigment_type: String,
    /// 舔笔/掭笔刮去多余水分与浮墨比例 `0.0..=0.8`。
    #[serde(default)]
    pub wipe_excess: f32,
    /// V6.0 掭笔理锋：是否在蘸墨时顺带聚拢散开的笔锋并清零绞锋扭力（默认 `true`）。
    #[serde(default = "default_reshape_tip")]
    pub reshape_tip: bool,
}

fn default_reshape_tip() -> bool {
    true
}

fn default_brush_slot() -> String {
    "primary".to_string()
}
fn default_water_load() -> f32 {
    0.72
}
fn default_belly_ink() -> f32 {
    0.28
}
fn default_tip_ink() -> f32 {
    0.90
}
fn default_ink_rgb() -> [u8; 3] {
    [14, 13, 12]
}
fn default_pigment_type() -> String {
    "pine_soot".to_string()
}

impl Default for DipInkParams {
    fn default() -> Self {
        Self {
            brush_slot: default_brush_slot(),
            water_load: default_water_load(),
            belly_ink: default_belly_ink(),
            tip_ink: default_tip_ink(),
            tip_rgb: default_ink_rgb(),
            belly_rgb: default_ink_rgb(),
            pigment_type: default_pigment_type(),
            wipe_excess: 0.0,
            reshape_tip: true,
        }
    }
}

/// 挂接在文档物理世界中的有状态毛笔蓄墨器（按 `brush_slot` 持久化，支持 Atom 重放回滚）。
/// V6.0 跨笔锋势记忆（行草书“笔断意连、顺锋切入、借势翻锋”与散锋累积状态）。
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BrushTipCarryover {
    pub last_end_pos: [f32; 2],
    pub last_dir: [f32; 2],
    pub tip_torsion: f32,
    pub splay_accum: f32,
    pub valid: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushReservoirState {
    pub tip_ink: f32,
    pub belly_ink: f32,
    pub water_load: f32,
    pub tip_rgb: [u8; 3],
    pub belly_rgb: [u8; 3],
    pub pigment_id: String,
    pub total_travel_px: f32,
    /// V6.0 跨笔锋势与散锋记忆状态（按 brush_slot 持久化）。
    #[serde(default)]
    pub carryover: BrushTipCarryover,
}

impl Default for BrushReservoirState {
    fn default() -> Self {
        Self::from_dip(&DipInkParams::default())
    }
}

impl BrushReservoirState {
    /// 由一次 `dip_ink` 初始化/重置蓄墨器。
    pub fn from_dip(p: &DipInkParams) -> Self {
        let keep = (1.0 - p.wipe_excess.clamp(0.0, 0.85)).max(0.15);
        Self {
            tip_ink: (p.tip_ink.clamp(0.0, 1.0) * (0.35 + 0.65 * keep)).clamp(0.0, 1.0),
            belly_ink: (p.belly_ink.clamp(0.0, 1.0) * (0.45 + 0.55 * keep)).clamp(0.0, 1.0),
            water_load: (p.water_load.clamp(0.0, 1.0) * keep).clamp(0.0, 1.0),
            tip_rgb: p.tip_rgb,
            belly_rgb: p.belly_rgb,
            pigment_id: p.pigment_type.clone(),
            total_travel_px: 0.0,
            carryover: BrushTipCarryover::default(),
        }
    }

    /// V6.0 蘸墨更新现有蓄墨器（保留或按 `reshape_tip` 聚拢笔锋状态）。
    pub fn apply_dip(&mut self, p: &DipInkParams) {
        let prev_carryover = self.carryover;
        *self = Self::from_dip(p);
        if !p.reshape_tip {
            self.carryover = prev_carryover;
        }
    }

    /// 沿笔画单步耗墨：
    /// - `tip_ink` 消耗最快，并由笔肚水分向笔尖缓慢毛细稀释补充；
    /// - `water_load` 次之；
    /// - `belly_ink` 最慢；
    ///
    /// 返回当前步的 `(有效笔尖墨浓, 有效笔肚墨浓, 有效含水量)`。
    #[inline]
    pub fn deplete_step(
        &mut self,
        step_px: f32,
        contact_width_px: f32,
        paper_absorb_rate: f32,
    ) -> (f32, f32, f32) {
        let eff_tip = self.tip_ink.clamp(0.0, 1.0);
        let eff_belly = self.belly_ink.clamp(0.0, 1.0);
        let eff_water = self.water_load.clamp(0.0, 1.0);

        if step_px <= 0.0 {
            return (eff_tip, eff_belly, eff_water);
        }

        // 归一化纸面吸墨强度（生宣 0.18 -> ~1.0，熟宣 0.03 -> ~0.35）
        let absorb_factor = (0.25 + paper_absorb_rate * 4.2).clamp(0.25, 1.5);
        // 大号宽笔（斗笔/大羊毫）笔肚蓄墨容积随笔径增大，使用平方根亚线性缩放（0.45..1.20）
        let area_factor = (contact_width_px / 16.0).max(0.01).sqrt().clamp(0.45, 1.20);
        // 颜料悬浮黏度调制：重矿物颗粒挂纸更快（~1.16x），植物透明色流动性更强（~0.92x）
        let pigment_drain_mul = match self.pigment_id.as_str() {
            "shi_qing" | "tou_qing" | "er_qing" | "shi_lv" | "tou_lv" | "er_lv"
            | "zhu_sha" | "hu_fen" | "zhe_shi" => 1.15,
            "hua_qing" | "teng_huang" | "yan_zhi" | "shu_hong" => 0.92,
            _ => 1.0,
        };
        let base_drain = step_px * 0.00020 * absorb_factor * area_factor * pigment_drain_mul;

        // 1. 笔尖消耗最快（~1.65x）
        self.tip_ink = (self.tip_ink - base_drain * 1.65).max(0.0);
        // 2. 水分次之（~0.95x）
        self.water_load = (self.water_load - base_drain * 0.95).max(0.0);
        // 3. 笔肚淡墨最慢（~0.55x）
        self.belly_ink = (self.belly_ink - base_drain * 0.55).max(0.0);

        // 4. 双向毛细均衡：
        //    - 笔尖浓、笔肚淡时，笔肚清水向笔尖毛细稀释；
        //    - 笔尖耗竭而笔肚仍有余墨余水时，笔腹向笔尖微弱续墨（笔腹补墨）
        if self.water_load > 0.05 {
            if self.tip_ink > self.belly_ink {
                let dilute = (base_drain * 0.45 * self.water_load).min(0.15);
                self.tip_ink += (self.belly_ink - self.tip_ink) * dilute;
            } else if self.water_load > 0.14 && self.belly_ink > self.tip_ink + 0.02 {
                let replenish = (base_drain * 0.28 * self.water_load).min(0.08);
                self.tip_ink += (self.belly_ink - self.tip_ink) * replenish;
            }
        }

        let prev_tick = (self.total_travel_px * 0.08) as u32;
        self.total_travel_px += step_px;
        let next_tick = (self.total_travel_px * 0.08) as u32;

        // 5. 一笔双色/三色毛细混色：高含水行笔时，笔肚底色沿笔毫缓慢向笔尖洇融
        if self.tip_rgb != self.belly_rgb && self.water_load > 0.14 && next_tick > prev_tick {
            let ticks = (next_tick - prev_tick).min(16) as i32;
            let step_rate = (0.018 * absorb_factor * self.water_load).clamp(0.002, 0.06);
            let blend = (1.0 - (1.0 - step_rate).powi(ticks)).clamp(0.0, 0.22);
            for ch in 0..3 {
                let t_c = self.tip_rgb[ch] as i32;
                let b_c = self.belly_rgb[ch] as i32;
                let diff = b_c - t_c;
                if diff != 0 {
                    let mut delta = (diff as f32 * blend).round() as i32;
                    if delta == 0 && diff.abs() >= 10 && self.water_load > 0.28 {
                        delta = diff.signum();
                    }
                    self.tip_rgb[ch] = (t_c + delta).clamp(0, 255) as u8;
                }
            }
        }

        // 6. 散锋动态演化：渴墨/枯笔阶段笔毫散锋累积；饱水行笔时毛细表面张力促使散锋局部自然聚拢
        if self.water_load < 0.34 {
            let dry_rate = ((0.34 - self.water_load) / 0.34).clamp(0.0, 1.0);
            self.carryover.splay_accum =
                (self.carryover.splay_accum + step_px * 0.00055 * dry_rate).clamp(0.0, 0.85);
        } else if self.water_load > 0.58 && self.carryover.splay_accum > 0.0 {
            let wet_cohesion = ((self.water_load - 0.58) / 0.42).clamp(0.0, 1.0);
            self.carryover.splay_accum =
                (self.carryover.splay_accum - step_px * 0.00028 * wet_cohesion).max(0.0);
        }

        (eff_tip, eff_belly, eff_water)
    }

    /// V4.6 一蘸多字“涨—润—渴—枯”阶段判定，辅助连续书写的蘸墨与枯飞白节奏。
    pub fn zhuang_ku_phase(&self) -> &'static str {
        let energy = self.tip_ink * 0.55 + self.water_load * 0.45;
        if energy >= 0.72 {
            "saturated_run"
        } else if energy >= 0.46 {
            "rich_nong"
        } else if energy >= 0.24 {
            "thirsty_ke"
        } else {
            "dry_feibai"
        }
    }

    /// 导出给 MCP `brush_stroke` 回执的简洁余量结构。
    pub fn remaining_json(&self) -> serde_json::Value {
        serde_json::json!({
            "tip_ink": (self.tip_ink * 1000.0).round() / 1000.0,
            "belly_ink": (self.belly_ink * 1000.0).round() / 1000.0,
            "water_load": (self.water_load * 1000.0).round() / 1000.0,
            "total_travel_px": (self.total_travel_px * 10.0).round() / 10.0,
            "pigment_type": self.pigment_id,
            "zhuang_ku_phase": self.zhuang_ku_phase(),
            "splay_accum": (self.carryover.splay_accum * 1000.0).round() / 1000.0,
            "tip_torsion": (self.carryover.tip_torsion * 1000.0).round() / 1000.0,
        })
    }
}
