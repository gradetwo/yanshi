//! 模块 1：3D 弹性笔毫束力学模型与非对称水滴/侧锋扁笔/散锋接触面光栅化（V4.4）。

use crate::pigment_alum::PigmentPhysicsSpec;
use crate::reservoir::BrushReservoirState;
use crate::tile_field::{
    grid_hash_2d, hash_to_unit_f32, smoothstep, splitmix64, value_noise_2d, PixelRect,
};
use crate::xuan_substrate::{
    dry_brush_grazing_mask_with_speed, sample_paper_height_and_vein_fast, sample_paper_height_fast,
    PaperSubstrateSpec,
};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;

thread_local! {
    static BAND_PAPER_H: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) };
    static BAND_PAPER_V: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) };
}

/// V6.0 传统毛笔毫性分类（决定刚度、回弹速度、蓄水容量与锋颖锐度）。
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushHairKind {
    #[default]
    Standard,
    /// 狼毫：弹性强、回弹迅捷、聚锋锐利、蓄水适中（楷/行/兰竹）
    LangHao,
    /// 羊毫：柔软丰润、蓄水极丰、回弹舒缓、铺毫宽厚（泼墨/榜书/润墨）
    YangHao,
    /// 兼毫：外羊内狼、刚柔并济、蓄墨与弹力均衡（行楷通用）
    JianHao,
    /// 紫毫（兔毫）：锋颖如锥、刚劲弹跳、最宜瘦金/小楷/魏碑
    ZiHao,
    /// 鸡毫 / 长锋：超长极柔、滞后摆幅大、最宜狂草长弧使转
    JiHao,
    /// 斗笔 / 排刷：超大笔肚与蓄水容量、阔幅渲染
    DouBi,
    /// 勾线 / 鼠须：细劲弹性、稳定中锋细线
    GouXian,
    /// 枯笔 / 竹笔：高摩擦高散锋阈值、天生苍茫飞白
    KuBi,
}

fn default_rebound_speed() -> f32 {
    0.65
}
fn default_water_capacity_mul() -> f32 {
    1.0
}
fn default_tip_sharpness() -> f32 {
    0.72
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BristleProfile {
    pub belly_radius_px: f32,
    pub length_px: f32,
    pub stiffness: f32,
    pub friction: f32,
    pub split_threshold: f32,
    pub sub_tuft_count: u8,
    /// V6.0 毫性枚举（狼毫/羊毫/兼毫/紫毫/鸡毫/斗笔等）
    #[serde(default)]
    pub hair_kind: BrushHairKind,
    /// V6.0 提笔与转折后笔毫回弹复原速度（0.1..1.0；紫毫/狼毫极快，羊毫/鸡毫舒缓）
    #[serde(default = "default_rebound_speed")]
    pub rebound_speed: f32,
    /// V6.0 毫性蓄墨/蓄水容量倍率（羊毫/斗笔 >1.4，狼毫/紫毫 0.68..0.80）
    #[serde(default = "default_water_capacity_mul")]
    pub water_capacity_mul: f32,
    /// V6.0 笔锋锐度（0.2..1.0；紫毫/狼毫尖锐爽利，羊毫圆润浑厚）
    #[serde(default = "default_tip_sharpness")]
    pub tip_sharpness: f32,
}

impl BristleProfile {
    pub fn for_brush(brush_name: &str, size_px: f32) -> Self {
        let r = (size_px * 0.5).max(1.0);
        let lower = brush_name.to_ascii_lowercase();
        if lower.contains("zihao") || lower.contains("tuhao") || lower.contains("紫毫") {
            Self {
                belly_radius_px: r,
                length_px: (r * 1.9).max(5.0),
                stiffness: 0.86,
                friction: 0.52,
                split_threshold: 0.24,
                sub_tuft_count: 3,
                hair_kind: BrushHairKind::ZiHao,
                rebound_speed: 0.94,
                water_capacity_mul: 0.68,
                tip_sharpness: 0.96,
            }
        } else if lower.contains("jihao")
            || lower.contains("changfeng")
            || lower.contains("鸡毫")
            || lower.contains("长锋")
        {
            Self {
                belly_radius_px: r,
                length_px: (r * 3.1).max(8.0),
                stiffness: 0.16,
                friction: 0.70,
                split_threshold: 0.42,
                sub_tuft_count: 6,
                hair_kind: BrushHairKind::JiHao,
                rebound_speed: 0.22,
                water_capacity_mul: 1.56,
                tip_sharpness: 0.55,
            }
        } else if lower.contains("doubi")
            || lower.contains("paishua")
            || lower.contains("斗笔")
            || lower.contains("排刷")
        {
            Self {
                belly_radius_px: r,
                length_px: (r * 2.7).max(8.0),
                stiffness: 0.30,
                friction: 0.66,
                split_threshold: 0.34,
                sub_tuft_count: 6,
                hair_kind: BrushHairKind::DouBi,
                rebound_speed: 0.38,
                water_capacity_mul: 1.85,
                tip_sharpness: 0.38,
            }
        } else if lower.contains("jianhao") || lower.contains("兼毫") {
            Self {
                belly_radius_px: r,
                length_px: (r * 2.1).max(5.0),
                stiffness: 0.58,
                friction: 0.62,
                split_threshold: 0.38,
                sub_tuft_count: 5,
                hair_kind: BrushHairKind::JianHao,
                rebound_speed: 0.64,
                water_capacity_mul: 1.12,
                tip_sharpness: 0.70,
            }
        } else if lower.contains("yanghao")
            || lower.contains("baiyun")
            || lower.contains("wash")
            || lower.contains("羊毫")
        {
            Self {
                belly_radius_px: r,
                length_px: (r * 2.4).max(6.0),
                stiffness: 0.35,
                friction: 0.65,
                split_threshold: 0.36,
                sub_tuft_count: 5,
                hair_kind: BrushHairKind::YangHao,
                rebound_speed: 0.34,
                water_capacity_mul: 1.48,
                tip_sharpness: 0.42,
            }
        } else if lower.contains("langhao") || lower.contains("shufa") || lower.contains("狼毫") {
            Self {
                belly_radius_px: r,
                length_px: (r * 2.0).max(5.0),
                stiffness: 0.78,
                friction: 0.58,
                split_threshold: 0.30,
                sub_tuft_count: 4,
                hair_kind: BrushHairKind::LangHao,
                rebound_speed: 0.88,
                water_capacity_mul: 0.78,
                tip_sharpness: 0.90,
            }
        } else if lower.contains("gouxian")
            || lower.contains("yemao")
            || lower.contains("hair")
            || lower.contains("shuxu")
        {
            Self {
                belly_radius_px: r.min(6.0),
                length_px: (r * 1.8).max(4.0),
                stiffness: 0.86,
                friction: 0.45,
                split_threshold: 0.20,
                sub_tuft_count: 3,
                hair_kind: BrushHairKind::GouXian,
                rebound_speed: 0.92,
                water_capacity_mul: 0.65,
                tip_sharpness: 0.95,
            }
        } else if lower.contains("kubi") || lower.contains("feibai") || lower.contains("dry") {
            Self {
                belly_radius_px: r,
                length_px: (r * 2.2).max(6.0),
                stiffness: 0.68,
                friction: 0.72,
                split_threshold: 0.62,
                sub_tuft_count: 7,
                hair_kind: BrushHairKind::KuBi,
                rebound_speed: 0.72,
                water_capacity_mul: 0.75,
                tip_sharpness: 0.76,
            }
        } else {
            Self {
                belly_radius_px: r,
                length_px: (r * 2.1).max(5.0),
                stiffness: 0.58,
                friction: 0.62,
                split_threshold: 0.38,
                sub_tuft_count: 5,
                hair_kind: BrushHairKind::Standard,
                rebound_speed: 0.65,
                water_capacity_mul: 1.0,
                tip_sharpness: 0.72,
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct BristleState {
    pub root_pos: [f32; 3],
    pub tip_pos: [f32; 2],
    pub bend_vec: [f32; 2],
    pub flatten_ratio: f32,
    pub twist_rad: f32,
    pub split_factor: f32,
    pub corner_flare: f32,
    /// Calligraphy V4.5：方折翻锋激活度（0..1）、折点坐标与外肩法向量
    pub corner_chisel: f32,
    pub corner_chisel_pos: [f32; 2],
    pub corner_chisel_outer: [f32; 2],
    /// 上一微步接触半径（用于检测骤按铺毫 dw/ds 挤墨增强）
    pub prev_w_contact: f32,
    /// 使转绞转微扭力（行草弧弯处笔毫自然微偏）
    pub tip_torsion: f32,
    /// V6.1 上一微步笔杆自转角（度，用于捻管调锋增量计算）
    pub prev_roll_deg: Option<f32>,
    /// V12.0 P0-3：上一微步压感值（用于狼毫骨节压感骤变调制）
    pub prev_pressure: Option<f32>,
}

#[derive(Copy, Clone, Debug)]
pub struct StrokeSamplePoint {
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
    pub tilt_x: f32,
    pub tilt_y: f32,
    pub width: Option<f32>,
    pub width_left: Option<f32>,
    pub width_right: Option<f32>,
    pub nib_angle_deg: Option<f32>,
    pub dwell: f32,
    /// V4.8 可选采样时间戳（毫秒）。提供有效递增 `time_ms` 时按真实物理速度驱动 `speed_dynamics`；
    /// 缺失时自动由压感 `pressure` 与驻笔 `dwell` 反推隐含速度，防止重按弯笔误触发平行空心飞白。
    pub time_ms: Option<f32>,
    /// V6.0 书法停笔物理时长（毫秒，可选）：驱动毛细持续浸润与墨晕自然扩张。
    pub dwell_ms: Option<f32>,
    /// V6.0 显式三维笔根离纸高度（归一化至笔毫长度 L：<=0 全按铺毫，0..1 部分接触，>=1 悬空离纸不落墨）。
    pub z: Option<f32>,
    /// V6.1 笔杆自转/捻管角（度，可选）：与 `(x, y, z, tilt_x, tilt_y)` 构成完整 6-DoF 毛笔姿态，驱动捻管调锋。
    pub roll_deg: Option<f32>,
    /// 逐点扁平度短/长轴比（0.25..=1.0，可选）：支持一笔之内从侧锋卧扫平滑提按转为中锋锐线。
    pub nib_ar: Option<f32>,
    /// 逐点侧倾角（度，可选）：叠加在当前行笔方位角上，控制扁锋刀口朝向。
    pub tilt_angle_deg: Option<f32>,
}

impl StrokeSamplePoint {
    /// 综合归一化驻笔权重 `dwell` 与物理停笔时长 `dwell_ms`（ms）返回有效驻笔强度 `0..=1.25`。
    #[inline]
    pub fn effective_dwell(&self) -> f32 {
        let base = self.dwell.clamp(0.0, 1.0);
        match self.dwell_ms {
            Some(ms) if ms > 0.0 => {
                let cap = 1.0 - libm::expf(-ms.min(2000.0) / 240.0);
                base.max(cap * 1.15)
            }
            _ => base,
        }
    }
}

impl Default for StrokeSamplePoint {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            pressure: 0.5,
            tilt_x: 0.0,
            tilt_y: 0.0,
            width: None,
            width_left: None,
            width_right: None,
            nib_angle_deg: None,
            dwell: 0.0,
            time_ms: None,
            dwell_ms: None,
            z: None,
            roll_deg: None,
            nib_ar: None,
            tilt_angle_deg: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct StrokeDepositBuffer {
    pub rect: PixelRect,
    pub water: Vec<f32>,
    pub pigment_mass: Vec<f32>,
    pub pigment_r: Vec<f32>,
    pub pigment_g: Vec<f32>,
    pub pigment_b: Vec<f32>,
    pub coverage: Vec<f32>,
    pub edge_barrier: Vec<f32>,
    pub has_edge_barrier: bool,
    pub granulation: f32,
    pub diffusivity: f32,
    pub is_opaque_mineral: bool,
    pub settling: f32,
    pub staining: f32,
    /// 本笔实际生效的平均有效墨密度（供 `brush_stroke` 诊断回执排查过度稀释）。
    pub effective_ink_density: f32,
}

impl StrokeDepositBuffer {
    pub fn new(rect: PixelRect, pigment: &PigmentPhysicsSpec) -> Self {
        let len = rect.width() * rect.height();
        Self {
            rect,
            water: vec![0.0; len],
            pigment_mass: vec![0.0; len],
            pigment_r: vec![0.0; len],
            pigment_g: vec![0.0; len],
            pigment_b: vec![0.0; len],
            coverage: vec![0.0; len],
            // V5.5 性能优化：edge_barrier 按需惰性分配，常规笔触零分配/零清零开销
            edge_barrier: Vec::new(),
            has_edge_barrier: false,
            granulation: pigment.granulation,
            diffusivity: pigment.diffusivity,
            is_opaque_mineral: pigment.is_opaque_mineral,
            settling: pigment.settling,
            staining: pigment.staining,
            effective_ink_density: 0.0,
        }
    }

    #[inline]
    pub fn set_edge_barrier(&mut self, idx: usize, val: f32) {
        if val <= 1e-4 {
            return;
        }
        if self.edge_barrier.is_empty() {
            self.edge_barrier.resize(self.water.len(), 0.0);
        }
        if val > self.edge_barrier[idx] {
            self.edge_barrier[idx] = val;
            self.has_edge_barrier = true;
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryStyle {
    #[default]
    Default,
    CangFeng,
    LuFeng,
    /// Calligraphy V4.5：45° 切锋斜入（平直斜切刃口，晋唐行楷/魏碑圭角方笔）
    QieFeng,
    /// V6.0 汉隶蚕头起笔（逆锋重顿成饱满圆厚蚕首）
    CanTou,
}

impl EntryStyle {
    pub fn parse(s: Option<&str>) -> Self {
        match s.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("cang_feng" | "cangfeng" | "hidden" | "藏锋") => Self::CangFeng,
            Some("lu_feng" | "lufeng" | "exposed" | "露锋") => Self::LuFeng,
            Some("qie_feng" | "qiefeng" | "chisel" | "切锋") => Self::QieFeng,
            Some("can_tou" | "cantou" | "silkworm" | "蚕头") => Self::CanTou,
            _ => Self::Default,
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitStyle {
    #[default]
    Default,
    HuiFeng,
    ChuFeng,
    /// Calligraphy V4.5：悬针竖/撇（末段匀速拉细如针尖）
    XuanZhen,
    /// Calligraphy V4.5：垂露竖（末段微顿回蓄成饱满露珠）
    ChuiLu,
    /// V6.0 汉隶燕尾波磔（末段重按铺开后斜挑出锋如燕尾）
    YanWei,
    /// V6.0 篆书玉筋圆收（收笔均匀圆润无波磔尖锋）
    ZhuanRound,
    /// 写意宽笔生宣雾散淡出（保持宽尾不收尖，末段柔和提笔淡化并扩大柔边弥散）
    MistFade,
}

impl ExitStyle {
    pub fn parse(s: Option<&str>) -> Self {
        match s.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("hui_feng" | "huifeng" | "return" | "回锋") => Self::HuiFeng,
            Some("chu_feng" | "chufeng" | "flick" | "出锋") => Self::ChuFeng,
            Some("xuan_zhen" | "xuanzhen" | "needle" | "悬针") => Self::XuanZhen,
            Some("chui_lu" | "chuilu" | "dewdrop" | "垂露") => Self::ChuiLu,
            Some("yan_wei" | "yanwei" | "swallowtail" | "燕尾") => Self::YanWei,
            Some("zhuan_round" | "zhuan" | "seal" | "篆圆") => Self::ZhuanRound,
            Some(
                "mist_fade" | "wash_fade" | "soft_lift" | "wu_san" | "san_feng" | "雾散" | "淡出",
            ) => Self::MistFade,
            _ => Self::Default,
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CornerStyle {
    #[default]
    Round,
    SquareChisel,
    Auto,
    /// V6.0 篆书均匀圆转（抑制折角棱角，全程玉筋等粗）
    ZhuanUniform,
}

impl CornerStyle {
    pub fn parse(s: Option<&str>) -> Self {
        match s.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("square_chisel" | "square" | "chisel" | "fangzhe" | "方折") => {
                Self::SquareChisel
            }
            Some("zhuan_uniform" | "zhuan" | "seal" | "篆圆转") => Self::ZhuanUniform,
            Some("auto" | "自动") => Self::Auto,
            _ => Self::Round,
        }
    }
}

/// V6.0 传统书法用锋姿态（中锋 / 侧锋 / 绞锋）。
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeMode {
    #[default]
    Default,
    /// 中锋行笔：笔锋居中、两边齐平、墨脊饱满（篆隶颜欧主笔）
    ZhongFeng,
    /// 侧锋取妍：笔锋偏侧、一侧峻利一侧毛糙（魏碑/米芾/行草刷字）
    CeFeng,
    /// 绞锋使转：增强笔毫扭转张力与行进节律（狂草/王铎）
    JiaoFeng,
}

impl EdgeMode {
    pub fn parse(s: Option<&str>) -> Self {
        match s.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("zhong_feng" | "zhongfeng" | "center" | "中锋") => Self::ZhongFeng,
            Some("ce_feng" | "cefeng" | "side" | "侧锋") => Self::CeFeng,
            Some("jiao_feng" | "jiaofeng" | "twisted" | "绞锋") => Self::JiaoFeng,
            _ => Self::Default,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ZhongFeng => "zhong_feng",
            Self::CeFeng => "ce_feng",
            Self::JiaoFeng => "jiao_feng",
            Self::Default => "default",
        }
    }
}

/// V6.0 声明式力度/速度变化曲线（支持传统书法命名曲线或自定义控制点数组）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StrokeCurve {
    /// 命名预设：`uniform` / `press_lift_press`（起按行提收顿）/ `taper_in` / `taper_out` /
    /// `wave_three_turns`（一波三折）/ `slow_fast_slow`（慢起疾行慢收）/ `fast_flick`（疾扫出锋）/ `hesitant_heavy`（涩行屋漏）
    Named(String),
    /// 自定义采样控制点（沿笔程 u∈[0,1] 等距分布，分段线性平滑插值，值域 0.05..2.5）
    ControlPoints(Vec<f32>),
}

impl StrokeCurve {
    /// 在归一化笔程 `u ∈ [0, 1]` 处评估曲线倍率/值。
    pub fn sample(&self, u: f32) -> f32 {
        let u = u.clamp(0.0, 1.0);
        match self {
            Self::ControlPoints(pts) => {
                if pts.is_empty() {
                    return 1.0;
                }
                if pts.len() == 1 {
                    return pts[0].clamp(0.05, 2.5);
                }
                let scaled = u * (pts.len() - 1) as f32;
                let idx = (scaled.floor() as usize).min(pts.len() - 2);
                let frac = scaled - idx as f32;
                let s = frac * frac * (3.0 - 2.0 * frac);
                (pts[idx] + (pts[idx + 1] - pts[idx]) * s).clamp(0.05, 2.5)
            }
            Self::Named(name) => {
                let lower = name.trim().to_ascii_lowercase();
                match lower.as_str() {
                    "press_lift_press" | "起按行提收顿" => {
                        // 起笔按重(1.18) -> 中段轻提(0.78) -> 收笔顿蓄(1.16)
                        1.18 - 0.40 * libm::sinf(u * core::f32::consts::PI)
                    }
                    "taper_in" | "轻入渐重" => 0.35 + 0.80 * smoothstep(0.0, 0.75, u),
                    "taper_out" | "重入渐轻" => 1.15 - 0.85 * smoothstep(0.25, 1.0, u),
                    "wave_three_turns" | "一波三折" => {
                        1.0 + 0.24 * libm::sinf(u * core::f32::consts::PI * 3.0)
                    }
                    "slow_fast_slow" | "慢起疾行慢收" => {
                        // 速度倍率：起收慢(0.45)，中段疾(1.65)
                        0.45 + 1.20 * libm::sinf(u * core::f32::consts::PI)
                    }
                    "fast_flick" | "疾扫出锋" => {
                        // 起笔稳(0.70)，后段骤疾甩锋(2.10)
                        0.70 + 1.40 * smoothstep(0.35, 1.0, u)
                    }
                    "hesitant_heavy" | "涩行屋漏" => {
                        // 慢行涩进并带微颤节奏(0.32..0.52)
                        0.42 + 0.10 * libm::sinf(u * core::f32::consts::PI * 5.0)
                    }
                    _ => 1.0,
                }
            }
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InkLoadDirection {
    #[default]
    Auto,
    Left,
    Right,
    Tilt,
    Top,
    Bottom,
}

impl InkLoadDirection {
    pub fn parse(s: Option<&str>) -> Self {
        match s.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("left" | "左") => Self::Left,
            Some("right" | "右") => Self::Right,
            Some("tilt" | "侧锋" | "倾角") => Self::Tilt,
            Some("top" | "up" | "上") => Self::Top,
            Some("bottom" | "down" | "下") => Self::Bottom,
            _ => Self::Auto,
        }
    }
}

/// V12.0 P0-1：侧锋卧笔「一笔分阴阳」笔锋朝向（决定浓墨锋侧与淡墨/清水根侧方位）。
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TipSide {
    #[default]
    Auto,
    Left,
    Right,
    /// 双侧蘸浓、中腹留淡（一笔成型圆柱体竹竿/枝干光影）。
    BothEdges,
}

impl TipSide {
    pub fn parse(s: Option<&str>) -> Self {
        match s.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("left" | "l" | "左") => Self::Left,
            Some("right" | "r" | "右") => Self::Right,
            Some("both_edges" | "double_edge" | "cylinder" | "双边浓" | "竹竿") => {
                Self::BothEdges
            }
            _ => Self::Auto,
        }
    }
}

/// V4.9 P0-1：扁笔笔锋随路径切线自动朝向模式。
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NibOrientation {
    /// 自动模式：传了 `nib_angle_deg` 用 `Fixed`；否则若 `nib_aspect_ratio < 0.35` 用 `Perpendicular`，其余用 `Tangent`。
    #[default]
    Auto,
    /// 沿运动切线方向（传统刀锋/中锋）。
    Tangent,
    /// 始终垂直于局部运动切线（卧笔侧锋横扫，大弯弧保持宽笔肚不收细）。
    Perpendicular,
    /// 锁定固定角度（配合 `nib_angle_deg`）。
    Fixed,
}

impl NibOrientation {
    pub fn parse(s: Option<&str>) -> Self {
        match s.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("tangent" | "切线" | "顺锋") => Self::Tangent,
            Some("perpendicular" | "perp" | "normal" | "side_sweep" | "垂直" | "卧笔") => {
                Self::Perpendicular
            }
            Some("fixed" | "lock" | "固定") => Self::Fixed,
            _ => Self::Auto,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Tangent => "tangent",
            Self::Perpendicular => "perpendicular",
            Self::Fixed => "fixed",
        }
    }
}

/// V4.9 P1-1：山石枯笔侧锋皴擦风格预设。
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CunCaStyle {
    #[default]
    None,
    /// 斧劈皴：宽侧锋、强锯齿咬边、明显纸谷留白。
    FuPi,
    /// 折带皴：干涩平推折转、高频搓擦震颤与细密飞白。
    ZheDai,
    /// 披麻皴：长丝缕干湿相间、柔和纸谷断续。
    PiMa,
}

impl CunCaStyle {
    pub fn parse(s: Option<&str>) -> Self {
        match s.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("fu_pi" | "fupi" | "axe" | "斧劈" | "斧劈皴") => Self::FuPi,
            Some("zhe_dai" | "zhedai" | "folded_belt" | "折带" | "折带皴") => Self::ZheDai,
            Some("pi_ma" | "pima" | "hemp" | "披麻" | "披麻皴") => Self::PiMa,
            _ => Self::None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::FuPi => "fu_pi",
            Self::ZheDai => "zhe_dai",
            Self::PiMa => "pi_ma",
        }
    }
}

/// V4.9 P1-1：山石枯笔侧锋皴擦物理参数。
/// V5.0 P1-4：山石皴擦横向由实入虚渐变方向。
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CunCaLateralFade {
    #[default]
    None,
    Left,
    Right,
    Both,
}

impl CunCaLateralFade {
    pub fn parse(s: Option<&str>) -> Self {
        match s.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("left" | "左" | "l") => Self::Left,
            Some("right" | "右" | "r") => Self::Right,
            Some("both" | "双向" | "sides") => Self::Both,
            _ => Self::None,
        }
    }
}

#[inline]
fn default_lateral_fade_strength() -> f32 {
    0.75
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CunCaConfig {
    pub style: CunCaStyle,
    /// 高频非周期法向搓擦震颤强度（0..1）。
    pub roughness: f32,
    /// 纸谷留白跳过概率/阈值强度（0..1）。
    pub paper_skip: f32,
    /// 侧向笔腹不规则毛刺宽度抖动（0..1）。
    pub width_jitter: f32,
    /// V5.0 P1-4：横向由实入虚渐变方向（默认 None）。
    #[serde(default)]
    pub lateral_fade: CunCaLateralFade,
    /// V5.0.1 P1-1：横向衰减强度（0..1，默认 0.75；小块怪石推荐 0.55，大幅山坡斧劈皴推荐 0.95）。
    #[serde(default = "default_lateral_fade_strength")]
    pub lateral_fade_strength: f32,
}

impl Default for CunCaConfig {
    fn default() -> Self {
        Self {
            style: CunCaStyle::None,
            roughness: 0.0,
            paper_skip: 0.0,
            width_jitter: 0.0,
            lateral_fade: CunCaLateralFade::None,
            lateral_fade_strength: 0.75,
        }
    }
}

impl CunCaConfig {
    pub fn from_style(style: CunCaStyle) -> Self {
        match style {
            CunCaStyle::None => Self::default(),
            CunCaStyle::FuPi => Self {
                style,
                roughness: 0.85,
                paper_skip: 0.62,
                width_jitter: 0.80,
                lateral_fade: CunCaLateralFade::None,
                lateral_fade_strength: 0.75,
            },
            CunCaStyle::ZheDai => Self {
                style,
                roughness: 0.78,
                paper_skip: 0.66,
                width_jitter: 0.64,
                lateral_fade: CunCaLateralFade::None,
                lateral_fade_strength: 0.75,
            },
            CunCaStyle::PiMa => Self {
                style,
                roughness: 0.60,
                paper_skip: 0.48,
                width_jitter: 0.46,
                lateral_fade: CunCaLateralFade::None,
                lateral_fade_strength: 0.75,
            },
        }
    }

    #[inline]
    pub fn is_enabled(&self) -> bool {
        self.style != CunCaStyle::None
            || self.roughness > 1e-3
            || self.paper_skip > 1e-3
            || self.width_jitter > 1e-3
    }
}

#[derive(Clone, Debug)]
pub struct BristleRasterConfig {
    pub profile: BristleProfile,
    pub pigment: PigmentPhysicsSpec,
    pub paper: PaperSubstrateSpec,
    pub seed: u64,
    pub paper_seed: u64,
    pub canvas_w: u32,
    pub canvas_h: u32,
    pub ink_density: f32,
    pub asymmetric_feather: f32,
    pub entry_style: EntryStyle,
    pub exit_style: ExitStyle,
    pub splay_boost: f32,
    pub ink_load_direction: InkLoadDirection,
    pub crisp_tip_edge: f32,
    pub nib_aspect_ratio: f32,
    /// 扁锋自动笔宽补偿：按扁锋纵横比补偿主轴半径，并在急转折/出钩处向 0.85 平滑回弹
    pub preserve_stroke_width: bool,
    pub nib_angle_deg: Option<f32>,
    pub corner_pivot_flare: f32,
    pub spline_tension: f32,
    pub corner_angle_deg: f32,
    /// V4.5 含水量物理稀释墨色强度（0.0=关闭稀释，默认 0.72）。
    pub water_dilutes_ink: f32,
    /// V4.5 宣纸纤维有机咬边粗糙度（0.0=解析光滑边，默认 1.0）。
    pub fiber_edge_roughness: f32,
    /// Calligraphy V4.5：切锋入纸与方折翻锋倾角（度，默认 45.0，相对画布水平顺时针）。
    pub entry_angle_deg: f32,
    /// Calligraphy V4.5：转折方圆风格（round / square_chisel / auto）。
    pub corner_style: CornerStyle,
    /// Calligraphy V4.5：书法纸墨咬合涩感（None 时随纸性自动设定；0..1 显式覆盖）。
    pub paper_bite: Option<f32>,
    /// Calligraphy V4.5：evolve_steps==0 且开启 ink_wet_merge 时收紧粗折外缘低 alpha 灰晕。
    pub trim_wet_merge_halo: bool,
    /// V4.6 真实运笔速度动力学强度（0.0=关闭，0.3..1.0=慢行涩进屋漏痕 / 疾扫轻提自动枯飞白）。
    pub speed_dynamics: f32,
    /// V4.6 三段蘸色笔根色 RGB 0..1（配合笔尖 tip_rgb 与笔肚 belly_rgb 实现一笔三色渐变，如胭脂→曙红→清水）。
    pub root_color: Option<[f32; 3]>,
    /// V4.6.1 非有状态蓄墨模式（`use_reservoir == false`）时启用自然呼吸保底，杜绝超长宽笔单笔中途归零断墨。
    pub stateless_stroke: bool,
    /// V4.7 可调耗墨倍率（默认 1.0；< 1.0 如 0.2 适合大排刷/斗笔长距离扫地，0.0=不耗墨）。
    pub depletion_scale: f32,
    /// V4.7 笔肚蓄墨池容量倍率（默认 1.0；如 3.0 表示 3 倍大排刷高容量蓄墨池）。
    pub reservoir_capacity: f32,
    /// V7.5 蓄墨底线保护（0.0..=0.85，默认 0.0 关闭；> 0 时有状态蓄墨耗墨不低于此底线）。
    pub ink_floor: f32,
    /// V4.8 离心飞白与长弧甩锋强度（0..1，默认 0.0；狂草默认 0.55）：弯弧内侧聚锋实墨、外侧离心散锋拉丝。
    pub centrifugal_splay: f32,
    /// V4.9 P0-1 扁笔随切线自动转锋模式（`Auto` / `Tangent` / `Perpendicular` / `Fixed`）。
    pub nib_orientation: NibOrientation,
    /// V4.9 P0-1 叠加在切线或垂直轴上的可选偏角（度，默认 0.0）。
    pub nib_offset_deg: f32,
    /// V4.9 P0-2a 对称无暗脊水膜模式：消除笔锋单侧浓墨偏置与暗脊，多道卧笔并排零接缝。
    pub symmetric_wash: bool,
    /// V4.9 P1-1 山石枯笔侧锋皴擦物理参数（斧劈/折带/披麻皴）。
    pub cun_ca: CunCaConfig,
    /// V5.0 P1-3b 松烟老墨岁月暖褐氧化色温（0..1，默认 0.0）。
    pub aged_warmth: f32,
    /// V6.0 显式用锋姿态（默认 `Default`，可选 `ZhongFeng` / `CeFeng` / `JiaoFeng`）。
    pub edge_mode: EdgeMode,
    /// V6.0 跨笔画笔势延续（继承上一笔末端的 `tip_torsion` 与干笔散锋记忆，并在本笔结束时写回）。
    pub stroke_carryover: bool,
    /// V6.0 藏锋逆入/回锋微钩轨迹（在起/收笔自动注入 2–4px 真实折回路径）。
    pub micro_reverse_hook: bool,
    /// V6.0 声明式整笔力度变化曲线（自动调制各采样点压感）。
    pub pressure_curve: Option<StrokeCurve>,
    /// V6.0 声明式整笔速度变化曲线（未显式提供 `time_ms` 时自动合成物理时间戳驱动疾徐飞白/屋漏痕）。
    pub speed_curve: Option<StrokeCurve>,
    /// V12.0 P0-1：侧锋卧笔「一笔分阴阳」横向浓淡调墨强度（0.0..=1.0，默认 0.0）。
    pub side_ink_gradient: f32,
    /// 侧锋淡墨侧最低保底比例（0.0..=0.85，默认 0.28）：避免淡侧归零至纸白导致湿接笔触间出现白缝。
    pub side_ink_min_ratio: f32,
    /// V12.0 P0-1：侧锋笔锋朝向（`Auto` / `Left` / `Right`），决定浓墨锋侧与清水羽化根侧。
    pub tip_side: TipSide,
    /// 干湿边缘锐化与生宣纸纹截断强度（0.0..=1.0，默认 0.0；>0 时消除浓墨外缘灰雾晕并强化宣纸纤维咬边）。
    pub dry_edge_crispness: f32,
    /// 单笔沿行笔方向的纵向三段调墨梯度（`-1.0..=1.0`，默认 `0.0`）：
    /// `> 0` 为前浓后淡（`tip_dark_to_pale`，如齐白石虾头/大斧劈），`< 0` 为笔尖清水渐浓（`water_tip_to_dark`，如花瓣/兰叶）。
    pub longitudinal_ink_gradient: f32,
    /// 破墨湿区羽化柔和度（0.0..=1.0，默认 0.0）：>0 时在落墨阶段即柔和化外缘锯齿，配合流体毛细扩散消除剪纸硬边。
    pub pomo_feather_softness: f32,
    /// 笔触边缘柔化度（0..1，扩大柔边羽化但不抹杀宣纸纤维毛边）
    pub edge_soft: f32,
    /// 连续笔尾收锋宽比 `0.0..=1.0`（`0.0`=尖锋出，`0.85..1.0`=宽笔平提；`None` 沿用 `exit_style`）。
    pub tip_taper_ratio: Option<f32>,
    /// 连续起笔宽比 `0.0..=1.0`（`0.0`=尖入，`0.85..1.0`=宽笔顿入/平落；`None` 沿用 `entry_style`）。
    pub entry_taper_ratio: Option<f32>,
    /// 提笔淡出段占全笔弧长比例 `0.0..=0.75`（`None` 时 `MistFade` 默认 `0.42`，其余模式默认不强制淡出）。
    pub lift_fade_length: Option<f32>,
    /// 提笔瞬间毛细微散羽化扩展 `0.0..=1.0`（与 `tip_taper_ratio` 正交，宽笔平提亦可雾散收尾）。
    pub exit_feather_spread: Option<f32>,
    /// 实测纵向墨浓度曲线（沿弧长 `u ∈ [0, 1]` 均匀采样，值域 `0.0..=1.0`，非空时替代单一标量 `longitudinal_ink_gradient`）。
    pub ink_curve: Vec<f32>,
    /// 大笔动态分叉起势弧长阈值（0.0..=0.95，`None` 时大笔自动 0.28、小笔 0.0）：入笔聚锋实墨，中后段随压感与弧长撕裂分叉。
    pub split_onset_t: Option<f32>,
    /// 分叉笔束宽窄方差（0.0..=1.0，默认 0.62）：打破等宽平行耙子齿，产生宽墨带与细飞白丝混杂的有机分叉。
    pub split_cluster_variance: f32,
    /// 大笔深劈叉通道深度（0.0..=1.0，`None` 时在 `size>=48px` 且 `bristle_split>=0.72` 自动激活）：
    /// 在 `t > split_onset_t` 后将毛束间缝隙权重压至 `0.0` 露出宣纸大白，单笔甩出 3–5 股独立飞白毛束。
    pub split_channel_depth: Option<f32>,
    /// 大笔分叉渐进锥形过渡带宽（0.05..=0.50，`None` 默认 `0.22`）：
    /// 在 `[split_onset_t, split_onset_t + split_transition_width]` 区间平滑驱动通道深度与各子束收细。
    pub split_transition_width: Option<f32>,
    /// 大笔分叉后各子毛束随弧长非平行扇形发散幅度（0.0..=1.0，默认 `0.18`）。
    pub split_fan_spread: f32,
    /// 独立平滑水渍锐边（backrun rim）强度（0.0..=1.0，`None` 表示沿用默认流体边缘行为）。
    pub backrun_rim_strength: Option<f32>,
    /// 独立平滑水渍锐边带宽（像素，0.5..=4.0，`None` 默认 `1.5`）。
    pub backrun_rim_width_px: Option<f32>,
    /// 单笔两侧边缘软硬非对称度（`-1.0..=1.0`，默认 `0.0`，正负号沿用 `tip_side` 约定）：
    /// 硬锋侧抑制羽化与噪点咬边（刀切骨边），虚散侧放大羽化带宽与干擦飞白衰减。
    pub side_edge_asymmetry: f32,
}

#[inline]
fn lerp_opt(a: Option<f32>, b: Option<f32>, t: f32) -> Option<f32> {
    match (a, b) {
        (Some(va), Some(vb)) => Some(va + (vb - va) * t),
        (Some(v), None) | (None, Some(v)) => Some(v),
        (None, None) => None,
    }
}

#[inline]
fn lerp_angle_deg_opt(a: Option<f32>, b: Option<f32>, t: f32) -> Option<f32> {
    match (a, b) {
        (Some(va), Some(vb)) => {
            let delta = (vb - va + 540.0).rem_euclid(360.0) - 180.0;
            Some(va + delta * t)
        }
        (Some(v), None) | (None, Some(v)) => Some(v),
        (None, None) => None,
    }
}

/// V4.4 需求 4：折角保持型向心 Catmull-Rom 弹力曲线重采样。
pub fn resample_elastic_spline(
    points: &[StrokeSamplePoint],
    spline_tension: f32,
    corner_angle_deg: f32,
) -> Vec<StrokeSamplePoint> {
    let tens = spline_tension.clamp(0.0, 1.0);
    if points.len() < 3 || tens <= 1e-3 {
        return points.to_vec();
    }
    let n = points.len();
    let corner_cos = libm::cosf(corner_angle_deg.clamp(5.0, 175.0).to_radians());

    let mut tangents = vec![[0.0f32, 0.0f32]; n];
    for i in 1..n - 1 {
        let ax = points[i].x - points[i - 1].x;
        let ay = points[i].y - points[i - 1].y;
        let bx = points[i + 1].x - points[i].x;
        let by = points[i + 1].y - points[i].y;
        let la = (ax * ax + ay * ay).sqrt().max(1e-4);
        let lb = (bx * bx + by * by).sqrt().max(1e-4);
        let dot = ((ax * bx + ay * by) / (la * lb)).clamp(-1.0, 1.0);
        let wa = libm::sqrtf(la);
        let wb = libm::sqrtf(lb);
        let denom = (wa + wb).max(1e-4);
        let cr_x = (bx / lb * wa + ax / la * wb) / denom * ((la + lb) * 0.5);
        let cr_y = (by / lb * wa + ay / la * wb) / denom * ((la + lb) * 0.5);

        let is_sharp_corner = dot < corner_cos;
        let w_cr = if is_sharp_corner {
            (0.45 * tens).clamp(0.0, 0.45)
        } else {
            (1.85 * tens).clamp(0.0, 1.25)
        };
        tangents[i] = [cr_x * w_cr, cr_y * w_cr];
    }

    {
        let dx0 = points[1].x - points[0].x;
        let dy0 = points[1].y - points[0].y;
        let m1 = tangents[1];
        let nat0 = [1.5 * dx0 - 0.5 * m1[0], 1.5 * dy0 - 0.5 * m1[1]];
        tangents[0] = [dx0 + (nat0[0] - dx0) * tens, dy0 + (nat0[1] - dy0) * tens];

        let dxn = points[n - 1].x - points[n - 2].x;
        let dyn_ = points[n - 1].y - points[n - 2].y;
        let mn_1 = tangents[n - 2];
        let nat_n = [1.5 * dxn - 0.5 * mn_1[0], 1.5 * dyn_ - 0.5 * mn_1[1]];
        tangents[n - 1] = [
            dxn + (nat_n[0] - dxn) * tens,
            dyn_ + (nat_n[1] - dyn_) * tens,
        ];
    }

    // Fritsch-Carlson 保单调三次样条斜率（无过冲、C1 连续弧线过渡，消除分段线性梯形硬棱）
    let mut seg_lens = Vec::with_capacity(n - 1);
    for i in 0..n - 1 {
        let dx = points[i + 1].x - points[i].x;
        let dy = points[i + 1].y - points[i].y;
        seg_lens.push((dx * dx + dy * dy).sqrt().max(1e-3));
    }
    let compute_monotone_slopes = |vals: &[f32]| -> Vec<f32> {
        let mut slopes = vec![0.0f32; n];
        let mut secants = Vec::with_capacity(n - 1);
        for i in 0..n - 1 {
            secants.push((vals[i + 1] - vals[i]) / seg_lens[i]);
        }
        slopes[0] = secants[0];
        slopes[n - 1] = secants[n - 2];
        for i in 1..n - 1 {
            let d0 = secants[i - 1];
            let d1 = secants[i];
            if d0 * d1 <= 0.0 {
                slopes[i] = 0.0;
            } else {
                let w1 = 2.0 * seg_lens[i] + seg_lens[i - 1];
                let w2 = seg_lens[i] + 2.0 * seg_lens[i - 1];
                slopes[i] = (w1 + w2) / (w1 / d0 + w2 / d1);
            }
        }
        slopes
    };
    let p_vals: Vec<f32> = points.iter().map(|pt| pt.pressure).collect();
    let p_slopes = compute_monotone_slopes(&p_vals);
    let w_all = points.iter().all(|pt| pt.width.is_some());
    let w_slopes = if w_all {
        let vals: Vec<f32> = points.iter().map(|pt| pt.width.unwrap()).collect();
        Some(compute_monotone_slopes(&vals))
    } else {
        None
    };
    let wl_all = points.iter().all(|pt| pt.width_left.is_some());
    let wl_slopes = if wl_all {
        let vals: Vec<f32> = points.iter().map(|pt| pt.width_left.unwrap()).collect();
        Some(compute_monotone_slopes(&vals))
    } else {
        None
    };
    let wr_all = points.iter().all(|pt| pt.width_right.is_some());
    let wr_slopes = if wr_all {
        let vals: Vec<f32> = points.iter().map(|pt| pt.width_right.unwrap()).collect();
        Some(compute_monotone_slopes(&vals))
    } else {
        None
    };
    let z_all = points.iter().all(|pt| pt.z.is_some());
    let z_slopes = if z_all {
        let vals: Vec<f32> = points.iter().map(|pt| pt.z.unwrap()).collect();
        Some(compute_monotone_slopes(&vals))
    } else {
        None
    };

    let mut out = Vec::with_capacity(n * 8);
    for i in 0..n - 1 {
        let a = points[i];
        let b = points[i + 1];
        let seg_len = seg_lens[i];
        let sub = if seg_len <= 3.0 {
            1
        } else {
            (libm::ceilf(seg_len / 5.5) as usize).clamp(2, 24)
        };
        let m0 = tangents[i];
        let m1 = tangents[i + 1];

        for s in 0..sub {
            let t = s as f32 / sub as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
            let h10 = t3 - 2.0 * t2 + t;
            let h01 = -2.0 * t3 + 3.0 * t2;
            let h11 = t3 - t2;

            let x = h00 * a.x + h10 * m0[0] + h01 * b.x + h11 * m1[0];
            let y = h00 * a.y + h10 * m0[1] + h01 * b.y + h11 * m1[1];
            let omt = 1.0 - t;
            let dwell = a.dwell * (omt * omt * omt) + b.dwell * t3;
            let pressure = (h00 * a.pressure
                + h10 * (p_slopes[i] * seg_len)
                + h01 * b.pressure
                + h11 * (p_slopes[i + 1] * seg_len))
                .clamp(0.04, 1.0);
            let width = if let Some(ref ws) = w_slopes {
                let wa = a.width.unwrap();
                let wb = b.width.unwrap();
                Some(
                    (h00 * wa + h10 * (ws[i] * seg_len) + h01 * wb + h11 * (ws[i + 1] * seg_len))
                        .max(0.5),
                )
            } else {
                lerp_opt(a.width, b.width, t)
            };
            let width_left = if let Some(ref ws) = wl_slopes {
                let wa = a.width_left.unwrap();
                let wb = b.width_left.unwrap();
                Some(
                    (h00 * wa + h10 * (ws[i] * seg_len) + h01 * wb + h11 * (ws[i + 1] * seg_len))
                        .max(0.25),
                )
            } else {
                lerp_opt(a.width_left, b.width_left, t)
            };
            let width_right = if let Some(ref ws) = wr_slopes {
                let wa = a.width_right.unwrap();
                let wb = b.width_right.unwrap();
                Some(
                    (h00 * wa + h10 * (ws[i] * seg_len) + h01 * wb + h11 * (ws[i + 1] * seg_len))
                        .max(0.25),
                )
            } else {
                lerp_opt(a.width_right, b.width_right, t)
            };
            let z = if let Some(ref zs) = z_slopes {
                let za = a.z.unwrap();
                let zb = b.z.unwrap();
                Some(
                    (h00 * za + h10 * (zs[i] * seg_len) + h01 * zb + h11 * (zs[i + 1] * seg_len))
                        .clamp(0.0, 1.0),
                )
            } else {
                lerp_opt(a.z, b.z, t)
            };
            out.push(StrokeSamplePoint {
                x,
                y,
                pressure,
                tilt_x: a.tilt_x + (b.tilt_x - a.tilt_x) * t,
                tilt_y: a.tilt_y + (b.tilt_y - a.tilt_y) * t,
                width,
                width_left,
                width_right,
                nib_angle_deg: lerp_angle_deg_opt(a.nib_angle_deg, b.nib_angle_deg, t),
                dwell,
                time_ms: lerp_opt(a.time_ms, b.time_ms, t),
                dwell_ms: lerp_opt(a.dwell_ms, b.dwell_ms, t),
                z,
                roll_deg: lerp_angle_deg_opt(a.roll_deg, b.roll_deg, t),
                nib_ar: lerp_opt(a.nib_ar, b.nib_ar, t),
                tilt_angle_deg: lerp_angle_deg_opt(a.tilt_angle_deg, b.tilt_angle_deg, t),
            });
        }
    }
    out.push(points[n - 1]);
    out
}

/// V6.0 藏锋/蚕头逆锋起笔与回锋微钩轨迹注入：在首尾自动插入 2–4px 物理折回路径，还原真实逆入平出与回锋收束。
pub fn apply_micro_reverse_hook(
    points: &[StrokeSamplePoint],
    entry_style: EntryStyle,
    exit_style: ExitStyle,
    radius_px: f32,
) -> Vec<StrokeSamplePoint> {
    if points.len() < 2 {
        return points.to_vec();
    }
    let need_entry = matches!(entry_style, EntryStyle::CangFeng | EntryStyle::CanTou);
    let need_exit = matches!(exit_style, ExitStyle::HuiFeng);
    if !need_entry && !need_exit {
        return points.to_vec();
    }
    let hook_len = (radius_px * 0.42).clamp(2.0, 5.5);
    let mut out = Vec::with_capacity(points.len() + 2);
    if need_entry {
        let p0 = points[0];
        let p1 = points[1];
        let dx = p1.x - p0.x;
        let dy = p1.y - p0.y;
        let d = (dx * dx + dy * dy).sqrt();
        if d > 1e-3 {
            let ux = dx / d;
            let uy = dy / d;
            let mut pre = p0;
            // 逆锋轻触（沿行进反方向偏上微回）
            pre.x = p0.x - ux * hook_len - uy * (hook_len * 0.22);
            pre.y = p0.y - uy * hook_len + ux * (hook_len * 0.22);
            pre.pressure = (p0.pressure * 0.52).clamp(0.12, 0.48);
            pre.width = p0.width.map(|w| (w * 0.72).max(1.2));
            pre.width_left = p0.width_left.map(|w| (w * 0.72).max(0.6));
            pre.width_right = p0.width_right.map(|w| (w * 0.72).max(0.6));
            pre.dwell = pre.dwell.max(0.18);
            out.push(pre);
        }
    }
    out.extend_from_slice(points);
    if need_exit {
        let pn = points[points.len() - 1];
        let pm = points[points.len() - 2];
        let dx = pn.x - pm.x;
        let dy = pn.y - pm.y;
        let d = (dx * dx + dy * dy).sqrt();
        if d > 1e-3 {
            let ux = dx / d;
            let uy = dy / d;
            let mut post = pn;
            post.x = pn.x - ux * (hook_len * 0.85) + uy * (hook_len * 0.18);
            post.y = pn.y - uy * (hook_len * 0.85) - ux * (hook_len * 0.18);
            post.pressure = (pn.pressure * 0.45).clamp(0.10, 0.42);
            post.width = pn.width.map(|w| (w * 0.68).max(1.2));
            post.width_left = pn.width_left.map(|w| (w * 0.68).max(0.6));
            post.width_right = pn.width_right.map(|w| (w * 0.68).max(0.6));
            out.push(post);
        }
    }
    out
}

/// V6.0 行草自然游丝牵丝生成器：根据上一笔终点/切向与本笔起点/切向，生成 0.8–1.8px 细劲弧线映带。
pub fn synthesize_qiansi_points(
    prev_end: [f32; 2],
    prev_dir: [f32; 2],
    next_start: [f32; 2],
    next_dir: [f32; 2],
    base_width_px: f32,
) -> Vec<StrokeSamplePoint> {
    let dx = next_start[0] - prev_end[0];
    let dy = next_start[1] - prev_end[1];
    let dist = (dx * dx + dy * dy).sqrt();
    if !(2.0..=260.0).contains(&dist) {
        return Vec::new();
    }
    let chord = [dx / dist, dy / dist];
    let p_len = (prev_dir[0] * prev_dir[0] + prev_dir[1] * prev_dir[1]).sqrt();
    let p_u = if p_len > 1e-4 {
        [prev_dir[0] / p_len, prev_dir[1] / p_len]
    } else {
        chord
    };
    let n_len = (next_dir[0] * next_dir[0] + next_dir[1] * next_dir[1]).sqrt();
    let n_u = if n_len > 1e-4 {
        [next_dir[0] / n_len, next_dir[1] / n_len]
    } else {
        chord
    };
    let handle = (dist * 0.32).clamp(3.0, 56.0);
    let c1 = [prev_end[0] + p_u[0] * handle, prev_end[1] + p_u[1] * handle];
    let c2 = [
        next_start[0] - n_u[0] * handle,
        next_start[1] - n_u[1] * handle,
    ];
    let segs = ((dist / 9.0).ceil() as usize).clamp(4, 14);
    let w_hair = (base_width_px * 0.14).clamp(0.85, 1.85);
    let mut pts = Vec::with_capacity(segs + 1);
    for i in 0..=segs {
        let t = i as f32 / segs as f32;
        let omt = 1.0 - t;
        let x = omt * omt * omt * prev_end[0]
            + 3.0 * omt * omt * t * c1[0]
            + 3.0 * omt * t * t * c2[0]
            + t * t * t * next_start[0];
        let y = omt * omt * omt * prev_end[1]
            + 3.0 * omt * omt * t * c1[1]
            + 3.0 * omt * t * t * c2[1]
            + t * t * t * next_start[1];
        // 中段最细，起落稍承接
        let mid_thin = 1.0 - 0.35 * libm::sinf(t * core::f32::consts::PI);
        pts.push(StrokeSamplePoint {
            x,
            y,
            pressure: (0.17 * mid_thin).clamp(0.10, 0.24),
            width: Some((w_hair * mid_thin).max(0.75)),
            ..StrokeSamplePoint::default()
        });
    }
    pts
}

struct StrokeBandCtx<'a> {
    cfg: &'a BristleRasterConfig,
    p0_x: f32,
    p0_y: f32,
    entry_cut_n: [f32; 2],
    sym_wash: bool,
    cun_ca_enabled: bool,
    cun_ca_rough: f32,
    cun_ca_fade: CunCaLateralFade,
    cun_ca_fade_str: f32,
    aged_warmth: f32,
    is_calligraphy_mode: bool,
    x0_rect: i32,
    y0_rect: i32,
    rw: usize,
    do_post_bite: bool,
    bite_amp: f32,
    init_water_load: f32,
    low_paper_bite: bool,
}

#[derive(Copy, Clone)]
struct HairlineStamp {
    hx0: i32,
    hy0: i32,
    hx1: i32,
    hy1: i32,
    cx: f32,
    cy: f32,
    outer_r: f32,
    inner_r: f32,
    h_ink: f32,
    h_water: f32,
    col_r: f32,
    col_g: f32,
    col_b: f32,
}

#[derive(Copy, Clone)]
struct FullStamp {
    bx0: i32,
    by0: i32,
    bx1: i32,
    by1: i32,
    cx: f32,
    cy: f32,
    ux_m: f32,
    uy_m: f32,
    vx_p: f32,
    vy_p: f32,
    nx_l: f32,
    ny_l: f32,
    inv_lat: f32,
    tilt_proj_x: f32,
    tilt_proj_y: f32,
    tilt_mag: f32,
    reject_e2: f32,
    u_lim: f32,
    sym_quad_a: f32,
    can_skip_saturated: bool,
    max_mass_cap: f32,
    max_water_cap: f32,
    is_chisel: bool,
    use_squareness: bool,
    sq_blend: f32,
    apex_taper: f32,
    apex_floor: f32,
    back_u_scale: f32,
    has_asym: bool,
    side_grad: f32,
    has_crisp_tip: bool,
    effective_crisp_tip: f32,
    torsion_k: f32,
    has_torsion: bool,
    is_hairline: bool,
    is_dry_zone: bool,
    dry_edge_bite: bool,
    water_edge_amp: f32,
    xieyi_fray_drive: f32,
    cur_travel: f32,
    cun_skip_thresh: f32,
    move_dir: [f32; 2],
    water_load: f32,
    eff_water_load: f32,
    p: f32,
    speed_split: f32,
    dryness: f32,
    tip_floor_base: f32,
    belly_spread_base: f32,
    sym_wash_soft: f32,
    edge_limit: f32,
    qiefeng_active: bool,
    r_base: f32,
    corner_chisel_active: bool,
    corner_chisel_pos: [f32; 2],
    corner_chisel_outer: [f32; 2],
    r_shoulder: f32,
    do_split: bool,
    splay_boost: f32,
    cent_drive: f32,
    cent_out_sign: f32,
    curve_k: f32,
    eff_tufts_f: f32,
    tufts: usize,
    tuft_drift: [f32; 8],
    tuft_widths: [f32; 8],
    tuft_edges: [f32; 9],
    tuft_inv_spans: [f32; 8],
    edge_calm_scale: f32,
    fray_size_scale: f32,
    split_drive: f32,
    groove_depth: f32,
    channel_active: f32,
    side_edge_asym: f32,
    backrun_rim_s: f32,
    backrun_rim_band: f32,
    w_contact: f32,
    flat_belly_smooth: bool,
    stroke_u: f32,
    tip_ink: f32,
    eff_belly_ink: f32,
    sym_ink_uniform: f32,
    water_dil: f32,
    eff_ink_density: f32,
    pivot_pool_mul: f32,
    tip_w_lo: f32,
    belly_w_hi: f32,
    tip_rgb: [f32; 3],
    belly_rgb: [f32; 3],
    warp_y_lut: [f32; 5],
    strand_fork_mul: [f32; 8],
    strand_wobble: [f32; 8],
    mist_tail: f32,
    tuft_tail_alive: [f32; 8],
    eff_paper_roughness: f32,
    side_cohesion_sign: f32,
}

#[derive(Copy, Clone)]
#[allow(clippy::large_enum_variant)]
enum PreparedStamp {
    Hairline(HairlineStamp),
    Full(FullStamp),
}

impl PreparedStamp {
    #[inline]
    fn y_bounds(&self) -> (i32, i32) {
        match self {
            PreparedStamp::Hairline(s) => (s.hy0, s.hy1),
            PreparedStamp::Full(s) => (s.by0, s.by1),
        }
    }
}

struct BandSlices<'a> {
    by_start: usize,
    band_rows: usize,
    coverage: &'a mut [f32],
    pigment_mass: &'a mut [f32],
    water: &'a mut [f32],
    pigment_r: &'a mut [f32],
    pigment_g: &'a mut [f32],
    pigment_b: &'a mut [f32],
    edge_barrier: Option<&'a mut [f32]>,
}

fn rasterize_stamps_band(
    ctx: &StrokeBandCtx<'_>,
    stamps: &[PreparedStamp],
    mut band: BandSlices<'_>,
) -> bool {
    let rw = ctx.rw;
    let band_y0 = ctx.y0_rect + band.by_start as i32;
    let band_y1 = band_y0 + band.band_rows as i32;
    let band_len = band.band_rows * rw;
    let cfg = ctx.cfg;
    let x0_rect = ctx.x0_rect;
    let dry_crisp = cfg.dry_edge_crispness.clamp(0.0, 1.0);
    let mut band_has_barrier = false;

    BAND_PAPER_H.with(|h_cell| {
        BAND_PAPER_V.with(|v_cell| {
            let mut h_cache = h_cell.borrow_mut();
            let mut v_cache = v_cell.borrow_mut();
            if h_cache.len() < band_len {
                h_cache.resize(band_len, -1.0);
                v_cache.resize(band_len, -1.0);
            }
            let h_buf = &mut h_cache[..band_len];
            let v_buf = &mut v_cache[..band_len];
            h_buf.fill(-1.0);

            for stamp in stamps {
                let (sy0, sy1) = stamp.y_bounds();
                if sy1 <= band_y0 || sy0 >= band_y1 {
                    continue;
                }
                match stamp {
                    PreparedStamp::Hairline(s) => {
                        let y_lo = s.hy0.max(band_y0);
                        let y_hi = s.hy1.min(band_y1);
                        let outer_r2 = s.outer_r * s.outer_r;
                        for py in y_lo..y_hi {
                            let dy = py as f32 + 0.5 - s.cy;
                            let rem2 = outer_r2 - dy * dy;
                            if rem2 <= 0.0 {
                                continue;
                            }
                            let span = rem2.sqrt();
                            let px_lo = s.hx0.max(libm::floorf(s.cx - span - 0.5) as i32);
                            let px_hi = s.hx1.min(libm::ceilf(s.cx + span - 0.5) as i32 + 1);
                            let row_off = (py - band_y0) as usize * rw;
                            for px in px_lo..px_hi {
                                let dx = px as f32 + 0.5 - s.cx;
                                let d2 = dx * dx + dy * dy;
                                if d2 >= outer_r2 {
                                    continue;
                                }
                                let d = d2.sqrt();
                                let raw_cov = smoothstep(s.outer_r, s.inner_r, d);
                                let cov = if d <= 0.72 {
                                    raw_cov.max(0.72)
                                } else {
                                    raw_cov
                                };
                                if cov <= 1e-4 {
                                    continue;
                                }
                                let idx = row_off + (px - x0_rect) as usize;
                                let mass = cov * s.h_ink;
                                let water = cov * s.h_water;
                                if cov > band.coverage[idx] {
                                    band.coverage[idx] = cov;
                                }
                                if water > band.water[idx] {
                                    band.water[idx] = water;
                                }
                                if mass > band.pigment_mass[idx] {
                                    band.pigment_mass[idx] = mass;
                                    band.pigment_r[idx] = s.col_r;
                                    band.pigment_g[idx] = s.col_g;
                                    band.pigment_b[idx] = s.col_b;
                                }
                            }
                        }
                    }
                    PreparedStamp::Full(s) => {
                        let y_lo = s.by0.max(band_y0);
                        let y_hi = s.by1.min(band_y1);
                        let sym_wash = ctx.sym_wash;
                        let cun_ca_enabled = ctx.cun_ca_enabled;
                        let is_calligraphy_mode = ctx.is_calligraphy_mode;
                        let side_grad = s.side_grad;
                        let can_skip = s.can_skip_saturated && !band_has_barrier;
                        let eff_tw_mul = 1.0 - 0.42 * s.split_drive - 0.22 * s.channel_active;
                        let groove_soft = 0.14 - 0.03 * s.channel_active;
                        let ch_floor = 0.28 * (1.0 - s.channel_active * 0.85);
                        let ch_lo = (0.16 + 0.22 * s.channel_active).clamp(0.16, 0.42);
                        let ch_hi = (ch_lo + 0.30).min(0.94);
                        let ch_inv_span = 1.0 / (ch_hi - ch_lo).max(1e-6);
                        let ch_groove_floor = s.channel_active * 0.99;
                        let ch_water_att = 1.0 - 0.42 * s.channel_active;
                        let side_edge_asym_abs = s.side_edge_asym.abs();
                        let has_side_edge_asym = side_edge_asym_abs > 0.01;
                        let side_edge_asym_pos = s.side_edge_asym >= 0.0;
                        let rim_calm_mul = if s.backrun_rim_s > 0.01 {
                            1.0 - 0.72 * s.backrun_rim_s
                        } else {
                            1.0
                        };
                        let has_backrun_rim = s.backrun_rim_s > 0.01 && !sym_wash;
                        let rim_band = (s.backrun_rim_band * 1.85).clamp(0.06, 0.42);
                        let inv_rim_span = 1.0 / (rim_band + 0.04).max(1e-4);
                        let rim_boost_gain = s.backrun_rim_s * 1.15;
                        let wet_t_scale = ((s.water_load - 0.30) * (1.0 / 0.55)).clamp(0.0, 1.0)
                            * (1.0 - 0.82 * s.channel_active);
                        let min_wash_ext = if cfg.profile.hair_kind == BrushHairKind::YangHao
                            && s.water_load < 0.32
                            && s.splay_boost <= 0.10
                        {
                            0.16
                        } else {
                            0.0
                        };
                        let inv_r_base = 1.0 / s.r_base.max(1.0);
                        let mist_mt2 = s.mist_tail * s.mist_tail;
                        let tip_width_gate = smoothstep(2.4, 6.0, 1.0 / s.inv_lat.max(1e-4));
                        let xieyi_splay_active = !cun_ca_enabled && s.splay_boost >= 0.25;
                        let bite_drive =
                            (s.dryness * 0.62 + s.eff_paper_roughness * 0.55).clamp(0.0, 1.0);
                        let xieyi_p_wt = (0.26 + 0.60 * bite_drive).clamp(0.26, 0.86);
                        let xieyi_g_fl = (0.20 * (1.0 - 0.82 * bite_drive)).clamp(0.03, 0.20);
                        let dry_core_floor = if s.splay_boost < 0.05 { 0.68 } else { 0.38 };
                        let core_keep_scale = (dry_core_floor
                            + (1.0 - dry_core_floor) * smoothstep(0.14, 0.42, s.water_load))
                            * (1.0 - s.splay_boost * 2.2).clamp(0.0, 1.0);
                        let wild_dry = if s.is_dry_zone && s.splay_boost > 0.48 {
                            (smoothstep(0.48, 0.72, s.splay_boost)
                                * smoothstep(0.20, 0.10, s.water_load))
                            .clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let side_asym_gain = (0.38 - 0.26 * s.dryness).clamp(0.08, 0.38);
                        let cut_thresh = if s.w_contact < 4.2 {
                            0.24
                        } else {
                            0.36 + 0.05 * wild_dry
                        };
                        let inv_cut_thresh = 1.0 / cut_thresh.max(0.1);
                        let tail_shatter_active = !sym_wash
                            && !cun_ca_enabled
                            && tip_width_gate > 0.02
                            && s.stroke_u > 0.74
                            && ((s.is_dry_zone && (s.splay_boost > 0.30 || s.water_load < 0.24))
                                || (s.curve_k > 0.16 && s.p < 0.42 && s.water_load < 0.32));
                        let tail_shatter_tu = if tail_shatter_active {
                            smoothstep(0.72, 0.96, s.stroke_u)
                        } else {
                            0.0
                        };

                        for py in y_lo..y_hi {
                            let dy = py as f32 + 0.5 - s.cy;
                            let dy_u = dy * s.uy_m;
                            let dy_v = dy * s.vy_p;

                            let mut px_lo = s.bx0;
                            let mut px_hi = s.bx1;
                            if sym_wash && !s.use_squareness && s.sym_quad_a > 1e-12 {
                                let b = s.ux_m * dy_u + s.vx_p * dy_v;
                                let c = dy_u * dy_u + dy_v * dy_v - s.reject_e2;
                                let disc = b * b - s.sym_quad_a * c;
                                if disc <= 0.0 {
                                    continue;
                                }
                                let sd = disc.sqrt();
                                let inv_a = 1.0 / s.sym_quad_a;
                                let dx_min = (-b - sd) * inv_a;
                                let dx_max = (-b + sd) * inv_a;
                                px_lo = px_lo.max(libm::floorf(s.cx + dx_min - 0.5) as i32);
                                px_hi = px_hi.min(libm::ceilf(s.cx + dx_max - 0.5) as i32 + 1);
                            } else {
                                let mut dx_min = f32::NEG_INFINITY;
                                let mut dx_max = f32::INFINITY;
                                if s.ux_m.abs() > 1e-7 {
                                    let inv = 1.0 / s.ux_m;
                                    let a = (-s.u_lim - dy_u) * inv;
                                    let b = (s.u_lim - dy_u) * inv;
                                    dx_min = dx_min.max(a.min(b));
                                    dx_max = dx_max.min(a.max(b));
                                } else if dy_u.abs() >= s.u_lim {
                                    continue;
                                }
                                if s.vx_p.abs() > 1e-7 {
                                    let inv = 1.0 / s.vx_p;
                                    let a = (-1.62 - dy_v) * inv;
                                    let b = (1.62 - dy_v) * inv;
                                    dx_min = dx_min.max(a.min(b));
                                    dx_max = dx_max.min(a.max(b));
                                } else if dy_v.abs() >= 1.62 {
                                    continue;
                                }
                                if dx_min > dx_max {
                                    continue;
                                }
                                if dx_min.is_finite() {
                                    px_lo = px_lo.max(libm::floorf(s.cx + dx_min - 0.5) as i32);
                                }
                                if dx_max.is_finite() {
                                    px_hi = px_hi.min(libm::ceilf(s.cx + dx_max - 0.5) as i32 + 1);
                                }
                            }
                            if px_lo >= px_hi {
                                continue;
                            }

                            let dy_n = dy * s.ny_l;
                            let dy_tilt = dy * s.tilt_proj_y;
                            let qie_y = if s.qiefeng_active {
                                (py as f32 + 0.5 - ctx.p0_y) * ctx.entry_cut_n[1] + 0.12 * s.r_base
                            } else {
                                0.0
                            };
                            let chisel_y = if s.corner_chisel_active {
                                (py as f32 + 0.5 - s.corner_chisel_pos[1])
                                    * s.corner_chisel_outer[1]
                            } else {
                                0.0
                            };
                            let row_off = (py - band_y0) as usize * rw;
                            // 行不变量外提：将双线性噪声的 py 网格坐标提至 px 内循环外，减少每像素浮点除法与 floorf
                            let (iy13, ty13, inv_ty13, iy4, ty4, inv_ty4, iy6, ty6, inv_ty6) =
                                if s.do_split && s.is_dry_zone && !sym_wash {
                                    let fy13 = py as f32 * (1.0 / 13.0);
                                    let i13 = fy13.floor() as i32;
                                    let t13 = fy13 - i13 as f32;
                                    let fy4 = py as f32 * 0.22;
                                    let i4 = fy4.floor() as i32;
                                    let t4 = fy4 - i4 as f32;
                                    let fy6 = py as f32 * (1.0 / 6.0);
                                    let i6 = fy6.floor() as i32;
                                    let t6 = fy6 - i6 as f32;
                                    (i13, t13, 1.0 - t13, i4, t4, 1.0 - t4, i6, t6, 1.0 - t6)
                                } else {
                                    (0, 0.0, 1.0, 0, 0.0, 1.0, 0, 0.0, 1.0)
                                };
                            let (iy3_mist, ty3_mist, inv_ty3_mist) = if s.mist_tail > 0.04 {
                                let fy3 = py as f32 * (1.0 / 3.0);
                                let i3 = fy3.floor() as i32;
                                let t3 = fy3 - i3 as f32;
                                (i3, t3, 1.0 - t3)
                            } else {
                                (0, 0.0, 1.0)
                            };
                            let dy_move = (py as f32 + 0.5 - s.cy) * s.move_dir[1];

                            for px in px_lo..px_hi {
                                let idx = row_off + (px - x0_rect) as usize;
                                if can_skip
                                    && band.coverage[idx] >= 0.9999
                                    && band.pigment_mass[idx] >= s.max_mass_cap
                                    && band.water[idx] >= s.max_water_cap
                                {
                                    continue;
                                }
                                let dx = px as f32 + 0.5 - s.cx;
                                let u_raw = dx * s.ux_m + dy_u;
                                // 短笔画/点画单向偏心铺毫（P0-2）：前腹(u_raw<=0)饱满圆润，后沿(u_raw>0)按 back_u_scale 收束防吞噬起笔细尖
                                let u_n = if u_raw > 0.0 && s.back_u_scale > 1.001 {
                                    u_raw * s.back_u_scale
                                } else {
                                    u_raw
                                };
                                let u2 = u_n * u_n;
                                if u2 >= s.reject_e2 || u_n.abs() >= 1.20 {
                                    continue;
                                }
                                let v_n = dx * s.vx_p + dy_v;
                                if v_n.abs() >= 1.62 {
                                    continue;
                                }

                                let vs = if sym_wash {
                                    v_n
                                } else if s.is_chisel {
                                    let denom = if u_n < -0.15 {
                                        (1.0 + 0.34 * (u_n + 0.15)).clamp(0.42, 1.0)
                                    } else {
                                        1.0 + 0.08 * u_n.max(0.0)
                                    };
                                    v_n / denom
                                } else if is_calligraphy_mode {
                                    let denom = if u_n < 0.0 {
                                        (1.0 + s.apex_taper * u_n).clamp(s.apex_floor, 1.0)
                                    } else if s.back_u_scale > 1.05 {
                                        (1.0 - 0.28 * u_n).clamp(0.55, 1.0)
                                    } else {
                                        1.0 + 0.18 * u_n
                                    };
                                    v_n / denom
                                } else {
                                    let denom = if u_n < 0.0 {
                                        if s.back_u_scale > 1.05 {
                                            let round_t = smoothstep(1.05, 1.40, s.back_u_scale);
                                            let taper = 0.45 * (1.0 - 0.90 * round_t);
                                            (1.0 + taper * u_n).max(0.35 + 0.55 * round_t)
                                        } else {
                                            (1.0 + 0.45 * u_n).max(0.35)
                                        }
                                    } else if s.back_u_scale > 1.05 {
                                        (1.0 - 0.28 * u_n).clamp(0.55, 1.0)
                                    } else {
                                        1.0 + 0.15 * u_n
                                    };
                                    v_n / denom
                                };

                                let vs2 = vs * vs;
                                let e2 = u2 + vs2;
                                if e2 >= s.reject_e2 {
                                    continue;
                                }

                                let dist = if s.use_squareness {
                                    let e4 = u2 * u2 + vs2 * vs2;
                                    let d2 = e2.sqrt();
                                    let d4 = e4.sqrt().sqrt();
                                    d2 + (d4 - d2) * s.sq_blend
                                } else {
                                    e2.sqrt()
                                };

                                if dist >= 1.18 {
                                    continue;
                                }

                                let lat_n = (dx * s.nx_l + dy_n).clamp(-1.0, 1.0);
                                let side_t = match cfg.tip_side {
                                    TipSide::Left => ((lat_n + 1.0) * 0.5).clamp(0.0, 1.0),
                                    TipSide::Right => ((1.0 - lat_n) * 0.5).clamp(0.0, 1.0),
                                    TipSide::BothEdges => {
                                        let edge_d = lat_n.abs();
                                        (1.0 - edge_d * (0.45 + 0.55 * edge_d)).clamp(0.0, 1.0)
                                    }
                                    TipSide::Auto => match cfg.ink_load_direction {
                                        InkLoadDirection::Auto => {
                                            if s.has_asym || side_grad > 0.01 {
                                                ((lat_n + 1.0) * 0.5).clamp(0.0, 1.0)
                                            } else {
                                                ((u_n + 1.0) * 0.5).clamp(0.0, 1.0)
                                            }
                                        }
                                        InkLoadDirection::Left => {
                                            ((lat_n + 1.0) * 0.5).clamp(0.0, 1.0)
                                        }
                                        InkLoadDirection::Right => {
                                            ((1.0 - lat_n) * 0.5).clamp(0.0, 1.0)
                                        }
                                        InkLoadDirection::Tilt => {
                                            if s.tilt_mag > 0.05 {
                                                let proj = dx * s.tilt_proj_x + dy_tilt;
                                                ((proj + 1.0) * 0.5).clamp(0.0, 1.0)
                                            } else {
                                                ((u_n + 1.0) * 0.5).clamp(0.0, 1.0)
                                            }
                                        }
                                        InkLoadDirection::Top => {
                                            ((dy * s.inv_lat + 1.0) * 0.5).clamp(0.0, 1.0)
                                        }
                                        InkLoadDirection::Bottom => {
                                            ((-dy * s.inv_lat + 1.0) * 0.5).clamp(0.0, 1.0)
                                        }
                                    },
                                };

                                let tip_zone = if sym_wash || !s.has_crisp_tip {
                                    0.0
                                } else {
                                    1.0 - smoothstep(0.18, 0.45, side_t)
                                };
                                let torsion_asym = lat_n * s.torsion_k;
                                let explicit_low_bite = cfg.paper_bite.is_some_and(|v| v <= 0.06);
                                let zero_bite_smooth =
                                    explicit_low_bite && s.splay_boost <= 0.08 && !cun_ca_enabled;
                                let in_edge_band = !s.is_hairline
                                    && !sym_wash
                                    && !zero_bite_smooth
                                    && (dist > 0.68
                                        || (cun_ca_enabled && dist > 0.38)
                                        || (s.xieyi_fray_drive > 0.15 && dist > 0.72)
                                        || (torsion_asym < -0.15 && dist > 0.58))
                                    && (s.water_edge_amp > 1e-4
                                        || cun_ca_enabled
                                        || s.xieyi_fray_drive > 0.15
                                        || torsion_asym.abs() > 0.15)
                                    && band.coverage[idx] < 0.999;

                                let (paper_h_opt, eff_dist) = if in_edge_band {
                                    let (ph, mv) = if h_buf[idx] >= 0.0 {
                                        (h_buf[idx], v_buf[idx])
                                    } else {
                                        let (h, v) = sample_paper_height_and_vein_fast(
                                            px,
                                            py,
                                            &cfg.paper,
                                            cfg.paper_seed,
                                        );
                                        h_buf[idx] = h;
                                        v_buf[idx] = v;
                                        (h, v)
                                    };
                                    let mut edge_noise = (ph - 0.5) * 0.18 + (mv - 0.5) * 0.14;
                                    let tip_damp = (1.0 - 0.45 * s.effective_crisp_tip * tip_zone)
                                        * (1.0 - 0.62 * torsion_asym.max(0.0)
                                            + 0.85 * (-torsion_asym).max(0.0));
                                    let asym_noise_mul = if has_side_edge_asym {
                                        let bone_t = if side_edge_asym_pos {
                                            side_t
                                        } else {
                                            1.0 - side_t
                                        };
                                        let ht = ((bone_t - 0.18) * (1.0 / 0.37)).clamp(0.0, 1.0);
                                        let hs = ht * ht * (3.0 - 2.0 * ht);
                                        let st = ((bone_t - 0.48) * (1.0 / 0.44)).clamp(0.0, 1.0);
                                        let ss = st * st * (3.0 - 2.0 * st);
                                        (1.0 - 0.92 * side_edge_asym_abs * (1.0 - hs))
                                            * (1.0 + 0.85 * side_edge_asym_abs * ss)
                                    } else {
                                        1.0
                                    };
                                    let mut ed = dist
                                        + edge_noise
                                            * s.water_edge_amp.max(0.45 * (-torsion_asym).max(0.0))
                                            * tip_damp
                                            * s.edge_calm_scale
                                            * asym_noise_mul
                                            * rim_calm_mul;
                                    if cun_ca_enabled {
                                        let lf = value_noise_2d(
                                            px as f32 * 0.11,
                                            py as f32 * 0.11,
                                            cfg.seed ^ 0x3A2F_91D3,
                                        );
                                        let hf = value_noise_2d(
                                            px as f32 * 0.38,
                                            py as f32 * 0.38,
                                            cfg.seed ^ 0x6C8E_9CF5,
                                        );
                                        edge_noise = (ph - 0.5) * 0.46
                                            + (mv - 0.5) * 0.34
                                            + (lf - 0.5) * 0.52
                                            + (hf - 0.5) * 0.66;
                                        let side_bias = 0.72 + 0.68 * side_t;
                                        let ridge_calm = match ctx.cun_ca_fade {
                                            CunCaLateralFade::None => 1.0,
                                            CunCaLateralFade::Right => {
                                                smoothstep(-0.82, 0.12, lat_n)
                                            }
                                            CunCaLateralFade::Left => {
                                                smoothstep(-0.82, 0.12, -lat_n)
                                            }
                                            CunCaLateralFade::Both => 0.30 + 0.70 * lat_n.abs(),
                                        };
                                        ed += edge_noise
                                            * (0.34 + 0.62 * ctx.cun_ca_rough)
                                            * side_bias
                                            * ridge_calm;
                                    } else if s.xieyi_fray_drive > 0.15 && dist > 0.72 {
                                        let fray_suppress = if side_grad > 0.25 {
                                            1.0 - 0.85 * tip_zone * side_grad
                                        } else {
                                            1.0
                                        };
                                        if fray_suppress > 0.10 {
                                            let outer_ring = smoothstep(0.72, 0.96, dist);
                                            let along_u = s.cur_travel * 0.016;
                                            let wisp_coord = lat_n * 3.8 + (ph - 0.5) * 1.4;
                                            let wisp_n1 = value_noise_2d(
                                                wisp_coord * 2.1,
                                                along_u,
                                                cfg.seed ^ 0x7A4D_19E3,
                                            );
                                            let wisp_n2 = value_noise_2d(
                                                px as f32 * 0.22,
                                                py as f32 * 0.22,
                                                cfg.seed ^ 0x2F1B_8C49,
                                            );
                                            let wisp_jagged = (wisp_n1 - 0.46) * 0.58
                                                + (wisp_n2 - 0.50) * 0.44
                                                + (ph - 0.50) * 0.36;
                                            ed += wisp_jagged
                                                * (0.32 + 0.46 * s.xieyi_fray_drive)
                                                * outer_ring
                                                * fray_suppress
                                                * s.fray_size_scale;
                                        }
                                    }
                                    (Some(ph), ed)
                                } else if s.is_dry_zone || cun_ca_enabled {
                                    let ph = if h_buf[idx] >= 0.0 {
                                        h_buf[idx]
                                    } else {
                                        let (h, v) = sample_paper_height_and_vein_fast(
                                            px,
                                            py,
                                            &cfg.paper,
                                            cfg.paper_seed,
                                        );
                                        h_buf[idx] = h;
                                        v_buf[idx] = v;
                                        h
                                    };
                                    (Some(ph), dist)
                                } else {
                                    (None, dist)
                                };
                                if eff_dist >= s.edge_limit + 0.24 {
                                    continue;
                                }

                                let cun_fade_t = if cun_ca_enabled {
                                    match ctx.cun_ca_fade {
                                        CunCaLateralFade::None => 0.0,
                                        CunCaLateralFade::Right => {
                                            ((lat_n + 1.0) * 0.5).clamp(0.0, 1.0)
                                        }
                                        CunCaLateralFade::Left => {
                                            ((1.0 - lat_n) * 0.5).clamp(0.0, 1.0)
                                        }
                                        CunCaLateralFade::Both => lat_n.abs().clamp(0.0, 1.0),
                                    }
                                } else {
                                    0.0
                                };
                                if s.cun_skip_thresh > 1e-3 {
                                    let ph = paper_h_opt.unwrap_or(0.5);
                                    let px_f = px as f32;
                                    let py_f = py as f32;
                                    let tang_u = px_f * s.move_dir[0] + py_f * s.move_dir[1];
                                    let norm_v = -px_f * s.move_dir[1] + py_f * s.move_dir[0];
                                    let (strata_n, fine_n) = match cfg.cun_ca.style {
                                        CunCaStyle::ZheDai => (
                                            value_noise_2d(
                                                tang_u * 0.075,
                                                norm_v * 0.19,
                                                cfg.seed ^ 0x517C_C1B7,
                                            ),
                                            value_noise_2d(
                                                px_f * 0.38,
                                                py_f * 0.38,
                                                cfg.seed ^ 0x9E37_4A11,
                                            ),
                                        ),
                                        CunCaStyle::PiMa => (
                                            value_noise_2d(
                                                tang_u * 0.055,
                                                norm_v * 0.28,
                                                cfg.seed ^ 0x517C_C1B7,
                                            ),
                                            value_noise_2d(
                                                px_f * 0.34,
                                                py_f * 0.34,
                                                cfg.seed ^ 0x9E37_4A11,
                                            ),
                                        ),
                                        CunCaStyle::FuPi | CunCaStyle::None => (
                                            value_noise_2d(
                                                tang_u * 0.16,
                                                norm_v * 0.24,
                                                cfg.seed ^ 0x517C_C1B7,
                                            ),
                                            value_noise_2d(
                                                px_f * 0.36,
                                                py_f * 0.36,
                                                cfg.seed ^ 0x9E37_4A11,
                                            ),
                                        ),
                                    };
                                    let paper_crest = ph * 0.44 + strata_n * 0.34 + fine_n * 0.22;
                                    let eff_skip = if ctx.cun_ca_fade != CunCaLateralFade::None {
                                        if cun_fade_t < 0.28 {
                                            0.0
                                        } else if cun_fade_t < 0.72 {
                                            let mid_u = (cun_fade_t - 0.28) / 0.44;
                                            (s.cun_skip_thresh
                                                * (0.44 + 0.42 * mid_u)
                                                * (0.65 + 0.35 * ctx.cun_ca_fade_str))
                                                .clamp(0.12, 0.56)
                                        } else {
                                            let tail_u = (cun_fade_t - 0.72) / 0.28;
                                            (s.cun_skip_thresh
                                                * (0.88 + 0.78 * tail_u)
                                                * (0.72 + 0.28 * ctx.cun_ca_fade_str))
                                                .clamp(0.42, 0.90)
                                        }
                                    } else {
                                        s.cun_skip_thresh
                                    };
                                    if paper_crest < eff_skip {
                                        continue;
                                    }
                                }

                                let base_edge_soft = if s.is_hairline {
                                    0.22
                                } else if sym_wash {
                                    s.sym_wash_soft
                                } else {
                                    let raw_soft = if s.has_crisp_tip {
                                        let tip_floor = s.tip_floor_base
                                            * (1.0 - 0.56 * s.effective_crisp_tip * tip_zone);
                                        let belly_spread = s.belly_spread_base
                                            * (1.0 - 0.48 * s.effective_crisp_tip * tip_zone);
                                        let root_feather_mul = if side_grad > 0.01 {
                                            1.0 + 0.55 * side_grad * smoothstep(0.55, 0.96, side_t)
                                        } else {
                                            1.0
                                        };
                                        (tip_floor + side_t * belly_spread) * root_feather_mul
                                    } else {
                                        s.tip_floor_base + side_t * s.belly_spread_base
                                    };
                                    if s.has_torsion {
                                        let torsion_soft_mul = (1.0 - 0.56 * torsion_asym.max(0.0)
                                            + 0.58 * (-torsion_asym).max(0.0))
                                        .clamp(0.32, 1.65);
                                        (raw_soft * torsion_soft_mul).clamp(0.024, 0.62)
                                    } else {
                                        raw_soft.clamp(0.024, 0.62)
                                    }
                                };
                                let (soft_eff, asym_ext) = if !s.is_hairline
                                    && !sym_wash
                                    && has_side_edge_asym
                                {
                                    let bone_t = if side_edge_asym_pos {
                                        side_t
                                    } else {
                                        1.0 - side_t
                                    };
                                    let ht = ((bone_t - 0.18) * (1.0 / 0.30)).clamp(0.0, 1.0);
                                    let hard_side = 1.0 - ht * ht * (3.0 - 2.0 * ht);
                                    let st = ((bone_t - 0.45) * (1.0 / 0.45)).clamp(0.0, 1.0);
                                    let soft_side = st * st * (3.0 - 2.0 * st);
                                    let base_dc =
                                        (base_edge_soft * (1.0 - 0.72 * dry_crisp)).max(0.024);
                                    let hard_target = (0.018f32).min(base_dc);
                                    let soft_target = (base_dc * (1.0 + 3.2 * side_edge_asym_abs)
                                        + 0.34 * side_edge_asym_abs)
                                        .clamp(0.024, 0.78);
                                    let blended = base_dc
                                        + (hard_target - base_dc)
                                            * (hard_side * side_edge_asym_abs)
                                        + (soft_target - base_dc)
                                            * (soft_side * side_edge_asym_abs);
                                    (
                                        blended.clamp(0.018, 0.78),
                                        0.12 * soft_side * side_edge_asym_abs,
                                    )
                                } else {
                                    ((base_edge_soft * (1.0 - 0.72 * dry_crisp)).max(0.024), 0.0)
                                };
                                let eff_limit = if s.is_hairline || sym_wash {
                                    s.edge_limit
                                } else {
                                    s.edge_limit
                                        + ((soft_eff - 0.10).max(0.0) * 0.48).max(min_wash_ext)
                                        + asym_ext
                                };
                                let smooth_meniscus = zero_bite_smooth && !s.dry_edge_bite;
                                let eff_soft_aa = if smooth_meniscus {
                                    soft_eff.max((1.20 / s.w_contact.max(2.0)).min(0.28))
                                } else {
                                    soft_eff
                                };
                                let mut cov = if eff_dist <= eff_limit - eff_soft_aa {
                                    1.0
                                } else {
                                    let dither = if smooth_meniscus {
                                        0.0
                                    } else {
                                        (grid_hash_2d(px, py, cfg.seed ^ 0xD174_E201) - 0.5) * 0.014
                                    };
                                    let lin_cov = (((eff_limit - eff_dist) / eff_soft_aa) + dither)
                                        .clamp(0.0, 1.0);
                                    let raw_cov = if sym_wash || smooth_meniscus {
                                        lin_cov * lin_cov * (3.0 - 2.0 * lin_cov)
                                    } else {
                                        lin_cov
                                    };
                                    let mut out_cov = if s.dry_edge_bite {
                                        let ph = paper_h_opt.unwrap_or(0.5);
                                        let dry_bite = smoothstep(0.26, 0.68, ph + raw_cov * 0.45);
                                        raw_cov * (0.35 + 0.65 * dry_bite)
                                    } else {
                                        raw_cov
                                    };
                                    if dry_crisp > 0.01 && !sym_wash {
                                        let ph = paper_h_opt.unwrap_or_else(|| {
                                            if h_buf[idx] >= 0.0 {
                                                h_buf[idx]
                                            } else {
                                                let (h, v) = sample_paper_height_and_vein_fast(
                                                    px,
                                                    py,
                                                    &cfg.paper,
                                                    cfg.paper_seed,
                                                );
                                                h_buf[idx] = h;
                                                v_buf[idx] = v;
                                                h
                                            }
                                        });
                                        let cut_lo = 0.26 + 0.22 * dry_crisp;
                                        let cut_hi = (0.74 - 0.18 * dry_crisp).max(cut_lo + 0.10);
                                        let crisp_mask =
                                            smoothstep(cut_lo, cut_hi, out_cov * 0.76 + ph * 0.44);
                                        let powder_graze =
                                            smoothstep(0.46, 0.86, ph) * out_cov * 0.34;
                                        let blended = crisp_mask.max(powder_graze);
                                        out_cov = out_cov + (blended - out_cov) * dry_crisp;
                                        if out_cov < 0.06 * dry_crisp && ph < 0.46 {
                                            out_cov = 0.0;
                                        }
                                    }
                                    out_cov
                                };
                                // 宽笔提笔雾散收尾：沿行笔前缘平滑双线性纤维雾化消散，消除圆钝硬帽与 3x3 像素块
                                if s.mist_tail > 0.04 {
                                    let fwd_n = (((px as f32 + 0.5 - s.cx) * s.move_dir[0]
                                        + dy_move)
                                        * inv_r_base)
                                        .clamp(-1.0, 1.5);
                                    let fx3 = px as f32 * (1.0 / 3.0);
                                    let ix3 = fx3.floor() as i32;
                                    let tx3 = fx3 - ix3 as f32;
                                    let m00 =
                                        grid_hash_2d(ix3, iy3_mist, cfg.paper_seed ^ 0x71E2_3B45);
                                    let m10 = grid_hash_2d(
                                        ix3 + 1,
                                        iy3_mist,
                                        cfg.paper_seed ^ 0x71E2_3B45,
                                    );
                                    let m01 = grid_hash_2d(
                                        ix3,
                                        iy3_mist + 1,
                                        cfg.paper_seed ^ 0x71E2_3B45,
                                    );
                                    let m11 = grid_hash_2d(
                                        ix3 + 1,
                                        iy3_mist + 1,
                                        cfg.paper_seed ^ 0x71E2_3B45,
                                    );
                                    let mist_noise = (m00 + (m10 - m00) * tx3) * inv_ty3_mist
                                        + (m01 + (m11 - m01) * tx3) * ty3_mist;
                                    let fwd_fade =
                                        smoothstep(-0.35, 0.92, fwd_n + (mist_noise - 0.5) * 0.28);
                                    let mist_cov_mul =
                                        (1.0 - 0.44 * mist_mt2 * fwd_fade).clamp(0.14, 1.0);
                                    cov *= mist_cov_mul;
                                }
                                if s.qiefeng_active {
                                    let qdx = px as f32 + 0.5 - ctx.p0_x;
                                    let qdy = py as f32 + 0.5 - ctx.p0_y;
                                    let n_dist = qdx * ctx.entry_cut_n[0] + qie_y;
                                    // 真实毛笔切锋压纸微呈外凸弧刃（非直尺几何硬切面），两端笔毫自然微收
                                    let t_lat =
                                        -qdx * ctx.entry_cut_n[1] + qdy * ctx.entry_cut_n[0];
                                    let blade_arch = 0.085 * (t_lat * t_lat) / s.r_base.max(3.0);
                                    let bite_jitter =
                                        paper_h_opt.map_or(0.0, |ph| (ph - 0.5) * 0.72);
                                    let blade_clip =
                                        smoothstep(-0.78, 0.78, n_dist - blade_arch + bite_jitter);
                                    cov *= blade_clip;
                                }
                                if s.corner_chisel_active {
                                    let cdx = px as f32 + 0.5 - s.corner_chisel_pos[0];
                                    let cdy = py as f32 + 0.5 - s.corner_chisel_pos[1];
                                    let proj_out = cdx * s.corner_chisel_outer[0] + chisel_y;
                                    // 方折转肩带有笔腹微凸弹弧，避免出现机械直切硬折边
                                    let t_lat = -cdx * s.corner_chisel_outer[1]
                                        + cdy * s.corner_chisel_outer[0];
                                    let shoulder_arch =
                                        0.075 * (t_lat * t_lat) / s.r_shoulder.max(3.0);
                                    let bite_jitter =
                                        paper_h_opt.map_or(0.0, |ph| (ph - 0.5) * 0.68);
                                    let chisel_clip = smoothstep(
                                        s.r_shoulder + 0.85,
                                        s.r_shoulder - 0.85,
                                        proj_out + shoulder_arch + bite_jitter,
                                    );
                                    cov *= chisel_clip;
                                }
                                if cov <= 1e-4 {
                                    continue;
                                }

                                if s.do_split {
                                    let xieyi_warp = if (!is_calligraphy_mode && !cun_ca_enabled)
                                        || xieyi_splay_active
                                    {
                                        let raw_fade = 1.0 - smoothstep(0.65, 0.96, lat_n.abs());
                                        // 枯笔/散锋外侧细丝保留足够扭动，消除外缘平行机械感
                                        let interior_fade = if s.is_dry_zone || xieyi_splay_active {
                                            raw_fade.max(0.62)
                                        } else {
                                            raw_fade
                                        };
                                        let cent_att = (1.0 - 0.5 * s.cent_drive).clamp(0.45, 1.0);
                                        let wx = lat_n * 1.45;
                                        let wix = libm::floorf(wx) as i32;
                                        let wfx = wx - wix as f32;
                                        let wux = wfx * wfx * (3.0 - 2.0 * wfx);
                                        let wk = (wix + 2).clamp(0, 3) as usize;
                                        let wn = s.warp_y_lut[wk]
                                            + (s.warp_y_lut[wk + 1] - s.warp_y_lut[wk]) * wux;
                                        (wn - 0.5) * 0.52 * interior_fade * cent_att
                                    } else {
                                        0.0
                                    };
                                    // 世界空间毛细聚散扰动（双频双线性插值）：令弧顶外侧飞白细丝偶有两两粘连、弹开与纸纤挂扯，消除机械平行排线
                                    let outer_world_warp = if s.is_dry_zone
                                        && !sym_wash
                                        && (!is_calligraphy_mode || s.splay_boost > 0.20)
                                        && lat_n.abs() > 0.28
                                    {
                                        let ow_t = smoothstep(0.28, 0.84, lat_n.abs());
                                        let fx13 = px as f32 * (1.0 / 13.0);
                                        let ix13 = fx13.floor() as i32;
                                        let tx13 = fx13 - ix13 as f32;
                                        let a00 =
                                            grid_hash_2d(ix13, iy13, cfg.paper_seed ^ 0x2B91_7E43);
                                        let a10 = grid_hash_2d(
                                            ix13 + 1,
                                            iy13,
                                            cfg.paper_seed ^ 0x2B91_7E43,
                                        );
                                        let a01 = grid_hash_2d(
                                            ix13,
                                            iy13 + 1,
                                            cfg.paper_seed ^ 0x2B91_7E43,
                                        );
                                        let a11 = grid_hash_2d(
                                            ix13 + 1,
                                            iy13 + 1,
                                            cfg.paper_seed ^ 0x2B91_7E43,
                                        );
                                        let bundle_n = (a00 + (a10 - a00) * tx13) * inv_ty13
                                            + (a01 + (a11 - a01) * tx13) * ty13;
                                        let fx4 = px as f32 * 0.22;
                                        let ix4 = fx4.floor() as i32;
                                        let tx4 = fx4 - ix4 as f32;
                                        let b00 =
                                            grid_hash_2d(ix4, iy4, cfg.paper_seed ^ 0x8F4C_1A29);
                                        let b10 = grid_hash_2d(
                                            ix4 + 1,
                                            iy4,
                                            cfg.paper_seed ^ 0x8F4C_1A29,
                                        );
                                        let b01 = grid_hash_2d(
                                            ix4,
                                            iy4 + 1,
                                            cfg.paper_seed ^ 0x8F4C_1A29,
                                        );
                                        let b11 = grid_hash_2d(
                                            ix4 + 1,
                                            iy4 + 1,
                                            cfg.paper_seed ^ 0x8F4C_1A29,
                                        );
                                        let snag_n = (b00 + (b10 - b00) * tx4) * inv_ty4
                                            + (b01 + (b11 - b01) * tx4) * ty4;
                                        ((bundle_n - 0.5) * 0.68 + (snag_n - 0.5) * 0.34)
                                            * ow_t
                                            * (0.72 + 0.85 * s.eff_paper_roughness)
                                    } else {
                                        0.0
                                    };
                                    // 提笔收锋末段：毛束随离纸进度微微散开微曲，打破斜直短条的刚性平行边缘
                                    let tail_wander = if tail_shatter_active {
                                        let tw_x = (px as f32 * 0.11).floor() as i32;
                                        let tw_y = (py as f32 * 0.11).floor() as i32;
                                        let tw_fx = px as f32 * 0.11 - tw_x as f32;
                                        let tw_fy = py as f32 * 0.11 - tw_y as f32;
                                        let tw_ux = tw_fx * tw_fx * (3.0 - 2.0 * tw_fx);
                                        let tw_uy = tw_fy * tw_fy * (3.0 - 2.0 * tw_fy);
                                        let tw_s = cfg.paper_seed ^ 0x6D2B_79F5;
                                        let n00 = grid_hash_2d(tw_x, tw_y, tw_s);
                                        let n10 = grid_hash_2d(tw_x + 1, tw_y, tw_s);
                                        let n01 = grid_hash_2d(tw_x, tw_y + 1, tw_s);
                                        let n11 = grid_hash_2d(tw_x + 1, tw_y + 1, tw_s);
                                        let tw_n = (n00 + (n10 - n00) * tw_ux) * (1.0 - tw_uy)
                                            + (n01 + (n11 - n01) * tw_ux) * tw_uy;
                                        (tw_n - 0.5)
                                            * 0.34
                                            * tail_shatter_tu
                                            * (0.45 + 0.55 * lat_n.abs())
                                    } else {
                                        0.0
                                    };
                                    let u_norm =
                                        (((lat_n + xieyi_warp + outer_world_warp + tail_wander)
                                            + 1.0)
                                            * 0.5)
                                            .clamp(0.0, 0.9999);
                                    let (tuft_idx, local_u) = if s.tufts > 1 {
                                        let mut idx_found = s.tufts - 1;
                                        for k in 0..s.tufts {
                                            if u_norm < s.tuft_edges[k + 1] {
                                                idx_found = k;
                                                break;
                                            }
                                        }
                                        let e0 = s.tuft_edges[idx_found];
                                        let lu = ((u_norm - e0) * s.tuft_inv_spans[idx_found])
                                            .clamp(0.0, 1.0);
                                        (idx_found, lu)
                                    } else {
                                        let tc = (u_norm * s.eff_tufts_f)
                                            .clamp(0.0, s.eff_tufts_f - 0.001);
                                        let ti = tc as usize;
                                        (ti, tc - ti as f32)
                                    };
                                    let drift = if s.tufts > 1 {
                                        s.tuft_drift[tuft_idx]
                                    } else {
                                        0.0
                                    };
                                    let base_tw = if s.tufts > 1 {
                                        s.tuft_widths[tuft_idx]
                                    } else {
                                        0.54
                                    };
                                    let t_alive = s.tuft_tail_alive[tuft_idx.min(7)];
                                    let (paper_mask, paper_h_split) = if s.is_dry_zone {
                                        let paper_h = paper_h_opt.unwrap_or_else(|| {
                                            if h_buf[idx] >= 0.0 {
                                                h_buf[idx]
                                            } else {
                                                let (h, v) = sample_paper_height_and_vein_fast(
                                                    px,
                                                    py,
                                                    &cfg.paper,
                                                    cfg.paper_seed,
                                                );
                                                h_buf[idx] = h;
                                                v_buf[idx] = v;
                                                h
                                            }
                                        });
                                        // 极干笔锋下有效压墨系数随含水衰减，防止干笔重按抹平宣纸枯白
                                        let graze_p = if s.water_load < 0.28 {
                                            s.p * (0.38
                                                + 0.62 * (s.water_load / 0.28).clamp(0.0, 1.0))
                                        } else {
                                            s.p
                                        };
                                        (
                                            dry_brush_grazing_mask_with_speed(
                                                s.water_load,
                                                graze_p,
                                                s.speed_split,
                                                paper_h,
                                                s.eff_paper_roughness,
                                            ),
                                            paper_h,
                                        )
                                    } else {
                                        (1.0, 0.5)
                                    };
                                    let eff_tw = (base_tw * eff_tw_mul * (0.28 + 0.72 * t_alive))
                                        .clamp(0.06, 0.76);
                                    // 像素级生宣纸纹微扰：让外侧分叉丝挂纸起毛、错落不齐，消除平行铁丝感
                                    let fiber_jit = if s.is_dry_zone
                                        && !sym_wash
                                        && (!is_calligraphy_mode
                                            || s.splay_boost > 0.22
                                            || s.water_load < 0.24)
                                    {
                                        (paper_h_split - 0.5)
                                            * (0.24 + 0.24 * s.eff_paper_roughness)
                                            * (0.35 + 0.65 * lat_n.abs())
                                    } else {
                                        0.0
                                    };
                                    let local_f = (((local_u - 0.5 + drift).abs() * 2.0)
                                        + fiber_jit)
                                        .clamp(0.0, 1.0);
                                    let groove_mask = smoothstep(
                                        eff_tw + groove_soft,
                                        (eff_tw - groove_soft).max(0.0),
                                        local_f,
                                    );
                                    let paper_cut = if s.is_dry_zone {
                                        0.16 * paper_mask
                                            + 0.84 * smoothstep(0.10, 0.78, paper_mask)
                                    } else {
                                        1.0
                                    };
                                    let (strand_coh, outer_break_direct) =
                                        if s.is_dry_zone && s.dryness > 0.25 && !sym_wash {
                                            let ti = tuft_idx.min(7);
                                            let track_phase = lat_n * (s.eff_tufts_f * 0.96)
                                                + s.strand_wobble[ti];
                                            let f = (track_phase * 0.5).fract().abs();
                                            let tri = 1.0 - (2.0 * f - 1.0).abs();
                                            let track = tri * tri * (3.0 - 2.0 * tri);
                                            // 外侧细丝按生宣纸纹与局部纤维凸点随机挂断起毛，消除整齐平行铁丝感；
                                            // 极细出锋尖端（w_contact <= 3px）平滑收束，避免细尾出现等距点珠
                                            let outer_break =
                                                if lat_n.abs() > 0.36 && tip_width_gate > 0.02 {
                                                    let ob_t = smoothstep(0.36, 0.88, lat_n.abs())
                                                        * tip_width_gate;
                                                    let fx6 = px as f32 * (1.0 / 6.0);
                                                    let ix6 = fx6.floor() as i32;
                                                    let tx6 = fx6 - ix6 as f32;
                                                    let g00 = grid_hash_2d(
                                                        ix6,
                                                        iy6,
                                                        cfg.paper_seed ^ 0x5E7A_3319,
                                                    );
                                                    let g10 = grid_hash_2d(
                                                        ix6 + 1,
                                                        iy6,
                                                        cfg.paper_seed ^ 0x5E7A_3319,
                                                    );
                                                    let g01 = grid_hash_2d(
                                                        ix6,
                                                        iy6 + 1,
                                                        cfg.paper_seed ^ 0x5E7A_3319,
                                                    );
                                                    let g11 = grid_hash_2d(
                                                        ix6 + 1,
                                                        iy6 + 1,
                                                        cfg.paper_seed ^ 0x5E7A_3319,
                                                    );
                                                    let gap_n = (g00 + (g10 - g00) * tx6) * inv_ty6
                                                        + (g01 + (g11 - g01) * tx6) * ty6;
                                                    let wisp = smoothstep(
                                                        0.28 + 0.28 * s.dryness,
                                                        0.76,
                                                        paper_h_split * 0.56 + gap_n * 0.54,
                                                    );
                                                    1.0 - ob_t
                                                        * (1.0 - wisp)
                                                        * (0.72 + 0.24 * s.dryness)
                                                } else {
                                                    1.0
                                                };
                                            (
                                                (0.64 + 0.36 * track)
                                                    * s.strand_fork_mul[ti]
                                                    * t_alive
                                                    * outer_break,
                                                outer_break,
                                            )
                                        } else {
                                            (t_alive, 1.0)
                                        };
                                    let strand = if s.channel_active > 0.05 {
                                        (ch_floor + (1.0 - ch_floor) * groove_mask)
                                            * (0.76 + 0.24 * paper_cut)
                                            * strand_coh
                                    } else if xieyi_splay_active {
                                        // 高干枯度 + 生宣粗糙度动态放大纸谷穿透权重，真正撕出絮状枯白与灰粉擦痕
                                        (xieyi_g_fl + (1.0 - xieyi_g_fl) * groove_mask)
                                            * ((1.0 - xieyi_p_wt) + xieyi_p_wt * paper_cut)
                                            * strand_coh
                                    } else if is_calligraphy_mode
                                        && s.is_dry_zone
                                        && !cun_ca_enabled
                                    {
                                        (0.38 + 0.62 * groove_mask)
                                            * (0.35 + 0.65 * paper_cut)
                                            * strand_coh
                                    } else if !is_calligraphy_mode
                                        && !cun_ca_enabled
                                        && s.cent_drive <= 0.12
                                    {
                                        let core_keep = (1.0 - smoothstep(0.18, 0.78, lat_n.abs()))
                                            * core_keep_scale;
                                        let raw_s = (0.46 + 0.54 * groove_mask)
                                            * (0.42 + 0.58 * paper_cut)
                                            * strand_coh;
                                        (raw_s + (1.0 - raw_s) * core_keep * 0.88).clamp(0.0, 1.0)
                                    } else {
                                        groove_mask * (0.70 + 0.30 * paper_cut) * strand_coh
                                    };
                                    // 转弯内侧（凹侧）压制飞白劈叉，还原真实毛笔弯内聚毫挤实、弯外散锋甩出，消除交叉叠栅
                                    // 极干枯笔（water 极低且高 splay_boost）弯内同样缺墨，适度放开弯内擦纸枯白，避免极干弯弧半边仍显湿实
                                    let inner_bend_damp = if (s.channel_active > 0.05
                                        || s.is_dry_zone
                                        || s.splay_boost > 0.18)
                                        && s.curve_k > 0.06
                                    {
                                        let out_coord = lat_n * s.cent_out_sign;
                                        let inner_t = smoothstep(0.22, -0.58, out_coord);
                                        let base_k =
                                            if s.channel_active > 0.05 { 0.88 } else { 0.74 };
                                        let damp_k = base_k * (1.0 - 0.62 * wild_dry);
                                        1.0 - inner_t * s.curve_k * damp_k
                                    } else {
                                        1.0
                                    };
                                    // 侧锋压笔侧自然聚拢实边，对侧裂出不对称絮状枯丝（消除机械对称梳齿；离心甩锋由 cent_drive 独立主导）
                                    let side_asym_damp = if s.side_cohesion_sign.abs() > 0.01
                                        && s.cent_drive <= 0.12
                                        && s.is_dry_zone
                                        && !sym_wash
                                        && !cun_ca_enabled
                                    {
                                        let pressed_coord = lat_n * s.side_cohesion_sign;
                                        let spine_t = smoothstep(0.08, 0.88, pressed_coord);
                                        1.0 - spine_t * side_asym_gain
                                    } else {
                                        1.0
                                    };
                                    let base_groove_depth = (if s.cent_drive > 0.12 {
                                        let out_coord = lat_n * s.cent_out_sign;
                                        let inner_keep_g = 0.08 + 0.62 * wild_dry;
                                        if out_coord < -0.15 {
                                            s.groove_depth * inner_keep_g
                                        } else {
                                            let outer_t = smoothstep(-0.15, 0.72, out_coord);
                                            let cent_g = (0.35 + 0.65 * outer_t) * s.cent_drive;
                                            let base_mix = inner_keep_g.max(0.20);
                                            s.groove_depth.max(cent_g)
                                                * (base_mix + (1.0 - base_mix) * outer_t)
                                        }
                                    } else {
                                        s.groove_depth
                                    }
                                    .max(ch_groove_floor))
                                        * inner_bend_damp
                                        * side_asym_damp;
                                    // 收锋离纸段打开毛束间飞白裂隙，令残留长毫根根分明而不粘连成斜直灰条
                                    let tail_gap_open = if tail_shatter_active || t_alive < 0.995 {
                                        ((1.0 - t_alive) * 0.88).max(tail_shatter_tu * 0.56)
                                    } else {
                                        0.0
                                    };
                                    let eff_groove_depth =
                                        base_groove_depth.max(tail_gap_open).clamp(0.0, 1.0);
                                    let kept =
                                        (1.0 - eff_groove_depth * (1.0 - strand)).clamp(0.0, 1.0);
                                    let sharp_kept = if s.channel_active > 0.15 {
                                        let kt = ((kept - ch_lo) * ch_inv_span).clamp(0.0, 1.0);
                                        kt * kt * (3.0 - 2.0 * kt)
                                    } else if eff_groove_depth > 0.34 {
                                        if xieyi_splay_active {
                                            // 纸纤维凸点处保留淡灰干擦粉痕，纸谷切穿透出干净宣纸白底
                                            let core = smoothstep(
                                                cut_thresh - 0.04,
                                                (cut_thresh + 0.16).min(0.95),
                                                kept,
                                            );
                                            if s.is_dry_zone
                                                && cov > 0.14
                                                && core < 0.34
                                                && paper_h_split > 0.46
                                            {
                                                let crest = smoothstep(0.46, 0.86, paper_h_split);
                                                let grain_n = grid_hash_2d(
                                                    px.div_euclid(2),
                                                    py.div_euclid(2),
                                                    cfg.paper_seed ^ 0x4E1B_9A37,
                                                );
                                                let tooth_mod = 0.72 + 0.42 * grain_n;
                                                let gap_powder_floor = if s.w_contact >= 4.0
                                                    && s.eff_paper_roughness >= 0.26
                                                {
                                                    0.36
                                                } else {
                                                    0.20
                                                };
                                                let powder = crest
                                                    * tooth_mod
                                                    * (kept * inv_cut_thresh)
                                                        .clamp(gap_powder_floor, 1.0)
                                                    * (0.28
                                                        + 0.28 * s.eff_paper_roughness
                                                        + 0.14 * wild_dry);
                                                core.max(powder.min(0.46))
                                            } else {
                                                core
                                            }
                                        } else if kept < cut_thresh {
                                            if s.is_dry_zone && cov > 0.16 && paper_h_split > 0.50 {
                                                let crest = smoothstep(0.50, 0.88, paper_h_split);
                                                let gap_floor = if s.w_contact >= 4.0
                                                    && s.eff_paper_roughness >= 0.28
                                                    && (s.splay_boost >= 0.32 || s.dryness >= 0.36)
                                                {
                                                    0.30
                                                } else {
                                                    0.0
                                                };
                                                let powder = crest
                                                    * (kept * inv_cut_thresh).clamp(gap_floor, 1.0)
                                                    * (0.24
                                                        + 0.22 * s.eff_paper_roughness
                                                        + 0.12 * (1.0 - s.dryness));
                                                if powder < 0.05 {
                                                    0.0
                                                } else {
                                                    powder.min(0.34)
                                                }
                                            } else {
                                                0.0
                                            }
                                        } else if s.is_dry_zone
                                            && !sym_wash
                                            && !cun_ca_enabled
                                            && is_calligraphy_mode
                                        {
                                            let hi = smoothstep(
                                                cut_thresh,
                                                (cut_thresh + 0.24).min(0.95),
                                                kept,
                                            );
                                            (kept + (1.0 - kept) * hi * 0.74).clamp(0.0, 1.0)
                                        } else {
                                            kept
                                        }
                                    } else {
                                        kept
                                    };
                                    // 极干笔锋末段/急弯枯尾按宣纸峰谷平滑双线性撕碎外轮廓，消除 2x2 像素块感与硬楔形齐边收尾
                                    let tail_shatter = if tail_shatter_active {
                                        let n_t = {
                                            let sx = px as f32 * 0.42;
                                            let sy = py as f32 * 0.42;
                                            let ix = libm::floorf(sx) as i32;
                                            let iy = libm::floorf(sy) as i32;
                                            let fx = sx - ix as f32;
                                            let fy = sy - iy as f32;
                                            let ux = fx * fx * (3.0 - 2.0 * fx);
                                            let uy = fy * fy * (3.0 - 2.0 * fy);
                                            let s_t = cfg.paper_seed ^ 0xA91C_4F23;
                                            let n00 = grid_hash_2d(ix, iy, s_t);
                                            let n10 = grid_hash_2d(ix + 1, iy, s_t);
                                            let n01 = grid_hash_2d(ix, iy + 1, s_t);
                                            let n11 = grid_hash_2d(ix + 1, iy + 1, s_t);
                                            let nx0 = n00 + (n10 - n00) * ux;
                                            let nx1 = n01 + (n11 - n01) * ux;
                                            nx0 + (nx1 - nx0) * uy
                                        };
                                        let crest = smoothstep(
                                            0.34 + 0.26 * tail_shatter_tu,
                                            0.82,
                                            paper_h_split * 0.68 + n_t * 0.38,
                                        );
                                        1.0 - tail_shatter_tu
                                            * (1.0 - crest)
                                            * (0.68 + 0.28 * s.dryness)
                                    } else {
                                        1.0
                                    };
                                    // 已离纸毛束（t_alive -> 0）直接脱触归零，保留最长 1-2 股主毫自然尖尾，消除直边斜切短条
                                    let tuft_lift_gate = if t_alive < 0.998 {
                                        t_alive.clamp(0.0, 1.0)
                                    } else {
                                        1.0
                                    };
                                    // 外侧干丝挂断（outer_break_direct）同样直接门控覆盖率，避免被 eff_groove_depth < 1.0 稀释回连续细灰线
                                    let outer_snap_gate = if outer_break_direct < 0.99
                                        && (s.water_load < 0.28 || s.splay_boost > 0.28)
                                    {
                                        (0.38 + 0.62 * outer_break_direct).clamp(0.0, 1.0)
                                    } else {
                                        1.0
                                    };
                                    let mut split_cov = cov
                                        * sharp_kept
                                        * tail_shatter
                                        * tuft_lift_gate
                                        * outer_snap_gate;
                                    // 高速甩锋末段极细（0.8–1.5px）长距离散射枯毫游丝（写意马尾/狂草甩尾）
                                    if !sym_wash
                                        && !is_calligraphy_mode
                                        && !cun_ca_enabled
                                        && s.w_contact >= 4.0
                                        && s.stroke_u > 0.58
                                        && (s.speed_split > 0.20
                                            || (s.splay_boost >= 0.35 && s.p < 0.48))
                                        && (lat_n.abs() > 0.18 || t_alive < 0.72)
                                    {
                                        let whip_t = smoothstep(0.58, 0.86, s.stroke_u)
                                            * (s.speed_split * 1.15)
                                                .max(s.splay_boost * smoothstep(0.52, 0.22, s.p))
                                                .clamp(0.0, 1.0);
                                        if whip_t > 0.08 {
                                            let micro_n = (s.w_contact * 1.45).clamp(10.0, 18.0);
                                            let u_wisp = ((lat_n + 1.0) * 0.5 * micro_n)
                                                .clamp(0.0, micro_n - 0.001);
                                            let wi = u_wisp as usize;
                                            let wf = u_wisp - wi as f32;
                                            let hw = hash_to_unit_f32(splitmix64(
                                                cfg.seed
                                                    ^ 0xC4D2_817F
                                                    ^ ((wi as u64).wrapping_mul(0x9E37_79B9)),
                                            ));
                                            let hw2 = hash_to_unit_f32(splitmix64(
                                                cfg.seed
                                                    ^ 0x3B91_6E2D
                                                    ^ ((wi as u64).wrapping_mul(0xBF58_476D)),
                                            ));
                                            let wisp_end = 0.76 + 0.24 * hw;
                                            if s.stroke_u < wisp_end && hw2 > 0.24 {
                                                // 极细 0.8–1.5px 单毫宽度
                                                let center = 0.5 + (hw2 - 0.5) * 0.32;
                                                let half_w = (0.14 + 0.12 * hw).clamp(0.12, 0.26);
                                                let d_hair = (wf - center).abs();
                                                if d_hair < half_w {
                                                    let hair_prof = 1.0
                                                        - smoothstep(half_w * 0.35, half_w, d_hair);
                                                    let len_fade = 1.0
                                                        - smoothstep(
                                                            (wisp_end - 0.18).max(0.58),
                                                            wisp_end,
                                                            s.stroke_u,
                                                        );
                                                    let paper_touch =
                                                        smoothstep(0.28, 0.72, paper_h_split);
                                                    let wisp_cov = cov
                                                        * hair_prof
                                                        * len_fade
                                                        * (0.45 + 0.55 * paper_touch)
                                                        * whip_t
                                                        * 0.88;
                                                    if wisp_cov > split_cov {
                                                        split_cov = wisp_cov;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    cov = split_cov;
                                    if cov <= 1e-4 {
                                        continue;
                                    }
                                }

                                let wide_wet_eligible = side_grad <= 0.01
                                    && (s.flat_belly_smooth
                                        || (is_calligraphy_mode
                                            && s.water_load > 0.62
                                            && !sym_wash
                                            && !s.is_dry_zone)
                                        || (s.r_base > 18.0 && s.water_load > 0.62 && !sym_wash));
                                let wide_wet_blend = if wide_wet_eligible {
                                    smoothstep(0.94, 0.42, dist)
                                } else {
                                    0.0
                                };
                                let wide_wet_core = wide_wet_blend > 0.5;
                                if is_calligraphy_mode
                                    && wide_wet_core
                                    && s.r_base > 10.0
                                    && !s.do_split
                                {
                                    cov = cov.max(smoothstep(0.84, 0.56, dist));
                                }
                                let lateral_base = if wide_wet_blend > 1e-4 {
                                    let smooth_lat = side_t * side_t * (3.0 - 2.0 * side_t);
                                    let flat_lat = 0.50 + (side_t - 0.50) * 0.10;
                                    smooth_lat + (flat_lat - smooth_lat) * wide_wet_blend
                                } else if side_grad > 0.01 {
                                    side_t * (0.68 + 0.32 * side_t)
                                } else {
                                    side_t * side_t * (3.0 - 2.0 * side_t)
                                };
                                let lateral_mix = if let Some(ph) = paper_h_opt {
                                    let j_amp = if wide_wet_core {
                                        0.012
                                    } else if side_grad > 0.01 {
                                        0.035
                                    } else {
                                        0.08
                                    };
                                    (lateral_base + (ph - 0.5) * j_amp).clamp(0.0, 1.0)
                                } else {
                                    lateral_base
                                };
                                let color_mix =
                                    (lateral_mix * 0.72 + s.stroke_u * 0.28).clamp(0.0, 1.0);
                                let ink_grad = if sym_wash {
                                    s.sym_ink_uniform
                                } else if side_grad > 0.01 {
                                    let tip_boost =
                                        (s.tip_ink * (1.0 + 0.24 * side_grad)).min(1.15);
                                    let tip_dil_restore = 1.0
                                        + ((1.0 / s.water_dil.max(0.24)) - 1.0)
                                            * side_grad
                                            * (1.0 - smoothstep(0.0, 0.85, side_t))
                                            * 0.72;
                                    let min_ratio = cfg.side_ink_min_ratio.clamp(0.0, 0.85);
                                    let root_target = s
                                        .eff_belly_ink
                                        .min(s.tip_ink * (1.0 - 0.90 * side_grad).max(min_ratio));
                                    let root_ink = s.eff_belly_ink
                                        + (root_target - s.eff_belly_ink) * side_grad;
                                    ((tip_boost + (root_ink - tip_boost) * lateral_mix)
                                        * tip_dil_restore)
                                        .clamp(0.02, 1.45)
                                } else {
                                    s.tip_ink + (s.eff_belly_ink - s.tip_ink) * lateral_mix
                                };
                                let ink_grad = if has_backrun_rim {
                                    let rim_inner = (eff_limit - rim_band).max(0.0);
                                    let rim_outer = eff_limit + 0.04;
                                    if eff_dist > rim_inner && eff_dist <= rim_outer {
                                        let rt =
                                            ((eff_dist - rim_inner) * inv_rim_span).clamp(0.0, 1.0);
                                        let tail_t = ((rt - 0.82) * (1.0 / 0.18)).clamp(0.0, 1.0);
                                        let tail_s = tail_t * tail_t * (3.0 - 2.0 * tail_t);
                                        let rim_env =
                                            (rt * rt * (3.0 - 2.0 * rt)) * (1.0 - 0.20 * tail_s);
                                        (ink_grad * (1.0 + rim_boost_gain * rim_env))
                                            .clamp(0.02, 1.85)
                                    } else {
                                        ink_grad
                                    }
                                } else {
                                    ink_grad
                                };
                                let (col_r, col_g, col_b) = if let Some(root_rgb) = cfg.root_color {
                                    if color_mix <= 0.5 {
                                        let t = color_mix * 2.0;
                                        (
                                            s.tip_rgb[0] + (s.belly_rgb[0] - s.tip_rgb[0]) * t,
                                            s.tip_rgb[1] + (s.belly_rgb[1] - s.tip_rgb[1]) * t,
                                            s.tip_rgb[2] + (s.belly_rgb[2] - s.tip_rgb[2]) * t,
                                        )
                                    } else {
                                        let t = (color_mix - 0.5) * 2.0;
                                        (
                                            s.belly_rgb[0] + (root_rgb[0] - s.belly_rgb[0]) * t,
                                            s.belly_rgb[1] + (root_rgb[1] - s.belly_rgb[1]) * t,
                                            s.belly_rgb[2] + (root_rgb[2] - s.belly_rgb[2]) * t,
                                        )
                                    }
                                } else {
                                    (
                                        s.tip_rgb[0] + (s.belly_rgb[0] - s.tip_rgb[0]) * color_mix,
                                        s.tip_rgb[1] + (s.belly_rgb[1] - s.tip_rgb[1]) * color_mix,
                                        s.tip_rgb[2] + (s.belly_rgb[2] - s.tip_rgb[2]) * color_mix,
                                    )
                                };

                                let mut cun_ridge_boost = 1.0f32;
                                if cun_ca_enabled && ctx.cun_ca_fade != CunCaLateralFade::None {
                                    if cun_fade_t < 0.28 {
                                        let c0 = cov.max(0.0);
                                        let c_sqrt = c0.sqrt();
                                        let c_pow = c_sqrt.sqrt() * (0.72 + 0.28 * c_sqrt);
                                        cov = (c_pow * 1.12).clamp(0.0, 1.0);
                                        cun_ridge_boost = 1.75;
                                    } else {
                                        let u = ((cun_fade_t - 0.24) / 0.76).clamp(0.0, 1.0);
                                        let om = 1.0 - u;
                                        let gentle_slope = om * om.sqrt().sqrt();
                                        let dry_floor = 0.14 * (1.0 - 0.70 * u);
                                        let env =
                                            (gentle_slope * 0.84 + dry_floor).clamp(0.04, 1.0);
                                        let tail_drop = 1.0
                                            - smoothstep(0.56, 0.96, cun_fade_t)
                                                * (0.48 + 0.36 * ctx.cun_ca_fade_str);
                                        let weight = ((1.0 - ctx.cun_ca_fade_str)
                                            + ctx.cun_ca_fade_str * env)
                                            * tail_drop;
                                        cov *= weight.clamp(0.04, 1.0);
                                        if cun_fade_t < 0.68 {
                                            cun_ridge_boost = 1.08;
                                        }
                                    }
                                }
                                let torsion_ridge_mul = 1.0 + 0.16 * torsion_asym.max(0.0);
                                let mass = cov
                                    * ink_grad
                                    * s.eff_ink_density
                                    * torsion_ridge_mul
                                    * s.pivot_pool_mul
                                    * cun_ridge_boost;
                                let (col_r, col_g, col_b) = if ctx.aged_warmth > 1e-4 {
                                    let light_w =
                                        (1.0 - (mass * 0.85).clamp(0.0, 0.72)) * ctx.aged_warmth;
                                    (
                                        (col_r + 0.28 * light_w).clamp(0.0, 1.0),
                                        (col_g + 0.10 * light_w).clamp(0.0, 1.0),
                                        (col_b - 0.11 * light_w).clamp(0.0, 1.0),
                                    )
                                } else {
                                    (col_r, col_g, col_b)
                                };
                                let water_side = s.tip_w_lo + (s.belly_w_hi - s.tip_w_lo) * side_t;
                                let water_cov = if cov < 0.999 && wet_t_scale > 0.0 {
                                    cov + (cov.sqrt() - cov) * (0.65 * wet_t_scale)
                                } else {
                                    cov
                                };
                                let water =
                                    water_cov * s.eff_water_load * water_side * ch_water_att;
                                if cov > band.coverage[idx] {
                                    band.coverage[idx] = cov;
                                }
                                if water > band.water[idx] {
                                    band.water[idx] = water;
                                }
                                if mass > band.pigment_mass[idx] {
                                    band.pigment_mass[idx] = mass;
                                    band.pigment_r[idx] = col_r;
                                    band.pigment_g[idx] = col_g;
                                    band.pigment_b[idx] = col_b;
                                }
                                let barrier_outer = if side_grad > 0.01 { 0.82 } else { 0.70 };
                                let barrier_clear = if side_grad > 0.01 { 0.80 } else { 0.60 };
                                let lateral_tip_only = side_grad <= 0.01 || side_t < 0.20;
                                if s.effective_crisp_tip > 0.01
                                    && tip_zone > 0.01
                                    && lateral_tip_only
                                    && dist > barrier_outer
                                {
                                    let barrier = (s.effective_crisp_tip
                                        * (0.86 + 0.12 * (1.0 - side_t))
                                        * tip_zone)
                                        .clamp(0.0, 0.98);
                                    if barrier > 1e-4 {
                                        if let Some(eb) = band.edge_barrier.as_deref_mut() {
                                            if barrier > eb[idx] {
                                                eb[idx] = barrier;
                                                band_has_barrier = true;
                                            }
                                        }
                                    }
                                } else if band_has_barrier && cov >= 0.92 && dist < barrier_clear {
                                    if let Some(eb) = band.edge_barrier.as_deref_mut() {
                                        eb[idx] = 0.0;
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if ctx.do_post_bite {
                let bite_amp = ctx.bite_amp;
                let trim_halo = cfg.trim_wet_merge_halo;
                // 生宣笔肚内部水墨颗粒与纤维吸墨斑驳（“黑里透白”层次）：仅对非书法湿墨且未显式禁用 paper_bite=0 启用
                let explicit_zero_bite = cfg.paper_bite.is_some_and(|v| v <= 1e-4);
                let is_flat_belly_mode =
                    cfg.nib_aspect_ratio <= 0.22 && ctx.init_water_load >= 0.45;
                let edge_soft_c = cfg.edge_soft.clamp(0.0, 1.0);
                let belly_mottle_amp = if !ctx.is_calligraphy_mode
                    && !explicit_zero_bite
                    && !is_flat_belly_mode
                    && cfg.paper.roughness_amp > 0.08
                    && (ctx.init_water_load > 0.22 || edge_soft_c > 0.25)
                {
                    let base_m = (cfg.paper.roughness_amp * 0.24
                        + cfg.paper_bite.unwrap_or(0.06).clamp(0.0, 1.0) * 0.24)
                        .clamp(0.05, 0.26);
                    // 大面积 edge_soft / pomo_diffusion 下显著增强生宣笔肚多尺度纤维与碳粒沉降起伏，使其独立于边缘雾散平滑核
                    let soft_boost = 1.0 + 0.95 * edge_soft_c;
                    if ctx.low_paper_bite && edge_soft_c < 0.25 {
                        (base_m * 0.58).clamp(0.03, 0.22)
                    } else if edge_soft_c >= 0.25 {
                        (base_m * soft_boost).clamp(0.10, 0.52)
                    } else {
                        (base_m * soft_boost).clamp(0.05, 0.30)
                    }
                } else {
                    0.0
                };
                for local_y in 0..band.band_rows {
                    let py = band_y0 + local_y as i32;
                    let row = local_y * rw;
                    for bx in 0..rw {
                        let idx = row + bx;
                        let cov = band.coverage[idx];
                        if cov <= 1e-4 {
                            continue;
                        }
                        let gx = x0_rect + bx as i32;
                        let ph = if h_buf[idx] >= 0.0 {
                            h_buf[idx]
                        } else {
                            sample_paper_height_fast(gx, py, &cfg.paper, cfg.paper_seed)
                        };
                        if cov < 0.92 {
                            if trim_halo && cov < 0.14 && ph < 0.56 {
                                band.coverage[idx] = 0.0;
                                band.pigment_mass[idx] = 0.0;
                                band.water[idx] = 0.0;
                                continue;
                            }
                            if !explicit_zero_bite && bite_amp > 1e-4 {
                                let core_damp = if !ctx.cun_ca_enabled
                                    && ctx.low_paper_bite
                                    && ctx.init_water_load >= 0.30
                                    && edge_soft_c < 0.25
                                {
                                    1.0 - smoothstep(0.32, 0.82, cov)
                                } else {
                                    1.0 - cov * 0.52
                                };
                                let mod_f =
                                    (1.0 + (ph - 0.5) * bite_amp * core_damp).clamp(0.68, 1.24);
                                band.pigment_mass[idx] *= mod_f;
                            }
                        }
                        // 生宣笔肚碳粒沉降与纤维斑驳：在 cov > 0.18 的内部区域平滑启用，避免高 edge_soft 下因 cov < 0.92 而丢失颗粒
                        if cov > 0.18 && belly_mottle_amp > 1e-4 {
                            let interior_w = smoothstep(0.18, 0.58, cov);
                            let fx5 = gx as f32 * (1.0 / 5.0);
                            let fy5 = py as f32 * (1.0 / 5.0);
                            let ix5 = fx5.floor() as i32;
                            let iy5 = fy5.floor() as i32;
                            let tx5 = fx5 - ix5 as f32;
                            let ty5 = fy5 - iy5 as f32;
                            let s00 = grid_hash_2d(ix5, iy5, cfg.paper_seed ^ 0x6B1D_3A95);
                            let s10 = grid_hash_2d(ix5 + 1, iy5, cfg.paper_seed ^ 0x6B1D_3A95);
                            let s01 = grid_hash_2d(ix5, iy5 + 1, cfg.paper_seed ^ 0x6B1D_3A95);
                            let s11 = grid_hash_2d(ix5 + 1, iy5 + 1, cfg.paper_seed ^ 0x6B1D_3A95);
                            let coarse_n = (s00 + (s10 - s00) * tx5) * (1.0 - ty5)
                                + (s01 + (s11 - s01) * tx5) * ty5;
                            let mid_n = {
                                let fxm = gx as f32 * 0.42;
                                let fym = py as f32 * 0.42;
                                let ixm = fxm.floor() as i32;
                                let iym = fym.floor() as i32;
                                let txm = fxm - ixm as f32;
                                let tym = fym - iym as f32;
                                let sm = cfg.paper_seed ^ 0x9E37_4C11;
                                let m00 = grid_hash_2d(ixm, iym, sm);
                                let m10 = grid_hash_2d(ixm + 1, iym, sm);
                                let m01 = grid_hash_2d(ixm, iym + 1, sm);
                                let m11 = grid_hash_2d(ixm + 1, iym + 1, sm);
                                (m00 + (m10 - m00) * txm) * (1.0 - tym)
                                    + (m01 + (m11 - m01) * txm) * tym
                            };
                            if edge_soft_c >= 0.25 {
                                // 高 edge_soft 下增加 9px 纤维团聚层 + 15px 生宣水囊斑驳层（“花墨/碳粒沉降”与透亮水孔）
                                let fx9 = gx as f32 * (1.0 / 9.0);
                                let fy9 = py as f32 * (1.0 / 9.0);
                                let ix9 = fx9.floor() as i32;
                                let iy9 = fy9.floor() as i32;
                                let tx9 = fx9 - ix9 as f32;
                                let ty9 = fy9 - iy9 as f32;
                                let c00 = grid_hash_2d(ix9, iy9, cfg.paper_seed ^ 0x4CF5_AD43);
                                let c10 = grid_hash_2d(ix9 + 1, iy9, cfg.paper_seed ^ 0x4CF5_AD43);
                                let c01 = grid_hash_2d(ix9, iy9 + 1, cfg.paper_seed ^ 0x4CF5_AD43);
                                let c11 =
                                    grid_hash_2d(ix9 + 1, iy9 + 1, cfg.paper_seed ^ 0x4CF5_AD43);
                                let cloud_n = (c00 + (c10 - c00) * tx9) * (1.0 - ty9)
                                    + (c01 + (c11 - c01) * tx9) * ty9;
                                let fx15 = gx as f32 * (1.0 / 15.0);
                                let fy15 = py as f32 * (1.0 / 15.0);
                                let ix15 = fx15.floor() as i32;
                                let iy15 = fy15.floor() as i32;
                                let tx15 = fx15 - ix15 as f32;
                                let ty15 = fy15 - iy15 as f32;
                                let p00 = grid_hash_2d(ix15, iy15, cfg.paper_seed ^ 0x2F6E_2B19);
                                let p10 =
                                    grid_hash_2d(ix15 + 1, iy15, cfg.paper_seed ^ 0x2F6E_2B19);
                                let p01 =
                                    grid_hash_2d(ix15, iy15 + 1, cfg.paper_seed ^ 0x2F6E_2B19);
                                let p11 =
                                    grid_hash_2d(ix15 + 1, iy15 + 1, cfg.paper_seed ^ 0x2F6E_2B19);
                                let pocket_n = (p00 + (p10 - p00) * tx15) * (1.0 - ty15)
                                    + (p01 + (p11 - p01) * tx15) * ty15;
                                let valley_settle =
                                    ((0.46 - ph).max(0.0) * 1.55) - ((ph - 0.56).max(0.0) * 1.10);
                                let water_pocket_relief =
                                    ((pocket_n - 0.55).max(0.0) * 1.15) * (0.55 + 0.45 * ph);
                                let mottle = (0.5 - ph) * 0.46
                                    + valley_settle * 0.40
                                    + (mid_n - 0.5) * 0.28
                                    + (coarse_n - 0.5) * 0.26
                                    + (cloud_n - 0.5) * 0.24
                                    - water_pocket_relief * 0.36;
                                let gain = 2.55 + 1.45 * edge_soft_c;
                                let lo_clamp = if edge_soft_c >= 0.55 { 0.28 } else { 0.52 };
                                let hi_clamp = if edge_soft_c >= 0.55 { 1.72 } else { 1.46 };
                                let mod_f = (1.0 + mottle * belly_mottle_amp * gain * interior_w)
                                    .clamp(lo_clamp, hi_clamp);
                                band.pigment_mass[idx] *= mod_f;
                                // 双相水囊反相关蓄积：透亮微孔处略增含水以助碳粒向周边谷底沉降
                                if edge_soft_c >= 0.50 && water_pocket_relief > 0.04 {
                                    let w_boost =
                                        1.0 + (water_pocket_relief * 0.24 * interior_w).min(0.22);
                                    band.water[idx] = (band.water[idx] * w_boost).min(1.0);
                                }
                            } else {
                                let mottle = (0.5 - ph) * 0.54
                                    + (mid_n - 0.5) * 0.26
                                    + (coarse_n - 0.5) * 0.20;
                                let mod_f = (1.0 + mottle * belly_mottle_amp * 1.75 * interior_w)
                                    .clamp(0.72, 1.22);
                                band.pigment_mass[idx] *= mod_f;
                            }
                        }
                        // 高干枯度枯笔后处理生宣纸牙干擦灰粉层：在所有盖章 max 累积完成后一次性按宣纸凹凸截断/留灰，
                        // 避免密集盖章把前半程与弯腹的枯白和干擦灰粉重新填死成纯黑
                        if !explicit_zero_bite
                            && ctx.init_water_load <= 0.20
                            && (cfg.splay_boost >= 0.48
                                || cfg.profile.hair_kind == BrushHairKind::KuBi)
                            && cfg.paper_bite.unwrap_or(0.0) >= 0.28
                        {
                            let bite_v = cfg.paper_bite.unwrap_or(0.0).clamp(0.0, 1.0);
                            let dry_drive = (smoothstep(0.20, 0.08, ctx.init_water_load)
                                * smoothstep(0.32, 0.54, bite_v)
                                * smoothstep(0.45, 0.66, cfg.splay_boost.max(bite_v)))
                            .clamp(0.0, 0.88);
                            if dry_drive > 0.02 {
                                // 高频生宣纤维纸牙 + 笔毫覆盖度耦合（沿实际丝缕谷脊拉开干擦灰粉与实黑飞白，避免各向同性散点）
                                let fine_n = {
                                    let fxf = gx as f32 * 0.42;
                                    let fyf = py as f32 * 0.42;
                                    let ixf = fxf.floor() as i32;
                                    let iyf = fyf.floor() as i32;
                                    let txf = fxf - ixf as f32;
                                    let tyf = fyf - iyf as f32;
                                    let sf = cfg.paper_seed ^ 0xA14E_93C5;
                                    let q00 = grid_hash_2d(ixf, iyf, sf);
                                    let q10 = grid_hash_2d(ixf + 1, iyf, sf);
                                    let q01 = grid_hash_2d(ixf, iyf + 1, sf);
                                    let q11 = grid_hash_2d(ixf + 1, iyf + 1, sf);
                                    (q00 + (q10 - q00) * txf) * (1.0 - tyf)
                                        + (q01 + (q11 - q01) * txf) * tyf
                                };
                                let fx5 = gx as f32 * 0.20;
                                let fy5 = py as f32 * 0.20;
                                let ix5 = fx5.floor() as i32;
                                let iy5 = fy5.floor() as i32;
                                let tx5 = fx5 - ix5 as f32;
                                let ty5 = fy5 - iy5 as f32;
                                let f00 = grid_hash_2d(ix5, iy5, cfg.paper_seed ^ 0x5C3D_88E1);
                                let f10 = grid_hash_2d(ix5 + 1, iy5, cfg.paper_seed ^ 0x5C3D_88E1);
                                let f01 = grid_hash_2d(ix5, iy5 + 1, cfg.paper_seed ^ 0x5C3D_88E1);
                                let f11 =
                                    grid_hash_2d(ix5 + 1, iy5 + 1, cfg.paper_seed ^ 0x5C3D_88E1);
                                let fiber_n = (f00 + (f10 - f00) * tx5) * (1.0 - ty5)
                                    + (f01 + (f11 - f01) * tx5) * ty5;
                                let tooth = (ph * 0.56
                                    + fine_n * 0.18
                                    + fiber_n * 0.14
                                    + (cov - 0.5) * 0.24)
                                    .clamp(0.0, 1.0);
                                // 重按核心保住刚劲焦黑丝脊，半坡与宽腹拉开絮状枯白 + 炭灰粉擦痕
                                let core_keep = smoothstep(0.72, 1.0, cov);
                                let cut_lo = 0.24 + 0.16 * dry_drive - 0.08 * core_keep;
                                let cut_hi = cut_lo + 0.20;
                                let graze_mul = if tooth < cut_lo {
                                    // 宣纸深谷：悬空透白
                                    let t0 = (tooth / cut_lo.max(0.05)).clamp(0.0, 1.0);
                                    (t0 * t0 * 0.12).clamp(0.0, 0.12)
                                } else if tooth < cut_hi {
                                    // 宣纸半坡：细腻炭灰粉擦痕（0.16..0.46）
                                    let tm = ((tooth - cut_lo) / (cut_hi - cut_lo).max(0.05))
                                        .clamp(0.0, 1.0);
                                    0.16 + 0.30 * tm
                                } else {
                                    // 纤维凸峰：挂住实黑焦墨丝脊（0.82..1.05）
                                    let th = ((tooth - cut_hi) / (1.0 - cut_hi).max(0.08))
                                        .clamp(0.0, 1.0);
                                    0.82 + 0.23 * smoothstep(0.0, 0.35, th)
                                };
                                let eff_mul = 1.0 - dry_drive * (1.0 - graze_mul);
                                band.pigment_mass[idx] *= eff_mul;
                                if eff_mul < 0.16 {
                                    band.coverage[idx] *= (eff_mul / 0.16).clamp(0.0, 1.0);
                                    band.water[idx] *= eff_mul;
                                }
                            }
                        }
                    }
                }
            }
        });
    });

    band_has_barrier
}

pub fn rasterize_stroke_buffer(
    raw_points: &[StrokeSamplePoint],
    cfg: &BristleRasterConfig,
    reservoir: &mut BrushReservoirState,
) -> StrokeDepositBuffer {
    if raw_points.is_empty() {
        return StrokeDepositBuffer::new(PixelRect::empty(), &cfg.pigment);
    }

    let hooked_owned: Vec<StrokeSamplePoint>;
    let base_points: &[StrokeSamplePoint] = if cfg.micro_reverse_hook && raw_points.len() >= 2 {
        hooked_owned = apply_micro_reverse_hook(
            raw_points,
            cfg.entry_style,
            cfg.exit_style,
            cfg.profile.belly_radius_px,
        );
        &hooked_owned
    } else {
        raw_points
    };
    let resampled_owned: Vec<StrokeSamplePoint>;
    let (eff_spline_tension, eff_corner_deg) = if cfg.spline_tension > 1e-3 {
        (cfg.spline_tension, cfg.corner_angle_deg)
    } else if !cfg.symmetric_wash
        && cfg.corner_style != CornerStyle::SquareChisel
        && base_points.len() >= 3
    {
        // 仅当多点折线包含平缓/中度弯折（5°..62°）时自动启用软毫物理弹弧；纯 90° 急折角保持精确转折枢轴坐标
        let has_gentle_bend = base_points.windows(3).any(|w| {
            let ax = w[1].x - w[0].x;
            let ay = w[1].y - w[0].y;
            let bx = w[2].x - w[1].x;
            let by = w[2].y - w[1].y;
            let la = (ax * ax + ay * ay).sqrt();
            let lb = (bx * bx + by * by).sqrt();
            if la > 1e-3 && lb > 1e-3 {
                let d = ((ax * bx + ay * by) / (la * lb)).clamp(-1.0, 1.0);
                (0.47..0.996).contains(&d)
            } else {
                false
            }
        });
        if has_gentle_bend {
            let hair_flex = (1.0 - cfg.profile.stiffness.clamp(0.15, 0.95)).clamp(0.05, 0.85);
            ((0.24 + 0.34 * hair_flex).clamp(0.25, 0.52), 62.0)
        } else {
            (0.0, cfg.corner_angle_deg)
        }
    } else {
        (0.0, cfg.corner_angle_deg)
    };
    let points: &[StrokeSamplePoint] = if eff_spline_tension > 1e-3 && base_points.len() >= 3 {
        resampled_owned = resample_elastic_spline(base_points, eff_spline_tension, eff_corner_deg);
        &resampled_owned
    } else {
        base_points
    };

    let curved_owned: Vec<StrokeSamplePoint>;
    let points: &[StrokeSamplePoint] = if cfg.pressure_curve.is_some() || cfg.speed_curve.is_some()
    {
        let mut pts = points.to_vec();
        let total_arc: f32 = pts
            .windows(2)
            .map(|w| {
                let dx = w[1].x - w[0].x;
                let dy = w[1].y - w[0].y;
                (dx * dx + dy * dy).sqrt()
            })
            .sum::<f32>()
            .max(1.0);
        let has_explicit_time = pts.len() >= 2
            && pts.windows(2).any(
                |w| matches!((w[0].time_ms, w[1].time_ms), (Some(a), Some(b)) if b > a + 1e-4),
            );
        let mut arc = 0.0f32;
        let mut t_ms = 0.0f32;
        for i in 0..pts.len() {
            if i > 0 {
                let dx = pts[i].x - pts[i - 1].x;
                let dy = pts[i].y - pts[i - 1].y;
                let seg = (dx * dx + dy * dy).sqrt();
                arc += seg;
                if !has_explicit_time {
                    if let Some(ref sc) = cfg.speed_curve {
                        let u_mid = ((arc - seg * 0.5) / total_arc).clamp(0.0, 1.0);
                        // 基准运笔速率 ~0.45 px/ms，乘以速度曲线倍率
                        let spd = (0.45 * sc.sample(u_mid)).clamp(0.04, 4.0);
                        t_ms += seg / spd;
                    }
                }
            }
            let u = (arc / total_arc).clamp(0.0, 1.0);
            if let Some(ref pc) = cfg.pressure_curve {
                pts[i].pressure = (pts[i].pressure * pc.sample(u)).clamp(0.04, 1.0);
            }
            if !has_explicit_time && cfg.speed_curve.is_some() {
                pts[i].time_ms = Some(t_ms);
            }
        }
        curved_owned = pts;
        &curved_owned
    } else {
        points
    };

    // V12.7 宽笔侧锋（side_ink_gradient）锐角折谷几何圆角过渡：将尖锐 V 形折点化为自然旋腕圆弧，从几何根源消除山谷圆盘接缝
    let fillet_owned: Vec<StrokeSamplePoint>;
    let is_callig_pre = cfg.crisp_tip_edge > 0.01
        || cfg.entry_style != EntryStyle::Default
        || cfg.exit_style != ExitStyle::Default;
    let points = if !is_callig_pre
        && cfg.side_ink_gradient > 0.01
        && cfg.profile.belly_radius_px >= 14.0
        && points.len() >= 3
    {
        let mut out_pts = Vec::with_capacity(points.len() * 3);
        out_pts.push(points[0]);
        let r_fillet_cap = (cfg.profile.belly_radius_px * 1.25).clamp(18.0, 90.0);
        for i in 1..(points.len() - 1) {
            let prev = points[i - 1];
            let cur = points[i];
            let next = points[i + 1];
            let v1x = cur.x - prev.x;
            let v1y = cur.y - prev.y;
            let v2x = next.x - cur.x;
            let v2y = next.y - cur.y;
            let l1 = (v1x * v1x + v1y * v1y).sqrt();
            let l2 = (v2x * v2x + v2y * v2y).sqrt();
            if l1 > 8.0 && l2 > 8.0 {
                let tcos = (v1x * v2x + v1y * v2y) / (l1 * l2);
                if tcos < 0.88 {
                    let fdist = (l1.min(l2) * 0.36).min(r_fillet_cap);
                    let u1 = fdist / l1;
                    let u2 = fdist / l2;
                    let p_in = StrokeSamplePoint {
                        x: cur.x - v1x * u1,
                        y: cur.y - v1y * u1,
                        pressure: cur.pressure + (prev.pressure - cur.pressure) * u1,
                        tilt_x: cur.tilt_x + (prev.tilt_x - cur.tilt_x) * u1,
                        tilt_y: cur.tilt_y + (prev.tilt_y - cur.tilt_y) * u1,
                        width: lerp_opt(cur.width, prev.width, u1),
                        width_left: lerp_opt(cur.width_left, prev.width_left, u1),
                        width_right: lerp_opt(cur.width_right, prev.width_right, u1),
                        nib_angle_deg: lerp_angle_deg_opt(
                            cur.nib_angle_deg,
                            prev.nib_angle_deg,
                            u1,
                        ),
                        dwell: cur.dwell * (1.0 - u1) + prev.dwell * u1,
                        time_ms: lerp_opt(cur.time_ms, prev.time_ms, u1),
                        dwell_ms: lerp_opt(cur.dwell_ms, prev.dwell_ms, u1),
                        z: lerp_opt(cur.z, prev.z, u1),
                        roll_deg: lerp_angle_deg_opt(cur.roll_deg, prev.roll_deg, u1),
                        nib_ar: lerp_opt(cur.nib_ar, prev.nib_ar, u1),
                        tilt_angle_deg: lerp_angle_deg_opt(
                            cur.tilt_angle_deg,
                            prev.tilt_angle_deg,
                            u1,
                        ),
                    };
                    let p_out = StrokeSamplePoint {
                        x: cur.x + v2x * u2,
                        y: cur.y + v2y * u2,
                        pressure: cur.pressure + (next.pressure - cur.pressure) * u2,
                        tilt_x: cur.tilt_x + (next.tilt_x - cur.tilt_x) * u2,
                        tilt_y: cur.tilt_y + (next.tilt_y - cur.tilt_y) * u2,
                        width: lerp_opt(cur.width, next.width, u2),
                        width_left: lerp_opt(cur.width_left, next.width_left, u2),
                        width_right: lerp_opt(cur.width_right, next.width_right, u2),
                        nib_angle_deg: lerp_angle_deg_opt(
                            cur.nib_angle_deg,
                            next.nib_angle_deg,
                            u2,
                        ),
                        dwell: cur.dwell * (1.0 - u2) + next.dwell * u2,
                        time_ms: lerp_opt(cur.time_ms, next.time_ms, u2),
                        dwell_ms: lerp_opt(cur.dwell_ms, next.dwell_ms, u2),
                        z: lerp_opt(cur.z, next.z, u2),
                        roll_deg: lerp_angle_deg_opt(cur.roll_deg, next.roll_deg, u2),
                        nib_ar: lerp_opt(cur.nib_ar, next.nib_ar, u2),
                        tilt_angle_deg: lerp_angle_deg_opt(
                            cur.tilt_angle_deg,
                            next.tilt_angle_deg,
                            u2,
                        ),
                    };
                    for k in 0..=6 {
                        let t = k as f32 / 6.0;
                        let om = 1.0 - t;
                        let w0 = om * om;
                        let w1 = 2.0 * om * t;
                        let w2 = t * t;
                        out_pts.push(StrokeSamplePoint {
                            x: w0 * p_in.x + w1 * cur.x + w2 * p_out.x,
                            y: w0 * p_in.y + w1 * cur.y + w2 * p_out.y,
                            pressure: w0 * p_in.pressure + w1 * cur.pressure + w2 * p_out.pressure,
                            tilt_x: w0 * p_in.tilt_x + w1 * cur.tilt_x + w2 * p_out.tilt_x,
                            tilt_y: w0 * p_in.tilt_y + w1 * cur.tilt_y + w2 * p_out.tilt_y,
                            width: lerp_opt(p_in.width, p_out.width, t),
                            width_left: lerp_opt(p_in.width_left, p_out.width_left, t),
                            width_right: lerp_opt(p_in.width_right, p_out.width_right, t),
                            nib_angle_deg: lerp_angle_deg_opt(
                                p_in.nib_angle_deg,
                                p_out.nib_angle_deg,
                                t,
                            ),
                            dwell: w0 * p_in.dwell + w1 * cur.dwell + w2 * p_out.dwell,
                            time_ms: lerp_opt(p_in.time_ms, p_out.time_ms, t),
                            dwell_ms: lerp_opt(p_in.dwell_ms, p_out.dwell_ms, t),
                            z: lerp_opt(p_in.z, p_out.z, t),
                            roll_deg: lerp_angle_deg_opt(p_in.roll_deg, p_out.roll_deg, t),
                            nib_ar: lerp_opt(p_in.nib_ar, p_out.nib_ar, t),
                            tilt_angle_deg: lerp_angle_deg_opt(
                                p_in.tilt_angle_deg,
                                p_out.tilt_angle_deg,
                                t,
                            ),
                        });
                    }
                    continue;
                }
            }
            out_pts.push(cur);
        }
        out_pts.push(*points.last().unwrap());
        fillet_owned = out_pts;
        &fillet_owned
    } else {
        points
    };

    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut max_r = cfg.profile.belly_radius_px;
    for pt in points {
        min_x = min_x.min(pt.x);
        min_y = min_y.min(pt.y);
        max_x = max_x.max(pt.x);
        max_y = max_y.max(pt.y);
        let dwell_mul = 1.0 + pt.effective_dwell().clamp(0.0, 1.25) * 0.45;
        if let Some(w) = pt.width {
            max_r = max_r.max(w * 0.5 * dwell_mul);
        }
        if let Some(wl) = pt.width_left {
            max_r = max_r.max(wl * dwell_mul);
        }
        if let Some(wr) = pt.width_right {
            max_r = max_r.max(wr * dwell_mul);
        }
    }
    let pad = (max_r * 2.4 + cfg.profile.length_px * 0.75 + 6.0).ceil() as i32;
    let rect = PixelRect {
        x0: libm::floorf(min_x) as i32 - pad,
        y0: libm::floorf(min_y) as i32 - pad,
        x1: libm::ceilf(max_x) as i32 + pad,
        y1: libm::ceilf(max_y) as i32 + pad,
    }
    .clamp_to_canvas(cfg.canvas_w, cfg.canvas_h);

    let mut buf = StrokeDepositBuffer::new(rect, &cfg.pigment);
    if rect.is_empty() {
        return buf;
    }

    let p0 = points[0];
    let is_single_tap = points.len() == 1;
    let init_dir = if points.len() >= 2 {
        let dx = points[1].x - p0.x;
        let dy = points[1].y - p0.y;
        let d = (dx * dx + dy * dy).sqrt();
        if d > 1e-4 {
            [dx / d, dy / d]
        } else {
            [0.707_106_77, 0.707_106_77]
        }
    } else {
        // 单点落笔/苔点：有倾角时沿倾角铺毫，否则沿自然执笔 45° 斜落（非僵硬水平子弹头）
        let tmag = (p0.tilt_x * p0.tilt_x + p0.tilt_y * p0.tilt_y).sqrt();
        if tmag > 0.08 {
            [p0.tilt_x / tmag, p0.tilt_y / tmag]
        } else {
            [0.707_106_77, 0.707_106_77]
        }
    };

    let total_stroke_len: f32 = points
        .windows(2)
        .map(|seg| {
            let dx = seg[1].x - seg[0].x;
            let dy = seg[1].y - seg[0].y;
            (dx * dx + dy * dy).sqrt()
        })
        .sum::<f32>()
        .max(1.0);

    let init_tip_ink = reservoir.tip_ink.clamp(0.0, 1.0);
    let init_belly_ink = reservoir.belly_ink.clamp(0.0, 1.0);
    let init_water_load = reservoir.water_load.clamp(0.0, 1.0);
    let mut state = BristleState {
        root_pos: [
            p0.x,
            p0.y,
            cfg.profile.length_px * (1.0 - libm::powf(p0.pressure.clamp(0.05, 1.0), 0.85)),
        ],
        tip_pos: [p0.x - init_dir[0] * 0.6, p0.y - init_dir[1] * 0.6],
        bend_vec: [-init_dir[0] * 0.6, -init_dir[1] * 0.6],
        flatten_ratio: 1.0,
        twist_rad: libm::atan2f(init_dir[1], init_dir[0]),
        split_factor: 0.0,
        corner_flare: 0.0,
        corner_chisel: 0.0,
        corner_chisel_pos: [p0.x, p0.y],
        corner_chisel_outer: [0.707_106_77, -0.707_106_77],
        prev_w_contact: 0.0,
        tip_torsion: if cfg.stroke_carryover && reservoir.carryover.valid {
            reservoir.carryover.tip_torsion.clamp(-0.85, 0.85)
        } else {
            0.0
        },
        prev_roll_deg: p0.roll_deg,
        prev_pressure: Some(p0.pressure),
    };
    let entry_rad = cfg.entry_angle_deg.clamp(5.0, 85.0).to_radians();
    let (entry_bcos, entry_bsin) = (libm::cosf(entry_rad), libm::sinf(entry_rad));
    // 切锋法向指向笔画行进侧：保证 45° 斜切面在起笔端呈干脆直刃（横画左上→右下，竖画左上→右下）
    let entry_cut_n = {
        let dot0 = entry_bsin * init_dir[0] - entry_bcos * init_dir[1];
        if dot0 >= 0.0 {
            [entry_bsin, -entry_bcos]
        } else {
            [-entry_bsin, entry_bcos]
        }
    };

    let mut prev_dir = init_dir;
    let mut step_counter = 0u64;
    let mut travel_px = 0.0f32;
    let splay_boost = (cfg.splay_boost.clamp(0.0, 1.0)
        + if cfg.stroke_carryover {
            reservoir.carryover.splay_accum.clamp(0.0, 0.65) * 0.45
        } else {
            0.0
        })
    .clamp(0.0, 1.0);
    let crisp_tip = cfg.crisp_tip_edge.clamp(0.0, 1.0);
    let pivot_flare_cfg = cfg.corner_pivot_flare.clamp(0.0, 1.0);
    let nib_ar_cfg = cfg.nib_aspect_ratio.clamp(0.10, 1.0);
    let centrifugal_cfg = cfg.centrifugal_splay.clamp(0.0, 1.0);
    let sym_wash = cfg.symmetric_wash;
    let effective_crisp_tip = if sym_wash { 0.0 } else { crisp_tip };
    let resolved_nib_orient = match cfg.nib_orientation {
        NibOrientation::Auto => {
            if cfg.nib_angle_deg.is_some() {
                NibOrientation::Fixed
            } else if nib_ar_cfg < 0.35 {
                NibOrientation::Perpendicular
            } else {
                NibOrientation::Tangent
            }
        }
        other => other,
    };
    let is_perp_mode = resolved_nib_orient == NibOrientation::Perpendicular;
    let nib_off_rad = cfg.nib_offset_deg.to_radians();
    let (nib_off_cos, nib_off_sin) = if cfg.nib_offset_deg.abs() > 1e-4 {
        (libm::cosf(nib_off_rad), libm::sinf(nib_off_rad))
    } else {
        (1.0, 0.0)
    };
    let cun_ca_enabled = cfg.cun_ca.is_enabled();
    let cun_ca_rough = cfg.cun_ca.roughness.clamp(0.0, 1.0);
    let cun_ca_skip = cfg.cun_ca.paper_skip.clamp(0.0, 1.0);
    let cun_ca_wjit = cfg.cun_ca.width_jitter.clamp(0.0, 1.0);
    let cun_ca_fade = cfg.cun_ca.lateral_fade;
    let cun_ca_fade_str = cfg.cun_ca.lateral_fade_strength.clamp(0.0, 1.0);
    let aged_warmth = cfg.aged_warmth.clamp(0.0, 1.0);
    let is_calligraphy_mode = cfg.crisp_tip_edge > 0.01
        || cfg.entry_style != EntryStyle::Default
        || cfg.exit_style != ExitStyle::Default;
    let has_valid_time_ms = {
        let mut prev_t: Option<f32> = None;
        let mut inc_count = 0usize;
        for sp in raw_points {
            if let Some(t) = sp.time_ms {
                if let Some(pt_prev) = prev_t {
                    if t > pt_prev + 1e-4 {
                        inc_count += 1;
                    }
                }
                prev_t = Some(t);
            }
        }
        inc_count >= 1
    };

    let mut prepared_stamps: Vec<PreparedStamp> =
        Vec::with_capacity(points.len().saturating_mul(8));
    let mut any_crisp_tip = false;
    let buf_rect = buf.rect;
    let ink_curve_inv_peak = if cfg.ink_curve.len() >= 2 {
        1.0 / cfg
            .ink_curve
            .iter()
            .copied()
            .fold(0.0f32, f32::max)
            .max(0.25)
    } else {
        1.0
    };

    let r_entry_init = points
        .first()
        .map(|p_init| {
            p_init
                .width_left
                .zip(p_init.width_right)
                .map(|(l, r)| (l + r) * 0.5)
                .or_else(|| p_init.width.map(|w| w * 0.5))
                .unwrap_or(cfg.profile.belly_radius_px)
                .max(0.5)
        })
        .unwrap_or(cfg.profile.belly_radius_px);

    let stamp_step = |pt: StrokeSamplePoint,
                      move_dir: [f32; 2],
                      prev_seg_dir: [f32; 2],
                      step_len: f32,
                      turn_cos: f32,
                      win_turn_cos: f32,
                      cur_travel: f32,
                      dt_ms: f32,
                      signed_turn: f32,
                      st: &mut BristleState,
                      res: &mut BrushReservoirState,
                      stamps: &mut Vec<PreparedStamp>,
                      any_crisp: &mut bool| {
        let p = pt.pressure.clamp(0.04, 1.0);
        let dwell = pt.effective_dwell().clamp(0.0, 1.25);
        let dwell_ms_extra = pt
            .dwell_ms
            .filter(|ms| *ms > 0.0)
            .map(|ms| (1.0 - libm::expf(-ms.min(2000.0) / 280.0)) * 0.35)
            .unwrap_or(0.0);
        // V10.0：当外部已显式提供 pt.width（如书法铺毫曲线 width_scale）时，驻笔仅产生温和渗墨微胀，杜绝点画/转折重复膨胀成大黑圆球
        let dwell_w_mul = if pt.width.is_some() {
            (1.0 + dwell * 0.14 + dwell_ms_extra * 0.10).min(1.16)
        } else {
            1.0 + dwell * 0.45 + dwell_ms_extra * 0.28
        };
        let dwell_ink_mul = 1.0 + dwell * 0.18 + dwell_ms_extra * 0.20;
        let dwell_water_mul = 1.0 + dwell * 0.18 + dwell_ms_extra * 0.55;

        let l = cfg.profile.length_px.max(2.0);
        let stiff = cfg.profile.stiffness.clamp(0.05, 0.98);
        let r_base = pt
            .width
            .filter(|w| *w > 0.0)
            .map(|w| w * 0.5)
            .unwrap_or(cfg.profile.belly_radius_px)
            .max(0.5);

        let has_asym = pt.width_left.is_some() || pt.width_right.is_some();
        let eff_nib_angle = pt.nib_angle_deg.or(cfg.nib_angle_deg);
        let use_chisel_or_asym = has_asym || eff_nib_angle.is_some() || nib_ar_cfg < 0.99;

        let prev_z_norm = (st.root_pos[2] / l).clamp(0.0, 1.5);
        let z_norm = match pt.z {
            Some(zn) => zn.clamp(0.0, 1.5),
            None => (1.0 - libm::powf(p, 0.85)).clamp(0.0, 1.0),
        };
        let z = l * z_norm;
        let vz = (z_norm - prev_z_norm) / (dt_ms.max(1.0) * 0.001);
        // 显式 3D 悬空离纸（z >= 0.995）：仅推进笔根/笔尖与回弹调锋，不落墨
        if pt.z.is_some() && z_norm >= 0.995 {
            st.root_pos = [pt.x, pt.y, z];
            let reb = cfg.profile.rebound_speed.clamp(0.1, 1.0);
            st.tip_pos[0] += (pt.x - st.tip_pos[0]) * (0.35 + 0.50 * reb);
            st.tip_pos[1] += (pt.y - st.tip_pos[1]) * (0.35 + 0.50 * reb);
            st.tip_torsion *= 1.0 - 0.45 * reb;
            return;
        }
        let (vz_plunge, vz_lift) = if pt.z.is_some() {
            ((-vz * 0.08).clamp(0.0, 0.26), (vz * 0.08).clamp(0.0, 0.35))
        } else {
            (0.0, 0.0)
        };
        let z_contact = (1.0 - z_norm).clamp(0.0, 1.0);
        let w_factor = if pt.z.is_some() {
            (z_contact * (1.2 - 0.45 * stiff) * (1.0 + vz_plunge * 0.45 - vz_lift * 0.35))
                .clamp(0.08, 1.08)
        } else {
            (z_contact * (1.2 - 0.45 * stiff)).clamp(0.08, 1.0)
        };
        let stroke_u = (cur_travel / total_stroke_len).clamp(0.0, 1.0);
        let entry_ramp = (0.5 * l).clamp(2.0, 12.0);
        let entry_env = smoothstep(0.0, entry_ramp, cur_travel);
        let mut callig_square_boost = 0.0f32;
        let mut callig_ink_boost = 1.0f32;
        let mut chufeng_elong = 0.0f32;
        let lift_len_cfg = cfg.lift_fade_length.map(|v| v.clamp(0.06, 0.75));
        let exit_feather_cfg = cfg.exit_feather_spread.unwrap_or(0.0).clamp(0.0, 1.0);
        let style_width_mul = {
            let em = if let Some(er) = cfg.entry_taper_ratio {
                let er_c = er.clamp(0.06, 1.0);
                let head = smoothstep(0.0, 0.22, stroke_u);
                er_c + (1.0 - er_c) * head
            } else if pt.width.is_some() {
                // 调用方传入实测 widths[] 时，entry_style 不强行覆写起笔宽度
                1.0
            } else {
                match cfg.entry_style {
                    EntryStyle::LuFeng => {
                        0.26 + 0.74 * smoothstep(0.0, (0.45 * l).max(4.0), cur_travel)
                    }
                    EntryStyle::CangFeng => {
                        // V11.0 藏锋逆入顿笔：起笔前 15% 形成方润顿肩并微聚墨量，平滑衔接行笔 1.0 消除台阶缺口
                        if stroke_u < 0.15 {
                            let phase = (stroke_u / 0.15).clamp(0.0, 1.0);
                            let press = libm::sinf(phase * core::f32::consts::PI);
                            callig_square_boost =
                                callig_square_boost.max(0.56 * (1.0 - phase * 0.60));
                            callig_ink_boost *= 1.0 + 0.10 * press;
                            0.92 + 0.08 * smoothstep(0.0, 1.0, phase) + 0.11 * press
                        } else {
                            1.0
                        }
                    }
                    EntryStyle::QieFeng => {
                        // V11.0 刀切方笔入纸：0–14% 弧长生成 35°–48° 锐利斜切直刃棱角，平滑收归行笔 1.0
                        if stroke_u < 0.14 {
                            let phase = (stroke_u / 0.14).clamp(0.0, 1.0);
                            let fade = 1.0 - smoothstep(0.0, 1.0, phase);
                            callig_square_boost =
                                callig_square_boost.max(0.84 * (1.0 - phase * 0.55));
                            callig_ink_boost *= 1.0 + 0.12 * fade;
                            1.0 + 0.06 * fade
                        } else {
                            1.0
                        }
                    }
                    EntryStyle::CanTou => {
                        // V6.0 汉隶蚕头 + V12.6 短画防鼓包保护：仅长画充分蓄墨成蚕首，短画自动克制并平滑衔接 1.0
                        if stroke_u < 0.20 {
                            let len_gate = smoothstep(r_base * 2.2, r_base * 4.5, total_stroke_len);
                            let phase = (stroke_u / 0.20).clamp(0.0, 1.0);
                            let bulb = libm::sinf(phase * core::f32::consts::PI) * len_gate;
                            callig_ink_boost *= 1.0 + 0.14 * bulb;
                            1.0 + 0.02 * (1.0 - phase) + 0.28 * bulb
                        } else {
                            1.0
                        }
                    }
                    EntryStyle::Default => {
                        if is_perp_mode {
                            0.92 + 0.08 * smoothstep(0.0, 0.05, stroke_u)
                        } else if use_chisel_or_asym {
                            0.42 + 0.58 * smoothstep(0.0, 0.18, stroke_u)
                        } else {
                            1.0
                        }
                    }
                }
            };
            let xm = if let Some(tr) = cfg.tip_taper_ratio {
                let tr_c = tr.clamp(0.06, 1.0);
                let tail_start = (1.0 - lift_len_cfg.unwrap_or(0.32)).clamp(0.25, 0.94);
                let tail = smoothstep(tail_start, 1.0, stroke_u);
                1.0 - (1.0 - tr_c) * tail
            } else if pt.width.is_some() {
                // 调用方传入实测 widths[] 时，exit_style 不强行覆写末端宽度，仅调制提笔淡出与绒毛边缘
                1.0
            } else {
                match cfg.exit_style {
                    ExitStyle::ChuFeng => {
                        let tail = smoothstep(0.70, 1.0, stroke_u);
                        chufeng_elong = tail;
                        1.0 - 0.90 * tail
                    }
                    ExitStyle::HuiFeng => {
                        // 回锋驻笔收束：80%~94% 顿挫按肩蓄墨，94%~100% 干净收笔
                        if stroke_u > 0.80 && stroke_u <= 0.94 {
                            let phase = ((stroke_u - 0.80) / 0.14).clamp(0.0, 1.0);
                            let press = libm::sinf(phase * core::f32::consts::PI);
                            callig_square_boost = callig_square_boost.max(0.36 * press);
                            callig_ink_boost *= 1.0 + 0.08 * press;
                            1.0 + 0.15 * press
                        } else if stroke_u > 0.94 {
                            let tuck = smoothstep(0.94, 1.0, stroke_u);
                            1.0 - 0.24 * tuck
                        } else {
                            1.0
                        }
                    }
                    ExitStyle::XuanZhen => {
                        // 悬针：末段 58%..100% 匀速渐收为锋锐细针，末 15% 轻提拉丝收尖防钝点
                        let tail = smoothstep(0.58, 1.0, stroke_u);
                        chufeng_elong = tail * 1.15;
                        if stroke_u > 0.85 {
                            callig_ink_boost *= 1.0 - 0.18 * smoothstep(0.85, 1.0, stroke_u);
                        }
                        1.0 - 0.93 * tail
                    }
                    ExitStyle::ChuiLu => {
                        // 垂露：82%..93% 微顿蓄墨成饱满圆露，93%..100% 轻收
                        if stroke_u > 0.82 && stroke_u <= 0.94 {
                            let phase = ((stroke_u - 0.82) / 0.12).clamp(0.0, 1.0);
                            let press = libm::sinf(phase * core::f32::consts::PI);
                            callig_ink_boost *= 1.0 + 0.10 * press;
                            1.0 + 0.12 * press
                        } else if stroke_u > 0.94 {
                            let tuck = smoothstep(0.94, 1.0, stroke_u);
                            1.0 - 0.18 * tuck
                        } else {
                            1.0
                        }
                    }
                    ExitStyle::YanWei => {
                        // V6.0 汉隶燕尾波磔：72%..89% 铺毫放宽至 1.42x，89%..100% 斜挑锐收出锋
                        if stroke_u > 0.72 && stroke_u <= 0.89 {
                            let phase = ((stroke_u - 0.72) / 0.17).clamp(0.0, 1.0);
                            let swell = smoothstep(0.0, 1.0, phase);
                            callig_ink_boost *= 1.0 + 0.14 * swell;
                            1.0 + 0.42 * swell
                        } else if stroke_u > 0.89 {
                            let flick = smoothstep(0.89, 1.0, stroke_u);
                            chufeng_elong = flick * 1.05;
                            (1.42 * (1.0 - 0.84 * flick)).max(0.20)
                        } else {
                            1.0
                        }
                    }
                    ExitStyle::ZhuanRound => {
                        // V6.0 篆书玉筋圆收：全程等粗，末 8% 均匀圆润收束
                        if stroke_u > 0.92 {
                            let tuck = smoothstep(0.92, 1.0, stroke_u);
                            1.0 - 0.10 * tuck
                        } else {
                            1.0
                        }
                    }
                    ExitStyle::MistFade => {
                        // 写意宽笔雾散收尾：保留 >= 96% 宽尾，拒绝捏成尖叶或收拢感
                        let tail = smoothstep(0.58, 1.0, stroke_u);
                        1.0 - 0.04 * tail
                    }
                    ExitStyle::Default => {
                        if is_perp_mode {
                            1.0 - 0.08 * smoothstep(0.95, 1.0, stroke_u)
                        } else if use_chisel_or_asym {
                            1.0 - 0.58 * smoothstep(0.82, 1.0, stroke_u)
                        } else {
                            1.0
                        }
                    }
                }
            };
            let waist = if cfg.entry_style == EntryStyle::CangFeng
                && cfg.exit_style == ExitStyle::HuiFeng
                && pt.width.is_none()
                && !has_asym
                && stroke_u > 0.16
                && stroke_u < 0.80
            {
                // 传统书法「起按—行提—收顿」中腰轻提：横竖中段自然微收 10%
                let mid_t = ((stroke_u - 0.16) / 0.64).clamp(0.0, 1.0);
                1.0 - 0.10 * libm::sinf(mid_t * core::f32::consts::PI)
            } else {
                1.0
            };
            (em * xm * waist).clamp(0.08, 1.46)
        };

        let max_bend =
            ((l - z) * (0.45 + 0.55 * (1.0 - stiff)) * (0.5 + 0.5 * cfg.profile.friction))
                .clamp(0.5, (l * 0.85).max(0.5));
        st.root_pos = [pt.x, pt.y, z];
        let lag_x = st.tip_pos[0] - pt.x;
        let lag_y = st.tip_pos[1] - pt.y;
        let lag_len = (lag_x * lag_x + lag_y * lag_y).sqrt();
        if lag_len > max_bend && lag_len > 1e-5 {
            let pull = (lag_len - max_bend) / lag_len;
            st.tip_pos[0] -= lag_x * pull;
            st.tip_pos[1] -= lag_y * pull;
        }
        let dry_tail_exit =
            stroke_u > 0.72 && p < 0.45 && (res.water_load < 0.28 || cfg.splay_boost > 0.22);
        let huifeng_tail = matches!(
            cfg.exit_style,
            ExitStyle::HuiFeng | ExitStyle::ChuiLu | ExitStyle::ZhuanRound
        ) && stroke_u > 0.84;
        let cangfeng_entry =
            matches!(cfg.entry_style, EntryStyle::CangFeng | EntryStyle::CanTou) && stroke_u < 0.16;
        let suppress_auto_chisel = huifeng_tail
            || cangfeng_entry
            || (cfg.corner_style == CornerStyle::Auto
                && ((stroke_u > 0.68 && p < 0.58)
                    || cfg.profile.hair_kind == BrushHairKind::KuBi
                    || cfg.splay_boost > 0.22
                    || res.water_load < 0.28
                    || crisp_tip <= 0.55))
            || (cfg.corner_style == CornerStyle::SquareChisel && dry_tail_exit);
        let chisel_thresh = if suppress_auto_chisel {
            -2.0
        } else {
            match cfg.corner_style {
                CornerStyle::SquareChisel => 0.766, // > 40°
                CornerStyle::Auto => -0.25, // 仅真正 >104° 急折且高锋利度时启用自动方折，弯弧保持圆转肉感
                CornerStyle::Round | CornerStyle::ZhuanUniform => -2.0,
            }
        };
        if turn_cos < chisel_thresh {
            let ox_raw = prev_seg_dir[0] - move_dir[0];
            let oy_raw = prev_seg_dir[1] - move_dir[1];
            let olen = (ox_raw * ox_raw + oy_raw * oy_raw).sqrt();
            if olen > 1e-4 {
                st.corner_chisel_outer = [ox_raw / olen, oy_raw / olen];
            }
            st.corner_chisel_pos = [pt.x, pt.y];
            st.corner_chisel = 1.0;
        } else if step_len > 0.0 && st.corner_chisel > 1e-4 {
            let decay_scale = if suppress_auto_chisel || (stroke_u > 0.72 && p < 0.52) {
                0.38
            } else {
                1.35
            };
            let decay = libm::expf(-step_len / (r_base * decay_scale).max(2.5));
            st.corner_chisel *= decay;
        }
        // V4.6 使转绞转与提笔调锋物理闭环：
        // - 连续急转累积笔毫绞转扭力 tip_torsion；
        // - 提笔轻按（p < 0.38）自动触发「提笔调锋」，扭力快速回正恢复中锋聚毫。
        let turn_cross = prev_seg_dir[0] * move_dir[1] - prev_seg_dir[1] * move_dir[0];
        if turn_cross.abs() > 0.08 {
            let edge_t_mul = match cfg.edge_mode {
                EdgeMode::ZhongFeng => 0.50,
                EdgeMode::JiaoFeng => 1.45,
                _ => 1.0,
            };
            st.tip_torsion =
                (st.tip_torsion * 0.65 + turn_cross * 0.52 * edge_t_mul).clamp(-0.85, 0.85);
        } else if step_len > 0.0 {
            let realign_rate = if p < 0.38 { 0.22 } else { 0.65 };
            st.tip_torsion *= libm::expf(-step_len / (realign_rate * l).max(2.2));
        }
        let torsion_abs = st.tip_torsion.abs();

        let eff_bend_cos = if win_turn_cos < 0.72 {
            turn_cos.min(win_turn_cos)
        } else {
            turn_cos
        };
        if eff_bend_cos < 0.819 {
            let turn_strength = ((0.819 - eff_bend_cos) / 1.819).clamp(0.0, 1.0);
            let pivot_gain = 1.0 + pivot_flare_cfg * 1.15;
            st.corner_flare = st
                .corner_flare
                .max((turn_strength * (0.65 + 0.35 * p) * pivot_gain).min(1.35));
        } else if step_len > 0.0 {
            let decay = libm::expf(-step_len / (0.4 * l).max(2.0));
            st.corner_flare *= decay;
        }

        // 方折模式抑制圆鼓膨大（保持刀刻方肩）；圆转高曲率弯折随曲率与按压自然铺毫微胀圆浑
        let pivot_w_mul = if st.corner_chisel > 0.15 {
            1.0 + st.corner_chisel * (0.10 + 0.08 * pivot_flare_cfg)
        } else if pt.width.is_some() {
            1.0 + st.corner_flare * (0.04 + 0.14 * pivot_flare_cfg)
        } else {
            1.0 + st.corner_flare * (0.06 + 0.26 * pivot_flare_cfg)
        };
        let wl_px = pt.width_left.filter(|w| *w > 0.0).unwrap_or(r_base)
            * style_width_mul
            * dwell_w_mul
            * pivot_w_mul;
        let wr_px = pt.width_right.filter(|w| *w > 0.0).unwrap_or(r_base)
            * style_width_mul
            * dwell_w_mul
            * pivot_w_mul;

        // V12.0 P0-3：狼毫写意骨节压感骤变调制（急按顿笔膨大蓄墨、急提行笔劲瘦干擦）
        let prev_p = st.prev_pressure.unwrap_or(p);
        let dp_rate = (p - prev_p) / step_len.max(1.0);
        st.prev_pressure = Some(p);
        let is_langhao_xieyi =
            !is_calligraphy_mode && cfg.profile.stiffness >= 0.72 && pt.width.is_none();
        let (joint_w_mul, joint_ink_mul) = if is_langhao_xieyi && dp_rate.abs() > 0.002 {
            let rise = (dp_rate * 8.0).clamp(0.0, 1.0);
            let drop = ((-dp_rate) * 8.0).clamp(0.0, 1.0);
            let swell = rise * (0.16 + 0.18 * smoothstep(0.62, 0.92, p));
            let lean = drop * (0.14 + 0.14 * smoothstep(0.48, 0.20, p));
            (
                (1.0 + swell - lean).clamp(0.76, 1.34),
                (1.0 + swell * 0.45 - lean * 0.20).clamp(0.86, 1.20),
            )
        } else {
            (1.0, 1.0)
        };

        // 宽笔雾散收尾解耦尾端提笔降压：提笔时保持宽幅接触面不收尖，仅让墨量平滑雾散融纸
        let eff_w_factor = if cfg.exit_style == ExitStyle::MistFade && stroke_u > 0.45 {
            w_factor.max(0.84 + 0.06 * smoothstep(0.45, 0.90, stroke_u))
        } else {
            w_factor
        };
        let w_contact_raw = if has_asym {
            ((wl_px + wr_px) * 0.5 * joint_w_mul).max(0.55)
        } else if pt.width.is_some() {
            (r_base * 1.02 * style_width_mul * dwell_w_mul * pivot_w_mul * joint_w_mul).max(0.55)
        } else {
            (r_base
                * eff_w_factor
                * 1.06
                * style_width_mul
                * dwell_w_mul
                * pivot_w_mul
                * joint_w_mul)
                .max(0.55)
        };
        // 毛笔弹性铺毫/回弹滞后（仅对压感驱动的未指定实测宽度笔画生效，杜绝按提突变产生阶梯硬缩颈）
        let w_contact = if pt.width.is_none()
            && !has_asym
            && !sym_wash
            && st.prev_w_contact > 0.0
            && step_len > 1e-3
            && dwell <= 0.25
        {
            let tau_len = if w_contact_raw >= st.prev_w_contact {
                (0.18 * l * (1.0 - 0.55 * stiff)).clamp(1.2, 4.5)
            } else {
                let reb = cfg.profile.rebound_speed.clamp(0.1, 1.0);
                (0.28 * l * (1.15 - 0.75 * reb)).clamp(1.5, 7.5)
            };
            let alpha_w = (1.0 - libm::expf(-step_len / tau_len)).clamp(0.15, 1.0);
            (st.prev_w_contact + (w_contact_raw - st.prev_w_contact) * alpha_w).max(0.55)
        } else {
            w_contact_raw
        };

        let tilt_scale = w_contact * (0.85 + 0.65 * (1.0 - stiff));
        let target_bend_x = (st.tip_pos[0] - pt.x) + pt.tilt_x * tilt_scale;
        let target_bend_y = (st.tip_pos[1] - pt.y) + pt.tilt_y * tilt_scale;
        let blend_b = (step_len / (0.35 * l).max(1.5)).clamp(0.18, 0.75);
        st.bend_vec[0] += (target_bend_x - st.bend_vec[0]) * blend_b;
        st.bend_vec[1] += (target_bend_y - st.bend_vec[1]) * blend_b;

        let bend_mag = (st.bend_vec[0] * st.bend_vec[0] + st.bend_vec[1] * st.bend_vec[1]).sqrt();
        let tilt_sq = pt.tilt_x * pt.tilt_x + pt.tilt_y * pt.tilt_y;
        let tilt_mag = if tilt_sq > 1e-8 {
            tilt_sq.sqrt().min(1.0)
        } else {
            0.0
        };
        let exit_att = if cfg.exit_style == ExitStyle::ChuFeng {
            1.0 - smoothstep(0.72, 1.0, stroke_u)
        } else {
            1.0
        };
        let raw_flatten =
            (1.0 + p * (1.0 - stiff) * 1.65 + tilt_mag * 1.15 + st.corner_flare * 0.65)
                .clamp(1.0, 3.8);
        let target_flatten = 1.0 + (raw_flatten - 1.0) * entry_env * exit_att;
        if st.prev_w_contact > 0.0 && step_len > 1e-3 && dwell <= 0.25 {
            let tau_f = if target_flatten >= st.flatten_ratio {
                (0.16 * l * (1.0 - 0.50 * stiff)).clamp(1.2, 4.2)
            } else {
                let reb = cfg.profile.rebound_speed.clamp(0.1, 1.0);
                (0.26 * l * (1.15 - 0.70 * reb)).clamp(1.5, 6.8)
            };
            let alpha_f = (1.0 - libm::expf(-step_len / tau_f)).clamp(0.18, 1.0);
            st.flatten_ratio += (target_flatten - st.flatten_ratio) * alpha_f;
        } else {
            st.flatten_ratio = target_flatten;
        }
        let mut twist = libm::atan2f(move_dir[1], move_dir[0]);
        if let Some(roll) = pt.roll_deg {
            if let Some(prev_r) = st.prev_roll_deg {
                let mut d_roll = (roll - prev_r) % 360.0;
                if d_roll > 180.0 {
                    d_roll -= 360.0;
                } else if d_roll < -180.0 {
                    d_roll += 360.0;
                }
                if d_roll.abs() > 1e-3 {
                    st.tip_torsion =
                        (st.tip_torsion + d_roll.to_radians() * 0.48).clamp(-0.85, 0.85);
                }
            }
            st.prev_roll_deg = Some(roll);
            twist += roll.to_radians();
        }
        if let Some(ta) = pt.tilt_angle_deg {
            twist += ta.to_radians();
        }
        st.twist_rad = twist;

        let eff_drain_len = step_len
            * (cfg.depletion_scale.clamp(0.0, 4.0)
                / (if cfg.stateless_stroke {
                    cfg.reservoir_capacity
                } else {
                    cfg.reservoir_capacity * cfg.profile.water_capacity_mul
                })
                .clamp(0.1, 10.0));
        let (mut tip_ink, mut belly_ink, mut water_load) =
            res.deplete_step(eff_drain_len, w_contact * 2.0, cfg.paper.absorb_rate);
        if cfg.stateless_stroke {
            // 非蓄墨状态机模式下，单笔宽长扫地（如 800~2000px）允许尾段自然微淡 25~35%，但严禁归零断墨
            let tip_floor = init_tip_ink * 0.75;
            let belly_floor = init_belly_ink * 0.78;
            let water_floor = init_water_load * 0.80;
            if res.tip_ink < tip_floor {
                res.tip_ink = tip_floor;
            }
            if res.belly_ink < belly_floor {
                res.belly_ink = belly_floor;
            }
            if res.water_load < water_floor {
                res.water_load = water_floor;
            }
            tip_ink = tip_ink.max(tip_floor);
            belly_ink = belly_ink.max(belly_floor);
            water_load = water_load.max(water_floor);
        } else if cfg.ink_floor > 0.0 {
            // V7.5 P0-1：有状态蓄墨底线保护，确保一蘸多字末字保持苍润枯笔而非半透明隐形
            let floor = cfg.ink_floor.clamp(0.0, 0.85);
            let belly_floor = (floor * 0.90).clamp(0.0, 0.82);
            let water_floor = (floor * 0.45).min(init_water_load.max(0.18));
            if res.tip_ink < floor {
                res.tip_ink = floor;
            }
            if res.belly_ink < belly_floor {
                res.belly_ink = belly_floor;
            }
            if res.water_load < water_floor {
                res.water_load = water_floor;
            }
            tip_ink = tip_ink.max(floor);
            belly_ink = belly_ink.max(belly_floor);
            water_load = water_load.max(water_floor);
        }
        let long_grad = cfg.longitudinal_ink_gradient.clamp(-1.0, 1.0);
        if cfg.ink_curve.len() >= 2 {
            // 实测纵向墨浓度曲线（来自 fit_delta_strokes 或手工关键帧）：支持“前浓-中淡-折转复浓-后烟”任意曲线
            let n = cfg.ink_curve.len();
            let pos = stroke_u.clamp(0.0, 1.0) * (n - 1) as f32;
            let idx0 = (pos.floor() as usize).min(n - 1);
            let idx1 = (idx0 + 1).min(n - 1);
            let frac = (pos - idx0 as f32).clamp(0.0, 1.0);
            let frac_s = frac * frac * (3.0 - 2.0 * frac);
            let c0 = cfg.ink_curve[idx0].clamp(0.02, 1.0);
            let c1 = cfg.ink_curve[idx1].clamp(0.02, 1.0);
            let curve_ink = (c0 + (c1 - c0) * frac_s).clamp(0.04, 1.0);
            let rel_mul = (curve_ink * ink_curve_inv_peak).clamp(0.06, 1.0);
            tip_ink = (tip_ink * rel_mul).clamp(0.03, 1.0);
            belly_ink = (belly_ink * rel_mul).clamp(0.02, 1.0);
            if !cun_ca_enabled && water_load > 0.18 && rel_mul < 0.75 {
                let pale_t = (1.0 - rel_mul).clamp(0.0, 1.0);
                water_load = (water_load * (0.94 + 0.24 * pale_t)).clamp(0.08, 1.0);
            }
        } else if long_grad.abs() > 1e-3 {
            let u_prog = stroke_u.clamp(0.0, 1.0);
            if long_grad > 0.0 {
                // 单调平滑衰减（无 >1.0 顶帽平台与硬台阶）：前黑 -> 中灰 -> 烟灰连续过渡
                let g = long_grad;
                let ink_mul = (1.0 - g * (0.34 * u_prog + 0.54 * u_prog * u_prog)).clamp(0.12, 1.0);
                tip_ink = (tip_ink * ink_mul).clamp(0.04, 1.0);
                belly_ink = (belly_ink * ink_mul).clamp(0.02, 1.0);
                if !cun_ca_enabled && water_load > 0.20 {
                    water_load = (water_load * (0.92 + 0.24 * g * u_prog)).clamp(0.08, 1.0);
                }
            } else {
                let g = -long_grad;
                let u_rev = 1.0 - u_prog;
                let ink_mul = (1.0 - g * (0.34 * u_rev + 0.54 * u_rev * u_rev)).clamp(0.14, 1.0);
                tip_ink = (tip_ink * ink_mul).clamp(0.04, 1.0);
                belly_ink = (belly_ink * ink_mul).clamp(0.02, 1.0);
                water_load = (water_load * (0.94 + 0.22 * g * u_rev)).clamp(0.08, 1.0);
            }
        }
        let auto_yanghao_mist = cfg.exit_style == ExitStyle::Default
            && lift_len_cfg.is_none()
            && cfg.profile.hair_kind == BrushHairKind::YangHao
            && cfg.profile.belly_radius_px >= 14.0
            && cfg.edge_soft >= 0.45
            && stroke_u > 0.72
            && p < 0.48;
        let has_lift_fade = cfg.exit_style == ExitStyle::MistFade
            || lift_len_cfg.is_some()
            || exit_feather_cfg > 1e-3
            || auto_yanghao_mist;
        let mist_tail = if has_lift_fade {
            let fade_len = lift_len_cfg.unwrap_or(if cfg.exit_style == ExitStyle::MistFade {
                0.48
            } else if auto_yanghao_mist {
                0.28
            } else {
                0.30
            });
            let tail_start = (1.0 - fade_len).clamp(0.25, 0.94);
            let raw_mt = smoothstep(tail_start, 1.0, stroke_u);
            if auto_yanghao_mist {
                raw_mt * smoothstep(0.48, 0.18, p)
            } else {
                raw_mt
            }
        } else {
            0.0
        };
        if mist_tail > 1e-4
            && (cfg.exit_style == ExitStyle::MistFade
                || lift_len_cfg.is_some()
                || auto_yanghao_mist)
        {
            // 宽笔尾生宣雾散淡出：墨量按平滑 S 曲线化作烟灰融纸，同时提高含水驱动毛细扩散
            let fade_strength = if cfg.exit_style == ExitStyle::MistFade {
                0.93
            } else if auto_yanghao_mist {
                0.74
            } else {
                0.82
            };
            let mt_curve = mist_tail * (0.28 + 0.72 * mist_tail);
            let mist_ink_mul = (1.0 - fade_strength * mt_curve).clamp(0.025, 1.0);
            tip_ink = (tip_ink * mist_ink_mul).clamp(0.012, 1.0);
            belly_ink = (belly_ink * mist_ink_mul).clamp(0.010, 1.0);
            water_load = water_load
                .max((0.58 + 0.24 * exit_feather_cfg) * mist_tail)
                .clamp(0.08, 1.0);
        }

        // Calligraphy V4.5 需求 3：重按铺毫出墨物理（pressure > 0.65 或笔宽骤扩时挤墨增浓并抑制非预期散锋空心）
        let dw_rate = if st.prev_w_contact > 0.0 && step_len > 1e-3 {
            ((w_contact - st.prev_w_contact) / step_len).max(0.0)
        } else {
            0.0
        };
        st.prev_w_contact = w_contact;
        let squeeze_drive = smoothstep(0.60, 0.92, p)
            .max((dw_rate * 0.85).clamp(0.0, 1.0) * smoothstep(0.45, 0.78, p));
        let squeeze_water_gate = smoothstep(0.18, 0.30, water_load);
        let squeeze_boost = 1.0 + 0.35 * squeeze_drive * squeeze_water_gate;
        let heavy_split_suppress = if splay_boost <= 0.30 {
            smoothstep(0.62, 0.80, p)
                * (1.0 - splay_boost * 2.8).clamp(0.0, 1.0)
                * squeeze_water_gate
        } else {
            0.0
        };
        let dry_deficit = (cfg.profile.split_threshold - water_load).max(0.0)
            / cfg.profile.split_threshold.max(0.05);
        let split_width_gate = smoothstep(0.95, 1.65, w_contact);
        st.split_factor = if split_width_gate > 1e-4 {
            (((dry_deficit * (0.45 + 0.55 * p) * (1.0 - 0.92 * heavy_split_suppress))
                + splay_boost * 0.85)
                .clamp(0.0, 1.0))
                * split_width_gate
        } else {
            0.0
        };

        let (nx_m, ny_m) = (-move_dir[1], move_dir[0]);
        let (ux, uy) = if let Some(deg) = pt.nib_angle_deg {
            let rad = deg.to_radians();
            (libm::cosf(rad), libm::sinf(rad))
        } else {
            match resolved_nib_orient {
                NibOrientation::Perpendicular => {
                    let bx = nx_m * nib_off_cos - ny_m * nib_off_sin;
                    let by = nx_m * nib_off_sin + ny_m * nib_off_cos;
                    (bx, by)
                }
                NibOrientation::Fixed => {
                    if let Some(deg) = cfg.nib_angle_deg {
                        let rad = (deg + cfg.nib_offset_deg).to_radians();
                        (libm::cosf(rad), libm::sinf(rad))
                    } else {
                        let bt = smoothstep(0.12, 0.45, bend_mag);
                        if bt > 1e-4 && bend_mag > 1e-4 {
                            let bx = st.bend_vec[0] / bend_mag;
                            let by = st.bend_vec[1] / bend_mag;
                            let mx = -move_dir[0] * (1.0 - bt) + bx * bt;
                            let my = -move_dir[1] * (1.0 - bt) + by * bt;
                            let ml = (mx * mx + my * my).sqrt();
                            if ml > 1e-4 {
                                (mx / ml, my / ml)
                            } else {
                                (bx, by)
                            }
                        } else {
                            (-move_dir[0], -move_dir[1])
                        }
                    }
                }
                NibOrientation::Tangent | NibOrientation::Auto => {
                    let bt = smoothstep(0.12, 0.45, bend_mag);
                    let (tx, ty) = if bt > 1e-4 && bend_mag > 1e-4 {
                        let bx = st.bend_vec[0] / bend_mag;
                        let by = st.bend_vec[1] / bend_mag;
                        let mx = -move_dir[0] * (1.0 - bt) + bx * bt;
                        let my = -move_dir[1] * (1.0 - bt) + by * bt;
                        let ml = (mx * mx + my * my).sqrt();
                        if ml > 1e-4 {
                            (mx / ml, my / ml)
                        } else {
                            (bx, by)
                        }
                    } else {
                        (-move_dir[0], -move_dir[1])
                    };
                    if cfg.nib_offset_deg.abs() > 1e-4 {
                        (
                            tx * nib_off_cos - ty * nib_off_sin,
                            tx * nib_off_sin + ty * nib_off_cos,
                        )
                    } else {
                        (tx, ty)
                    }
                }
            }
        };

        let r_minor = w_contact.max(0.55);
        let major_gain = if pt.width.is_some() || has_asym {
            ((st.flatten_ratio - 1.0) * 0.14).min(0.18)
        } else {
            ((st.flatten_ratio - 1.0) * 0.22).min(0.32)
        };
        let qiefeng_active = cfg.entry_style == EntryStyle::QieFeng
            && (stroke_u < 0.18 || cur_travel <= (r_base * 2.2).max(6.0));
        let qiefeng_blend = if qiefeng_active {
            1.0 - smoothstep(0.08, 0.18, stroke_u)
        } else {
            0.0
        };
        let (ux, uy) = if qiefeng_blend > 1e-3 && eff_nib_angle.is_none() {
            let sgn = if entry_bcos * ux + entry_bsin * uy < 0.0 {
                -1.0
            } else {
                1.0
            };
            let mx = ux * (1.0 - qiefeng_blend) + (entry_bcos * sgn) * qiefeng_blend;
            let my = uy * (1.0 - qiefeng_blend) + (entry_bsin * sgn) * qiefeng_blend;
            let ml = (mx * mx + my * my).sqrt();
            if ml > 1e-4 {
                (mx / ml, my / ml)
            } else {
                (entry_bcos, entry_bsin)
            }
        } else {
            (ux, uy)
        };
        let (vx, vy) = (-uy, ux);
        let eff_nib_ar = pt.nib_ar.map(|v| v.clamp(0.25, 1.0)).unwrap_or(nib_ar_cfg);
        let (mut r_major, mut r_perp) = if eff_nib_angle.is_some() || eff_nib_ar < 0.99 {
            let eff_ar = if eff_nib_ar < 0.99 { eff_nib_ar } else { 0.42 };
            let blade_r = w_contact.max(0.55);
            (blade_r, (blade_r * eff_ar).max(0.55))
        } else if qiefeng_blend > 0.05 {
            // 切锋入纸扁平刀口（aspect ≈ 0.34），随后顺滑转入中锋
            let ar = 1.0 - 0.64 * qiefeng_blend;
            let blade_r = (w_contact * (1.0 + 0.12 * qiefeng_blend)).max(0.55);
            (blade_r, (blade_r * ar).max(0.55))
        } else {
            ((w_contact * (1.0 + major_gain)).max(r_minor), r_minor)
        };
        if chufeng_elong > 0.01 {
            r_major *= 1.0 + 0.22 * chufeng_elong;
        }
        let is_kubi_brush = cfg.profile.hair_kind == BrushHairKind::KuBi;
        // 急弯提锋或枯笔尾段沿行笔切线顺势拉丝甩出，防止高速回弯崩碎成稀疏孤点（重按直线段不扩宽）
        let whip_motion = smoothstep(0.60, 0.24, p).max((signed_turn.abs() * 5.0).clamp(0.0, 1.0));
        let tail_whip = if !cun_ca_enabled
            && !sym_wash
            && stroke_u > 0.56
            && whip_motion > 0.05
            && (is_kubi_brush || splay_boost > 0.22 || water_load < 0.36)
        {
            smoothstep(0.56, 0.96, stroke_u) * whip_motion
        } else {
            0.0
        };
        if tail_whip > 0.001 {
            // 末段提笔离纸时平滑收敛主轴伸长，避免在急弯终点拉出刚性斜切楔条
            let lift_taper = 1.0 - 0.62 * smoothstep(0.82, 0.99, stroke_u);
            r_major *= 1.0 + 0.34 * tail_whip * lift_taper;
            if is_kubi_brush || splay_boost > 0.35 || water_load < 0.20 {
                // 枯尾急弯保持适度散毫张幅，末段随逐束提离自然收细
                r_perp *=
                    1.0 + 0.38 * tail_whip * (0.5 + 0.5 * splay_boost) * (0.45 + 0.55 * lift_taper);
            }
        }
        let onset_t_pre = cfg
            .split_onset_t
            .unwrap_or(if cfg.profile.belly_radius_px >= 20.0 {
                0.28
            } else if is_kubi_brush || splay_boost > 0.18 {
                // 常规枯笔先实后枯；极干枯笔（water_load 极低 + 高 splay_boost）起笔即已干涩，快速裂出枯粉飞白
                let wild_early = (smoothstep(0.50, 0.70, splay_boost)
                    * smoothstep(0.18, 0.09, water_load))
                .clamp(0.0, 1.0);
                let base_on = (0.14
                    + 0.14 * (water_load / 0.36).clamp(0.0, 1.0) * (1.0 - splay_boost * 0.35))
                    .clamp(0.10, 0.28);
                base_on * (1.0 - 0.80 * wild_early)
            } else {
                0.0
            })
            .clamp(0.0, 0.92);
        let eff_channel_depth = if !is_calligraphy_mode && !cun_ca_enabled && !sym_wash {
            if let Some(d) = cfg.split_channel_depth {
                d.clamp(0.0, 1.0)
            } else if cfg.profile.belly_radius_px >= 24.0 && splay_boost >= 0.72 {
                (smoothstep(0.70, 0.86, splay_boost)
                    * smoothstep(20.0, 28.0, cfg.profile.belly_radius_px)
                    * 0.92)
                    .clamp(0.0, 1.0)
            } else {
                0.0
            }
        } else {
            0.0
        };
        let trans_w = cfg.split_transition_width.unwrap_or(0.28).clamp(0.05, 0.75);
        let raw_ch_env = if onset_t_pre > 0.01 {
            smoothstep(
                onset_t_pre,
                (onset_t_pre + trans_w * 1.25).min(0.99),
                stroke_u,
            )
        } else {
            smoothstep(0.04, (0.04 + trans_w * 1.25).min(0.99), stroke_u)
        };
        let channel_env = raw_ch_env * (0.45 + 0.55 * raw_ch_env);
        let curve_k = (signed_turn.abs() * 5.0).clamp(0.0, 1.0);
        let channel_active = (eff_channel_depth * channel_env).clamp(0.0, 1.0);
        if channel_active > 0.05
            && !is_perp_mode
            && eff_nib_angle.is_none()
            && eff_nib_ar >= 0.99
            && qiefeng_blend <= 0.05
        {
            // 大笔深劈叉压薄为横扫笔带；转弯处适度放松压扁系数，防止凹侧自交网格伪影
            let ribbon_mul = 1.0 - 0.56 * channel_active * (1.0 - 0.52 * curve_k);
            r_major = (r_major * ribbon_mul).max(4.2);
        }

        // V4.9 P1-1：山石枯笔侧锋皴擦——高频非周期法向搓擦震颤 + 不规则侧向宽度毛刺
        let (cun_tremor_lat, cun_w_scale) = if cun_ca_enabled {
            let n1 = value_noise_2d(cur_travel * 0.21, 1.37, cfg.seed ^ 0xA24B_AED5);
            let n2 = value_noise_2d(cur_travel * 0.53, 4.91, cfg.seed ^ 0x9E37_79B9);
            let n3 = value_noise_2d(cur_travel * 0.37, 8.23, cfg.seed ^ 0x517C_C1B7);
            let fade_damp = if cun_ca_fade != CunCaLateralFade::None {
                0.28
            } else {
                1.0
            };
            let tremor = ((n1 - 0.5) * 0.65 + (n2 - 0.5) * 0.55)
                * w_contact
                * (0.16 + 0.34 * cun_ca_rough)
                * fade_damp;
            let w_mod = (1.0
                + ((n3 - 0.5) * 0.70 + (n2 - 0.5) * 0.45) * cun_ca_wjit * 0.72 * fade_damp)
                .clamp(0.48, 1.48);
            (tremor, w_mod)
        } else {
            (0.0, 1.0)
        };
        if cun_ca_enabled {
            r_major = (r_major * cun_w_scale).max(0.55);
        }

        let mid_lat = if has_asym { (wr_px - wl_px) * 0.5 } else { 0.0 };
        let (cx, cy) = if has_asym {
            (
                pt.x + nx_m * (mid_lat + cun_tremor_lat),
                pt.y + ny_m * (mid_lat + cun_tremor_lat),
            )
        } else if is_perp_mode {
            (pt.x + nx_m * cun_tremor_lat, pt.y + ny_m * cun_tremor_lat)
        } else {
            (
                pt.x + st.bend_vec[0] * 0.18 + nx_m * cun_tremor_lat,
                pt.y + st.bend_vec[1] * 0.18 + ny_m * cun_tremor_lat,
            )
        };

        let max_ext = (r_major.max(r_perp).max(wl_px.max(wr_px)) + 3.8).ceil() as i32;
        let bx0 = (libm::floorf(cx) as i32 - max_ext).max(buf_rect.x0);
        let by0 = (libm::floorf(cy) as i32 - max_ext).max(buf_rect.y0);
        let bx1 = (libm::ceilf(cx) as i32 + max_ext).min(buf_rect.x1);
        let by1 = (libm::ceilf(cy) as i32 + max_ext).min(buf_rect.y1);
        if bx0 >= bx1 || by0 >= by1 {
            return;
        }

        let tip_rgb = [
            res.tip_rgb[0] as f32 * (1.0 / 255.0),
            res.tip_rgb[1] as f32 * (1.0 / 255.0),
            res.tip_rgb[2] as f32 * (1.0 / 255.0),
        ];
        let belly_rgb = [
            res.belly_rgb[0] as f32 * (1.0 / 255.0),
            res.belly_rgb[1] as f32 * (1.0 / 255.0),
            res.belly_rgb[2] as f32 * (1.0 / 255.0),
        ];

        let tufts = if w_contact >= 1.25
            && (st.split_factor > 0.12 || splay_boost > 0.15 || eff_channel_depth > 0.15)
        {
            if eff_channel_depth > 0.20 && cfg.profile.belly_radius_px >= 20.0 {
                // 大笔深劈叉聚为 4–5 股粗细有别的大毛束，确保束间能真正露出宽阔宣纸飞白通道
                cfg.profile.sub_tuft_count.clamp(4, 5) as usize
            } else {
                let base_t = cfg.profile.sub_tuft_count.clamp(3, 7);
                let extra = if splay_boost > 0.35 { 1 } else { 0 };
                (base_t + extra).min(8) as usize
            }
        } else {
            1
        };
        let mut tuft_drift = [0.0f32; 8];
        let mut tuft_widths = [0.65f32; 8];
        let mut tuft_edges = [0.0f32; 9];
        let mut tuft_inv_spans = [1.0f32; 8];
        let cluster_var = if is_kubi_brush || (water_load < 0.34 && splay_boost > 0.20) {
            cfg.split_cluster_variance.max(0.76).clamp(0.0, 1.0)
        } else {
            cfg.split_cluster_variance.clamp(0.0, 1.0)
        };
        if tufts > 1 {
            let travel_slow = if eff_channel_depth > 0.20 {
                cur_travel * 0.0040
            } else {
                cur_travel * 0.011
            };
            let drift_amp = if eff_channel_depth > 0.20 {
                0.14 + 0.08 * cluster_var
            } else {
                0.28 + 0.16 * cluster_var
            };
            let mut weights = [1.0f32; 8];
            let mut w_sum = 0.0f32;
            for ti in 0..tufts {
                let n_pos =
                    value_noise_2d(ti as f32 * 1.73 + 0.5, travel_slow, cfg.seed ^ 0x41C6_4E6D);
                let n_w = value_noise_2d(
                    ti as f32 * 2.31 + 7.1,
                    travel_slow * 0.75,
                    cfg.seed ^ 0x6073_9B25,
                );
                let fan_spread = cfg.split_fan_spread.clamp(0.0, 1.0);
                let fan_bias = if tufts > 1 && channel_active > 0.01 {
                    let norm_i = (ti as f32 / (tufts - 1) as f32) * 2.0 - 1.0;
                    let n_fan = value_noise_2d(
                        ti as f32 * 3.17 + 11.4,
                        cur_travel * 0.0085,
                        cfg.seed ^ 0x8F1B_BCDC,
                    );
                    let fan_walk = (n_fan - 0.5) * 0.85;
                    let arc_fan = 0.25 + 0.75 * stroke_u * stroke_u;
                    (norm_i * 0.62 + fan_walk * 0.38)
                        * fan_spread
                        * channel_env
                        * (0.45 + 0.55 * splay_boost.max(arc_fan))
                } else {
                    0.0
                };
                // 枯笔中频蛇行微摆 + 急弯枯尾不对称炸锋散开（打破平行细丝与硬楔形收尾）
                let dry_meander = if is_kubi_brush
                    || splay_boost > 0.22
                    || (!is_calligraphy_mode && water_load < 0.34)
                    || water_load < 0.24
                {
                    let n_fast = value_noise_2d(
                        ti as f32 * 4.13 + 19.7,
                        cur_travel * 0.036,
                        cfg.seed ^ 0x51A7_C903,
                    );
                    (n_fast - 0.5) * (0.20 + 0.16 * cluster_var)
                } else {
                    0.0
                };
                let tail_splay_fan = if tail_whip > 0.04
                    && tufts > 1
                    && (is_kubi_brush
                        || splay_boost > 0.22
                        || !is_calligraphy_mode
                        || water_load < 0.24)
                {
                    let norm_i = (ti as f32 / (tufts - 1) as f32) * 2.0 - 1.0;
                    let h_fan = hash_to_unit_f32(splitmix64(
                        cfg.seed ^ 0x77E3_92B1 ^ ((ti as u64).wrapping_mul(0xD6E8_FEB8)),
                    ));
                    (norm_i * 0.38 + (h_fan - 0.5) * 0.42) * tail_whip
                } else {
                    0.0
                };
                tuft_drift[ti] =
                    (n_pos - 0.5) * drift_amp + fan_bias + dry_meander + tail_splay_fan;
                let h_tuft = hash_to_unit_f32(splitmix64(
                    cfg.seed ^ ((ti as u64).wrapping_mul(0x9E37_79B9)),
                ));
                let h_span = hash_to_unit_f32(splitmix64(
                    cfg.seed ^ 0xD1B5_4A32 ^ ((ti as u64).wrapping_mul(0xBF58_476D)),
                ));
                // 宽窄不均且随行笔耗水动态聚散的有机毛束权重（消除规律平行耙子齿）
                let n_med = value_noise_2d(
                    ti as f32 * 3.89 + 4.3,
                    cur_travel * 0.021,
                    cfg.seed ^ 0x3C6E_F372,
                );
                let dry_asym = (1.0 - water_load).clamp(0.0, 1.0);
                let raw_span = 0.34
                    + 1.36 * h_span * h_span
                    + (0.32 + 0.26 * dry_asym) * (n_w - 0.5)
                    + 0.22 * dry_asym * (n_med - 0.5);
                let w_ti = (1.0 + (raw_span - 1.0) * cluster_var).clamp(0.28, 2.25);
                weights[ti] = w_ti;
                w_sum += w_ti;
                // 湿润时毫束凝实偏宽，随枯笔/散锋强度收细拉宽飞白通道（拉开微枯->焦枯->散锋干擦动态层级）
                let wet_coalesce = smoothstep(0.30, 0.68, water_load) * 0.14;
                let dry_thin_mul = if is_kubi_brush || splay_boost > 0.25 || water_load < 0.26 {
                    let dry_lvl = ((0.36 - water_load).max(0.0) / 0.30 * 0.52 + splay_boost * 0.62)
                        .clamp(0.0, 1.0);
                    (1.06 - 0.64 * dry_lvl).clamp(0.42, 1.06)
                } else if water_load < 0.34 {
                    let dry_lvl = ((0.36 - water_load).max(0.0) / 0.30 * 0.55 + splay_boost * 0.55)
                        .clamp(0.0, 1.0);
                    (1.06 - 0.46 * dry_lvl).clamp(0.56, 1.06)
                } else {
                    1.0
                };
                tuft_widths[ti] = ((0.28
                    + 0.44 * h_tuft
                    + 0.24 * (n_w - 0.5)
                    + 0.16 * dry_asym * (n_med - 0.5)
                    + wet_coalesce)
                    * dry_thin_mul)
                    .clamp(0.12, 0.92);
            }
            let inv_w = 1.0 / w_sum.max(1e-4);
            let mut acc = 0.0f32;
            tuft_edges[0] = 0.0;
            for ti in 0..tufts {
                let prev = acc;
                acc += weights[ti] * inv_w;
                let edge_hi = if ti + 1 == tufts { 1.0 } else { acc };
                tuft_edges[ti + 1] = edge_hi;
                tuft_inv_spans[ti] = 1.0 / (edge_hi - prev).max(1e-4);
            }
        }

        let inv_lat = 1.0 / w_contact.max(0.55);

        let inv_major = 1.0 / r_major.max(0.5);
        let inv_perp = 1.0 / r_perp.max(0.5);
        let feather = match cfg.edge_mode {
            EdgeMode::ZhongFeng => (cfg.asymmetric_feather * 0.25).clamp(0.0, 0.25),
            EdgeMode::CeFeng => cfg.asymmetric_feather.max(0.58).clamp(0.0, 1.0),
            EdgeMode::JiaoFeng => {
                (cfg.asymmetric_feather + 0.18 * st.tip_torsion.abs()).clamp(0.0, 1.0)
            }
            EdgeMode::Default => cfg.asymmetric_feather.clamp(0.0, 1.0),
        };
        let organic_round_corner = matches!(
            cfg.corner_style,
            CornerStyle::Round | CornerStyle::ZhuanUniform
        ) || (cfg.corner_style == CornerStyle::Auto
            && st.corner_chisel <= 0.15);
        let flare_sq_mul = if organic_round_corner {
            0.18
        } else {
            0.75 + 0.55 * pivot_flare_cfg
        };
        let squareness = (st.corner_flare * flare_sq_mul)
            .max(callig_square_boost)
            .max(st.corner_chisel * 0.90)
            .clamp(0.0, 1.0);
        let is_chisel = eff_nib_angle.is_some() || eff_nib_ar < 0.99 || qiefeng_blend > 0.25;
        let is_hairline = w_contact < 1.35;
        // V12.0 P0-1：侧锋卧笔「一笔分阴阳」强度与锋侧锁边联动
        let side_grad = if cfg.tip_side == TipSide::BothEdges {
            cfg.side_ink_gradient.clamp(0.0, 1.0).max(0.72)
        } else {
            cfg.side_ink_gradient.clamp(0.0, 1.0)
        };
        // V12.0 P0-4：赭石/花青/藤黄等透明植物/土矿罩染色保护（防止高含水羊毫浅染被 water_dil 过度稀释隐形）
        let is_chromatic_glaze = tip_ink <= 0.52
            && !cfg.pigment.is_opaque_mineral
            && (cfg.pigment.default_rgb[0].abs_diff(cfg.pigment.default_rgb[2]) > 22
                || cfg.pigment.default_rgb[1].abs_diff(cfg.pigment.default_rgb[2]) > 22);
        // V4.5 物理水稀释：低含水（<=0.35）保持焦墨/浓墨沉实；高含水（0.35..1.0）自然稀释呈润灰→空灵银灰；
        // 重矿物质石色（石青/石绿/朱砂/胡粉，`is_opaque_mineral`）具有强覆盖颗粒，高含水湿画仍保留覆盖底线
        let dil_s = cfg.water_dilutes_ink.clamp(0.0, 1.0);
        let water_dil = if dil_s > 1e-4 && water_load > 0.44 {
            let t = ((water_load - 0.44) / 0.56).clamp(0.0, 1.0);
            if dil_s <= 0.28 {
                // 焦墨/浓墨及低稀释模式：缓和非线性衰减，防止中等含水（0.44..0.60）被误洗灰
                let min_dil = if dil_s <= 0.12 { 0.80 } else { 0.62 };
                (1.0 - dil_s * 0.65 * t * t).clamp(min_dil, 1.0)
            } else {
                let min_dil = if cfg.pigment.is_opaque_mineral {
                    0.58
                } else if is_chromatic_glaze {
                    0.44
                } else {
                    0.12
                };
                let lin = (1.0 - dil_s * 0.94 * t).clamp(min_dil, 1.0);
                // Beer-Lambert 光学浓度非线性校正：<=0.44 保持焦墨/浓墨沉实，0.55 保 1:1 笔宽，0.72 呈清透润灰，0.92 呈空灵银灰水雾
                (lin * lin * (0.62 + 0.38 * lin)).clamp(min_dil, 1.0)
            }
        } else {
            1.0
        };
        // V12.0 P0-2：皴擦可见度保底解耦（防止低 opacity 0.35..0.60 + thirsty_ke 叠加乘算导致山石皴笔隐形）
        let cun_vis_boost = if cun_ca_enabled && tip_ink < 0.46 {
            (0.46 / tip_ink.max(0.26)).clamp(1.0, 1.32)
        } else {
            1.0
        };
        let glaze_vis_boost = if is_chromatic_glaze && water_load > 0.62 && tip_ink <= 0.48 {
            1.22
        } else {
            1.0
        };
        // V4.5 折转顿笔自然微积墨/微渗水耦合 + Calligraphy V4.5 重按挤墨增强
        // 若显式开启侧向蘸墨渐变（side_ink_gradient / asymmetric_feather / 定向 ink_load_direction），保留一笔分浓淡的笔肚层次；
        // 使用 C1 连续门控替代硬阈值分支，杜绝 longitudinal_ink_gradient 下出现“纯黑帽子断层台阶”。
        let dark_solid_gate = if !is_chromatic_glaze {
            smoothstep(0.74, 0.90, tip_ink)
                * smoothstep(0.58, 0.76, belly_ink)
                * (1.0 - smoothstep(0.44, 0.62, water_load))
        } else {
            0.0
        };
        let lateral_blend = if side_grad > 0.01 || cfg.ink_load_direction != InkLoadDirection::Auto
        {
            1.0
        } else if feather > 0.15 {
            1.0 - dark_solid_gate
        } else {
            0.0
        };
        let corner_pool = (st.corner_flare * 0.14).min(0.18);
        let eff_squeeze_boost = 1.0 + (squeeze_boost - 1.0) * (1.0 - lateral_blend);
        let dark_solid_boost = 1.0 + 0.24 * dark_solid_gate;
        let eff_ink_density = cfg.ink_density.clamp(0.05, 2.5)
            * dwell_ink_mul
            * callig_ink_boost
            * water_dil
            * eff_squeeze_boost
            * joint_ink_mul
            * cun_vis_boost
            * glaze_vis_boost
            * dark_solid_boost
            * (1.0 + corner_pool * 0.45);
        // 重按铺毫时笔肚挤墨向笔尖浓墨靠拢，杜绝急转重按笔肚发灰空心；皴擦模式下笔肚保底不隐形
        let eff_belly_ink = if cun_ca_enabled && side_grad <= 0.01 {
            belly_ink.max(tip_ink * 0.52)
        } else {
            belly_ink + (tip_ink - belly_ink) * (0.72 * squeeze_drive) * (1.0 - lateral_blend)
        };
        // V4.5 3D 表面水膜蓄水量非线性定律：干笔(0.15)几乎无自由水，饱水笔(0.92)在宣纸表面形成充沛水膜驱动远距毛细渗化
        let w_meniscus = if water_load <= 0.22 {
            water_load * 0.50
        } else {
            let wt = ((water_load - 0.22) / 0.78).clamp(0.0, 1.0);
            0.11 + wt * (0.65 + wt * 1.45)
        };
        let eff_water_load = (w_meniscus * dwell_water_mul * (1.0 + corner_pool)).min(2.20);
        let fiber_edge_rough = cfg.fiber_edge_roughness.clamp(0.0, 1.5);
        let w_soft_curve = smoothstep(0.16, 0.90, water_load);
        let paper_rough_amp = 0.45 + 0.65 * cfg.paper.roughness_amp.clamp(0.15, 1.0);
        // 参数正交化：pomo_diffusion / edge_soft 不再抵消 paper_bite 宣纸纤维粗糙度
        let pomo_edge_damp = if cfg.paper_bite.is_some_and(|v| v > 0.02) || cfg.edge_soft > 0.05 {
            1.0
        } else {
            1.0 - 0.12 * cfg.pomo_feather_softness.clamp(0.0, 1.0)
        };
        let mut water_edge_amp =
            (0.55 + 0.75 * water_load) * paper_rough_amp * fiber_edge_rough * pomo_edge_damp;
        if let Some(pb) = cfg.paper_bite {
            let pb_c = pb.clamp(0.0, 1.0);
            if pb_c <= 0.03 {
                water_edge_amp = 0.0;
            } else if pb_c <= 0.12 {
                water_edge_amp = water_edge_amp * smoothstep(0.03, 0.12, pb_c) * 0.85;
            } else {
                water_edge_amp =
                    water_edge_amp.max((0.36 + 1.25 * pb_c) * fiber_edge_rough.max(0.5));
            }
        }
        let no_explicit_dry = splay_boost <= 0.08 && eff_channel_depth <= 0.05 && !cun_ca_enabled;
        let is_dry_zone = if is_calligraphy_mode && !cun_ca_enabled && splay_boost <= 0.30 {
            !is_hairline && heavy_split_suppress < 0.75 && water_load < 0.34
        } else if no_explicit_dry && p >= 0.50 {
            // 显式 dry_brush=0 且正常按压时，低含水(wet_ink=false, water=0.25)仍保持饱满笔腹，仅极干(<0.20)进入干擦
            !is_hairline && heavy_split_suppress < 0.75 && water_load < 0.20
        } else {
            !is_hairline && heavy_split_suppress < 0.75 && (water_load * 0.72 + p * 0.48 < 0.78)
        };
        let dryness = if is_dry_zone {
            if is_calligraphy_mode && !cun_ca_enabled && splay_boost <= 0.30 {
                (((0.34 - water_load) / 0.28).clamp(0.0, 1.0)) * (1.0 - 0.70 * heavy_split_suppress)
            } else if no_explicit_dry && p >= 0.50 {
                (((0.20 - water_load) / 0.16).clamp(0.0, 1.0)) * (1.0 - 0.92 * heavy_split_suppress)
            } else {
                (((0.78 - (water_load * 0.72 + p * 0.48)) / 0.78).clamp(0.0, 1.0))
                    * (1.0 - 0.92 * heavy_split_suppress)
            }
        } else {
            0.0
        };

        // Calligraphy V4.5 需求 4：1-2px 极细游丝牵丝亚像素极速不断墨通道（零散锋/零噪声开销 + 中心线覆盖率保底）
        if is_hairline && !has_asym && !is_chisel {
            let r_hair = w_contact.max(0.62);
            let h_ext = (r_hair + 1.5).ceil() as i32;
            let hx0 = (libm::floorf(cx) as i32 - h_ext).max(buf_rect.x0);
            let hy0 = (libm::floorf(cy) as i32 - h_ext).max(buf_rect.y0);
            let hx1 = (libm::ceilf(cx) as i32 + h_ext).min(buf_rect.x1);
            let hy1 = (libm::ceilf(cy) as i32 + h_ext).min(buf_rect.y1);
            if hx0 < hx1 && hy0 < hy1 {
                stamps.push(PreparedStamp::Hairline(HairlineStamp {
                    hx0,
                    hy0,
                    hx1,
                    hy1,
                    cx,
                    cy,
                    outer_r: r_hair + 0.62,
                    inner_r: (r_hair - 0.42).max(0.0),
                    h_ink: tip_ink.max(eff_belly_ink) * eff_ink_density,
                    h_water: eff_water_load * 0.55,
                    col_r: tip_rgb[0],
                    col_g: tip_rgb[1],
                    col_b: tip_rgb[2],
                }));
            }
            return;
        }
        // V4.8 P0-2 速度动力学：有有效递增 time_ms 时按真实速度计算；
        // 无 time_ms 时严禁按几何点距误判“高速”，改为由压感 pressure 与驻笔 dwell 反推隐含速度：
        // 重按（p > 0.65）强制慢行涩进、彻底压制平行空心分叉；仅轻提（p < 0.38）或收锋出尖段触发疾扫飞白。
        let speed_dyn = cfg.speed_dynamics.clamp(0.0, 1.0);
        let (fast_sweep, slow_soak) = if speed_dyn > 1e-3 {
            if has_valid_time_ms {
                let eff_dt = dt_ms.max(0.25);
                let vel = (step_len / eff_dt).clamp(0.0, 6.0);
                let v_norm = smoothstep(0.35, 1.8, vel);
                let fs = (v_norm * (0.65 + 0.35 * (1.0 - p))) * speed_dyn;
                let ss = ((1.0 - v_norm) * 0.65 + p * 0.35) * speed_dyn;
                (fs.clamp(0.0, 1.0), ss.clamp(0.0, 1.0))
            } else {
                let dwell_damp = (1.0 - pt.dwell.clamp(0.0, 1.0) * 0.75).clamp(0.15, 1.0);
                let light_lift = smoothstep(0.42, 0.22, p);
                let exit_flick =
                    smoothstep(0.68, 0.25, exit_att) * (1.0 - smoothstep(0.55, 0.78, p));
                let fs =
                    (light_lift.max(exit_flick * 0.75) * dwell_damp * speed_dyn).clamp(0.0, 1.0);
                let heavy_press = smoothstep(0.50, 0.75, p);
                let ss = ((heavy_press * 0.75 + pt.dwell.clamp(0.0, 1.0) * 0.25) * speed_dyn)
                    .clamp(0.0, 1.0);
                (fs, ss)
            }
        } else {
            (0.0, 0.0)
        };
        // V10.0 湿墨表面张力聚锋：饱墨湿笔（water_load > 0.44 且非干枯区/非主动散锋）自然聚合成温润乌亮的实墨，
        // 彻底消除湿笔内部出现指纹/迷宫状空心条纹，仅在干笔、高曲率枯扫或显式散锋时自然拉丝飞白
        let wet_cohesion = if !is_dry_zone
            && !cun_ca_enabled
            && splay_boost <= 0.30
            && eff_channel_depth <= 0.15
        {
            if is_calligraphy_mode {
                smoothstep(0.32, 0.48, water_load)
            } else {
                smoothstep(0.44, 0.64, water_load)
            }
        } else {
            0.0
        };
        let heavy_no_hollow = if p > 0.62
            && splay_boost <= 0.30
            && eff_channel_depth <= 0.15
            && (!has_valid_time_ms || water_load > 0.44)
        {
            smoothstep(0.62, 0.76, p)
        } else {
            0.0
        };
        let wet_keep = 1.0 - wet_cohesion * 0.94;
        let torsion_split = ((torsion_abs - 0.32) * 0.55).clamp(0.0, 0.38)
            * (1.0 - heavy_split_suppress * 0.7)
            * (1.0 - heavy_no_hollow)
            * wet_keep;
        let speed_split =
            smoothstep(0.32, 0.75, fast_sweep) * 0.68 * (1.0 - heavy_no_hollow) * wet_keep;
        // V4.8 P1-1 离心飞白：使用局部有符号曲率与外侧法向，内侧聚锋实墨、外侧散锋拉丝
        let cent_out_sign = if signed_turn >= 0.0 { -1.0f32 } else { 1.0f32 };
        let cent_curv = (signed_turn.abs() * 6.5).clamp(0.0, 1.0);
        let cent_drive = if centrifugal_cfg > 1e-3 && cent_curv > 0.04 {
            (centrifugal_cfg * (0.45 + 0.55 * cent_curv) * (0.65 + 0.35 * (1.0 - p * 0.45)))
                .clamp(0.0, 1.0)
        } else {
            0.0
        };
        // V4.8 P1-2 & V4.9 P0-2a：卧笔大笔肚阔墨块平滑 / symmetric_wash 彻底抑制内部平行刷毛条纹
        let flat_belly_smooth =
            !cun_ca_enabled && (sym_wash || (nib_ar_cfg < 0.28 && water_load >= 0.45));
        let eff_base_split = st.split_factor * wet_keep;
        let split_drive = if flat_belly_smooth {
            0.0
        } else {
            eff_base_split
                .max(dryness * 0.90)
                .max(torsion_split)
                .max(speed_split)
                .max(cent_drive * 0.92)
                .max(channel_active * 0.96)
        };
        let eff_ink_density = eff_ink_density * (1.0 + slow_soak * 0.14 - fast_sweep * 0.22);
        // V12.0 P0-2：折带皴/斧劈皴改由非周期宣纸多频纸齿跳墨驱动，彻底消灭等距平行“斑马条纹”
        let cun_no_zebra =
            cun_ca_enabled && matches!(cfg.cun_ca.style, CunCaStyle::ZheDai | CunCaStyle::FuPi);
        let do_split = !is_hairline
            && !flat_belly_smooth
            && !cun_no_zebra
            && (tufts > 1
                || is_dry_zone
                || speed_split > 0.10
                || torsion_split > 0.12
                || cent_drive > 0.12)
            && split_drive > 0.05;
        // V12.0 P0-3：大笔写意泼墨散锋撕裂边缘（size >= 24px 且非书法/非均匀平涂；paper_bite=0 且无散锋时关闭以保表面张力润边）
        let explicit_low_bite_stamp = cfg.paper_bite.is_some_and(|v| v <= 0.06);
        let xieyi_fray_drive = if !is_calligraphy_mode
            && !sym_wash
            && !is_hairline
            && !cun_ca_enabled
            && !(explicit_low_bite_stamp && splay_boost <= 0.08 && !is_kubi_brush)
            && (r_base >= 12.0
                || (tail_whip > 0.15 && (is_kubi_brush || splay_boost > 0.22 || water_load < 0.26)))
            && water_load < 0.84
        {
            let wild_whip = if is_kubi_brush || splay_boost > 0.22 || water_load < 0.26 {
                tail_whip * 0.96
            } else {
                0.0
            };
            let base_drive = fast_sweep
                .max(cent_curv * 0.90)
                .max(splay_boost * 0.95)
                .max(wild_whip)
                .max(tilt_mag * 0.72);
            let dry_big_organic = if water_load < 0.50 && !(no_explicit_dry && p >= 0.55) {
                smoothstep(12.0, 20.0, r_base) * smoothstep(0.50, 0.26, water_load) * 0.55
            } else {
                0.0
            };
            base_drive.max(dry_big_organic).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let raw_eff_tufts = if tufts > 1 {
            tufts
        } else {
            cfg.profile.sub_tuft_count.clamp(4, 6) as usize
        };
        // V10.0：细笔干扫按真实笔锋接触半径自适应笔束数，避免 3~4px 细笔画硬塞 6 束笔毛产生斜切虚线锯齿
        let eff_tufts_f = if w_contact < 4.8 {
            (w_contact * 0.65).clamp(2.0, raw_eff_tufts as f32)
        } else {
            raw_eff_tufts as f32
        };
        let onset_t = onset_t_pre;
        // 沿笔程耗墨驱动的“先实后枯”包络：起笔保持笔锋蓄墨连贯实黑，行笔中后段随耗墨与提速渐进裂出飞白
        let deplete_prog = if is_kubi_brush || is_dry_zone || splay_boost > 0.22 {
            let paper_drain = 0.65 + 0.35 * cfg.paper.absorb_rate.clamp(0.2, 1.0);
            let travel_drain = smoothstep(0.0, 1.0, stroke_u) * paper_drain;
            let res_drain = (1.0 - tip_ink / init_tip_ink.max(0.05)).clamp(0.0, 1.0);
            (travel_drain * 0.72 + res_drain * 0.45).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let arc_split_env = if onset_t > 0.01 && !cun_ca_enabled {
            let wild_early = if is_kubi_brush || splay_boost > 0.48 {
                (smoothstep(0.48, 0.68, splay_boost) * smoothstep(0.18, 0.09, water_load))
                    .clamp(0.0, 1.0)
            } else {
                0.0
            };
            let ramp_lo = (onset_t * 0.45).max(0.02);
            let ramp_hi = (onset_t + (0.34 - 0.20 * wild_early)).min(0.94);
            let raw_env = smoothstep(ramp_lo, ramp_hi, stroke_u);
            let press_relief =
                smoothstep(0.90, 0.34, p) * 0.30 + speed_split * 0.34 + cent_drive * 0.72;
            let entry_floor = if wild_early > 0.25 {
                0.18 + 0.34 * wild_early
            } else if is_kubi_brush && splay_boost >= 0.75 {
                0.18
            } else {
                0.04
            };
            let prog_mix = (0.55 + 0.35 * wild_early) + (0.45 - 0.35 * wild_early) * deplete_prog;
            let env = (raw_env * prog_mix
                + press_relief * smoothstep(0.04, onset_t.max(0.08), stroke_u))
            .clamp(entry_floor, 1.0);
            if is_calligraphy_mode && !is_kubi_brush && splay_boost <= 0.25 {
                // 普通湿书法笔仅在低含水枯段渐进开叉
                env.max(0.35)
            } else {
                env
            }
        } else {
            1.0
        };
        let groove_depth = if do_split {
            if is_kubi_brush || splay_boost > 0.18 {
                let dry_dyn_gain =
                    (0.78 + 0.34 * splay_boost + 0.16 * deplete_prog).clamp(0.75, 1.25);
                let upper_knee = if cent_drive > 0.15 { 0.56 } else { 0.78 };
                (smoothstep(0.08, upper_knee, split_drive) * arc_split_env * dry_dyn_gain)
                    .clamp(0.0, 1.0)
            } else {
                smoothstep(0.10, 0.55, split_drive) * arc_split_env
            }
        } else {
            0.0
        };
        let use_squareness = squareness > 0.15;
        let feather_slope = 0.14 + 0.44 * feather;
        let edge_limit = if is_hairline { 1.04 } else { 1.00 };
        let max_possible_soft = if is_hairline {
            0.22
        } else {
            ((0.055 + 0.12 * w_soft_curve) + feather_slope * (0.55 + 0.85 * w_soft_curve))
                .clamp(0.032, 0.56)
        };
        let max_eff_dist =
            (edge_limit + (max_possible_soft - 0.10).max(0.0) * 0.48 + 0.165 * water_edge_amp)
                .min(1.18);
        let max_e2_reject = max_eff_dist * max_eff_dist;
        let max_mass_cap = tip_ink.max(eff_belly_ink) * eff_ink_density;
        let eff_crisp_v12 = effective_crisp_tip.max(side_grad * 0.88);
        let (tip_w_lo, belly_w_hi) = if sym_wash {
            (0.88, 0.88)
        } else if side_grad > 0.01 {
            (
                (0.46 + 0.16 * (1.0 - side_grad)).clamp(0.44, 0.65),
                (1.02 + 0.12 * side_grad).clamp(1.0, 1.16),
            )
        } else if eff_crisp_v12 > 0.01 {
            (
                0.22 + 0.23 * (1.0 - eff_crisp_v12),
                1.05 + 0.22 * eff_crisp_v12,
            )
        } else {
            (0.45, 1.00)
        };
        let max_water_cap = eff_water_load * belly_w_hi;
        // V12.6 性能优化：已完全饱和的内芯像素（cov>=0.9999 且 mass/water 均达上限）不受外缘 crisp/fray 影响，直接跳过
        let can_skip_saturated =
            !cun_ca_enabled && side_grad <= 0.01 && !is_dry_zone && eff_ink_density >= 0.45;
        let sym_ink_uniform = (tip_ink + eff_belly_ink) * 0.5;
        let cun_skip_thresh = if cun_ca_enabled && cun_ca_skip > 1e-3 {
            (0.22 + 0.36 * cun_ca_skip * (1.0 - 0.32 * water_load.clamp(0.0, 1.0)))
                .clamp(0.12, 0.62)
        } else {
            0.0
        };
        let ux_m = ux * inv_major;
        let uy_m = uy * inv_major;
        let vx_p = vx * inv_perp;
        let vy_p = vy * inv_perp;
        let nx_l = nx_m * inv_lat;
        let ny_l = ny_m * inv_lat;
        let reject_e2 = if use_squareness { 1.44 } else { max_e2_reject };
        let torsion_k = if !sym_wash && !is_hairline && torsion_abs > 0.10 {
            let t_sign = if st.tip_torsion >= 0.0 {
                1.0f32
            } else {
                -1.0f32
            };
            t_sign * smoothstep(0.10, 0.52, torsion_abs)
        } else {
            0.0
        };
        let has_torsion = torsion_k != 0.0;
        let (tilt_proj_x, tilt_proj_y) = if tilt_mag > 0.05 {
            let inv_tm_lat = inv_lat / tilt_mag;
            (pt.tilt_x * inv_tm_lat, pt.tilt_y * inv_tm_lat)
        } else {
            (0.0, 0.0)
        };
        let edge_soft_c = cfg.edge_soft.clamp(0.0, 1.0);
        let soft_extra = 0.22 * edge_soft_c + (0.28 + 0.36 * exit_feather_cfg) * mist_tail;
        let tip_floor_base = (0.055 + 0.12 * w_soft_curve + soft_extra * 0.85).clamp(0.05, 0.52);
        let belly_spread_base =
            (feather_slope * (0.55 + 0.85 * w_soft_curve) + soft_extra * 0.75).clamp(0.04, 0.60);
        let sym_wash_soft = (0.38 + 0.14 * w_soft_curve + soft_extra * 0.65).clamp(0.35, 0.72);
        let has_crisp_tip = eff_crisp_v12 > 0.01;
        let effective_crisp_tip = eff_crisp_v12;
        if has_crisp_tip {
            *any_crisp = true;
        }
        let dry_edge_bite = water_load < 0.28
            && !is_hairline
            && !(explicit_low_bite_stamp && splay_boost <= 0.08 && water_load >= 0.16)
            && !(no_explicit_dry && cfg.paper.roughness_amp <= 0.15)
            && !(cfg.profile.hair_kind == BrushHairKind::YangHao
                && splay_boost <= 0.10
                && water_load >= 0.20);
        let corner_chisel_active = st.corner_chisel > 0.18 && !huifeng_tail && !cangfeng_entry;
        let r_shoulder = r_minor * 1.06;
        // 短笔画/点画单向偏心铺毫（P0-2）：当笔画由细尖起笔迅速铺毫至粗肚且短程回退会吞噬起笔细尖时，
        // 沿行笔反向(u_raw>0)收束后半包络，保留起笔细锋与前腹饱满杏仁/水滴圆肚
        let ux_back_align = -(ux * move_dir[0] + uy * move_dir[1]);
        let back_u_scale = if !sym_wash
            && !is_chisel
            && !cun_ca_enabled
            && ux_back_align > 0.55
            && cur_travel > 0.5
            && r_minor > r_entry_init * 1.25
            && cur_travel < r_major * 2.4
        {
            let hi = r_major.max(0.1);
            let lo = r_entry_init.max(1.2).min(hi);
            let max_r_back = (cur_travel * 0.42 + r_entry_init * 0.55).clamp(lo, hi);
            (hi / max_r_back).clamp(1.0, 4.5)
        } else {
            1.0
        };
        let dot_belly_round = smoothstep(1.06, 1.38, back_u_scale);
        // 回锋/垂露/玉筋收笔末段、藏锋/蚕头起笔段及点画铺毫前腹松弛笔尖尖锥包络，呈现饱满圆润收尾/起笔
        let round_exit_t = if matches!(
            cfg.exit_style,
            ExitStyle::HuiFeng | ExitStyle::ChuiLu | ExitStyle::ZhuanRound
        ) {
            smoothstep(0.68, 0.92, stroke_u)
        } else {
            0.0
        };
        let round_entry_t = if matches!(cfg.entry_style, EntryStyle::CangFeng | EntryStyle::CanTou)
        {
            1.0 - smoothstep(0.06, 0.24, stroke_u)
        } else {
            0.0
        };
        let single_tap_round = if is_single_tap && !is_chisel {
            0.85
        } else {
            0.0
        };
        let round_end_t = round_exit_t
            .max(round_entry_t)
            .max(dot_belly_round)
            .max(single_tap_round);
        let apex_taper = (0.72 + 0.20 * chufeng_elong) * (1.0 - 0.92 * round_end_t);
        let base_apex_floor = (0.14 - 0.06 * chufeng_elong).max(0.08);
        let apex_floor = base_apex_floor + (0.86 - base_apex_floor) * round_end_t;
        let sq_blend = if cfg.corner_style == CornerStyle::SquareChisel {
            squareness * 0.80
        } else {
            (squareness * 0.62).min(0.50)
        };
        let pivot_pool_mul = if !cun_ca_enabled && !sym_wash && eff_bend_cos < 0.25 && p > 0.55 {
            1.0 + 0.12 * smoothstep(0.25, -0.45, eff_bend_cos) * smoothstep(0.55, 0.90, p)
        } else {
            1.0
        };
        let exact_max_mass_cap = max_mass_cap * (1.0 + 0.16 * torsion_k.abs()) * pivot_pool_mul;
        let exact_can_skip = !cun_ca_enabled && side_grad <= 0.01 && !is_dry_zone && !has_crisp_tip;
        let _ = can_skip_saturated;
        let mut warp_y_lut = [0.5f32; 5];
        if do_split
            && ((!is_calligraphy_mode && !cun_ca_enabled)
                || (!cun_ca_enabled && (splay_boost >= 0.25 || channel_active > 0.05)))
        {
            let wy = if eff_channel_depth > 0.20 {
                cur_travel * 0.0040
            } else {
                cur_travel * 0.009
            };
            let wiy = libm::floorf(wy) as i32;
            let wfy = wy - wiy as f32;
            let wuy = wfy * wfy * (3.0 - 2.0 * wfy);
            let wseed = cfg.seed ^ 0x4A91_23F7;
            for (k, slot) in warp_y_lut.iter_mut().enumerate() {
                let ix = k as i32 - 2;
                let v0 = grid_hash_2d(ix, wiy, wseed);
                let v1 = grid_hash_2d(ix, wiy + 1, wseed);
                *slot = v0 + (v1 - v0) * wuy;
            }
        }
        let mut strand_fork_mul = [1.0f32; 8];
        let mut strand_wobble = [0.0f32; 8];
        if do_split && is_dry_zone && dryness > 0.25 && !sym_wash {
            let seg_bucket = (cur_travel * 0.012) as u64;
            let seg_f = (cur_travel * 0.012).fract();
            let seg_u = seg_f * seg_f * (3.0 - 2.0 * seg_f);
            let b0 = seg_bucket.wrapping_mul(0xBF58_476D_1CE4_E5B9);
            let b1 = seg_bucket
                .wrapping_add(1)
                .wrapping_mul(0xBF58_476D_1CE4_E5B9);
            for ti in 0..8usize {
                let tm = (ti as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                let h_fork = hash_to_unit_f32(splitmix64(cfg.paper_seed ^ tm ^ b0));
                let h_next = hash_to_unit_f32(splitmix64(cfg.paper_seed ^ tm ^ b1));
                let fork_rand = h_fork + (h_next - h_fork) * seg_u;
                let wobble_u = (cur_travel * 0.0042 + fork_rand * 0.22).fract().abs();
                strand_wobble[ti] =
                    (1.0 - 2.0 * (2.0 * wobble_u - 1.0).abs()) * (0.22 + 0.16 * cluster_var);
                strand_fork_mul[ti] =
                    (0.86 - 0.28 * cluster_var) + (0.24 + 0.44 * cluster_var) * fork_rand;
            }
        }

        // 末尾散毫虚收：各毛束按弹性与内外侧异步先后离纸，彻底消除急弯末端的平直斜切硬楔面
        let mut tuft_tail_alive = [1.0f32; 8];
        let sharp_bend_lift = (turn_cos < 0.30 || st.corner_chisel > 0.12 || curve_k > 0.16)
            && stroke_u > 0.70
            && p < 0.48;
        let genuine_dry_tail =
            is_dry_zone && (splay_boost > 0.28 || water_load < 0.24 || is_kubi_brush);
        if do_split
            && tufts > 1
            && w_contact > 2.4
            && stroke_u > 0.62
            && !sym_wash
            && (genuine_dry_tail || channel_active > 0.18 || sharp_bend_lift)
        {
            let lift_drive = if sharp_bend_lift || !is_calligraphy_mode {
                smoothstep(0.52, 0.16, p) * smoothstep(0.70, 0.96, stroke_u)
            } else {
                0.0
            };
            let dry_tail_boost = if genuine_dry_tail {
                (0.40 + 0.60 * dryness) * smoothstep(0.68, 0.94, stroke_u)
            } else {
                0.0
            };
            let tail_fade_drive = dry_tail_boost
                .max(if genuine_dry_tail {
                    splay_boost * 0.90
                } else {
                    0.0
                })
                .max(channel_active * 0.78)
                .max(lift_drive * 0.96)
                .clamp(0.0, 1.0);
            let n_tufts = tufts.min(8);
            let spine_ti = n_tufts / 2;
            let alt_spine_ti = if n_tufts >= 4 {
                if (cfg.seed & 1) == 0 {
                    spine_ti.saturating_sub(1)
                } else {
                    (spine_ti + 1).min(n_tufts - 1)
                }
            } else {
                spine_ti
            };
            for (ti, alive_slot) in tuft_tail_alive.iter_mut().enumerate().take(n_tufts) {
                let norm_pos = if n_tufts > 1 {
                    ((ti as f32 / (n_tufts - 1) as f32) * 2.0 - 1.0).abs()
                } else {
                    0.0
                };
                let h_end = hash_to_unit_f32(splitmix64(
                    cfg.seed ^ 0xA5A5_1F3B ^ ((ti as u64).wrapping_mul(0x94D0_49BB)),
                ));
                let wild_tail = if is_kubi_brush
                    || splay_boost > 0.20
                    || !is_calligraphy_mode
                    || water_load < 0.28
                {
                    tail_whip
                        .max((splay_boost - 0.40).max(0.0) * 1.4)
                        .max(lift_drive)
                        .clamp(0.0, 1.0)
                } else {
                    lift_drive * 0.65
                };
                // 保证 1-2 股最长主毫拖尾至 0.96..1.00，其余毛束按内外侧与弹性在 0.68..0.92 错落离纸并归零虚化
                let end_u = if ti == spine_ti {
                    (0.995 + 0.01 * h_end).min(1.01)
                } else if ti == alt_spine_ti {
                    (0.935 + 0.045 * h_end).clamp(0.92, 0.99)
                } else {
                    (0.935 - (0.18 + 0.10 * wild_tail) * norm_pos
                        + (h_end - 0.48) * (0.14 + 0.08 * wild_tail))
                        .clamp(0.68, 0.94)
                };
                let fade_start = (end_u - (0.15 + 0.07 * wild_tail)).max(0.60);
                let alive = if stroke_u <= fade_start {
                    1.0
                } else if stroke_u >= end_u {
                    0.0
                } else {
                    let t_fade =
                        ((stroke_u - fade_start) / (end_u - fade_start).max(0.04)).clamp(0.0, 1.0);
                    (1.0 - t_fade) * (1.0 - t_fade) * (1.0 + 0.40 * (1.0 - t_fade)).min(1.0)
                };
                *alive_slot = (1.0 - tail_fade_drive * (1.0 - alive)).clamp(0.0, 1.0);
            }
        }

        stamps.push(PreparedStamp::Full(FullStamp {
            bx0,
            by0,
            bx1,
            by1,
            cx,
            cy,
            ux_m,
            uy_m,
            vx_p,
            vy_p,
            nx_l,
            ny_l,
            inv_lat,
            tilt_proj_x,
            tilt_proj_y,
            tilt_mag,
            reject_e2,
            u_lim: reject_e2.sqrt().min(1.20),
            sym_quad_a: ux_m * ux_m + vx_p * vx_p,
            can_skip_saturated: exact_can_skip,
            max_mass_cap: exact_max_mass_cap,
            max_water_cap,
            is_chisel,
            use_squareness,
            sq_blend,
            apex_taper,
            apex_floor,
            back_u_scale,
            has_asym,
            side_grad,
            has_crisp_tip,
            effective_crisp_tip,
            torsion_k,
            has_torsion,
            is_hairline,
            is_dry_zone,
            dry_edge_bite,
            water_edge_amp,
            xieyi_fray_drive,
            cur_travel,
            cun_skip_thresh,
            move_dir,
            water_load,
            eff_water_load,
            p,
            speed_split,
            dryness,
            tip_floor_base,
            belly_spread_base,
            sym_wash_soft,
            edge_limit,
            qiefeng_active,
            r_base,
            corner_chisel_active,
            corner_chisel_pos: st.corner_chisel_pos,
            corner_chisel_outer: st.corner_chisel_outer,
            r_shoulder,
            do_split,
            splay_boost,
            cent_drive,
            cent_out_sign,
            curve_k,
            eff_tufts_f,
            tufts,
            tuft_drift,
            tuft_widths,
            tuft_edges,
            tuft_inv_spans,
            edge_calm_scale: {
                let size_edge_scale = if r_base > 24.0 {
                    libm::powf(24.0 / r_base, 0.65).clamp(0.28, 1.0)
                } else {
                    1.0
                };
                let wet_belly_calm =
                    if !cun_ca_enabled && !is_dry_zone && splay_boost < 0.20 && r_base > 24.0 {
                        1.0 - 0.48
                            * smoothstep(0.50, 0.72, water_load)
                            * smoothstep(24.0, 44.0, r_base)
                    } else {
                        1.0
                    };
                size_edge_scale * wet_belly_calm
            },
            fray_size_scale: {
                if r_base > 24.0 && splay_boost < 0.20 {
                    let size_edge_scale = libm::powf(24.0 / r_base, 0.65).clamp(0.28, 1.0);
                    let wet_belly_calm = if !cun_ca_enabled && !is_dry_zone {
                        1.0 - 0.48
                            * smoothstep(0.50, 0.72, water_load)
                            * smoothstep(24.0, 44.0, r_base)
                    } else {
                        1.0
                    };
                    size_edge_scale * wet_belly_calm
                } else {
                    1.0
                }
            },
            split_drive,
            groove_depth,
            channel_active,
            side_edge_asym: match cfg.tip_side {
                TipSide::Right => -cfg.side_edge_asymmetry.clamp(-1.0, 1.0),
                TipSide::BothEdges => 0.0,
                TipSide::Left | TipSide::Auto => cfg.side_edge_asymmetry.clamp(-1.0, 1.0),
            },
            backrun_rim_s: cfg.backrun_rim_strength.unwrap_or(0.0).clamp(0.0, 1.0),
            backrun_rim_band: (cfg.backrun_rim_width_px.unwrap_or(1.5).clamp(0.5, 4.0)
                / r_base.max(2.0))
            .clamp(0.02, 0.36),
            w_contact,
            flat_belly_smooth,
            stroke_u,
            tip_ink,
            eff_belly_ink,
            sym_ink_uniform,
            water_dil,
            eff_ink_density,
            pivot_pool_mul,
            tip_w_lo,
            belly_w_hi,
            tip_rgb,
            belly_rgb,
            warp_y_lut,
            strand_fork_mul,
            strand_wobble,
            mist_tail,
            tuft_tail_alive,
            eff_paper_roughness: if let Some(pb) = cfg.paper_bite {
                (cfg.paper.roughness_amp * 0.55 + pb.clamp(0.0, 1.0) * 0.65).clamp(0.08, 1.0)
            } else {
                cfg.paper.roughness_amp
            },
            side_cohesion_sign: if tilt_mag > 0.08 {
                let lat_tilt = pt.tilt_x * nx_m + pt.tilt_y * ny_m;
                if lat_tilt >= 0.0 {
                    1.0
                } else {
                    -1.0
                }
            } else if curve_k > 0.10 {
                -cent_out_sign
            } else if is_kubi_brush || (is_dry_zone && splay_boost > 0.18) {
                if (cfg.seed & 1) == 0 {
                    1.0
                } else {
                    -1.0
                }
            } else {
                0.0
            },
        }));
    };

    if points.len() == 1 {
        stamp_step(
            p0,
            init_dir,
            init_dir,
            0.0,
            1.0,
            1.0,
            0.0,
            16.0,
            0.0,
            &mut state,
            reservoir,
            &mut prepared_stamps,
            &mut any_crisp_tip,
        );
    } else {
        let mut cum_arc = Vec::with_capacity(points.len());
        cum_arc.push(0.0f32);
        for w in points.windows(2) {
            let d = ((w[1].x - w[0].x).powi(2) + (w[1].y - w[0].y).powi(2)).sqrt();
            cum_arc.push(*cum_arc.last().unwrap() + d);
        }
        let curv_win_px = (cfg.profile.belly_radius_px * 0.75).clamp(8.0, 24.0);
        for seg_idx in 0..points.len() - 1 {
            let a = points[seg_idx];
            let b = points[seg_idx + 1];
            let (seg_signed_turn, win_turn_cos) = if points.len() >= 3 {
                let s_mid = cum_arc[seg_idx];
                let mut i_prev = seg_idx;
                while i_prev > 0 && (s_mid - cum_arc[i_prev]) < curv_win_px {
                    i_prev -= 1;
                }
                let mut i_next = (seg_idx + 1).min(points.len() - 1);
                while i_next + 1 < points.len() && (cum_arc[i_next] - s_mid) < curv_win_px {
                    i_next += 1;
                }
                let p_prev = points[i_prev];
                let p_mid = a;
                let p_next = points[i_next];
                let d1x = p_mid.x - p_prev.x;
                let d1y = p_mid.y - p_prev.y;
                let d2x = p_next.x - p_mid.x;
                let d2y = p_next.y - p_mid.y;
                let l1 = (d1x * d1x + d1y * d1y).sqrt();
                let l2 = (d2x * d2x + d2y * d2y).sqrt();
                if l1 > 1e-3 && l2 > 1e-3 {
                    let inv_l12 = 1.0 / (l1 * l2);
                    (
                        (d1x * d2y - d1y * d2x) * inv_l12,
                        ((d1x * d2x + d1y * d2y) * inv_l12).clamp(-1.0, 1.0),
                    )
                } else {
                    (0.0, 1.0)
                }
            } else {
                (0.0, 1.0)
            };
            let dx = b.x - a.x;
            let dy = b.y - a.y;
            let seg_len = (dx * dx + dy * dy).sqrt();
            let cur_dir = if seg_len > 1e-4 {
                [dx / seg_len, dy / seg_len]
            } else {
                prev_dir
            };
            let turn_cos = (prev_dir[0] * cur_dir[0] + prev_dir[1] * cur_dir[1]).clamp(-1.0, 1.0);
            let r_a = a
                .width_left
                .zip(a.width_right)
                .map(|(l, r)| (l + r) * 0.5)
                .or_else(|| a.width.map(|w| w * 0.5))
                .unwrap_or(cfg.profile.belly_radius_px);
            let r_b = b
                .width_left
                .zip(b.width_right)
                .map(|(l, r)| (l + r) * 0.5)
                .or_else(|| b.width.map(|w| w * 0.5))
                .unwrap_or(cfg.profile.belly_radius_px);
            let r_min = r_a.min(r_b);
            let p_scale_a = (0.22 + 0.78 * a.pressure.clamp(0.05, 1.0))
                * (1.0 - 0.62 * a.z.unwrap_or(0.28).clamp(0.0, 1.0)).clamp(0.18, 1.0);
            let p_scale_b = (0.22 + 0.78 * b.pressure.clamp(0.05, 1.0))
                * (1.0 - 0.62 * b.z.unwrap_or(0.28).clamp(0.0, 1.0)).clamp(0.18, 1.0);
            let eff_r_min = (r_a * p_scale_a).min(r_b * p_scale_b).min(r_min);
            let dw_seg = (r_b - r_a).abs();
            let is_calligraphy_stroke = cfg.crisp_tip_edge > 0.01
                || cfg.entry_style != EntryStyle::default()
                || cfg.exit_style != ExitStyle::default();
            let mut ds = if eff_r_min <= 1.8 {
                // V11.0：细锋出尾与游丝牵丝亚像素连续微步（≤0.24px），彻底消除撇/悬针/提末端点阵虚线
                0.24
            } else if is_calligraphy_stroke {
                // V12.6 性能优化 + 连续扫掠包络：保持 <= 0.14 * radius（上限 1.35px），零鱼鳞纹且大字减少 ~45% 冗余盖章
                (eff_r_min * 0.14).clamp(0.25, 1.35)
            } else if r_a < 3.0 {
                (r_a * 0.14).clamp(0.35, 1.5)
            } else if cfg.cun_ca.style != CunCaStyle::None
                || (reservoir.water_load >= 0.70
                    && cfg.side_ink_gradient <= 0.01
                    && !cfg.symmetric_wash)
            {
                // 高水破墨羽状墨丝与皴擦肌理保持 3.2px 步距上限，确保边缘纤维精度
                (r_a * 0.22).clamp(0.65, 3.2)
            } else if cfg.profile.hair_kind == BrushHairKind::KuBi || cfg.splay_boost >= 0.25 {
                // 枯笔飞白连续拖丝加密步距（<=1.45px），杜绝急弯收尾崩碎成稀疏孤点
                (eff_r_min * 0.18).clamp(0.32, 1.45)
            } else if cfg.split_channel_depth.unwrap_or(0.0) > 0.10
                || (cfg.profile.belly_radius_px >= 24.0 && cfg.splay_boost >= 0.72)
            {
                // 大笔深劈叉横扫笔带加密步距（<=2.6px），确保压薄笔带连续不断点且不涂死束间白缝
                (r_a * 0.10).clamp(0.65, 2.6)
            } else {
                // V12.7 大笔写意/侧锋/平涂渲染步距：保持 <= 0.22 * radius（上限 7.2px），大笔渲染提速近 2x
                (r_a * 0.22).clamp(0.65, 7.2)
            };
            if is_perp_mode && nib_ar_cfg < 0.35 {
                // V4.9 P0-1：卧笔扁平横扫沿薄边方向限步，防止大弯弧外侧出现锯齿缺口
                ds = ds.min((r_min * nib_ar_cfg.max(0.14) * 0.65).clamp(0.70, 2.2));
            }
            if cfg.paper_bite.is_some_and(|v| v <= 0.08) && cfg.splay_boost <= 0.08 {
                // 低/零咬纸饱墨润边加密盖章步距（≤1.5px），彻底消除椭圆包络波浪锯齿
                ds = ds.min((eff_r_min * 0.12).clamp(0.25, 1.5));
            }
            if turn_cos < 0.86
                || dw_seg > 1.8
                || (a.pressure.min(b.pressure) < 0.42
                    && (cfg.profile.hair_kind == BrushHairKind::KuBi || cfg.splay_boost >= 0.25))
            {
                // 高曲率急转、大压差铺毫或枯笔轻提甩尾动态加密步长（≤0.72px），杜绝拐点白缝与尾段断点
                ds = ds.min((eff_r_min * 0.12).clamp(0.32, 0.72));
            }
            let steps = (libm::ceilf(seg_len / ds) as usize).max(1);
            let sub_len = seg_len / steps as f32;

            for s in 0..steps {
                let t = s as f32 / steps as f32;
                let pt = StrokeSamplePoint {
                    x: a.x + dx * t,
                    y: a.y + dy * t,
                    pressure: a.pressure + (b.pressure - a.pressure) * t,
                    tilt_x: a.tilt_x + (b.tilt_x - a.tilt_x) * t,
                    tilt_y: a.tilt_y + (b.tilt_y - a.tilt_y) * t,
                    width: lerp_opt(a.width, b.width, t),
                    width_left: lerp_opt(a.width_left, b.width_left, t),
                    width_right: lerp_opt(a.width_right, b.width_right, t),
                    nib_angle_deg: lerp_angle_deg_opt(a.nib_angle_deg, b.nib_angle_deg, t),
                    dwell: a.dwell + (b.dwell - a.dwell) * t,
                    time_ms: lerp_opt(a.time_ms, b.time_ms, t),
                    dwell_ms: lerp_opt(a.dwell_ms, b.dwell_ms, t),
                    z: lerp_opt(a.z, b.z, t),
                    roll_deg: lerp_angle_deg_opt(a.roll_deg, b.roll_deg, t),
                    nib_ar: lerp_opt(a.nib_ar, b.nib_ar, t),
                    tilt_angle_deg: lerp_angle_deg_opt(a.tilt_angle_deg, b.tilt_angle_deg, t),
                };
                let tc = if s == 0 { turn_cos } else { 1.0 };
                let pdir = if s == 0 { prev_dir } else { cur_dir };
                let sub_dt_ms = match (a.time_ms, b.time_ms) {
                    (Some(t0), Some(t1)) if t1 > t0 + 1e-4 => (t1 - t0) / steps as f32,
                    _ => 16.0,
                };
                // 跨折点连续切线/毛束相位平滑旋腕（排除方折刀刻折角），消除折线拐点分段直条拼缝、三角白口与交叉叠栅
                let allow_corner_blend = (cfg.side_ink_gradient > 0.01 && !is_calligraphy_stroke)
                    || (cfg.corner_style != CornerStyle::SquareChisel
                        && cfg.entry_style != EntryStyle::QieFeng
                        && (turn_cos > 0.15
                            || cfg.profile.hair_kind == BrushHairKind::KuBi
                            || cfg.splay_boost >= 0.15
                            || reservoir.water_load < 0.40
                            || !is_calligraphy_stroke));
                let eff_dir = if allow_corner_blend {
                    let blend_dist = if cfg.side_ink_gradient > 0.01 {
                        (r_a.max(r_b) * 1.25).clamp(14.0, 96.0).min(seg_len * 0.48)
                    } else {
                        (r_a.max(r_b) * 1.35).clamp(10.0, 56.0).min(seg_len * 0.48)
                    };
                    let dist_from_start = s as f32 * sub_len;
                    let dist_to_end = (steps - s) as f32 * sub_len;
                    if dist_from_start < blend_dist && seg_idx > 0 && turn_cos > -0.55 {
                        let raw_u = (dist_from_start / blend_dist).clamp(0.0, 1.0);
                        let u = 0.5 + 0.5 * (raw_u * raw_u * (3.0 - 2.0 * raw_u));
                        let bx = prev_dir[0] + (cur_dir[0] - prev_dir[0]) * u;
                        let by = prev_dir[1] + (cur_dir[1] - prev_dir[1]) * u;
                        let bl = (bx * bx + by * by).sqrt();
                        if bl > 1e-4 {
                            [bx / bl, by / bl]
                        } else {
                            cur_dir
                        }
                    } else if dist_to_end < blend_dist && seg_idx + 2 < points.len() {
                        let c = points[seg_idx + 2];
                        let ndx = c.x - b.x;
                        let ndy = c.y - b.y;
                        let nlen = (ndx * ndx + ndy * ndy).sqrt();
                        if nlen > 1e-4 {
                            let ndir = [ndx / nlen, ndy / nlen];
                            if cur_dir[0] * ndir[0] + cur_dir[1] * ndir[1] > -0.55 {
                                let raw_u = 1.0 - (dist_to_end / blend_dist).clamp(0.0, 1.0);
                                let u = 0.5 * (raw_u * raw_u * (3.0 - 2.0 * raw_u));
                                let bx = cur_dir[0] + (ndir[0] - cur_dir[0]) * u;
                                let by = cur_dir[1] + (ndir[1] - cur_dir[1]) * u;
                                let bl = (bx * bx + by * by).sqrt();
                                if bl > 1e-4 {
                                    [bx / bl, by / bl]
                                } else {
                                    cur_dir
                                }
                            } else {
                                cur_dir
                            }
                        } else {
                            cur_dir
                        }
                    } else {
                        cur_dir
                    }
                } else {
                    cur_dir
                };
                stamp_step(
                    pt,
                    eff_dir,
                    pdir,
                    sub_len,
                    tc,
                    win_turn_cos,
                    travel_px,
                    sub_dt_ms,
                    seg_signed_turn,
                    &mut state,
                    reservoir,
                    &mut prepared_stamps,
                    &mut any_crisp_tip,
                );
                travel_px += sub_len;
                step_counter = step_counter.wrapping_add(1);
            }
            prev_dir = cur_dir;
        }
        let last = *points.last().unwrap();
        stamp_step(
            last,
            prev_dir,
            prev_dir,
            0.0,
            1.0,
            1.0,
            travel_px,
            16.0,
            0.0,
            &mut state,
            reservoir,
            &mut prepared_stamps,
            &mut any_crisp_tip,
        );
    }

    let rough = cfg.paper.roughness_amp.clamp(0.0, 0.5);
    let bite_opt = cfg.paper_bite.unwrap_or(0.0).clamp(0.0, 1.0);
    let do_post_bite = rough > 0.04 || bite_opt > 0.04 || cfg.trim_wet_merge_halo;
    let wet_bite_att = if !cun_ca_enabled && cfg.paper_bite.is_none() {
        1.0 - smoothstep(0.52, 0.92, init_water_load) * 0.58
    } else {
        1.0
    };
    let low_paper_bite = cfg.paper_bite.is_some_and(|v| v <= 0.08);
    let large_wet_belly_att = if !cun_ca_enabled
        && cfg.splay_boost < 0.20
        && low_paper_bite
        && cfg.profile.belly_radius_px > 16.0
        && init_water_load > 0.28
    {
        1.0 - 0.72
            * smoothstep(0.28, 0.52, init_water_load)
            * smoothstep(16.0, 36.0, cfg.profile.belly_radius_px)
    } else if !cun_ca_enabled
        && cfg.paper_bite.is_none()
        && cfg.splay_boost < 0.20
        && cfg.profile.belly_radius_px > 24.0
        && init_water_load > 0.52
    {
        1.0 - 0.34
            * smoothstep(0.52, 0.76, init_water_load)
            * smoothstep(24.0, 48.0, cfg.profile.belly_radius_px)
    } else {
        1.0
    };
    let bite_amp = if let Some(pb) = cfg.paper_bite {
        let pb_c = pb.clamp(0.0, 1.0);
        if pb_c <= 0.03 {
            0.0
        } else if pb_c <= 0.12 {
            // 显式低咬纸（0.03..0.12）：按 paper_bite 连续平滑过渡，不被基底 rough 强行抬高咬出锯齿
            (pb_c * 0.34 * smoothstep(0.03, 0.12, pb_c)) * large_wet_belly_att
        } else {
            ((rough * 0.22 * wet_bite_att).max(pb_c * 0.34)) * large_wet_belly_att
        }
    } else {
        (rough * 0.22 * wet_bite_att) * large_wet_belly_att
    };
    if !prepared_stamps.is_empty() {
        let mut dens_sum = 0.0f32;
        let mut dens_cnt = 0usize;
        for ps in &prepared_stamps {
            match ps {
                PreparedStamp::Full(s) => {
                    dens_sum += s.eff_ink_density * s.tip_ink.max(s.eff_belly_ink);
                    dens_cnt += 1;
                }
                PreparedStamp::Hairline(s) => {
                    dens_sum += s.h_ink;
                    dens_cnt += 1;
                }
            }
        }
        if dens_cnt > 0 {
            buf.effective_ink_density = dens_sum / dens_cnt as f32;
        }
    }

    let rw = buf.rect.width();
    let rh = buf.rect.height();
    if rw > 0 && rh > 0 && !prepared_stamps.is_empty() {
        if any_crisp_tip {
            buf.edge_barrier.resize(rw * rh, 0.0);
        }
        let ctx = StrokeBandCtx {
            cfg,
            p0_x: p0.x,
            p0_y: p0.y,
            entry_cut_n,
            sym_wash,
            cun_ca_enabled,
            cun_ca_rough,
            cun_ca_fade,
            cun_ca_fade_str,
            aged_warmth,
            is_calligraphy_mode,
            x0_rect: buf.rect.x0,
            y0_rect: buf.rect.y0,
            rw,
            do_post_bite,
            bite_amp,
            init_water_load,
            low_paper_bite,
        };
        const BAND_H: usize = 32;
        let band_stride = BAND_H * rw;
        let mut bands: Vec<BandSlices<'_>> = Vec::with_capacity(rh.div_ceil(BAND_H));
        let mut cov_it = buf.coverage.chunks_mut(band_stride);
        let mut mass_it = buf.pigment_mass.chunks_mut(band_stride);
        let mut water_it = buf.water.chunks_mut(band_stride);
        let mut r_it = buf.pigment_r.chunks_mut(band_stride);
        let mut g_it = buf.pigment_g.chunks_mut(band_stride);
        let mut b_it = buf.pigment_b.chunks_mut(band_stride);
        let mut eb_it = if any_crisp_tip {
            Some(buf.edge_barrier.chunks_mut(band_stride))
        } else {
            None
        };
        let mut by_start = 0usize;
        while let (Some(cov), Some(mass), Some(water), Some(pr), Some(pg), Some(pb)) = (
            cov_it.next(),
            mass_it.next(),
            water_it.next(),
            r_it.next(),
            g_it.next(),
            b_it.next(),
        ) {
            let band_rows = cov.len() / rw;
            let eb = eb_it.as_mut().and_then(|it| it.next());
            bands.push(BandSlices {
                by_start,
                band_rows,
                coverage: cov,
                pigment_mass: mass,
                water,
                pigment_r: pr,
                pigment_g: pg,
                pigment_b: pb,
                edge_barrier: eb,
            });
            by_start += band_rows;
        }

        let any_wrote_barrier = {
            #[cfg(feature = "parallel")]
            {
                if bands.len() >= 2 && rw * rh >= 16_384 && prepared_stamps.len() >= 8 {
                    use rayon::prelude::*;
                    bands
                        .into_par_iter()
                        .map(|band| rasterize_stamps_band(&ctx, &prepared_stamps, band))
                        .reduce(|| false, |a, b| a || b)
                } else {
                    bands.into_iter().fold(false, |acc, band| {
                        acc | rasterize_stamps_band(&ctx, &prepared_stamps, band)
                    })
                }
            }
            #[cfg(not(feature = "parallel"))]
            {
                bands.into_iter().fold(false, |acc, band| {
                    acc | rasterize_stamps_band(&ctx, &prepared_stamps, band)
                })
            }
        };

        if any_crisp_tip {
            if any_wrote_barrier {
                buf.has_edge_barrier = true;
            } else {
                buf.edge_barrier.clear();
            }
        }
    }

    if cfg.stroke_carryover {
        if let Some(last) = points.last() {
            reservoir.carryover.tip_torsion = (state.tip_torsion * 0.72).clamp(-0.85, 0.85);
            reservoir.carryover.last_end_pos = [last.x, last.y];
            reservoir.carryover.last_dir = prev_dir;
            reservoir.carryover.valid = true;
        }
    }
    let _ = step_counter;
    buf
}

/// V6.5 6-DoF 运笔物理遥测与毫性诊断摘要（微秒级无光栅化评估，用于实时笔锋 HUD 与飞白预判）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrokeTelemetry {
    /// 识别出的传统毛笔毫性分类
    pub hair_kind: BrushHairKind,
    /// 毫性回弹速度（0.1..1.0）
    pub rebound_speed: f32,
    /// 毫性蓄水容量倍率
    pub water_capacity_mul: f32,
    /// 笔锋锐度（0.2..1.0）
    pub tip_sharpness: f32,
    /// 有效轨迹采样点数
    pub point_count: usize,
    /// 轨迹总弧长（px）
    pub arc_length_px: f32,
    /// 平均压感（结合声明式 pressure_curve）
    pub mean_pressure: f32,
    /// 峰值压感
    pub peak_pressure: f32,
    /// 提按动态范围（peak - min）
    pub pressure_dynamic_range: f32,
    /// 是否包含有效递增时间戳
    pub has_time_ms: bool,
    /// 平均行笔速度（px/ms，若无时间戳则按隐含基准估算）
    pub mean_speed_px_per_ms: f32,
    /// 峰值行笔速度（px/ms）
    pub peak_speed_px_per_ms: f32,
    /// 平均 3D 提笔高度 z（0=重按贴纸，1=悬空离纸）
    pub mean_z: f32,
    /// 最低 3D 提笔高度 z
    pub min_z: f32,
    /// 悬空离纸点占比（z >= 0.995）
    pub airborne_ratio: f32,
    /// 捻管调锋累计最大笔杆旋转跨度（度）
    pub max_roll_delta_deg: f32,
    /// 驻笔蓄墨总停顿时长（ms）
    pub total_dwell_ms: f32,
    /// 预估飞白触发概率（0.0..=1.0，综合行笔速度、轻提压感与毫性散锋阈值）
    pub estimated_feibai_risk: f32,
}

/// V6.5 计算一条 6-DoF 书法运笔轨迹的物理遥测摘要（零像素光栅化开销）。
pub fn analyze_stroke_telemetry(
    points: &[StrokeSamplePoint],
    brush_name: &str,
    size_px: f32,
    pressure_curve: Option<&StrokeCurve>,
    speed_curve: Option<&StrokeCurve>,
) -> StrokeTelemetry {
    let profile = BristleProfile::for_brush(brush_name, size_px);
    if points.is_empty() {
        return StrokeTelemetry {
            hair_kind: profile.hair_kind,
            rebound_speed: profile.rebound_speed,
            water_capacity_mul: profile.water_capacity_mul,
            tip_sharpness: profile.tip_sharpness,
            point_count: 0,
            arc_length_px: 0.0,
            mean_pressure: 0.0,
            peak_pressure: 0.0,
            pressure_dynamic_range: 0.0,
            has_time_ms: false,
            mean_speed_px_per_ms: 0.0,
            peak_speed_px_per_ms: 0.0,
            mean_z: 1.0,
            min_z: 1.0,
            airborne_ratio: 0.0,
            max_roll_delta_deg: 0.0,
            total_dwell_ms: 0.0,
            estimated_feibai_risk: 0.0,
        };
    }

    let n = points.len();
    let mut arc_len = 0.0f32;
    let mut has_time = false;
    let mut speed_sum = 0.0f32;
    let mut speed_cnt = 0usize;
    let mut peak_speed = 0.0f32;

    for i in 1..n {
        let dx = points[i].x - points[i - 1].x;
        let dy = points[i].y - points[i - 1].y;
        let seg = libm::sqrtf(dx * dx + dy * dy);
        arc_len += seg;
        let u = i as f32 / (n - 1).max(1) as f32;
        let sc_mul = speed_curve.map_or(1.0, |c| c.sample(u));
        if let (Some(t0), Some(t1)) = (points[i - 1].time_ms, points[i].time_ms) {
            if t1 > t0 + 0.05 {
                has_time = true;
                let v = (seg / (t1 - t0)) * sc_mul;
                speed_sum += v;
                speed_cnt += 1;
                if v > peak_speed {
                    peak_speed = v;
                }
            }
        } else {
            // 无显式时间戳时以 16ms/段 基准结合 speed_curve 估算
            let v = (seg / 16.0) * sc_mul;
            speed_sum += v;
            speed_cnt += 1;
            if v > peak_speed {
                peak_speed = v;
            }
        }
    }

    let mut p_sum = 0.0f32;
    let mut p_min = 1.0f32;
    let mut p_max = 0.0f32;
    let mut z_sum = 0.0f32;
    let mut z_min = 1.5f32;
    let mut airborne = 0usize;
    let mut roll_min = f32::INFINITY;
    let mut roll_max = f32::NEG_INFINITY;
    let mut total_dwell_ms = 0.0f32;

    for (i, pt) in points.iter().enumerate() {
        let u = if n > 1 {
            i as f32 / (n - 1) as f32
        } else {
            0.0
        };
        let pc_mul = pressure_curve.map_or(1.0, |c| c.sample(u));
        let eff_p = (pt.pressure.clamp(0.04, 1.0) * pc_mul).clamp(0.04, 1.0);
        p_sum += eff_p;
        p_min = p_min.min(eff_p);
        p_max = p_max.max(eff_p);

        let z_val = match pt.z {
            Some(zv) => zv.clamp(0.0, 1.5),
            None => (1.0 - libm::powf(eff_p, 0.85)).clamp(0.0, 1.0),
        };
        z_sum += z_val;
        z_min = z_min.min(z_val);
        if pt.z.is_some() && z_val >= 0.995 {
            airborne += 1;
        }
        if let Some(r) = pt.roll_deg {
            roll_min = roll_min.min(r);
            roll_max = roll_max.max(r);
        }
        if let Some(ms) = pt.dwell_ms {
            if ms > 0.0 {
                total_dwell_ms += ms.min(2000.0);
            }
        }
    }

    let mean_p = p_sum / n as f32;
    let mean_z = z_sum / n as f32;
    let mean_speed = if speed_cnt > 0 {
        speed_sum / speed_cnt as f32
    } else {
        0.0
    };
    let max_roll_delta_deg = if roll_min.is_finite() && roll_max.is_finite() {
        (roll_max - roll_min).abs()
    } else {
        0.0
    };
    let speed_factor = smoothstep(0.45, 2.2, peak_speed.max(mean_speed));
    let lift_factor = (1.0 - mean_p).clamp(0.0, 1.0);
    let hair_dry_bias = (1.0 - profile.water_capacity_mul * 0.42).clamp(0.15, 0.90);
    let estimated_feibai_risk =
        (speed_factor * 0.55 + lift_factor * 0.30 + hair_dry_bias * 0.25 - 0.12).clamp(0.0, 1.0);

    StrokeTelemetry {
        hair_kind: profile.hair_kind,
        rebound_speed: profile.rebound_speed,
        water_capacity_mul: profile.water_capacity_mul,
        tip_sharpness: profile.tip_sharpness,
        point_count: n,
        arc_length_px: arc_len,
        mean_pressure: mean_p,
        peak_pressure: p_max,
        pressure_dynamic_range: (p_max - p_min).max(0.0),
        has_time_ms: has_time,
        mean_speed_px_per_ms: mean_speed,
        peak_speed_px_per_ms: peak_speed,
        mean_z,
        min_z: z_min,
        airborne_ratio: airborne as f32 / n as f32,
        max_roll_delta_deg,
        total_dwell_ms,
        estimated_feibai_risk,
    }
}

impl BristleProfile {
    /// 由 `callig-ir/2.1` 连续物理毫性向量构造 3D 弹性笔毫配置（保留基础尺寸与几何比例）。
    pub fn from_continuous_ir(
        base_brush_name: &str,
        size_px: f32,
        ir: &crate::callig_fit_ir::ContinuousBristleIr,
    ) -> Self {
        let mut p = Self::for_brush(base_brush_name, size_px);
        p.stiffness = ir.stiffness.value.clamp(0.12, 0.96);
        p.rebound_speed = ir.rebound_speed.value.clamp(0.15, 0.98);
        p.split_threshold = ir.split_threshold.value.clamp(0.15, 0.70);
        p.water_capacity_mul = ir.water_capacity_mul.value.clamp(0.50, 1.95);
        p.tip_sharpness = ir.tip_sharpness.value.clamp(0.25, 0.98);
        p
    }
}

/// 将 `TipMicroContourIr` 与 `CornerPivotMicroAction` 逆映射为物理三维运笔微动作序列
/// （露锋斜切 / 藏锋逆入 → 折前微提暗过 → 折肩斜顿驻笔 → 悬针掠起 / 护尾回锋）。
pub fn expand_stroke_with_micro_actions(
    base_pts: &[StrokeSamplePoint],
    entry_tip: Option<&crate::callig_fit_ir::TipMicroContourIr>,
    exit_tip: Option<&crate::callig_fit_ir::TipMicroContourIr>,
    pivots: &[crate::callig_fit_ir::CornerPivotMicroAction],
    px_per_em: f32,
) -> Vec<StrokeSamplePoint> {
    if base_pts.len() < 2 {
        return base_pts.to_vec();
    }
    let norm_dir = |dx: f32, dy: f32| -> (f32, f32) {
        let l = dx.hypot(dy);
        if l > 1e-4 {
            (dx / l, dy / l)
        } else {
            (1.0, 0.0)
        }
    };

    let mut out = Vec::with_capacity(base_pts.len() + 6 + pivots.len() * 2);

    // 1. 起笔微动作物理合成
    if let Some(tip) = entry_tip {
        let p0 = &base_pts[0];
        let p1 = &base_pts[1];
        let (tx, ty) = norm_dir(p1.x - p0.x, p1.y - p0.y);
        let (nx, ny) = (-ty, tx);
        let w_neck = 0.5 * (p0.width_left.unwrap_or(2.0) + p0.width_right.unwrap_or(2.0)).max(1.0);
        let prot_px = (tip.protrusion_em * px_per_em).clamp(0.0, w_neck * 2.5);
        if prot_px > 0.35 {
            let t0 = p0.time_ms.unwrap_or(25.0);
            if tip.apex_sharpness >= 0.45 {
                let lat = tip.apex_lateral_offset.clamp(-1.0, 1.0) * w_neck;
                let mut lead = *p0;
                lead.x = p0.x - tx * prot_px + nx * lat;
                lead.y = p0.y - ty * prot_px + ny * lat;
                let z_v = (0.90 - 0.16 * tip.bevel_flatness.clamp(0.0, 1.0)).clamp(0.45, 0.94);
                lead.z = Some(z_v);
                lead.pressure = (1.0 - z_v).clamp(0.08, 0.65);
                let w_lead = (w_neck * (0.14 + 0.52 * tip.bevel_flatness.clamp(0.0, 1.0))).max(0.5);
                lead.width_left = Some(w_lead);
                lead.width_right = Some(w_lead);
                lead.nib_angle_deg = Some(ty.atan2(tx).to_degrees() + tip.cut_angle_deg);
                lead.dwell_ms = Some(2.0);
                lead.time_ms = Some((t0 - 14.0).max(0.0));
                out.push(lead);
            } else {
                // 藏锋逆入短回折
                let mut rev = *p0;
                rev.x = p0.x + tx * (0.35 * w_neck);
                rev.y = p0.y + ty * (0.35 * w_neck);
                rev.z = Some(0.76);
                rev.pressure = 0.24;
                let w_rev = (0.32 * w_neck).max(0.5);
                rev.width_left = Some(w_rev);
                rev.width_right = Some(w_rev);
                rev.dwell_ms = Some(4.0);
                rev.time_ms = Some((t0 - 20.0).max(0.0));
                out.push(rev);
            }
        }
    }

    // 2. 主干行笔 + 折笔提顿耸肩微动作
    let mut total_len = 0.0_f32;
    for w in base_pts.windows(2) {
        total_len += (w[1].x - w[0].x).hypot(w[1].y - w[0].y);
    }
    let mut acc_len = 0.0_f32;
    let match_tol = 0.55 / (base_pts.len() as f32).max(2.0);
    for i in 0..base_pts.len() {
        if i > 0 {
            acc_len += (base_pts[i].x - base_pts[i - 1].x).hypot(base_pts[i].y - base_pts[i - 1].y);
        }
        let s_norm = if total_len > 1e-4 {
            acc_len / total_len
        } else {
            0.0
        };
        if i > 0 && i + 1 < base_pts.len() {
            if let Some(pv) = pivots
                .iter()
                .find(|p| (p.s_norm - s_norm).abs() <= match_tol)
            {
                let cur = &base_pts[i];
                let lift_dz = pv.lift_dip_delta_z.unwrap_or(pv.lift_dz).clamp(0.0, 0.65);
                let ridge_off = pv.outer_ridge_offset_em.unwrap_or([0.0, 0.0]);
                let rx = ridge_off[0] * px_per_em;
                let ry = ridge_off[1] * px_per_em;
                let cur_z = cur.z.unwrap_or(1.0 - cur.pressure);
                let cur_t = cur.time_ms.unwrap_or(i as f32 * 16.0);
                if lift_dz > 0.10 || rx.hypot(ry) > 0.4 {
                    let mut pre_lift = *cur;
                    let lz = (cur_z + lift_dz).clamp(0.08, 0.90);
                    pre_lift.z = Some(lz);
                    pre_lift.pressure = (1.0 - lz).clamp(0.10, 0.92);
                    pre_lift.time_ms = Some((cur_t - 6.0).max(0.0));
                    out.push(pre_lift);

                    let mut shoulder = *cur;
                    shoulder.x += 0.50 * rx;
                    shoulder.y += 0.50 * ry;
                    let sz = (cur_z - 0.10).clamp(0.04, 0.85);
                    shoulder.z = Some(sz);
                    shoulder.pressure = (1.0 - sz).clamp(0.15, 1.0);
                    shoulder.dwell_ms =
                        Some(pv.pivot_dwell_ms.unwrap_or(pv.dwell_s * 1000.0).max(0.0));
                    out.push(shoulder);
                }
            }
        }
        out.push(base_pts[i]);
    }

    // 3. 收笔微动作物理合成
    if let Some(tip) = exit_tip {
        let pn = base_pts.last().unwrap();
        let p_prev = &base_pts[base_pts.len() - 2];
        let (tx, ty) = norm_dir(pn.x - p_prev.x, pn.y - p_prev.y);
        let (nx, ny) = (-ty, tx);
        let w_neck = 0.5 * (pn.width_left.unwrap_or(2.0) + pn.width_right.unwrap_or(2.0)).max(1.0);
        let prot_px = (tip.protrusion_em * px_per_em).clamp(0.0, w_neck * 2.5);
        if prot_px > 0.35 {
            let tn = pn.time_ms.unwrap_or((base_pts.len() as f32) * 16.0);
            if tip.apex_sharpness >= 0.45 {
                let lat = tip.apex_lateral_offset.clamp(-1.0, 1.0) * w_neck;
                let mut tail = *pn;
                tail.x = pn.x + tx * prot_px + nx * lat;
                tail.y = pn.y + ty * prot_px + ny * lat;
                tail.z = Some(0.92);
                tail.pressure = 0.08;
                let w_tail = (w_neck * (0.08 + 0.42 * tip.bevel_flatness.clamp(0.0, 1.0))).max(0.5);
                tail.width_left = Some(w_tail);
                tail.width_right = Some(w_tail);
                tail.nib_angle_deg = Some(ty.atan2(tx).to_degrees() + tip.cut_angle_deg);
                tail.dwell_ms = Some(0.0);
                tail.time_ms = Some(tn + (16.0 * (prot_px / w_neck.max(1.0))).clamp(6.0, 42.0));
                out.push(tail);
            } else {
                let mut ret = *pn;
                ret.x = pn.x - tx * (0.32 * w_neck);
                ret.y = pn.y - ty * (0.32 * w_neck);
                ret.z = Some(0.84);
                ret.pressure = 0.16;
                let w_ret = (0.26 * w_neck).max(0.5);
                ret.width_left = Some(w_ret);
                ret.width_right = Some(w_ret);
                ret.dwell_ms = Some(6.0);
                ret.time_ms = Some(tn + 16.0);
                out.push(ret);
            }
        }
    }

    // 保证全局 time_ms 严格单调非减
    let mut prev_t = out[0].time_ms.unwrap_or(0.0);
    for pt in out.iter_mut().skip(1) {
        if let Some(t) = pt.time_ms {
            if t < prev_t + 0.5 {
                let nt = prev_t + 0.5;
                pt.time_ms = Some(nt);
                prev_t = nt;
            } else {
                prev_t = t;
            }
        }
    }
    out
}
