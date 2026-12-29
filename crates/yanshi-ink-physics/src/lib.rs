//! `yanshi-ink-physics`：稀疏 64×64 瓦片确定性国画水墨物理引擎 V4.4。
//!
//! 统一供 `yanshi-server`、`yanshi-timelapse` 与 `yanshi-wasm` 复用：
//! 1. `bristle3d`：3D 弹性笔毫束力学、侧锋扁笔非对称足迹、顿笔关节与弹力样条；
//! 2. `two_phase_fluid`：水—烟双相毛细渗流、笔锋锁边阻尼、湿墨同浓度融合上限与瓦片回收；
//! 3. `xuan_substrate`：无网格非正交宣纸 3D 纤维微地形 + 增量 Delta 导出；
//! 4. `reservoir`：有状态笔肚蓄墨—耗墨—蘸墨状态机；
//! 5. `pigment_alum`：矿物质颜料凹谷沉降（Granulation）与胶矾留白阻流掩码。

pub mod bristle3d;
pub mod callig_fit;
pub mod callig_fit_ir;
pub mod callig_fit_morph;
pub mod callig_fit_refine;
pub mod callig_fit_style;
pub use bristle3d::TipSide;
pub mod hanzi_skeleton;
pub mod master_grammar;
pub mod pigment_alum;
pub mod reservoir;
pub mod rhythm;
pub mod script_topology;
pub mod spectral_engine;
pub mod tile_field;
pub mod two_phase_fluid;
pub mod wash_patch;
pub mod xieyi_planner;
pub mod xuan_substrate;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};

use bristle3d::{
    rasterize_stroke_buffer, synthesize_qiansi_points, BristleProfile, BristleRasterConfig,
    CornerStyle, CunCaConfig, EdgeMode, EntryStyle, ExitStyle, InkLoadDirection, NibOrientation,
    StrokeCurve, StrokeSamplePoint,
};
use pigment_alum::{stamp_alum_rect, stamp_alum_stroke, PigmentPhysicsSpec};
use reservoir::{BrushReservoirState, BrushTipCarryover, DipInkParams};
use tile_field::{splitmix64, PixelRect};
use two_phase_fluid::{
    deposit_stroke_to_layer_tracked, deposit_stroke_to_layer_with_wet_physics,
    dry_layer_completely, hibernate_excess_fluid_tiles_protected, step_layer_fluid,
    step_layer_fluid_coupled, AdvectionMode, FluidStepParams,
};
use xuan_substrate::{
    InkGlueKind, LayerWetnessReport, LayerXuanState, PaperSubstrateSpec, XuanPaperKind,
};

/// 一次物理笔触提交的输入配置。
#[derive(Clone, Debug)]
pub struct InkStrokeRequest<'a> {
    pub layer_id: &'a str,
    pub atom_seq: u64,
    pub brush_name: &'a str,
    pub brush_slot: &'a str,
    pub size_px: f32,
    pub points: &'a [StrokeSamplePoint],
    /// 是否使用文档持久化的蓄墨器（`true` 时自动连续耗墨并更新蓄墨状态）。
    pub use_reservoir: bool,
    /// 非 `use_reservoir` 模式下的临时墨色与含水配置。
    pub fallback_tip_rgb: [u8; 3],
    pub fallback_belly_rgb: [u8; 3],
    pub fallback_tip_ink: f32,
    pub fallback_belly_ink: f32,
    pub fallback_water: f32,
    /// 颜料物理类型（如 `"pine_soot"`, `"shi_qing"`, `"hua_qing"`, `"hu_fen"`）。
    pub pigment_type: &'a str,
    /// 纸张类型。
    pub paper_kind: XuanPaperKind,
    /// 非对称笔肚羽化强度 `0.0..=1.0`。
    pub asymmetric_feather: f32,
    /// 破墨湿区边界门控（`nong_po_dan` / `dan_po_nong` 设为 `true`）。
    pub po_mo_wet_gate: bool,
    /// 落笔后立即推进的双相渗流步数（实时绘画推荐 `6..=10`，延时视频模式设为 `1`）。
    pub evolve_steps: usize,
    /// 起笔语义（藏锋/露锋，ENH-2）。
    pub entry_style: EntryStyle,
    /// 收笔语义（回锋/出锋，ENH-2）。
    pub exit_style: ExitStyle,
    /// 主动散锋开叉增强 `0.0..=1.0`（ENH-2）。
    pub splay_boost: f32,
    /// 跨笔双向平流模式（普通 / 撞水 / 撞粉，ENH-1）。
    pub advection_mode: AdvectionMode,
    /// 横向侧锋一笔浓淡方向（统一 V3 `ink_load.direction` 与 V4 `bristle3d`）。
    pub ink_load_direction: InkLoadDirection,
    /// V4.4 需求 1：笔锋侧毛细扩散锁边强度 `0.0..=1.0`（默认 `0.0`）。
    pub crisp_tip_edge: f32,
    /// V4.4 需求 2：侧锋扁笔纵横比 `0.25..=1.0`（默认 `1.0`）。
    pub nib_aspect_ratio: f32,
    /// 启用扁锋（`nib_aspect_ratio < 0.85`）时自动按纵横比补偿有效笔宽，并在急转折处向 0.85 平滑回弹。
    pub preserve_stroke_width: bool,
    /// V4.4 需求 2：笔触级独立笔锋方位角（度）。
    pub nib_angle_deg: Option<f32>,
    /// V4.4 需求 3：湿墨同浓度融合上限 `0.0..=1.0`（默认 `0.0`）。
    pub wet_overlap_ceiling: f32,
    /// V4.4 需求 4：折笔方折顿笔肩部强度 `0.0..=1.0`（默认 `0.0`）。
    pub corner_pivot_flare: f32,
    /// V4.4 需求 4：弹力曲线重采样张力 `0.0..=1.0`（默认 `0.0`）。
    pub spline_tension: f32,
    /// V4.4 需求 4：折角保持阈值（度，默认 `35.0`）。
    pub corner_angle_deg: f32,
    /// V4.4 水痕边线深浅覆盖（`None` 时沿用全局 `step_params.coffee_ring_strength`）。
    pub edge_darkening: Option<f32>,
    /// V4.4 破墨核保形强度（来自 `wet_ink.pomo_core_sharpness`，0..1，默认 0.0）。
    pub pomo_core_sharpness: f32,
    /// 破墨湿区毛细扩散半径（像素，0.0 表示自动；>0 按比例拓展湿区晕散并提升最小演进步数）。
    pub pomo_diffusion_radius_px: f32,
    /// 破墨湿区羽化柔和度（0..1，0.0 且开启 `po_mo_wet_gate` 时自动取 0.55，受 `1 - pomo_core_sharpness` 调制）。
    pub pomo_feather_softness: f32,
    /// 笔触边缘柔化度（0..1，扩大柔边羽化但不抹杀生宣纤维毛边）
    pub edge_soft: f32,
    /// 连续笔尾收锋宽比 `0.0..=1.0`（`0.0`=尖锋出，`0.85..1.0`=宽笔平提；`None` 沿用 `exit_style`）。
    pub tip_taper_ratio: Option<f32>,
    /// 连续起笔宽比 `0.0..=1.0`（`None` 沿用 `entry_style`）。
    pub entry_taper_ratio: Option<f32>,
    /// 提笔淡出长度占全笔比例 `0.0..=0.75`。
    pub lift_fade_length: Option<f32>,
    /// 提笔瞬间毛细微散宽度 `0.0..=1.0`。
    pub exit_feather_spread: Option<f32>,
    /// 实测纵向墨浓度曲线（`u ∈ [0,1]` 均匀采样，空切片时沿用 `longitudinal_ink_gradient`）。
    pub ink_curve: &'a [f32],
    /// 画布级湿接水压排斥强度 `0.0..=1.0`（湿墨落入尚湿区时交界自然留出浅亮过渡带，干后叠墨零排斥）。
    pub wet_repulsion: f32,
    /// 大笔动态分叉起势弧长阈值（0..0.95，`None` 时大笔自动 0.28）。
    pub split_onset_t: Option<f32>,
    /// 分叉笔束宽窄方差（0..1，默认 0.62；消除大笔等距平行耙子齿）。
    pub split_cluster_variance: f32,
    /// 大笔深劈叉通道深度（0..1，`None` 时 `size>=48px && splay_boost>=0.72` 自动启用）。
    pub split_channel_depth: Option<f32>,
    /// 大笔分叉渐进锥形过渡带宽（0.05..=0.50，`None` 默认 `0.22`）。
    pub split_transition_width: Option<f32>,
    /// 大笔分叉后各子毛束非平行扇形发散幅度（0.0..=1.0，默认 `0.18`）。
    pub split_fan_spread: f32,
    /// 独立平滑水渍锐边（backrun rim）强度（0.0..=1.0，`None` 默认沿用流体默认行为）。
    pub backrun_rim_strength: Option<f32>,
    /// 独立平滑水渍锐边带宽（像素，0.5..=4.0，`None` 默认 `1.5`）。
    pub backrun_rim_width_px: Option<f32>,
    /// 单笔两侧边缘软硬非对称度（`-1.0..=1.0`，默认 `0.0`，正负号沿用 `tip_side` 约定）。
    pub side_edge_asymmetry: f32,
    /// V4.5 含水量物理稀释墨色强度（`0.0..=1.0`，默认 `0.72`）。
    pub water_dilutes_ink: f32,
    /// V4.5 宣纸纤维有机咬边粗糙度（`0.0..=1.5`，默认 `1.0`）。
    pub fiber_edge_roughness: f32,
    /// V4.5 湿碰湿水线/回渗（backrun）强度（`0.0..=1.0`，默认 `0.35`）。
    pub backrun_strength: f32,
    /// Calligraphy V4.5：切锋入纸与方折翻锋倾角（度，默认 `45.0`）。
    pub entry_angle_deg: f32,
    /// Calligraphy V4.5：转折风格（`Round` / `SquareChisel` / `Auto`）。
    pub corner_style: CornerStyle,
    /// Calligraphy V4.5：书法纸墨咬合涩感（`None` 随纸性自动设定；`Some(0..=1)` 显式覆盖）。
    pub paper_bite: Option<f32>,
    /// V4.6 运笔速度动力学强度 `0.0..=1.0`（慢行涩进屋漏痕 / 疾扫轻提自动飞白）。
    pub speed_dynamics: f32,
    /// V4.6 三段蘸色笔根色 RGB（`None` 时退化为笔尖/笔肚两段蘸墨）。
    pub root_color: Option<[u8; 3]>,
    /// V4.6 墨胶与烟粒物理类型（松烟 / 油烟 / 宿墨 / 积墨）。
    pub ink_glue: InkGlueKind,
    /// V4.7 可调耗墨倍率（默认 1.0；< 1.0 如 0.2 适合大排刷/斗笔长距离扫地，0.0=不耗墨）。
    pub depletion_scale: f32,
    /// 可选连续 6 维物理毫性覆盖（`callig-ir/2.1` 闭环反演与 1:1 物理回放使用）。
    pub bristle_profile_override: Option<BristleProfile>,
    /// V4.7 蓄墨池容量倍率（默认 1.0；如 3.0 表示大排刷 3 倍蓄墨池容量）。
    pub reservoir_capacity: f32,
    /// V7.5 蓄墨底线保护（0.0..=0.85，默认 0.0 关闭；> 0 时有状态蓄墨耗墨不低于此底线，避免蘸墨末字发虚隐形）。
    pub ink_floor: f32,
    /// V4.7 显式涨枯阶段覆写（`saturated_run` / `rich_nong` / `thirsty_ke` / `dry_feibai`）。
    pub zhuang_ku_phase: Option<&'a str>,
    /// V4.7 跨层胶矾留白耦合：只读感知这些图层的胶矾防渗掩码（不修改源图层）。
    pub couple_alum_layers: &'a [&'a str],
    /// V4.7 跨层破墨湿度耦合：只读感知这些图层的湿润区域，使上层破墨自然渗入下层湿域（不修改源图层）。
    pub couple_wetness_layers: &'a [&'a str],
    /// V4.8 P1-1 离心飞白强度（0.0..=1.0，默认 0.0；kuangcao 预设默认 0.55）。
    pub centrifugal_splay: f32,
    /// V4.8 P1-3 画案微倾角流挂方向（度，默认 90.0 向下）与重力强度（0.0..=1.0，默认 0.0）。
    pub gravity_angle_deg: f32,
    pub gravity_strength: f32,
    /// V4.9 P0-1 扁笔随切线自动转锋模式（`Auto` / `Tangent` / `Perpendicular` / `Fixed`）。
    pub nib_orientation: NibOrientation,
    /// V4.9 P0-1 叠加在切线或垂直轴上的可选偏角（度，默认 0.0）。
    pub nib_offset_deg: f32,
    /// V4.9 P0-2a 对称无暗脊水膜模式（默认 `false`；当 `crisp_tip_edge == 0 && edge_darkening == Some(0.0)` 时亦自动启用）。
    pub symmetric_wash: bool,
    /// V4.9 P1-1 山石枯笔侧锋皴擦物理参数（斧劈/折带/披麻皴）。
    pub cun_ca: CunCaConfig,
    /// V5.0 P1-3b 松烟老墨岁月暖褐氧化色温（0..1，默认 0.0）。
    pub aged_warmth: f32,
    /// V6.0 显式用锋姿态（中锋 / 侧锋 / 绞锋）。
    pub edge_mode: EdgeMode,
    /// V6.0 跨笔画笔势延续（继承并写回 `tip_torsion`、`last_end_pos`、`last_dir`、`splay_accum`）。
    pub stroke_carryover: bool,
    /// V6.0 藏锋逆入/回锋微钩轨迹注入。
    pub micro_reverse_hook: bool,
    /// V6.0 行草自动游丝牵丝：若上一笔有效则自动在起笔前拼接细劲游丝映带。
    pub qiansi_connect: bool,
    /// V6.0 声明式整笔力度变化曲线（命名预设或控制点数组）。
    pub pressure_curve: Option<StrokeCurve>,
    /// V6.0 声明式整笔速度变化曲线（未显式提供 time_ms 时自动合成物理时间戳）。
    pub speed_curve: Option<StrokeCurve>,
    /// V12.0 P0-1：侧锋卧笔「一笔分阴阳」横向浓淡渐变强度（0.0..=1.0，默认 0.0）。
    pub side_ink_gradient: f32,
    /// 侧锋淡墨侧最低保底比例（0.0..=0.85，默认 0.28）：避免淡侧归零至纸白导致湿接笔触间出现白缝。
    pub side_ink_min_ratio: f32,
    /// V12.0 P0-1：侧锋卧笔笔锋朝向（`Auto` / `Left` / `Right`）。
    pub tip_side: TipSide,
    /// 干湿边缘锐化与宣纸纤维咬边截断强度（0.0..=1.0，默认 0.0）。
    pub dry_edge_crispness: f32,
    /// 画布级柔和炭黑呼吸底限（0.0..=0.45，默认 0.0；>0 或 ink_wet_merge 多遍叠墨时防止塌陷成死黑）。
    pub ink_floor_luma: f32,
    /// 纵向墨色梯度（`-1.0..=1.0`：正值起笔浓→收笔淡，负值起笔清水→收笔浓）
    pub longitudinal_ink_gradient: f32,
    /// 水线排斥强度（`0.0..=1.0`：相邻湿笔水锋碰撞退让形成细窄透亮水线）
    pub water_backrun_strength: f32,
}

/// V4.5 根据含水量自适应映射默认双相毛细演化步数（当调用方未显式指定 `evolve_steps` 时生效）。
/// - 焦墨/枯笔（water < 0.25）→ 1 步（几乎不渗，同时省去 5× 流体计算）
/// - 浓墨/重墨（water ≈ 0.45..0.55）→ 4..5 步（2-3.5px 细微纤维毛边）
/// - 淡墨/润墨（water ≈ 0.72..0.82）→ 9..11 步（5-8.5px 不规则毛细微渗）
/// - 清墨/饱水（water ≈ 0.92..1.00）→ 14..16 步（9-15px 雾状羽化水晕）
// V7.5.1：涨润渴枯阶段物理调制（零堆分配、无跨笔累乘断崖、严格遵守 `ink_floor` 底线）：
// 枯笔/飞白的核心物理是“低含水（paper-skip 飞白）+ 足够墨色浓度（苍润焦黑）”，而非浅灰半透明。
fn apply_zhuang_ku_phase_override(
    res: &mut BrushReservoirState,
    phase: Option<&str>,
    ink_floor: f32,
) {
    let Some(p) = phase else { return };
    let floor = ink_floor.clamp(0.0, 0.85);
    let belly_fl = (floor * 0.88).clamp(0.0, 0.80);
    if p.eq_ignore_ascii_case("saturated_run")
        || p.eq_ignore_ascii_case("saturated")
        || p.eq_ignore_ascii_case("heavy")
        || p.eq_ignore_ascii_case("zhang")
    {
        res.tip_ink = res.tip_ink.clamp(0.82f32.max(floor), 1.0);
        res.belly_ink = res.belly_ink.clamp(0.72f32.max(belly_fl), 1.0);
        res.water_load = res.water_load.clamp(0.68, 0.96);
    } else if p.eq_ignore_ascii_case("rich_nong")
        || p.eq_ignore_ascii_case("rich")
        || p.eq_ignore_ascii_case("run")
        || p.eq_ignore_ascii_case("moist")
    {
        let lo_tip = 0.78f32.max(floor);
        let lo_belly = 0.68f32.max(belly_fl);
        res.tip_ink = res.tip_ink.clamp(lo_tip, 0.94f32.max(lo_tip));
        res.belly_ink = res.belly_ink.clamp(lo_belly, 0.86f32.max(lo_belly));
        res.water_load = res.water_load.clamp(0.44, 0.66);
    } else if p.eq_ignore_ascii_case("balanced_run") || p.eq_ignore_ascii_case("balanced") {
        let lo_tip = 0.70f32.max(floor);
        let lo_belly = 0.60f32.max(belly_fl);
        res.tip_ink = res.tip_ink.clamp(lo_tip, 0.86f32.max(lo_tip));
        res.belly_ink = res.belly_ink.clamp(lo_belly, 0.78f32.max(lo_belly));
        res.water_load = res.water_load.clamp(0.30, 0.48);
    } else if p.eq_ignore_ascii_case("thirsty_ke")
        || p.eq_ignore_ascii_case("thirsty")
        || p.eq_ignore_ascii_case("ke")
        || p.eq_ignore_ascii_case("semi_dry")
    {
        // V11.0 锐利黑白飞白：渴笔着墨丝缕保持沉黑（tip >= 0.76），靠低含水（0.18..0.30）形成燥润节奏
        let lo_tip = 0.76f32.max(floor);
        let lo_belly = 0.68f32.max(belly_fl);
        res.tip_ink = res.tip_ink.clamp(lo_tip, 0.90f32.max(lo_tip));
        res.belly_ink = res.belly_ink.clamp(lo_belly, 0.82f32.max(lo_belly));
        res.water_load = res.water_load.clamp(0.18, 0.30);
    } else if p.eq_ignore_ascii_case("dry_feibai")
        || p.eq_ignore_ascii_case("dry")
        || p.eq_ignore_ascii_case("ku")
        || p.eq_ignore_ascii_case("feibai")
    {
        // V11.0 废除“30% 脏灰铅笔线”假枯笔：着墨丝缕保持焦黑实墨（>= 0.78），由低含水（0.10..0.20）+ 纸峰咬合拉出纯净纸白丝缕
        let lo_tip = 0.78f32.max(floor);
        let lo_belly = 0.70f32.max(belly_fl);
        res.tip_ink = res.tip_ink.clamp(lo_tip, 0.92f32.max(lo_tip));
        res.belly_ink = res.belly_ink.clamp(lo_belly, 0.84f32.max(lo_belly));
        res.water_load = res.water_load.clamp(0.10, 0.20);
    }
}

/// 检测本次落笔区域内是否压在尚湿的既有墨迹上（常规湿碰湿，如焦墨落进湿淡墨），
/// 若存在显著湿碰湿交叠则返回 true，以自动补足毛细演化步数使交界自然晕化。
fn has_wet_ink_under_rect(layer: &LayerXuanState, rect: PixelRect) -> bool {
    if rect.is_empty() || layer.fluid_tiles.is_empty() {
        return false;
    }
    let ts = tile_field::TILE_SIZE as i32;
    let tx0 = rect.x0.div_euclid(ts);
    let tx1 = (rect.x1 - 1).div_euclid(ts);
    let ty0 = rect.y0.div_euclid(ts);
    let ty1 = (rect.y1 - 1).div_euclid(ts);
    let mut hits = 0usize;
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            let coord = tile_field::TileCoord::new(tx, ty);
            let Some(tile) = layer.fluid_tiles.get(coord) else {
                continue;
            };
            let fixed_tile = layer.fixture_tiles.get(coord);
            let ox = tx * ts;
            let oy = ty * ts;
            let lx0 = (rect.x0 - ox).max(0) as usize;
            let lx1 = (rect.x1 - ox).min(ts) as usize;
            let ly0 = (rect.y0 - oy).max(0) as usize;
            let ly1 = (rect.y1 - oy).min(ts) as usize;
            let mut ly = ly0;
            while ly < ly1 {
                let row = ly * tile_field::TILE_SIZE;
                let mut lx = lx0;
                while lx < lx1 {
                    let i = row + lx;
                    let w_here = tile.water[i];
                    if w_here > 0.16 {
                        let tot_m = tile.pigment_mass[i] + fixed_tile.map_or(0.0, |ft| ft.mass(i));
                        let conc = tot_m / (w_here + 0.08);
                        if tot_m > 0.005 && conc < 0.85 {
                            hits += 1;
                            if hits >= 6 {
                                return true;
                            }
                        }
                    }
                    lx += 2;
                }
                ly += 2;
            }
        }
    }
    false
}

pub fn adaptive_evolve_steps(water: f32, po_mo_wet_gate: bool) -> usize {
    let w = water.clamp(0.0, 1.0);
    let base = if w < 0.24 {
        1
    } else if w < 0.55 {
        let t = (w - 0.24) / 0.31;
        (2.0 + t * 4.0).round() as usize
    } else if w < 0.82 {
        let t = (w - 0.55) / 0.27;
        (6.0 + t * 8.0).round() as usize
    } else {
        let t = (w - 0.82) / 0.18;
        (14.0 + t * 10.0).round() as usize
    };
    if po_mo_wet_gate {
        base.max(10)
    } else {
        base
    }
}

fn resolve_request_bristle_profile(req: &InkStrokeRequest<'_>) -> BristleProfile {
    let eff_size = if req.preserve_stroke_width && req.nib_aspect_ratio < 0.85 {
        let ar = req.nib_aspect_ratio.clamp(0.25, 0.85);
        req.size_px * (1.0 / (0.60 + 0.40 * ar)).clamp(1.0, 1.40)
    } else {
        req.size_px
    };
    if let Some(mut ov) = req.bristle_profile_override.clone() {
        if req.preserve_stroke_width && req.nib_aspect_ratio < 0.85 && req.size_px > 1e-4 {
            let scale = (eff_size / req.size_px).clamp(1.0, 1.40);
            ov.belly_radius_px *= scale;
            ov.length_px *= scale;
        }
        ov
    } else {
        BristleProfile::for_brush(req.brush_name, eff_size)
    }
}

impl Default for InkStrokeRequest<'_> {
    fn default() -> Self {
        Self {
            layer_id: "ink",
            atom_seq: 0,
            brush_name: "maobi-jianhao",
            brush_slot: "primary",
            size_px: 16.0,
            points: &[],
            use_reservoir: false,
            fallback_tip_rgb: [18, 18, 18],
            fallback_belly_rgb: [28, 28, 28],
            fallback_tip_ink: 0.85,
            fallback_belly_ink: 0.55,
            fallback_water: 0.55,
            pigment_type: "pine_soot",
            paper_kind: XuanPaperKind::XuanRaw,
            asymmetric_feather: 0.50,
            po_mo_wet_gate: false,
            evolve_steps: 4,
            entry_style: EntryStyle::Default,
            exit_style: ExitStyle::Default,
            splay_boost: 0.0,
            advection_mode: AdvectionMode::Normal,
            ink_load_direction: InkLoadDirection::Auto,
            crisp_tip_edge: 0.0,
            nib_aspect_ratio: 1.0,
            preserve_stroke_width: false,
            nib_angle_deg: None,
            wet_overlap_ceiling: 0.0,
            corner_pivot_flare: 0.0,
            spline_tension: 0.0,
            corner_angle_deg: 35.0,
            edge_darkening: None,
            pomo_core_sharpness: 0.0,
            pomo_diffusion_radius_px: 0.0,
            pomo_feather_softness: 0.0,
            edge_soft: 0.0,
            tip_taper_ratio: None,
            entry_taper_ratio: None,
            lift_fade_length: None,
            exit_feather_spread: None,
            ink_curve: &[],
            wet_repulsion: 0.0,
            split_onset_t: None,
            split_cluster_variance: 0.62,
            split_channel_depth: None,
            split_transition_width: None,
            split_fan_spread: 0.18,
            backrun_rim_strength: None,
            backrun_rim_width_px: None,
            side_edge_asymmetry: 0.0,
            water_dilutes_ink: 0.72,
            fiber_edge_roughness: 1.0,
            backrun_strength: 0.35,
            entry_angle_deg: 45.0,
            corner_style: CornerStyle::Round,
            paper_bite: None,
            speed_dynamics: 0.0,
            root_color: None,
            ink_glue: InkGlueKind::Default,
            depletion_scale: 1.0,
            bristle_profile_override: None,
            reservoir_capacity: 1.0,
            ink_floor: 0.0,
            zhuang_ku_phase: None,
            couple_alum_layers: &[],
            couple_wetness_layers: &[],
            centrifugal_splay: 0.0,
            gravity_angle_deg: 90.0,
            gravity_strength: 0.0,
            nib_orientation: NibOrientation::Auto,
            nib_offset_deg: 0.0,
            symmetric_wash: false,
            cun_ca: CunCaConfig::default(),
            aged_warmth: 0.0,
            edge_mode: EdgeMode::Default,
            stroke_carryover: false,
            micro_reverse_hook: false,
            qiansi_connect: false,
            pressure_curve: None,
            speed_curve: None,
            side_ink_gradient: 0.0,
            side_ink_min_ratio: 0.28,
            tip_side: TipSide::Auto,
            dry_edge_crispness: 0.0,
            ink_floor_luma: 0.0,
            longitudinal_ink_gradient: 0.0,
            water_backrun_strength: 0.0,
        }
    }
}

/// 一次物理笔触提交的结果摘要。
#[derive(Clone, Debug)]
pub struct InkStrokeOutcome {
    pub dirty_rect: PixelRect,
    pub active_fluid_tiles: usize,
    pub reclaimed_tiles: usize,
    pub reservoir_remaining: Option<BrushReservoirState>,
    /// V4.9 P1-2：同浓度湿墨融合触发防叠黑钳位的像素占比（`0.0..=1.0`）。
    pub wet_merge_clamped_ratio: f32,
    /// 本笔实际生效的平均有效墨密度（供诊断过度稀释或确认焦墨/浓墨深度）。
    pub effective_ink_density: f32,
    /// 牵引引擎回执（墨量终态/墨尽信号/钳位记录/生效配置），非牵引路径为 `None`。
    pub leash_report: Option<spectral_engine::LeashStrokeReport>,
}

/// V4.9 P1-2：AI 自主迭代闭环单笔/块面量化回执（零额外堆分配，单遍扫描 `< 0.2ms`）。
#[derive(Copy, Clone, Debug, Default)]
pub struct StrokeDeltaMetrics {
    /// 本笔实际落墨像素数（`alpha > 12`）。
    pub ink_coverage_px: u32,
    /// 本笔落墨区域的平均相对墨浓度（`0.0..=1.0`）。
    pub mean_ink_darkness: f32,
    /// 相比几何笔宽/轮廓的实际毛细渗化外扩均值（像素）。
    pub actual_bleed_px: f32,
    /// `ink_wet_merge` / 同浓度湿墨上限触发防叠黑钳位的像素占比（`0.0..=1.0`）。
    pub wet_merge_clamped_ratio: f32,
}

/// 零堆分配纯整数单遍扫描增量 RGBA8 缓冲区，计算 `ink_coverage_px`、`mean_ink_darkness` 与 `actual_bleed_px`（< 0.05ms）。
pub fn compute_delta_metrics_stroke(
    delta_rgba: &[u8],
    geom_half_width_px: f32,
    geom_length_px: f32,
    wet_merge_clamped_ratio: f32,
) -> StrokeDeltaMetrics {
    let n_px = delta_rgba.len() >> 2;
    let stride = if n_px > 8192 { 4usize } else { 1usize };
    let step_bytes = stride << 2;
    let mut cov_samples = 0u32;
    let mut dark_sum_u64 = 0u64;
    let mut i = 0usize;
    let len = delta_rgba.len();
    while i + 3 < len {
        let a = delta_rgba[i + 3];
        if a > 12 {
            cov_samples += 1;
            let lum255 = (77u32 * u32::from(delta_rgba[i])
                + 150u32 * u32::from(delta_rgba[i + 1])
                + 29u32 * u32::from(delta_rgba[i + 2]))
                >> 8;
            dark_sum_u64 += u64::from(a) * u64::from(255u32.saturating_sub(lum255));
        }
        i += step_bytes;
    }
    let cov_px = cov_samples.saturating_mul(stride as u32);
    let mean_dark = if cov_samples > 0 {
        (dark_sum_u64 as f64 / (65025.0 * f64::from(cov_samples))).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let eff_len = geom_length_px.max(1.0);
    let nominal_area = eff_len * (geom_half_width_px * 2.0)
        + core::f32::consts::PI * geom_half_width_px * geom_half_width_px;
    let perim = (2.0 * eff_len + 2.0 * core::f32::consts::PI * geom_half_width_px).max(1.0);
    let actual_bleed_px = if cov_px > 0 {
        ((cov_px as f32 - nominal_area) / perim).max(0.0)
    } else {
        0.0
    };
    StrokeDeltaMetrics {
        ink_coverage_px: cov_px,
        mean_ink_darkness: mean_dark,
        actual_bleed_px,
        wet_merge_clamped_ratio: wet_merge_clamped_ratio.clamp(0.0, 1.0),
    }
}

/// 零堆分配纯整数单遍扫描泼墨块面增量 RGBA8，计算覆盖像素、平均墨度与外轮廓渗化外扩均值。
pub fn compute_delta_metrics_patch(
    delta_rgba: &[u8],
    polygon: &[[f32; 2]],
    holes: &[&[[f32; 2]]],
    wet_merge_clamped_ratio: f32,
) -> StrokeDeltaMetrics {
    let n_px = delta_rgba.len() >> 2;
    let stride = if n_px > 8192 { 4usize } else { 1usize };
    let step_bytes = stride << 2;
    let mut cov_samples = 0u32;
    let mut dark_sum_u64 = 0u64;
    let mut i = 0usize;
    let len = delta_rgba.len();
    while i + 3 < len {
        let a = delta_rgba[i + 3];
        if a > 12 {
            cov_samples += 1;
            let lum255 = (77u32 * u32::from(delta_rgba[i])
                + 150u32 * u32::from(delta_rgba[i + 1])
                + 29u32 * u32::from(delta_rgba[i + 2]))
                >> 8;
            dark_sum_u64 += u64::from(a) * u64::from(255u32.saturating_sub(lum255));
        }
        i += step_bytes;
    }
    let cov_px = cov_samples.saturating_mul(stride as u32);
    let mean_dark = if cov_samples > 0 {
        (dark_sum_u64 as f64 / (65025.0 * f64::from(cov_samples))).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let (outer_area, outer_perim) = wash_patch::polygon_area_and_perimeter(polygon);
    let hole_area: f32 = holes
        .iter()
        .map(|h| wash_patch::polygon_area_and_perimeter(h).0)
        .sum();
    let net_area = (outer_area - hole_area).max(0.0);
    let actual_bleed_px = if cov_px > 0 && outer_perim > 1.0 {
        ((cov_px as f32 - net_area) / outer_perim).max(0.0)
    } else {
        0.0
    };
    StrokeDeltaMetrics {
        ink_coverage_px: cov_px,
        mean_ink_darkness: mean_dark,
        actual_bleed_px,
        wet_merge_clamped_ratio: wet_merge_clamped_ratio.clamp(0.0, 1.0),
    }
}

/// 文档级确定性水墨物理世界（按 `layer_id` 隔离双层宣纸瓦片，按 `brush_slot` 管理蓄墨器）。
/// V5.0 P0-1：默认单层活跃流体瓦片上限（256 tiles，覆盖 2K 画布多张巨幅泼墨块面，避免 64×64 休眠框）。
pub const DEFAULT_MAX_ACTIVE_FLUID_TILES: usize = 256;

/// V5.6：图层物理引擎轻量化遥测统计（适用于服务端诊断与 WASM 实时画布状态栏）。
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LayerInkStats {
    pub active_fluid_tiles: usize,
    pub fixture_tiles: usize,
    pub alum_tiles: usize,
    pub estimated_memory_bytes: usize,
    pub mean_tile_peak_water: f32,
    pub wet_tile_ratio: f32,
}

#[derive(Clone, Debug)]
pub struct InkPhysicsWorld {
    pub doc_seed: u64,
    pub canvas_w: u32,
    pub canvas_h: u32,
    /// 画布物理宽度（毫米，默认 340 mm），用于 DPI 无关 `spectral_engine` 标定。
    pub canvas_width_mm: f32,
    /// 物理引擎模式（交互精确 vs `yanshi-fit` 光滑可微代理）。
    pub sim_mode: spectral_engine::SimMode,
    pub step_params: FluidStepParams,
    /// 单层活跃流体瓦片上限（默认 256，可按需配置）。
    pub max_active_fluid_tiles: usize,
    layers: BTreeMap<String, LayerXuanState>,
    reservoirs: BTreeMap<String, BrushReservoirState>,
    /// 第一性原理 8 波段 K-M + 4 槽 PME 物理图层。
    pub spectral_layers: BTreeMap<String, spectral_engine::SpectralInkWorld>,
    /// 2D 9×6 多色蓄墨池（按 `brush_slot` 隔离）。
    pub spectral_reservoirs: BTreeMap<String, spectral_engine::GridReservoirState>,
    /// 光谱引擎 GPU / CPU 计算后端偏好（默认 Auto：有硬件 GPU 自动加速，无 GPU 自动回退 CPU）。
    pub spectral_backend_preference: spectral_engine::ComputeBackendPreference,
}

/// 无瓦片、无画布分配的单笔直出光栅化（供 `callig_fit` 局部物理精修零开销调用，配置与 `apply_stroke` 完全同源）。
pub(crate) fn rasterize_stroke_direct_buffer(
    doc_seed: u64,
    canvas_w: u32,
    canvas_h: u32,
    req: &InkStrokeRequest<'_>,
) -> (crate::bristle3d::StrokeDepositBuffer, u64) {
    let stroke_seed = splitmix64(doc_seed ^ req.atom_seq.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let eff_symmetric_wash =
        req.symmetric_wash || (req.crisp_tip_edge <= 1e-4 && req.edge_darkening == Some(0.0));
    let mut temp_res = BrushReservoirState {
        tip_ink: req.fallback_tip_ink.clamp(0.0, 1.0),
        belly_ink: req.fallback_belly_ink.clamp(0.0, 1.0),
        water_load: req.fallback_water.clamp(0.0, 1.0),
        tip_rgb: req.fallback_tip_rgb,
        belly_rgb: req.fallback_belly_rgb,
        pigment_id: req.pigment_type.to_string(),
        total_travel_px: 0.0,
        carryover: BrushTipCarryover::default(),
    };
    let pigment = PigmentPhysicsSpec::resolve(req.pigment_type);
    let paper_spec = PaperSubstrateSpec::from_kind(req.paper_kind);
    let paper_seed = splitmix64(doc_seed ^ hash_str(req.layer_id));
    let raster_cfg = BristleRasterConfig {
        profile: resolve_request_bristle_profile(req),
        pigment,
        paper: paper_spec,
        seed: stroke_seed,
        paper_seed,
        canvas_w,
        canvas_h,
        ink_density: 1.18,
        asymmetric_feather: req.asymmetric_feather,
        entry_style: req.entry_style,
        exit_style: req.exit_style,
        splay_boost: req.splay_boost,
        ink_load_direction: req.ink_load_direction,
        crisp_tip_edge: req.crisp_tip_edge,
        nib_aspect_ratio: req.nib_aspect_ratio,
        preserve_stroke_width: req.preserve_stroke_width,
        nib_angle_deg: req.nib_angle_deg,
        corner_pivot_flare: req.corner_pivot_flare,
        spline_tension: req.spline_tension,
        corner_angle_deg: req.corner_angle_deg,
        water_dilutes_ink: req.water_dilutes_ink,
        fiber_edge_roughness: req.fiber_edge_roughness,
        entry_angle_deg: req.entry_angle_deg,
        corner_style: req.corner_style,
        paper_bite: req.paper_bite,
        trim_wet_merge_halo: req.evolve_steps == 0 && req.wet_overlap_ceiling > 0.01,
        speed_dynamics: req.speed_dynamics,
        stateless_stroke: true,
        depletion_scale: req.depletion_scale,
        reservoir_capacity: req.reservoir_capacity,
        ink_floor: req.ink_floor,
        centrifugal_splay: req.centrifugal_splay,
        nib_orientation: req.nib_orientation,
        nib_offset_deg: req.nib_offset_deg,
        symmetric_wash: eff_symmetric_wash,
        cun_ca: req.cun_ca,
        aged_warmth: req.aged_warmth,
        edge_mode: req.edge_mode,
        stroke_carryover: req.stroke_carryover || req.qiansi_connect,
        micro_reverse_hook: req.micro_reverse_hook,
        pressure_curve: req.pressure_curve.clone(),
        speed_curve: req.speed_curve.clone(),
        side_ink_gradient: req.side_ink_gradient,
        side_ink_min_ratio: req.side_ink_min_ratio,
        tip_side: req.tip_side,
        dry_edge_crispness: req.dry_edge_crispness,
        longitudinal_ink_gradient: req.longitudinal_ink_gradient,
        pomo_feather_softness: req.pomo_feather_softness.clamp(0.0, 1.0),
        edge_soft: req.edge_soft.clamp(0.0, 1.0) * (1.0 - req.pomo_core_sharpness.clamp(0.0, 1.0)),
        tip_taper_ratio: req.tip_taper_ratio,
        entry_taper_ratio: req.entry_taper_ratio,
        lift_fade_length: req.lift_fade_length,
        exit_feather_spread: req.exit_feather_spread,
        ink_curve: req.ink_curve.to_vec(),
        split_onset_t: req.split_onset_t,
        split_cluster_variance: req.split_cluster_variance,
        split_channel_depth: req.split_channel_depth,
        split_transition_width: req.split_transition_width,
        split_fan_spread: req.split_fan_spread,
        backrun_rim_strength: req.backrun_rim_strength,
        backrun_rim_width_px: req.backrun_rim_width_px,
        side_edge_asymmetry: req.side_edge_asymmetry,
        root_color: req.root_color.map(|c| {
            [
                f32::from(c[0]) / 255.0,
                f32::from(c[1]) / 255.0,
                f32::from(c[2]) / 255.0,
            ]
        }),
    };
    let buf = rasterize_stroke_buffer(req.points, &raster_cfg, &mut temp_res);
    (buf, paper_seed)
}

impl InkPhysicsWorld {
    pub fn new(doc_seed: u64, canvas_w: u32, canvas_h: u32) -> Self {
        Self {
            doc_seed,
            canvas_w,
            canvas_h,
            canvas_width_mm: 340.0,
            sim_mode: spectral_engine::SimMode::InteractiveExact,
            step_params: FluidStepParams::default(),
            max_active_fluid_tiles: DEFAULT_MAX_ACTIVE_FLUID_TILES,
            layers: BTreeMap::new(),
            reservoirs: BTreeMap::new(),
            spectral_layers: BTreeMap::new(),
            spectral_reservoirs: BTreeMap::new(),
            spectral_backend_preference: spectral_engine::ComputeBackendPreference::Auto,
        }
    }

    pub fn set_canvas_width_mm(&mut self, width_mm: f32) {
        self.canvas_width_mm = width_mm.max(10.0);
        let spec = self.canvas_physical_spec();
        for w in self.spectral_layers.values_mut() {
            w.canvas = spec;
        }
    }

    pub fn canvas_physical_spec(&self) -> spectral_engine::CanvasPhysicalSpec {
        spectral_engine::CanvasPhysicalSpec::from_pixels_and_width_mm(
            self.canvas_w,
            self.canvas_h,
            self.canvas_width_mm,
        )
    }

    pub fn set_sim_mode(&mut self, mode: spectral_engine::SimMode) {
        self.sim_mode = mode;
        for w in self.spectral_layers.values_mut() {
            w.sim_mode = mode;
        }
    }

    /// 设置光谱引擎计算后端偏好（同步更新所有已创建与后续创建的光谱图层）。
    pub fn set_spectral_backend_preference(
        &mut self,
        pref: spectral_engine::ComputeBackendPreference,
    ) {
        self.spectral_backend_preference = pref;
        for w in self.spectral_layers.values_mut() {
            w.set_backend_preference(pref);
        }
    }

    /// 查询光谱引擎当前计算后端状态（支持无图层时直接探测硬件 GPU 可用性）。
    pub fn spectral_compute_status(&self) -> spectral_engine::SpectralComputeStatus {
        let last = self
            .spectral_layers
            .values()
            .next()
            .map(|w| w.compute_status().last_backend)
            .unwrap_or(spectral_engine::ActiveComputeBackend::Cpu);
        spectral_engine::gpu_backend::query_status(self.spectral_backend_preference, last)
    }

    pub fn ensure_spectral_layer(
        &mut self,
        layer_id: &str,
        paper_kind: XuanPaperKind,
    ) -> &mut spectral_engine::SpectralInkWorld {
        let seed = splitmix64(self.doc_seed ^ hash_str(layer_id));
        let w = self.canvas_w;
        let h = self.canvas_h;
        let w_mm = self.canvas_width_mm;
        let mode = self.sim_mode;
        let pref = self.spectral_backend_preference;
        self.spectral_layers
            .entry(layer_id.to_string())
            .or_insert_with(|| {
                let mut sw = spectral_engine::SpectralInkWorld::new(seed, w, h, w_mm, paper_kind);
                sw.sim_mode = mode;
                sw.set_backend_preference(pref);
                sw
            })
    }

    /// “一笔蘸三色”初始化指定笔槽的 2D 9×6 蓄墨网格。
    #[allow(clippy::too_many_arguments)]
    pub fn dip_spectral_three_tone(
        &mut self,
        brush_slot: &str,
        belly_radius_mm: f32,
        water_saturation: f32,
        base: Option<(&str, f32)>,
        waist: Option<(&str, f32, f32)>,
        tip: Option<(&str, f32)>,
    ) {
        let res = self
            .spectral_reservoirs
            .entry(brush_slot.to_string())
            .or_insert_with(|| spectral_engine::GridReservoirState::new(belly_radius_mm, 1.0));
        res.dip_three_tone(
            water_saturation,
            base.map(|(n, c)| (spectral_engine::TileSlotSpec::from_pigment_name(n), c)),
            waist.map(|(n, c, b)| (spectral_engine::TileSlotSpec::from_pigment_name(n), c, b)),
            tip.map(|(n, c)| (spectral_engine::TileSlotSpec::from_pigment_name(n), c)),
        );
    }

    /// 通过第一性原理 `spectral_engine`（8 波段 K-M + 4 槽 PME + 9×6 XPBD + 2D 蓄墨池）执行一笔提交，
    /// 返回 `(InkStrokeOutcome, transparent_delta_rgba8_for_dirty_rect)`：
    /// - 空白宣纸与未变化前笔 `alpha = 0`（零灰框、零二次叠暗）；
    /// - 自动按物理弧长做 Catmull-Rom 样条加密并按真实弧长分配时间步，消除稀疏控制点超音速跳变；
    /// - 接入 `width` / `entry_style` / `exit_style` / `splay_boost` / 宣纸聚锋内聚约束。
    ///
    /// 使用笔根牵引泪滴足迹引擎（`leash_stamp`）执行单笔物理落墨，
    /// 并返回 `(InkStrokeOutcome, transparent_delta_rgba8)`；
    /// 墨尽与钳位记录在 `outcome.leash_report` 中响亮回执，不静默。
    pub fn apply_stroke_leash(
        &mut self,
        req: &InkStrokeRequest<'_>,
        mut cfg: spectral_engine::LeashBrushConfig,
    ) -> (InkStrokeOutcome, Vec<u8>) {
        if req.points.is_empty() {
            return (
                InkStrokeOutcome {
                    dirty_rect: PixelRect::empty(),
                    active_fluid_tiles: 0,
                    reclaimed_tiles: 0,
                    reservoir_remaining: None,
                    wet_merge_clamped_ratio: 0.0,
                    effective_ink_density: 0.0,
                    leash_report: None,
                },
                Vec::new(),
            );
        }
        let canvas = self.canvas_physical_spec();
        // 始终以 req.size_px 的物理毫米宽度作为笔宽基准，确保 MCP size 与画布尺度精确一致
        if !cfg.max_width_mm.is_finite() || cfg.max_width_mm <= 0.0 {
            let req_w_mm = canvas.px_to_mm(req.size_px.max(2.0)).clamp(0.4, 60.0);
            cfg.max_width_mm = req_w_mm;
        }
        // 结合墨色强度调节颜料浓度（淡墨/清墨自然降低 pigment_strength）
        let ink_strength = req
            .fallback_tip_ink
            .max(req.fallback_belly_ink)
            .clamp(0.08, 1.0);
        cfg.pigment_strength =
            (cfg.pigment_strength * (0.28 + 0.72 * ink_strength)).clamp(0.08, 2.0);

        let mut samples = Vec::with_capacity(req.points.len());
        let mut prev_t_ms = req.points[0].time_ms.unwrap_or(0.0);
        let mut min_x = self.canvas_w as i32;
        let mut min_y = self.canvas_h as i32;
        let mut max_x = 0i32;
        let mut max_y = 0i32;

        for (idx, pt) in req.points.iter().enumerate() {
            let x_mm = canvas.px_to_mm(pt.x);
            let y_mm = canvas.px_to_mm(pt.y);
            let dt_s = if idx == 0 {
                0.016
            } else if let Some(t_ms) = pt.time_ms {
                let d = ((t_ms - prev_t_ms) * 0.001).clamp(1.0 / 240.0, 0.08);
                prev_t_ms = t_ms;
                d
            } else {
                let seg_mm = canvas.px_to_mm(
                    ((pt.x - req.points[idx - 1].x).powi(2)
                        + (pt.y - req.points[idx - 1].y).powi(2))
                    .sqrt(),
                );
                (seg_mm / 90.0).clamp(1.0 / 240.0, 0.05)
            };
            let tilt_mag = (pt.tilt_x * pt.tilt_x + pt.tilt_y * pt.tilt_y)
                .sqrt()
                .clamp(0.0, 1.0);
            let altitude_rad = (std::f32::consts::FRAC_PI_2 - tilt_mag * 0.95).clamp(0.42, 1.54);
            let azimuth = if tilt_mag > 0.05 {
                [pt.tilt_x / tilt_mag, pt.tilt_y / tilt_mag]
            } else if idx > 0 {
                let dx = pt.x - req.points[idx - 1].x;
                let dy = pt.y - req.points[idx - 1].y;
                let l = (dx * dx + dy * dy).sqrt();
                if l > 1e-3 {
                    [-dx / l, -dy / l]
                } else {
                    [0.0, 1.0]
                }
            } else {
                [0.0, 1.0]
            };
            samples.push(spectral_engine::LeashStrokeSample {
                x_mm,
                y_mm,
                pressure: pt.pressure.clamp(0.05, 1.0),
                altitude_rad,
                azimuth,
                dt_s,
            });
            min_x = min_x.min(pt.x.floor() as i32);
            min_y = min_y.min(pt.y.floor() as i32);
            max_x = max_x.max(pt.x.ceil() as i32);
            max_y = max_y.max(pt.y.ceil() as i32);
        }

        // 若传入非中性彩色（如朱砂 #C83B2B），通过 from_custom_rgb 保留真实色相
        let rgb_u8 = req.fallback_tip_rgb;
        let is_chromatic = rgb_u8[0].abs_diff(rgb_u8[1]) > 15
            || rgb_u8[1].abs_diff(rgb_u8[2]) > 15
            || rgb_u8[0].abs_diff(rgb_u8[2]) > 15;
        let is_opaque_mineral = PigmentPhysicsSpec::resolve(req.pigment_type).is_opaque_mineral;
        let pigment = if is_chromatic {
            let pid = 1000u16
                + ((rgb_u8[0] as u16) >> 3) * 1024
                + ((rgb_u8[1] as u16) >> 3) * 32
                + ((rgb_u8[2] as u16) >> 3);
            spectral_engine::TileSlotSpec::from_custom_rgb(rgb_u8, is_opaque_mineral, pid)
        } else {
            spectral_engine::TileSlotSpec::from_pigment_name(req.pigment_type)
        };

        let active_tiles;
        let rgba;
        let mut dirty_rect;
        let leash_report: Option<spectral_engine::LeashStrokeReport>;
        {
            let sw = self.ensure_spectral_layer(req.layer_id, req.paper_kind);
            sw.enable_crisp_dual_layer_deposition();
            let bloom_pad = (req.evolve_steps as f32 * 1.2).min(36.0);
            let pad = (req.size_px * 2.2 + 28.0 + bloom_pad).ceil() as i32;
            let x0 = (min_x - pad).clamp(0, sw.width_px as i32) as u32;
            let y0 = (min_y - pad).clamp(0, sw.height_px as i32) as u32;
            let x1 = (max_x + pad).clamp(0, sw.width_px as i32) as u32;
            let y1 = (max_y + pad).clamp(0, sw.height_px as i32) as u32;
            dirty_rect = PixelRect {
                x0: x0 as i32,
                y0: y0 as i32,
                x1: x1 as i32,
                y1: y1 as i32,
            };
            let pre_snap = if dirty_rect.is_empty() {
                None
            } else {
                Some(sw.snapshot_rect_linear_srgb(x0, y0, x1, y1))
            };
            leash_report = Some(sw.apply_leash_teardrop_stroke_reported(
                &samples,
                cfg,
                pigment,
                req.evolve_steps.min(24),
                0.015,
                true,
            ));
            active_tiles = sw.fluids.len();
            if dirty_rect.is_empty() {
                rgba = Vec::new();
            } else {
                let full_rgba = sw.render_rect_transparent_delta_rgba8(
                    x0,
                    y0,
                    x1,
                    y1,
                    pre_snap.as_ref(),
                    is_opaque_mineral,
                );
                let rw = (x1 - x0) as usize;
                let rh = (y1 - y0) as usize;
                let mut t_min_x = rw;
                let mut t_min_y = rh;
                let mut t_max_x = 0usize;
                let mut t_max_y = 0usize;
                for row in 0..rh {
                    let row_off = row * rw * 4;
                    for col in 0..rw {
                        if full_rgba[row_off + col * 4 + 3] != 0 {
                            if col < t_min_x {
                                t_min_x = col;
                            }
                            if col + 1 > t_max_x {
                                t_max_x = col + 1;
                            }
                            if row < t_min_y {
                                t_min_y = row;
                            }
                            if row + 1 > t_max_y {
                                t_max_y = row + 1;
                            }
                        }
                    }
                }
                if t_min_x < t_max_x && t_min_y < t_max_y {
                    let tw = t_max_x - t_min_x;
                    let th = t_max_y - t_min_y;
                    if tw == rw && th == rh {
                        rgba = full_rgba;
                    } else {
                        let mut cropped = Vec::with_capacity(tw * th * 4);
                        for row in t_min_y..t_max_y {
                            let start = (row * rw + t_min_x) * 4;
                            cropped.extend_from_slice(&full_rgba[start..start + tw * 4]);
                        }
                        dirty_rect = PixelRect {
                            x0: x0 as i32 + t_min_x as i32,
                            y0: y0 as i32 + t_min_y as i32,
                            x1: x0 as i32 + t_max_x as i32,
                            y1: y0 as i32 + t_max_y as i32,
                        };
                        rgba = cropped;
                    }
                } else {
                    dirty_rect = PixelRect {
                        x0: x0 as i32,
                        y0: y0 as i32,
                        x1: x0 as i32,
                        y1: y0 as i32,
                    };
                    rgba = Vec::new();
                }
            }
        }

        let mut alpha_sum = 0u64;
        let mut alpha_cnt = 0u64;
        for px in rgba.chunks_exact(4) {
            if px[3] > 4 {
                alpha_sum += px[3] as u64;
                alpha_cnt += 1;
            }
        }
        let eff_density = if alpha_cnt > 0 {
            ((alpha_sum as f32) / ((alpha_cnt as f32) * 255.0)).clamp(0.0, 1.0)
        } else {
            0.0
        };

        (
            InkStrokeOutcome {
                dirty_rect,
                active_fluid_tiles: active_tiles,
                reclaimed_tiles: 0,
                reservoir_remaining: None,
                wet_merge_clamped_ratio: 0.0,
                effective_ink_density: eff_density,
                leash_report,
            },
            rgba,
        )
    }

    pub fn apply_stroke_spectral(
        &mut self,
        req: &InkStrokeRequest<'_>,
    ) -> (InkStrokeOutcome, Vec<u8>) {
        if req.points.is_empty() {
            return (
                InkStrokeOutcome {
                    dirty_rect: PixelRect::empty(),
                    active_fluid_tiles: 0,
                    reclaimed_tiles: 0,
                    reservoir_remaining: None,
                    wet_merge_clamped_ratio: 0.0,
                    effective_ink_density: 0.0,
                    leash_report: None,
                },
                Vec::new(),
            );
        }
        let canvas = self.canvas_physical_spec();
        let profile = req
            .bristle_profile_override
            .clone()
            .unwrap_or_else(|| BristleProfile::for_brush(req.brush_name, req.size_px));
        let belly_mm = canvas.px_to_mm(profile.belly_radius_px).clamp(0.4, 30.0);
        let len_mm = canvas.px_to_mm(profile.length_px).clamp(4.0, 65.0);

        // 1. 平滑 Catmull-Rom 物理弧长重采样（修复稀疏 2~5 控制点超音速跳变与漏画）
        let step_mm = (belly_mm * 0.25).clamp(0.18, 0.55);
        let resampled = resample_stroke_points_for_spectral(req.points, canvas, step_mm, 768);
        let total_arc_mm: f32 = resampled
            .windows(2)
            .map(|w| {
                let dx = canvas.px_to_mm(w[1].x - w[0].x);
                let dy = canvas.px_to_mm(w[1].y - w[0].y);
                (dx * dx + dy * dy).sqrt()
            })
            .sum();

        // 判断是否有显式时间戳；缺省时按自然行笔速度由弧长推导 dt_s（绝不把 100mm 塞进 12ms）
        let has_explicit_time = req.points.len() >= 2
            && req.points.first().and_then(|p| p.time_ms).is_some()
            && req.points.last().and_then(|p| p.time_ms).is_some();
        let nominal_speed_mm_s = if req.splay_boost > 0.35 || req.fallback_water < 0.35 {
            160.0f32 // 高速干笔飞白行笔速度
        } else {
            65.0f32 // 常规书法/写意中速行笔
        };

        let mut poses = Vec::with_capacity(resampled.len());
        let mut target_widths_mm = Vec::with_capacity(resampled.len());
        let mut any_explicit_width = false;
        let mut prev_t_ms = resampled[0].time_ms.unwrap_or(0.0);
        let mut accum_arc_mm = 0.0f32;
        let mut min_x = self.canvas_w as i32;
        let mut min_y = self.canvas_h as i32;
        let mut max_x = 0i32;
        let mut max_y = 0i32;

        let n_pts = resampled.len();
        for (idx, pt) in resampled.iter().enumerate() {
            let u = if n_pts <= 1 {
                0.5
            } else {
                (idx as f32) / ((n_pts - 1) as f32)
            };
            let seg_mm = if idx == 0 {
                0.0
            } else {
                let dx = canvas.px_to_mm(pt.x - resampled[idx - 1].x);
                let dy = canvas.px_to_mm(pt.y - resampled[idx - 1].y);
                (dx * dx + dy * dy).sqrt()
            };
            accum_arc_mm += seg_mm;
            let s_frac = if total_arc_mm > 1e-4 {
                (accum_arc_mm / total_arc_mm).clamp(0.0, 1.0)
            } else {
                u
            };

            // 接入 pt.width / preserve_stroke_width 反算有效压感
            let mut p = pt.pressure.clamp(0.05, 1.0);
            if let Some(w_px) = pt.width {
                if w_px > 0.1 && req.size_px > 0.5 {
                    let w_ratio = (w_px / req.size_px).clamp(0.10, 1.35);
                    let p_from_w = (0.18 + 0.82 * w_ratio).clamp(0.08, 1.0);
                    p = if req.preserve_stroke_width {
                        p_from_w
                    } else {
                        0.55 * p + 0.45 * p_from_w
                    };
                }
            }

            // 接入 entry_style / exit_style 起收笔提按塑形
            if s_frac < 0.12 {
                let t_in = (s_frac / 0.12).clamp(0.0, 1.0);
                match req.entry_style {
                    EntryStyle::LuFeng => {
                        p *= 0.25 + 0.75 * t_in;
                    }
                    EntryStyle::CangFeng | EntryStyle::CanTou => {
                        p = (p * (0.88 + 0.12 * t_in)).min(1.0);
                    }
                    _ => {}
                }
            }
            if s_frac > 0.85 {
                let t_out = ((1.0 - s_frac) / 0.15).clamp(0.0, 1.0);
                match req.exit_style {
                    ExitStyle::ChuFeng | ExitStyle::XuanZhen | ExitStyle::MistFade => {
                        p *= 0.16 + 0.84 * t_out;
                    }
                    ExitStyle::HuiFeng | ExitStyle::ChuiLu => {
                        // 回锋/垂露：轻提收圆但不突然断墨，避免平齐梳齿
                        p *= 0.72 + 0.28 * t_out;
                    }
                    _ => {}
                }
            }
            p = p.clamp(0.06, 1.0);

            // 短点画露锋入笔塑形：尖锋入纸后顺滑铺开成饱满水滴腹
            if total_arc_mm < 14.0 && matches!(req.entry_style, EntryStyle::LuFeng) {
                if s_frac < 0.25 {
                    let t_dot = (s_frac / 0.25).clamp(0.0, 1.0);
                    p = (0.28 + 0.72 * t_dot) * p.max(0.55);
                } else if s_frac < 0.80 {
                    p = p.max(0.72);
                }
            }

            // 急折角（> 60°）驻笔蓄势：避免折角跨步丢墨或镂空断裂
            let mut corner_dwell_mul = 1.0f32;
            if idx > 0 && idx + 1 < n_pts {
                let vx0 = pt.x - resampled[idx - 1].x;
                let vy0 = pt.y - resampled[idx - 1].y;
                let vx1 = resampled[idx + 1].x - pt.x;
                let vy1 = resampled[idx + 1].y - pt.y;
                let l0 = (vx0 * vx0 + vy0 * vy0).sqrt();
                let l1 = (vx1 * vx1 + vy1 * vy1).sqrt();
                if l0 > 1e-3 && l1 > 1e-3 {
                    let cos_a = ((vx0 * vx1 + vy0 * vy1) / (l0 * l1)).clamp(-1.0, 1.0);
                    if cos_a < 0.5 {
                        corner_dwell_mul = 1.65;
                        p = p.max(0.55);
                    }
                }
            }

            let dt_s = if idx == 0 {
                0.012
            } else if has_explicit_time {
                let t_ms = pt.time_ms.unwrap_or(prev_t_ms + 8.0);
                let dt = ((t_ms - prev_t_ms) * 0.001 * corner_dwell_mul).clamp(0.0015, 0.06);
                prev_t_ms = t_ms;
                dt
            } else {
                ((seg_mm / nominal_speed_mm_s) * corner_dwell_mul).clamp(0.002, 0.045)
            };

            // 连续下压深度反演：保证 p >= 0.06 时笔尖始终稳定触纸不悬空断墨，p = 1.0 充分铺毫
            let root_z_mm = (len_mm * (0.86 - 0.68 * p)).max(0.25);
            let w_mm = if let Some(w_px) = pt.width {
                if w_px > 0.1 {
                    any_explicit_width = true;
                    canvas.px_to_mm(w_px)
                } else {
                    0.0
                }
            } else {
                0.0
            };
            target_widths_mm.push(w_mm);
            poses.push(spectral_engine::BrushHandlePoseMm {
                root_x_mm: canvas.px_to_mm(pt.x),
                root_y_mm: canvas.px_to_mm(pt.y),
                root_z_mm,
                tilt_x_rad: pt.tilt_x.clamp(-1.0, 1.0) * 0.85,
                tilt_y_rad: pt.tilt_y.clamp(-1.0, 1.0) * 0.85,
                roll_rad: pt.roll_deg.unwrap_or(0.0).to_radians(),
                pressure: p,
                dt_s,
            });
            min_x = min_x.min(pt.x.floor() as i32);
            min_y = min_y.min(pt.y.floor() as i32);
            max_x = max_x.max(pt.x.ceil() as i32);
            max_y = max_y.max(pt.y.ceil() as i32);
        }

        let mut bristle =
            spectral_engine::MultiTuftBristleState::from_profile(&profile, canvas, poses[0]);
        // 按宣纸类型、含水量与 splay_boost 调节毛细聚锋内聚力：熟宣/饱墨书法聚锋防梳齿，干笔/散锋允许飞白
        let paper_cohesion = match req.paper_kind {
            XuanPaperKind::XuanSized => 1.85,
            XuanPaperKind::XuanSemi => 1.35,
            XuanPaperKind::SilkWeave | XuanPaperKind::GoldFleckXuan => 1.65,
            XuanPaperKind::XuanAged => 1.20,
            XuanPaperKind::XuanRaw | XuanPaperKind::PiPaper => 1.05,
        };
        let splay_atten = (1.0 - 0.65 * req.splay_boost.clamp(0.0, 1.5)).clamp(0.25, 1.0);
        bristle.wet_cohesion_boost = (paper_cohesion * splay_atten).clamp(0.25, 2.6);
        let sized_paper = matches!(
            req.paper_kind,
            XuanPaperKind::XuanSized | XuanPaperKind::SilkWeave | XuanPaperKind::GoldFleckXuan
        );
        let req_bite = req.paper_bite.unwrap_or(0.0);
        bristle.dry_fiber_bite = if sized_paper || matches!(req.paper_bite, Some(v) if v <= 0.02) {
            0.0
        } else if req.fallback_water < 0.32 || req.splay_boost > 0.35 {
            1.0
        } else if req.fallback_water < 0.48 && req_bite > 0.05 {
            // 仅干/半干笔触发纤维咬纸跳墨；高含水湿画（water >= 0.48）由连续液膜桥接微谷，不留白孔
            let dry_t = ((0.48 - req.fallback_water) / 0.16).clamp(0.0, 1.0);
            (req_bite * dry_t).clamp(0.0, 1.2)
        } else {
            0.0
        };

        // 枯笔/散锋飞白：预先撕裂外环液桥，使干笔从起笔就自然分束呈现纤维飞白而非均匀灰带
        if req.fallback_water < 0.35 || req.splay_boost > 0.35 {
            #[allow(clippy::needless_range_loop)]
            for b in 0..spectral_engine::xpbd_bristle::NUM_BRIDGES {
                if b >= 8 || (b % 2 == 1) {
                    bristle.bridge_state[b] = 0.0;
                }
            }
        }

        // 单笔蘸墨（use_reservoir=false）按物理笔程自适应储墨容量，保证 200-500mm 常规笔划全程不断墨；
        // 枯笔飞白（低水/高散锋）保留适度衰减，但绝不在前 1/4 笔程提前耗尽
        let stroke_cap_mul = if req.fallback_water < 0.35 || req.splay_boost > 0.35 {
            (1.15 + total_arc_mm / 180.0).clamp(1.15, 2.60)
        } else {
            (1.30 + total_arc_mm / 100.0).clamp(1.30, 3.80)
        };
        let pigment_spec = spectral_engine::TileSlotSpec::from_pigment_name(req.pigment_type);
        let mut temp_res = spectral_engine::GridReservoirState::from_legacy_gradients_calibrated_ex(
            belly_mm,
            stroke_cap_mul,
            req.fallback_water,
            pigment_spec,
            req.fallback_tip_rgb,
            req.fallback_belly_rgb,
            req.fallback_tip_ink,
            req.fallback_belly_ink,
            req.side_ink_gradient,
            req.side_ink_min_ratio,
            req.longitudinal_ink_gradient,
            req.water_dilutes_ink,
        );

        let use_persistent =
            req.use_reservoir && self.spectral_reservoirs.contains_key(req.brush_slot);
        let mut persistent_res = if use_persistent {
            self.spectral_reservoirs.remove(req.brush_slot)
        } else {
            None
        };

        // 检测本次笔触使用的颜料是否含不透明矿物色（用于决定 SourceOver 遮盖 vs ink_multiply 透射反解）
        let is_opaque_mineral = {
            let res_check = persistent_res.as_ref().unwrap_or(&temp_res);
            let mut has_mineral = PigmentPhysicsSpec::resolve(req.pigment_type).is_opaque_mineral;
            if !has_mineral {
                for slot in &res_check.brush_pigments {
                    if slot.is_active() {
                        let s_avg =
                            slot.s_spec.iter().sum::<f32>() / (spectral_engine::KM_BANDS as f32);
                        if s_avg >= 0.35 {
                            has_mineral = true;
                            break;
                        }
                    }
                }
            }
            has_mineral
        };

        let active_tiles;
        let rgba;
        let mut dirty_rect;
        {
            let sw = self.ensure_spectral_layer(req.layer_id, req.paper_kind);
            // 留足笔腹 + 渗化扩散边距，彻底避免起收笔端被 dirty_rect 裁切
            let bloom_pad = (req.evolve_steps as f32 * 1.4).min(40.0);
            let pad = (req.size_px * 2.0 + 28.0 + bloom_pad).ceil() as i32;
            let x0 = (min_x - pad).clamp(0, sw.width_px as i32) as u32;
            let y0 = (min_y - pad).clamp(0, sw.height_px as i32) as u32;
            let x1 = (max_x + pad).clamp(0, sw.width_px as i32) as u32;
            let y1 = (max_y + pad).clamp(0, sw.height_px as i32) as u32;
            dirty_rect = PixelRect {
                x0: x0 as i32,
                y0: y0 as i32,
                x1: x1 as i32,
                y1: y1 as i32,
            };

            // 笔触前光学快照 -> 精确透明增量导出（空白纸面与未变化前笔 alpha = 0，零灰框、零二次叠暗）
            let pre_snap = if dirty_rect.is_empty() {
                None
            } else {
                Some(sw.snapshot_rect_linear_srgb(x0, y0, x1, y1))
            };

            let res_ref = persistent_res.as_mut().unwrap_or(&mut temp_res);
            res_ref.water_dilutes_ink = req.water_dilutes_ink.clamp(0.0, 1.0);
            let widths_opt = if any_explicit_width && req.preserve_stroke_width {
                Some(target_widths_mm.as_slice())
            } else {
                None
            };
            sw.apply_xpbd_stroke_with_widths(
                &mut bristle,
                res_ref,
                &poses,
                widths_opt,
                req.evolve_steps.min(40),
                0.015,
                true,
            );

            active_tiles = sw.fluids.len();
            if dirty_rect.is_empty() {
                rgba = Vec::new();
            } else {
                let full_rgba = sw.render_rect_transparent_delta_rgba8(
                    x0,
                    y0,
                    x1,
                    y1,
                    pre_snap.as_ref(),
                    is_opaque_mineral,
                );
                let rw = (x1 - x0) as usize;
                let rh = (y1 - y0) as usize;
                let mut t_min_x = rw;
                let mut t_min_y = rh;
                let mut t_max_x = 0usize;
                let mut t_max_y = 0usize;
                for row in 0..rh {
                    let row_off = row * rw * 4;
                    for col in 0..rw {
                        if full_rgba[row_off + col * 4 + 3] != 0 {
                            if col < t_min_x {
                                t_min_x = col;
                            }
                            if col + 1 > t_max_x {
                                t_max_x = col + 1;
                            }
                            if row < t_min_y {
                                t_min_y = row;
                            }
                            if row + 1 > t_max_y {
                                t_max_y = row + 1;
                            }
                        }
                    }
                }
                if t_min_x < t_max_x && t_min_y < t_max_y {
                    let tw = t_max_x - t_min_x;
                    let th = t_max_y - t_min_y;
                    if tw == rw && th == rh {
                        rgba = full_rgba;
                    } else {
                        let mut cropped = Vec::with_capacity(tw * th * 4);
                        for row in t_min_y..t_max_y {
                            let start = (row * rw + t_min_x) * 4;
                            cropped.extend_from_slice(&full_rgba[start..start + tw * 4]);
                        }
                        dirty_rect = PixelRect {
                            x0: x0 as i32 + t_min_x as i32,
                            y0: y0 as i32 + t_min_y as i32,
                            x1: x0 as i32 + t_max_x as i32,
                            y1: y0 as i32 + t_max_y as i32,
                        };
                        rgba = cropped;
                    }
                } else {
                    dirty_rect = PixelRect {
                        x0: x0 as i32,
                        y0: y0 as i32,
                        x1: x0 as i32,
                        y1: y0 as i32,
                    };
                    rgba = Vec::new();
                }
            }
        }

        if let Some(pr) = persistent_res {
            self.spectral_reservoirs
                .insert(req.brush_slot.to_string(), pr);
        }

        let mut alpha_sum = 0u64;
        let mut alpha_cnt = 0u64;
        for px in rgba.chunks_exact(4) {
            if px[3] > 4 {
                alpha_sum += px[3] as u64;
                alpha_cnt += 1;
            }
        }
        let eff_density = if alpha_cnt > 0 {
            ((alpha_sum as f32) / ((alpha_cnt as f32) * 255.0)).clamp(0.0, 1.0)
        } else {
            0.0
        };

        (
            InkStrokeOutcome {
                dirty_rect,
                active_fluid_tiles: active_tiles,
                reclaimed_tiles: 0,
                reservoir_remaining: None,
                wet_merge_clamped_ratio: 0.0,
                effective_ink_density: eff_density,
                leash_report: None,
            },
            rgba,
        )
    }

    pub fn step_spectral_fluid(
        &mut self,
        layer_id: &str,
        steps: usize,
        dt_s: f32,
        evaporation_enabled: bool,
    ) {
        if let Some(sw) = self.spectral_layers.get_mut(layer_id) {
            sw.step_fluid(steps, dt_s, evaporation_enabled);
        }
    }

    pub fn dry_spectral_layer(&mut self, layer_id: &str, micro_cov_scale: f32) {
        if let Some(sw) = self.spectral_layers.get_mut(layer_id) {
            sw.dry_all_to_fixture(micro_cov_scale);
        }
    }

    pub fn render_spectral_rect_rgba(&self, layer_id: &str, rect: PixelRect) -> Vec<u8> {
        let Some(sw) = self.spectral_layers.get(layer_id) else {
            return Vec::new();
        };
        if rect.is_empty() {
            return Vec::new();
        }
        sw.render_rect_srgb_rgba8(
            rect.x0.max(0) as u32,
            rect.y0.max(0) as u32,
            rect.x1.max(0) as u32,
            rect.y1.max(0) as u32,
        )
    }

    pub fn ensure_layer(
        &mut self,
        layer_id: &str,
        paper_kind: XuanPaperKind,
    ) -> &mut LayerXuanState {
        let seed = splitmix64(self.doc_seed ^ hash_str(layer_id));
        self.layers
            .entry(layer_id.to_string())
            .or_insert_with(|| LayerXuanState::new(PaperSubstrateSpec::from_kind(paper_kind), seed))
    }

    /// V4.6：查询图层指定区域的干湿度窗口诊断（判断破墨/撞水/撞粉“七八分干”时机）。
    pub fn query_wetness_window(&self, layer_id: &str, rect: PixelRect) -> LayerWetnessReport {
        if let Some(sw) = self.spectral_layers.get(layer_id) {
            if !sw.fluids.is_empty() {
                return self.query_spectral_wetness_window(sw, rect);
            }
        }
        if let Some(layer) = self.layers.get(layer_id) {
            layer.query_wetness_window(rect, self.canvas_w, self.canvas_h)
        } else {
            LayerWetnessReport {
                mean_water: 0.0,
                max_water: 0.0,
                wet_px: 0,
                semi_dry_px: 0,
                dry_px: 0,
                phase: "dry".to_string(),
                recommended_technique: "积墨/干皴/重勾（纸面尚未落水）".to_string(),
                estimated_semi_dry_seconds: 0.0,
            }
        }
    }

    fn query_spectral_wetness_window(
        &self,
        sw: &spectral_engine::SpectralInkWorld,
        rect: PixelRect,
    ) -> LayerWetnessReport {
        let r = rect.clamp_to_canvas(self.canvas_w, self.canvas_h);
        if r.is_empty() || sw.fluids.is_empty() {
            return LayerWetnessReport {
                mean_water: 0.0,
                max_water: 0.0,
                wet_px: 0,
                semi_dry_px: 0,
                dry_px: 0,
                phase: "dry".to_string(),
                recommended_technique: "积墨/干皴/重勾（纸面已干透）".to_string(),
                estimated_semi_dry_seconds: 0.0,
            };
        }
        let mut sum_w = 0.0f64;
        let mut max_w = 0.0f32;
        let mut wet_px = 0u32;
        let mut semi_dry_px = 0u32;
        let mut dry_px = 0u32;
        let mut active_cnt = 0u32;
        let tx0 = r.x0.div_euclid(spectral_engine::TILE_SIZE as i32);
        let tx1 = (r.x1 - 1).div_euclid(spectral_engine::TILE_SIZE as i32);
        let ty0 = r.y0.div_euclid(spectral_engine::TILE_SIZE as i32);
        let ty1 = (r.y1 - 1).div_euclid(spectral_engine::TILE_SIZE as i32);
        for ty in ty0..=ty1 {
            let py0 = (ty * spectral_engine::TILE_SIZE as i32).max(r.y0);
            let py1 = ((ty + 1) * spectral_engine::TILE_SIZE as i32).min(r.y1);
            for tx in tx0..=tx1 {
                let coord = tile_field::TileCoord { tx, ty };
                let Some(ft) = sw.fluids.get(&coord) else {
                    continue;
                };
                let px0 = (tx * spectral_engine::TILE_SIZE as i32).max(r.x0);
                let px1 = ((tx + 1) * spectral_engine::TILE_SIZE as i32).min(r.x1);
                for py in py0..py1 {
                    let ly = (py - ty * spectral_engine::TILE_SIZE as i32) as usize;
                    for px in px0..px1 {
                        let lx = (px - tx * spectral_engine::TILE_SIZE as i32) as usize;
                        let ti = ly * spectral_engine::TILE_SIZE + lx;
                        let w_eff = (ft.theta_cap[ti] + ft.h_surf[ti] * 2.5).clamp(0.0, 1.0);
                        if w_eff > 0.02 {
                            sum_w += w_eff as f64;
                            active_cnt += 1;
                            if w_eff > max_w {
                                max_w = w_eff;
                            }
                            if w_eff >= 0.48 {
                                wet_px += 1;
                            } else if w_eff >= 0.14 {
                                semi_dry_px += 1;
                            } else {
                                dry_px += 1;
                            }
                        }
                    }
                }
            }
        }
        let mean_water = if active_cnt > 0 {
            (sum_w / active_cnt as f64) as f32
        } else {
            0.0
        };
        let (phase, rec_tech, eta_s) = if max_w >= 0.48 {
            (
                "saturated",
                "泼墨/趁湿破墨/水撞墨（高含水窗口）",
                (mean_water * 6.0).max(0.5),
            )
        } else if max_w >= 0.14 {
            ("semi_dry", "撞色/润染/半干积墨（最佳破墨窗口）", 0.0)
        } else {
            ("dry", "积墨/干皴/重勾（纸面已干透）", 0.0)
        };
        LayerWetnessReport {
            mean_water,
            max_water: max_w,
            wet_px,
            semi_dry_px,
            dry_px,
            phase: phase.to_string(),
            recommended_technique: rec_tech.to_string(),
            estimated_semi_dry_seconds: eta_s,
        }
    }

    /// V4.7：跨层干湿度窗口查询（合并主图层与指定下层耦合图层的实时含水量，支持非破坏性跨层破墨前探测）。
    pub fn query_wetness_window_coupled(
        &self,
        layer_id: &str,
        couple_layers: &[&str],
        rect: PixelRect,
    ) -> LayerWetnessReport {
        if couple_layers.is_empty() {
            return self.query_wetness_window(layer_id, rect);
        }
        let clipped = rect.clamp_to_canvas(self.canvas_w, self.canvas_h);
        if clipped.is_empty() {
            return self.query_wetness_window(layer_id, rect);
        }
        let mut sources: Vec<&LayerXuanState> = Vec::new();
        if let Some(l) = self.layers.get(layer_id) {
            sources.push(l);
        }
        for &cid in couple_layers {
            if cid != layer_id {
                if let Some(l) = self.layers.get(cid) {
                    sources.push(l);
                }
            }
        }
        if sources.is_empty() {
            return self.query_wetness_window(layer_id, rect);
        }
        // V5.6 性能优化：改为按 64×64 瓦片主序查询，将每像素 BTreeMap 查找降至每瓦片 1 次
        let tx0 = clipped.x0.div_euclid(tile_field::TILE_SIZE as i32);
        let tx1 = (clipped.x1 - 1).div_euclid(tile_field::TILE_SIZE as i32);
        let ty0 = clipped.y0.div_euclid(tile_field::TILE_SIZE as i32);
        let ty1 = (clipped.y1 - 1).div_euclid(tile_field::TILE_SIZE as i32);
        let mut sum_w = 0.0f64;
        let mut max_w = 0.0f32;
        let mut wet_px = 0u32;
        let mut semi_dry_px = 0u32;
        let mut dry_px = 0u32;
        let sampled = clipped.width() * clipped.height();
        let mut tile_flu: Vec<&two_phase_fluid::InkFluidTile> = Vec::with_capacity(sources.len());

        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let c = tile_field::TileCoord::new(tx, ty);
                let (ox, oy) = c.origin_px();
                let lx0 = (clipped.x0 - ox).max(0) as usize;
                let ly0 = (clipped.y0 - oy).max(0) as usize;
                let lx1 = (clipped.x1 - ox).min(tile_field::TILE_SIZE as i32) as usize;
                let ly1 = (clipped.y1 - oy).min(tile_field::TILE_SIZE as i32) as usize;
                tile_flu.clear();
                for l in &sources {
                    if let Some(ft) = l.fluid_tiles.get(c) {
                        tile_flu.push(ft);
                    }
                }
                if tile_flu.is_empty() {
                    dry_px = dry_px.saturating_add(((lx1 - lx0) * (ly1 - ly0)) as u32);
                    continue;
                }
                for ly in ly0..ly1 {
                    let row = ly * tile_field::TILE_SIZE;
                    for lx in lx0..lx1 {
                        let idx = row + lx;
                        let mut w = 0.0f32;
                        for ft in &tile_flu {
                            w = w.max(ft.water[idx]);
                        }
                        sum_w += f64::from(w);
                        if w > max_w {
                            max_w = w;
                        }
                        if w >= 0.45 {
                            wet_px += 1;
                        } else if w >= 0.14 {
                            semi_dry_px += 1;
                        } else {
                            dry_px += 1;
                        }
                    }
                }
            }
        }
        let mean_w = if sampled > 0 {
            (sum_w / sampled as f64) as f32
        } else {
            0.0
        };
        let (phase, rec) = if max_w < 0.06 {
            ("dry", "积墨/干皴/重勾（纸面已干，适合清晰复叠不化散）")
        } else if mean_w >= 0.48 || max_w >= 0.72 {
            ("saturated", "撞水/撞粉/泼彩流淌（含水充沛，墨色剧烈交融）")
        } else if semi_dry_px > 0 && (0.16..0.58).contains(&max_w) {
            (
                "semi_dry_optimal",
                "破墨/宿墨冲撞最佳时机（七八分干黄金窗口：渗而不散、骨肉分明）",
            )
        } else {
            ("wet", "湿破湿/淡墨晕染（纸面润泽，边缘柔和过渡）")
        };
        let evap_rate = sources.first().map_or(0.008, |l| l.spec.evap_rate);
        let eta_secs = if phase == "saturated" || phase == "wet" {
            xuan_substrate::estimate_semi_dry_seconds(mean_w, evap_rate)
        } else {
            0.0
        };
        LayerWetnessReport {
            mean_water: (mean_w * 1000.0).round() / 1000.0,
            max_water: (max_w * 1000.0).round() / 1000.0,
            wet_px,
            semi_dry_px,
            dry_px,
            phase: phase.to_string(),
            recommended_technique: rec.to_string(),
            estimated_semi_dry_seconds: eta_secs,
        }
    }

    fn collect_coupled_alum(
        &self,
        target_layer: &str,
        couple_alum_layers: &[&str],
    ) -> Option<HashMap<tile_field::TileCoord, [u8; tile_field::TILE_PIXELS]>> {
        if couple_alum_layers.is_empty() {
            return None;
        }
        let mut merged: HashMap<tile_field::TileCoord, [u8; tile_field::TILE_PIXELS]> =
            HashMap::new();
        for &cid in couple_alum_layers {
            if cid == target_layer {
                continue;
            }
            if let Some(src_layer) = self.layers.get(cid) {
                for (coord, at) in src_layer.alum_tiles.iter() {
                    let entry = merged
                        .entry(coord)
                        .or_insert([0u8; tile_field::TILE_PIXELS]);
                    for (dst, &v) in entry.iter_mut().zip(at.mask.iter()) {
                        if v > *dst {
                            *dst = v;
                        }
                    }
                }
            }
        }
        if merged.is_empty() {
            None
        } else {
            Some(merged)
        }
    }

    fn collect_coupled_wetness(
        &self,
        target_layer: &str,
        couple_wetness_layers: &[&str],
        roi: PixelRect,
    ) -> Vec<(tile_field::TileCoord, [f32; tile_field::TILE_PIXELS])> {
        if couple_wetness_layers.is_empty() || roi.is_empty() {
            return Vec::new();
        }
        let ts = tile_field::TILE_SIZE as i32;
        let tx0 = (roi.x0 - 32).div_euclid(ts);
        let ty0 = (roi.y0 - 32).div_euclid(ts);
        let tx1 = (roi.x1 + 32).div_euclid(ts);
        let ty1 = (roi.y1 + 32).div_euclid(ts);
        let mut merged: HashMap<tile_field::TileCoord, [f32; tile_field::TILE_PIXELS]> =
            HashMap::new();
        for &cid in couple_wetness_layers {
            if cid == target_layer {
                continue;
            }
            if let Some(src_layer) = self.layers.get(cid) {
                for ty in ty0..=ty1 {
                    for tx in tx0..=tx1 {
                        let c = tile_field::TileCoord::new(tx, ty);
                        if let Some(ft) = src_layer.fluid_tiles.get(c) {
                            if ft.max_water > 0.05 {
                                let entry =
                                    merged.entry(c).or_insert([0.0f32; tile_field::TILE_PIXELS]);
                                for (dst, &w) in entry.iter_mut().zip(ft.water.iter()) {
                                    if w > *dst {
                                        *dst = w;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        merged.into_iter().collect()
    }

    pub fn layer(&self, layer_id: &str) -> Option<&LayerXuanState> {
        self.layers.get(layer_id)
    }

    pub fn layer_mut(&mut self, layer_id: &str) -> Option<&mut LayerXuanState> {
        self.layers.get_mut(layer_id)
    }

    pub fn dip_ink(&mut self, params: &DipInkParams) -> BrushReservoirState {
        let entry = self
            .reservoirs
            .entry(params.brush_slot.clone())
            .or_insert_with(|| BrushReservoirState::from_dip(params));
        entry.apply_dip(params);
        let cloned = entry.clone();
        // 同步写入光谱引擎 2D 蓄墨池，保证 dip_ink 后接 spectral_engine:true 笔触无缝继承蘸墨状态
        let pig_spec = spectral_engine::TileSlotSpec::from_pigment_name(&cloned.pigment_id);
        let belly_mm = self.canvas_physical_spec().px_to_mm(12.0).clamp(1.2, 18.0);
        let spec_res = spectral_engine::GridReservoirState::from_legacy_gradients(
            belly_mm,
            cloned.water_load,
            pig_spec,
            cloned.tip_ink,
            cloned.belly_ink,
            0.0,
            0.0,
        );
        self.spectral_reservoirs
            .insert(params.brush_slot.clone(), spec_res);
        cloned
    }

    pub fn reservoir(&self, brush_slot: &str) -> Option<&BrushReservoirState> {
        self.reservoirs.get(brush_slot)
    }

    /// V6.3 确定性冷重放：直接恢复完整蓄墨器快照（保留跨笔锋势 `carryover` 与累计行笔里程 `total_travel_px`）。
    pub fn restore_reservoir(&mut self, brush_slot: &str, state: BrushReservoirState) {
        self.reservoirs.insert(brush_slot.to_string(), state);
    }

    pub fn apply_alum_stroke(
        &mut self,
        layer_id: &str,
        paper_kind: XuanPaperKind,
        points: &[(f32, f32)],
        radius_px: f32,
        strength: f32,
    ) -> PixelRect {
        let (cw, ch) = (self.canvas_w, self.canvas_h);
        let layer = self.ensure_layer(layer_id, paper_kind);
        stamp_alum_stroke(&mut layer.alum_tiles, points, radius_px, strength, cw, ch)
    }

    pub fn apply_alum_rect(
        &mut self,
        layer_id: &str,
        paper_kind: XuanPaperKind,
        rect: PixelRect,
        strength: f32,
    ) -> PixelRect {
        let (cw, ch) = (self.canvas_w, self.canvas_h);
        let layer = self.ensure_layer(layer_id, paper_kind);
        stamp_alum_rect(&mut layer.alum_tiles, rect, strength, cw, ch)
    }

    /// 执行一笔 3D 笔毫落墨 + 双相流体渗流演进。
    pub fn apply_stroke(&mut self, req: &InkStrokeRequest<'_>) -> InkStrokeOutcome {
        let stroke_seed =
            splitmix64(self.doc_seed ^ req.atom_seq.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let (cw, ch) = (self.canvas_w, self.canvas_h);
        let mut params = self.step_params;
        let eff_symmetric_wash =
            req.symmetric_wash || (req.crisp_tip_edge <= 1e-4 && req.edge_darkening == Some(0.0));
        if let Some(ed) = req.edge_darkening {
            params.coffee_ring_strength = (ed * 3.0).clamp(0.0, 1.2);
        } else if eff_symmetric_wash {
            params.coffee_ring_strength = 0.0;
        } else if req.po_mo_wet_gate && req.wet_overlap_ceiling > 0.5 {
            // 大笔湿融叠加破墨且未显式开启 edge_darkening 时抑制咖啡环黑边，避免产生胶囊轮廓环
            params.coffee_ring_strength *= 0.22;
        }
        params.pomo_core_sharpness = req.pomo_core_sharpness.clamp(0.0, 1.0);
        params.pomo_diffusion_radius_px = req.pomo_diffusion_radius_px.clamp(0.0, 32.0);
        params.backrun_rim_strength = req.backrun_rim_strength.map(|v| v.clamp(0.0, 1.0));
        params.backrun_rim_width_px = req.backrun_rim_width_px.map(|v| v.clamp(0.5, 4.0));
        let eff_pomo_feather = if req.pomo_feather_softness > 1e-4 {
            req.pomo_feather_softness.clamp(0.0, 1.0)
        } else if req.po_mo_wet_gate {
            0.55
        } else {
            0.0
        };
        params.pomo_feather_softness = eff_pomo_feather;
        params.backrun_strength = if eff_symmetric_wash {
            0.0
        } else {
            req.backrun_strength.clamp(0.0, 1.0)
        };
        params.ink_glue = req.ink_glue;
        params.gravity_angle_deg = req.gravity_angle_deg;
        params.gravity_strength = req.gravity_strength.clamp(0.0, 1.0);

        let mut temp_res = if req.use_reservoir {
            self.reservoirs
                .entry(req.brush_slot.to_string())
                .or_default()
                .clone()
        } else {
            BrushReservoirState {
                tip_ink: req.fallback_tip_ink.clamp(0.0, 1.0),
                belly_ink: req.fallback_belly_ink.clamp(0.0, 1.0),
                water_load: req.fallback_water.clamp(0.0, 1.0),
                tip_rgb: req.fallback_tip_rgb,
                belly_rgb: req.fallback_belly_rgb,
                pigment_id: req.pigment_type.to_string(),
                total_travel_px: 0.0,
                carryover: BrushTipCarryover::default(),
            }
        };

        let pigment_name = if req.use_reservoir && !temp_res.pigment_id.is_empty() {
            temp_res.pigment_id.as_str()
        } else {
            req.pigment_type
        };
        let pigment = PigmentPhysicsSpec::resolve(pigment_name);
        let (paper_spec, paper_seed) = self
            .layers
            .get(req.layer_id)
            .map(|l| (l.spec, l.seed))
            .unwrap_or_else(|| {
                (
                    PaperSubstrateSpec::from_kind(req.paper_kind),
                    splitmix64(self.doc_seed ^ hash_str(req.layer_id)),
                )
            });

        let raster_cfg = BristleRasterConfig {
            profile: resolve_request_bristle_profile(req),
            pigment,
            paper: paper_spec,
            seed: stroke_seed,
            paper_seed,
            canvas_w: cw,
            canvas_h: ch,
            ink_density: 1.18,
            asymmetric_feather: req.asymmetric_feather,
            entry_style: req.entry_style,
            exit_style: req.exit_style,
            splay_boost: req.splay_boost,
            ink_load_direction: req.ink_load_direction,
            crisp_tip_edge: req.crisp_tip_edge,
            nib_aspect_ratio: req.nib_aspect_ratio,
            preserve_stroke_width: req.preserve_stroke_width,
            nib_angle_deg: req.nib_angle_deg,
            corner_pivot_flare: req.corner_pivot_flare,
            spline_tension: req.spline_tension,
            corner_angle_deg: req.corner_angle_deg,
            water_dilutes_ink: req.water_dilutes_ink,
            fiber_edge_roughness: req.fiber_edge_roughness,
            entry_angle_deg: req.entry_angle_deg,
            corner_style: req.corner_style,
            paper_bite: req.paper_bite,
            trim_wet_merge_halo: req.evolve_steps == 0 && req.wet_overlap_ceiling > 0.01,
            speed_dynamics: req.speed_dynamics,
            stateless_stroke: !req.use_reservoir,
            depletion_scale: req.depletion_scale,
            reservoir_capacity: req.reservoir_capacity,
            ink_floor: req.ink_floor,
            centrifugal_splay: req.centrifugal_splay,
            nib_orientation: req.nib_orientation,
            nib_offset_deg: req.nib_offset_deg,
            symmetric_wash: eff_symmetric_wash,
            cun_ca: req.cun_ca,
            aged_warmth: req.aged_warmth,
            edge_mode: req.edge_mode,
            stroke_carryover: req.stroke_carryover || req.qiansi_connect,
            micro_reverse_hook: req.micro_reverse_hook,
            pressure_curve: req.pressure_curve.clone(),
            speed_curve: req.speed_curve.clone(),
            side_ink_gradient: req.side_ink_gradient,
            side_ink_min_ratio: req.side_ink_min_ratio,
            tip_side: req.tip_side,
            dry_edge_crispness: req.dry_edge_crispness,
            longitudinal_ink_gradient: req.longitudinal_ink_gradient,
            pomo_feather_softness: eff_pomo_feather * (1.0 - params.pomo_core_sharpness),
            edge_soft: req.edge_soft.clamp(0.0, 1.0),
            tip_taper_ratio: req.tip_taper_ratio,
            entry_taper_ratio: req.entry_taper_ratio,
            lift_fade_length: req.lift_fade_length,
            exit_feather_spread: req.exit_feather_spread,
            ink_curve: req.ink_curve.to_vec(),
            split_onset_t: req.split_onset_t,
            split_cluster_variance: req.split_cluster_variance,
            split_channel_depth: req.split_channel_depth,
            split_transition_width: req.split_transition_width,
            split_fan_spread: req.split_fan_spread,
            backrun_rim_strength: req.backrun_rim_strength,
            backrun_rim_width_px: req.backrun_rim_width_px,
            side_edge_asymmetry: req.side_edge_asymmetry,
            root_color: req.root_color.map(|c| {
                [
                    f32::from(c[0]) / 255.0,
                    f32::from(c[1]) / 255.0,
                    f32::from(c[2]) / 255.0,
                ]
            }),
        };

        let req_tip_cap = if !req.use_reservoir && req.cun_ca.is_enabled() {
            Some(req.fallback_tip_ink.clamp(0.20, 1.0))
        } else {
            None
        };
        apply_zhuang_ku_phase_override(&mut temp_res, req.zhuang_ku_phase, req.ink_floor);
        if let Some(cap) = req_tip_cap {
            temp_res.tip_ink = temp_res.tip_ink.min(cap);
            temp_res.belly_ink = temp_res.belly_ink.min(cap * 0.75);
        }
        let qiansi_owned: Vec<StrokeSamplePoint>;
        let stroke_points: &[StrokeSamplePoint] =
            if req.qiansi_connect && temp_res.carryover.valid && req.points.len() >= 2 {
                let p0 = req.points[0];
                let p1 = req.points[1];
                let dx = p1.x - p0.x;
                let dy = p1.y - p0.y;
                let d = (dx * dx + dy * dy).sqrt();
                let next_dir = if d > 1e-4 {
                    [dx / d, dy / d]
                } else {
                    [1.0, 0.0]
                };
                let lig = synthesize_qiansi_points(
                    temp_res.carryover.last_end_pos,
                    temp_res.carryover.last_dir,
                    [p0.x, p0.y],
                    next_dir,
                    req.size_px,
                );
                if lig.is_empty() {
                    req.points
                } else {
                    let mut v = Vec::with_capacity(lig.len() + req.points.len());
                    v.extend_from_slice(&lig);
                    v.extend_from_slice(req.points);
                    qiansi_owned = v;
                    &qiansi_owned
                }
            } else {
                req.points
            };
        let deposit_buf = rasterize_stroke_buffer(stroke_points, &raster_cfg, &mut temp_res);
        let ext_alum = self.collect_coupled_alum(req.layer_id, req.couple_alum_layers);
        let ext_wet =
            self.collect_coupled_wetness(req.layer_id, req.couple_wetness_layers, deposit_buf.rect);
        let max_tiles = self.max_active_fluid_tiles;
        let layer = self.ensure_layer(req.layer_id, req.paper_kind);
        if req.ink_floor_luma > 1e-4 {
            let rf = req.ink_floor_luma.clamp(0.0, 0.45);
            // 同层先铺淡墨再压浓/焦墨时允许更暗墨阶下调图层底限，避免首笔淡墨将整层永久锁死在浅灰
            layer.ink_floor_luma = if layer.ink_floor_luma <= 1e-4 {
                rf
            } else {
                layer.ink_floor_luma.min(rf)
            };
        } else if req.wet_overlap_ceiling >= 0.70 && req.wet_overlap_ceiling < 0.95 {
            // ink_wet_merge 多遍叠墨自动启用丝绒炭黑呼吸底限（≈RGB 27），避免塌陷成无纹理死黑柏油
            layer.ink_floor_luma = if layer.ink_floor_luma <= 1e-4 {
                0.105
            } else {
                layer.ink_floor_luma.min(0.105)
            };
        } else if req.fallback_tip_ink >= 0.78 && req.wet_overlap_ceiling < 0.50 {
            // 显式焦墨/浓墨（ink_floor_luma=0）压黑时解除早期淡墨留下的高亮度底限
            layer.ink_floor_luma = 0.0;
        }
        for (coord, wbuf) in &ext_wet {
            let ft = layer
                .fluid_tiles
                .get_or_insert_with(*coord, two_phase_fluid::InkFluidTile::default);
            let mut max_w = ft.max_water;
            for (dst, &uw) in ft.water.iter_mut().zip(wbuf.iter()) {
                let bridged = uw * 0.78;
                if bridged > *dst {
                    *dst = bridged;
                }
                if *dst > max_w {
                    max_w = *dst;
                }
            }
            ft.max_water = max_w;
            ft.last_touched_seq = req.atom_seq;
        }
        let eff_wet_repel = if req.wet_repulsion > 1e-3 {
            req.wet_repulsion
        } else if req.po_mo_wet_gate {
            0.48
        } else {
            0.0
        };
        let wet_under_stroke = req.evolve_steps >= 2
            && !req.po_mo_wet_gate
            && has_wet_ink_under_rect(layer, deposit_buf.rect);
        let (dep_rect, wet_merge_clamped_ratio) = deposit_stroke_to_layer_with_wet_physics(
            layer,
            &deposit_buf,
            req.po_mo_wet_gate || !ext_wet.is_empty(),
            req.advection_mode,
            if eff_symmetric_wash && req.wet_overlap_ceiling > 1e-3 {
                req.wet_overlap_ceiling.max(0.98)
            } else {
                req.wet_overlap_ceiling
            },
            req.water_backrun_strength,
            eff_wet_repel,
        );
        if !dep_rect.is_empty() {
            let tx0 = dep_rect.x0.div_euclid(tile_field::TILE_SIZE as i32);
            let tx1 = (dep_rect.x1 - 1).div_euclid(tile_field::TILE_SIZE as i32);
            let ty0 = dep_rect.y0.div_euclid(tile_field::TILE_SIZE as i32);
            let ty1 = (dep_rect.y1 - 1).div_euclid(tile_field::TILE_SIZE as i32);
            for ty in ty0..=ty1 {
                for tx in tx0..=tx1 {
                    if let Some(t) = layer
                        .fluid_tiles
                        .get_mut(tile_field::TileCoord::new(tx, ty))
                    {
                        t.last_touched_seq = req.atom_seq;
                    }
                }
            }
        }
        let eff_evolve_steps = if req.evolve_steps > 0
            && req.po_mo_wet_gate
            && params.pomo_diffusion_radius_px > 0.0
        {
            req.evolve_steps
                .max((params.pomo_diffusion_radius_px * 0.65).ceil() as usize)
                .min(24)
        } else if req.evolve_steps > 0
            && wet_under_stroke
            && (0.24..=0.52).contains(&req.fallback_water)
        {
            req.evolve_steps.max(20)
        } else {
            req.evolve_steps
        };
        let (step_rect, mut reclaimed) = if eff_evolve_steps > 0 && !dep_rect.is_empty() {
            step_layer_fluid_coupled(
                layer,
                cw,
                ch,
                eff_evolve_steps,
                &params,
                Some(dep_rect),
                ext_alum.as_ref(),
            )
        } else {
            (PixelRect::empty(), 0)
        };
        let dirty_rect = dep_rect.union(step_rect).clamp_to_canvas(cw, ch);
        reclaimed += hibernate_excess_fluid_tiles_protected(layer, max_tiles, Some(dirty_rect));
        let active_fluid_tiles = layer.fluid_tiles.len();

        let remaining = if req.use_reservoir {
            self.reservoirs
                .insert(req.brush_slot.to_string(), temp_res.clone());
            Some(temp_res)
        } else {
            None
        };

        InkStrokeOutcome {
            dirty_rect: dep_rect.union(step_rect).clamp_to_canvas(cw, ch),
            active_fluid_tiles,
            reclaimed_tiles: reclaimed,
            reservoir_remaining: remaining,
            wet_merge_clamped_ratio,
            effective_ink_density: deposit_buf.effective_ink_density,
            leash_report: None,
        }
    }

    /// V4.4 需求 0（方案 A）：执行一笔物理笔触并仅导出相对落笔前的净增量 Delta RGBA8。
    /// 与 `ink_multiply` 组合时严格避免历史墨层二次叠黑与脏矩形接缝。
    pub fn apply_stroke_with_delta(
        &mut self,
        req: &InkStrokeRequest<'_>,
    ) -> (InkStrokeOutcome, Vec<u8>) {
        let stroke_seed =
            splitmix64(self.doc_seed ^ req.atom_seq.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let (cw, ch) = (self.canvas_w, self.canvas_h);
        let mut params = self.step_params;
        let eff_symmetric_wash =
            req.symmetric_wash || (req.crisp_tip_edge <= 1e-4 && req.edge_darkening == Some(0.0));
        if let Some(ed) = req.edge_darkening {
            params.coffee_ring_strength = (ed * 3.0).clamp(0.0, 1.2);
        } else if eff_symmetric_wash {
            params.coffee_ring_strength = 0.0;
        } else if req.po_mo_wet_gate && req.wet_overlap_ceiling > 0.5 {
            // 大笔湿融叠加破墨且未显式开启 edge_darkening 时抑制咖啡环黑边，避免产生胶囊轮廓环
            params.coffee_ring_strength *= 0.22;
        }
        params.pomo_core_sharpness = req.pomo_core_sharpness.clamp(0.0, 1.0);
        params.pomo_diffusion_radius_px = req.pomo_diffusion_radius_px.clamp(0.0, 32.0);
        params.backrun_rim_strength = req.backrun_rim_strength.map(|v| v.clamp(0.0, 1.0));
        params.backrun_rim_width_px = req.backrun_rim_width_px.map(|v| v.clamp(0.5, 4.0));
        let eff_pomo_feather = if req.pomo_feather_softness > 1e-4 {
            req.pomo_feather_softness.clamp(0.0, 1.0)
        } else if req.po_mo_wet_gate {
            0.55
        } else {
            0.0
        };
        params.pomo_feather_softness = eff_pomo_feather;
        params.backrun_strength = if eff_symmetric_wash {
            0.0
        } else {
            req.backrun_strength.clamp(0.0, 1.0)
        };
        params.ink_glue = req.ink_glue;
        params.gravity_angle_deg = req.gravity_angle_deg;
        params.gravity_strength = req.gravity_strength.clamp(0.0, 1.0);

        let mut temp_res = if req.use_reservoir {
            self.reservoirs
                .entry(req.brush_slot.to_string())
                .or_default()
                .clone()
        } else {
            BrushReservoirState {
                tip_ink: req.fallback_tip_ink.clamp(0.0, 1.0),
                belly_ink: req.fallback_belly_ink.clamp(0.0, 1.0),
                water_load: req.fallback_water.clamp(0.0, 1.0),
                tip_rgb: req.fallback_tip_rgb,
                belly_rgb: req.fallback_belly_rgb,
                pigment_id: req.pigment_type.to_string(),
                total_travel_px: 0.0,
                carryover: BrushTipCarryover::default(),
            }
        };

        let pigment_name = if req.use_reservoir && !temp_res.pigment_id.is_empty() {
            temp_res.pigment_id.as_str()
        } else {
            req.pigment_type
        };
        let pigment = PigmentPhysicsSpec::resolve(pigment_name);
        let (paper_spec, paper_seed) = self
            .layers
            .get(req.layer_id)
            .map(|l| (l.spec, l.seed))
            .unwrap_or_else(|| {
                (
                    PaperSubstrateSpec::from_kind(req.paper_kind),
                    splitmix64(self.doc_seed ^ hash_str(req.layer_id)),
                )
            });

        let raster_cfg = BristleRasterConfig {
            profile: resolve_request_bristle_profile(req),
            pigment,
            paper: paper_spec,
            seed: stroke_seed,
            paper_seed,
            canvas_w: cw,
            canvas_h: ch,
            ink_density: 1.18,
            asymmetric_feather: req.asymmetric_feather,
            entry_style: req.entry_style,
            exit_style: req.exit_style,
            splay_boost: req.splay_boost,
            ink_load_direction: req.ink_load_direction,
            crisp_tip_edge: req.crisp_tip_edge,
            nib_aspect_ratio: req.nib_aspect_ratio,
            preserve_stroke_width: req.preserve_stroke_width,
            nib_angle_deg: req.nib_angle_deg,
            corner_pivot_flare: req.corner_pivot_flare,
            spline_tension: req.spline_tension,
            corner_angle_deg: req.corner_angle_deg,
            water_dilutes_ink: req.water_dilutes_ink,
            fiber_edge_roughness: req.fiber_edge_roughness,
            entry_angle_deg: req.entry_angle_deg,
            corner_style: req.corner_style,
            paper_bite: req.paper_bite,
            trim_wet_merge_halo: req.evolve_steps == 0 && req.wet_overlap_ceiling > 0.01,
            speed_dynamics: req.speed_dynamics,
            stateless_stroke: !req.use_reservoir,
            depletion_scale: req.depletion_scale,
            reservoir_capacity: req.reservoir_capacity,
            ink_floor: req.ink_floor,
            centrifugal_splay: req.centrifugal_splay,
            nib_orientation: req.nib_orientation,
            nib_offset_deg: req.nib_offset_deg,
            symmetric_wash: eff_symmetric_wash,
            cun_ca: req.cun_ca,
            aged_warmth: req.aged_warmth,
            edge_mode: req.edge_mode,
            stroke_carryover: req.stroke_carryover || req.qiansi_connect,
            micro_reverse_hook: req.micro_reverse_hook,
            pressure_curve: req.pressure_curve.clone(),
            speed_curve: req.speed_curve.clone(),
            side_ink_gradient: req.side_ink_gradient,
            side_ink_min_ratio: req.side_ink_min_ratio,
            tip_side: req.tip_side,
            dry_edge_crispness: req.dry_edge_crispness,
            longitudinal_ink_gradient: req.longitudinal_ink_gradient,
            pomo_feather_softness: eff_pomo_feather * (1.0 - params.pomo_core_sharpness),
            edge_soft: req.edge_soft.clamp(0.0, 1.0),
            tip_taper_ratio: req.tip_taper_ratio,
            entry_taper_ratio: req.entry_taper_ratio,
            lift_fade_length: req.lift_fade_length,
            exit_feather_spread: req.exit_feather_spread,
            ink_curve: req.ink_curve.to_vec(),
            split_onset_t: req.split_onset_t,
            split_cluster_variance: req.split_cluster_variance,
            split_channel_depth: req.split_channel_depth,
            split_transition_width: req.split_transition_width,
            split_fan_spread: req.split_fan_spread,
            backrun_rim_strength: req.backrun_rim_strength,
            backrun_rim_width_px: req.backrun_rim_width_px,
            side_edge_asymmetry: req.side_edge_asymmetry,
            root_color: req.root_color.map(|c| {
                [
                    f32::from(c[0]) / 255.0,
                    f32::from(c[1]) / 255.0,
                    f32::from(c[2]) / 255.0,
                ]
            }),
        };

        apply_zhuang_ku_phase_override(&mut temp_res, req.zhuang_ku_phase, req.ink_floor);
        let qiansi_owned: Vec<StrokeSamplePoint>;
        let stroke_points: &[StrokeSamplePoint] =
            if req.qiansi_connect && temp_res.carryover.valid && req.points.len() >= 2 {
                let p0 = req.points[0];
                let p1 = req.points[1];
                let dx = p1.x - p0.x;
                let dy = p1.y - p0.y;
                let d = (dx * dx + dy * dy).sqrt();
                let next_dir = if d > 1e-4 {
                    [dx / d, dy / d]
                } else {
                    [1.0, 0.0]
                };
                let lig = synthesize_qiansi_points(
                    temp_res.carryover.last_end_pos,
                    temp_res.carryover.last_dir,
                    [p0.x, p0.y],
                    next_dir,
                    req.size_px,
                );
                if lig.is_empty() {
                    req.points
                } else {
                    let mut v = Vec::with_capacity(lig.len() + req.points.len());
                    v.extend_from_slice(&lig);
                    v.extend_from_slice(req.points);
                    qiansi_owned = v;
                    &qiansi_owned
                }
            } else {
                req.points
            };
        let deposit_buf = rasterize_stroke_buffer(stroke_points, &raster_cfg, &mut temp_res);
        let snap_rect = if deposit_buf.rect.is_empty() {
            PixelRect::empty()
        } else {
            let ts = tile_field::TILE_SIZE as i32;
            let pad = (req.evolve_steps as i32 + 4).min(24);
            let base_tx0 = (deposit_buf.rect.x0 - pad).div_euclid(ts).max(0);
            let base_ty0 = (deposit_buf.rect.y0 - pad).div_euclid(ts).max(0);
            let base_tx1 = (deposit_buf.rect.x1 + pad - 1).div_euclid(ts);
            let base_ty1 = (deposit_buf.rect.y1 + pad - 1).div_euclid(ts);
            // V5.1 性能优化：仅当存在已激活湿瓦片邻接时才外扩 1-tile halo，干纸落笔保持紧致快照（降内存带宽 60%+）
            let has_wet_halo = req.evolve_steps > 0
                && self.layers.get(req.layer_id).is_some_and(|l| {
                    !l.fluid_tiles.is_empty()
                        && l.fluid_tiles.iter().any(|(c, _)| {
                            c.tx >= base_tx0 - 1
                                && c.tx <= base_tx1 + 1
                                && c.ty >= base_ty0 - 1
                                && c.ty <= base_ty1 + 1
                        })
                });
            let (tx0, ty0, tx1, ty1) = if has_wet_halo {
                (
                    (base_tx0 - 1).max(0),
                    (base_ty0 - 1).max(0),
                    base_tx1 + 1,
                    base_ty1 + 1,
                )
            } else {
                (base_tx0, base_ty0, base_tx1, base_ty1)
            };
            PixelRect {
                x0: tx0 * ts,
                y0: ty0 * ts,
                x1: (tx1 + 1) * ts,
                y1: (ty1 + 1) * ts,
            }
            .clamp_to_canvas(cw, ch)
        };
        let ext_alum = self.collect_coupled_alum(req.layer_id, req.couple_alum_layers);
        let ext_wet =
            self.collect_coupled_wetness(req.layer_id, req.couple_wetness_layers, snap_rect);
        let max_tiles = self.max_active_fluid_tiles;
        let layer = self.ensure_layer(req.layer_id, req.paper_kind);
        if req.ink_floor_luma > 1e-4 {
            let rf = req.ink_floor_luma.clamp(0.0, 0.45);
            layer.ink_floor_luma = if layer.ink_floor_luma <= 1e-4 {
                rf
            } else {
                layer.ink_floor_luma.min(rf)
            };
        } else if req.wet_overlap_ceiling >= 0.70 && req.wet_overlap_ceiling < 0.95 {
            layer.ink_floor_luma = if layer.ink_floor_luma <= 1e-4 {
                0.105
            } else {
                layer.ink_floor_luma.min(0.105)
            };
        } else if req.fallback_tip_ink >= 0.78 && req.wet_overlap_ceiling < 0.50 {
            layer.ink_floor_luma = 0.0;
        }
        let pre_snap = layer.snapshot_rect(snap_rect, cw, ch);
        for (coord, wbuf) in &ext_wet {
            let ft = layer
                .fluid_tiles
                .get_or_insert_with(*coord, two_phase_fluid::InkFluidTile::default);
            let mut max_w = ft.max_water;
            for (dst, &uw) in ft.water.iter_mut().zip(wbuf.iter()) {
                let bridged = uw * 0.78;
                if bridged > *dst {
                    *dst = bridged;
                }
                if *dst > max_w {
                    max_w = *dst;
                }
            }
            ft.max_water = max_w;
            ft.last_touched_seq = req.atom_seq;
        }

        let eff_wet_repel = if req.wet_repulsion > 1e-3 {
            req.wet_repulsion
        } else if req.po_mo_wet_gate {
            0.48
        } else {
            0.0
        };
        let wet_under_stroke = req.evolve_steps >= 2
            && !req.po_mo_wet_gate
            && has_wet_ink_under_rect(layer, deposit_buf.rect);
        let (dep_rect, wet_merge_clamped_ratio) = deposit_stroke_to_layer_with_wet_physics(
            layer,
            &deposit_buf,
            req.po_mo_wet_gate || !ext_wet.is_empty(),
            req.advection_mode,
            if eff_symmetric_wash && req.wet_overlap_ceiling > 1e-3 {
                req.wet_overlap_ceiling.max(0.98)
            } else {
                req.wet_overlap_ceiling
            },
            req.water_backrun_strength,
            eff_wet_repel,
        );
        if !dep_rect.is_empty() {
            let tx0 = dep_rect.x0.div_euclid(tile_field::TILE_SIZE as i32);
            let tx1 = (dep_rect.x1 - 1).div_euclid(tile_field::TILE_SIZE as i32);
            let ty0 = dep_rect.y0.div_euclid(tile_field::TILE_SIZE as i32);
            let ty1 = (dep_rect.y1 - 1).div_euclid(tile_field::TILE_SIZE as i32);
            for ty in ty0..=ty1 {
                for tx in tx0..=tx1 {
                    if let Some(t) = layer
                        .fluid_tiles
                        .get_mut(tile_field::TileCoord::new(tx, ty))
                    {
                        t.last_touched_seq = req.atom_seq;
                    }
                }
            }
        }
        let eff_evolve_steps = if req.evolve_steps > 0
            && req.po_mo_wet_gate
            && params.pomo_diffusion_radius_px > 0.0
        {
            req.evolve_steps
                .max((params.pomo_diffusion_radius_px * 0.65).ceil() as usize)
                .min(24)
        } else if req.evolve_steps > 0
            && wet_under_stroke
            && (0.24..=0.52).contains(&req.fallback_water)
        {
            req.evolve_steps.max(20)
        } else {
            req.evolve_steps
        };
        let (step_rect, mut reclaimed) = if eff_evolve_steps > 0 && !dep_rect.is_empty() {
            step_layer_fluid_coupled(
                layer,
                cw,
                ch,
                eff_evolve_steps,
                &params,
                Some(dep_rect),
                ext_alum.as_ref(),
            )
        } else {
            (PixelRect::empty(), 0)
        };
        let dirty_rect = dep_rect.union(step_rect).clamp_to_canvas(cw, ch);
        reclaimed += hibernate_excess_fluid_tiles_protected(layer, max_tiles, Some(dirty_rect));
        let delta_rgba = layer.render_rect_delta_rgba(dirty_rect, &pre_snap, cw, ch);
        let active_fluid_tiles = layer.fluid_tiles.len();

        let remaining = if req.use_reservoir {
            self.reservoirs
                .insert(req.brush_slot.to_string(), temp_res.clone());
            Some(temp_res)
        } else {
            None
        };

        (
            InkStrokeOutcome {
                dirty_rect,
                active_fluid_tiles,
                reclaimed_tiles: reclaimed,
                reservoir_remaining: remaining,
                wet_merge_clamped_ratio,
                effective_ink_density: deposit_buf.effective_ink_density,
                leash_report: None,
            },
            delta_rgba,
        )
    }

    /// V4.9 P0-2b：执行原生写意泼墨大块面（`ink_wash_patch`），直接注入双相毛细流体场。
    pub fn apply_wash_patch(
        &mut self,
        req: &wash_patch::InkWashPatchRequest<'_>,
    ) -> InkStrokeOutcome {
        let (cw, ch) = (self.canvas_w, self.canvas_h);
        let mut params = self.step_params;
        // V5.0.1 P0-2：对 ink_wash_patch 外缘 coffee_ring_strength 乘以平滑阻尼因子，消除高含水外缘双环
        let water_damp = (1.0 - ((req.water - 0.45) * 1.15).clamp(0.0, 0.72)).clamp(0.18, 1.0);
        if let Some(ed) = req.edge_darkening {
            params.coffee_ring_strength = (ed * 0.55 * water_damp).clamp(0.0, 0.28);
        } else {
            params.coffee_ring_strength =
                (params.coffee_ring_strength * 0.22 * water_damp).clamp(0.0, 0.14);
        }
        params.backrun_strength = req.backrun_strength.clamp(0.0, 1.0);
        params.gravity_angle_deg = req.gravity_angle_deg;
        params.gravity_strength = req.gravity_strength.clamp(0.0, 1.0);

        let pigment = PigmentPhysicsSpec::resolve(req.pigment_type);
        let (paper_spec, paper_seed) = self
            .layers
            .get(req.layer_id)
            .map(|l| (l.spec, l.seed))
            .unwrap_or_else(|| {
                (
                    PaperSubstrateSpec::from_kind(req.paper_kind),
                    splitmix64(self.doc_seed ^ hash_str(req.layer_id)),
                )
            });

        let deposit_buf =
            wash_patch::rasterize_wash_patch_buffer(req, pigment, &paper_spec, paper_seed, cw, ch);
        let ext_alum = self.collect_coupled_alum(req.layer_id, req.couple_alum_layers);
        let ext_wet =
            self.collect_coupled_wetness(req.layer_id, req.couple_wetness_layers, deposit_buf.rect);
        let max_tiles = self.max_active_fluid_tiles;
        let layer = self.ensure_layer(req.layer_id, req.paper_kind);
        if req.wet_overlap_ceiling >= 0.70 && req.wet_overlap_ceiling < 0.95 {
            // ink_wet_merge 多遍叠墨自动启用丝绒炭黑呼吸底限（≈RGB 27），避免塌陷成无纹理死黑柏油
            layer.ink_floor_luma = layer.ink_floor_luma.max(0.105);
        }
        for (coord, wbuf) in &ext_wet {
            let ft = layer
                .fluid_tiles
                .get_or_insert_with(*coord, two_phase_fluid::InkFluidTile::default);
            let mut max_w = ft.max_water;
            for (dst, &uw) in ft.water.iter_mut().zip(wbuf.iter()) {
                let bridged = uw * 0.78;
                if bridged > *dst {
                    *dst = bridged;
                }
                if *dst > max_w {
                    max_w = *dst;
                }
            }
            ft.max_water = max_w;
            ft.last_touched_seq = req.atom_seq;
        }
        let (dep_rect, wet_merge_clamped_ratio) = deposit_stroke_to_layer_tracked(
            layer,
            &deposit_buf,
            !ext_wet.is_empty(),
            AdvectionMode::Normal,
            req.wet_overlap_ceiling,
        );
        if !dep_rect.is_empty() {
            let tx0 = dep_rect.x0.div_euclid(tile_field::TILE_SIZE as i32);
            let tx1 = (dep_rect.x1 - 1).div_euclid(tile_field::TILE_SIZE as i32);
            let ty0 = dep_rect.y0.div_euclid(tile_field::TILE_SIZE as i32);
            let ty1 = (dep_rect.y1 - 1).div_euclid(tile_field::TILE_SIZE as i32);
            for ty in ty0..=ty1 {
                for tx in tx0..=tx1 {
                    if let Some(t) = layer
                        .fluid_tiles
                        .get_mut(tile_field::TileCoord::new(tx, ty))
                    {
                        t.last_touched_seq = req.atom_seq;
                    }
                }
            }
        }
        let (step_rect, mut reclaimed) = if req.evolve_steps > 0 && !dep_rect.is_empty() {
            step_layer_fluid_coupled(
                layer,
                cw,
                ch,
                req.evolve_steps,
                &params,
                Some(dep_rect),
                ext_alum.as_ref(),
            )
        } else {
            (PixelRect::empty(), 0)
        };
        let dirty_rect = dep_rect.union(step_rect).clamp_to_canvas(cw, ch);
        reclaimed += hibernate_excess_fluid_tiles_protected(layer, max_tiles, Some(dirty_rect));
        let active_fluid_tiles = layer.fluid_tiles.len();
        InkStrokeOutcome {
            dirty_rect,
            active_fluid_tiles,
            reclaimed_tiles: reclaimed,
            reservoir_remaining: None,
            wet_merge_clamped_ratio,
            effective_ink_density: req.ink_amount.clamp(0.05, 1.0),
            leash_report: None,
        }
    }

    /// V4.9 P0-2b：执行原生泼墨大块面并仅导出净增量 Delta RGBA8。
    pub fn apply_wash_patch_with_delta(
        &mut self,
        req: &wash_patch::InkWashPatchRequest<'_>,
    ) -> (InkStrokeOutcome, Vec<u8>) {
        let (cw, ch) = (self.canvas_w, self.canvas_h);
        let mut params = self.step_params;
        // V5.0.1 P0-2：对 ink_wash_patch 外缘 coffee_ring_strength 乘以平滑阻尼因子，消除高含水外缘双环
        let water_damp = (1.0 - ((req.water - 0.45) * 1.15).clamp(0.0, 0.72)).clamp(0.18, 1.0);
        if let Some(ed) = req.edge_darkening {
            params.coffee_ring_strength = (ed * 0.55 * water_damp).clamp(0.0, 0.28);
        } else {
            params.coffee_ring_strength =
                (params.coffee_ring_strength * 0.22 * water_damp).clamp(0.0, 0.14);
        }
        params.backrun_strength = req.backrun_strength.clamp(0.0, 1.0);
        params.gravity_angle_deg = req.gravity_angle_deg;
        params.gravity_strength = req.gravity_strength.clamp(0.0, 1.0);

        let pigment = PigmentPhysicsSpec::resolve(req.pigment_type);
        let (paper_spec, paper_seed) = self
            .layers
            .get(req.layer_id)
            .map(|l| (l.spec, l.seed))
            .unwrap_or_else(|| {
                (
                    PaperSubstrateSpec::from_kind(req.paper_kind),
                    splitmix64(self.doc_seed ^ hash_str(req.layer_id)),
                )
            });

        let deposit_buf =
            wash_patch::rasterize_wash_patch_buffer(req, pigment, &paper_spec, paper_seed, cw, ch);
        let snap_rect = if deposit_buf.rect.is_empty() {
            PixelRect::empty()
        } else {
            let ts = tile_field::TILE_SIZE as i32;
            let pad = (req.evolve_steps as i32 + 4).min(24);
            let base_tx0 = (deposit_buf.rect.x0 - pad).div_euclid(ts).max(0);
            let base_ty0 = (deposit_buf.rect.y0 - pad).div_euclid(ts).max(0);
            let base_tx1 = (deposit_buf.rect.x1 + pad - 1).div_euclid(ts);
            let base_ty1 = (deposit_buf.rect.y1 + pad - 1).div_euclid(ts);
            // V5.1 性能优化：仅当存在已激活湿瓦片邻接时才外扩 1-tile halo，干纸落笔保持紧致快照（降内存带宽 60%+）
            let has_wet_halo = req.evolve_steps > 0
                && self.layers.get(req.layer_id).is_some_and(|l| {
                    !l.fluid_tiles.is_empty()
                        && l.fluid_tiles.iter().any(|(c, _)| {
                            c.tx >= base_tx0 - 1
                                && c.tx <= base_tx1 + 1
                                && c.ty >= base_ty0 - 1
                                && c.ty <= base_ty1 + 1
                        })
                });
            let (tx0, ty0, tx1, ty1) = if has_wet_halo {
                (
                    (base_tx0 - 1).max(0),
                    (base_ty0 - 1).max(0),
                    base_tx1 + 1,
                    base_ty1 + 1,
                )
            } else {
                (base_tx0, base_ty0, base_tx1, base_ty1)
            };
            PixelRect {
                x0: tx0 * ts,
                y0: ty0 * ts,
                x1: (tx1 + 1) * ts,
                y1: (ty1 + 1) * ts,
            }
            .clamp_to_canvas(cw, ch)
        };
        let ext_alum = self.collect_coupled_alum(req.layer_id, req.couple_alum_layers);
        let ext_wet =
            self.collect_coupled_wetness(req.layer_id, req.couple_wetness_layers, snap_rect);
        let max_tiles = self.max_active_fluid_tiles;
        let layer = self.ensure_layer(req.layer_id, req.paper_kind);
        if req.wet_overlap_ceiling >= 0.70 && req.wet_overlap_ceiling < 0.95 {
            layer.ink_floor_luma = layer.ink_floor_luma.max(0.105);
        }
        let pre_snap = layer.snapshot_rect(snap_rect, cw, ch);
        for (coord, wbuf) in &ext_wet {
            let ft = layer
                .fluid_tiles
                .get_or_insert_with(*coord, two_phase_fluid::InkFluidTile::default);
            let mut max_w = ft.max_water;
            for (dst, &uw) in ft.water.iter_mut().zip(wbuf.iter()) {
                let bridged = uw * 0.78;
                if bridged > *dst {
                    *dst = bridged;
                }
                if *dst > max_w {
                    max_w = *dst;
                }
            }
            ft.max_water = max_w;
            ft.last_touched_seq = req.atom_seq;
        }
        let (dep_rect, wet_merge_clamped_ratio) = deposit_stroke_to_layer_tracked(
            layer,
            &deposit_buf,
            !ext_wet.is_empty(),
            AdvectionMode::Normal,
            req.wet_overlap_ceiling,
        );
        if !dep_rect.is_empty() {
            let tx0 = dep_rect.x0.div_euclid(tile_field::TILE_SIZE as i32);
            let tx1 = (dep_rect.x1 - 1).div_euclid(tile_field::TILE_SIZE as i32);
            let ty0 = dep_rect.y0.div_euclid(tile_field::TILE_SIZE as i32);
            let ty1 = (dep_rect.y1 - 1).div_euclid(tile_field::TILE_SIZE as i32);
            for ty in ty0..=ty1 {
                for tx in tx0..=tx1 {
                    if let Some(t) = layer
                        .fluid_tiles
                        .get_mut(tile_field::TileCoord::new(tx, ty))
                    {
                        t.last_touched_seq = req.atom_seq;
                    }
                }
            }
        }
        let (step_rect, mut reclaimed) = if req.evolve_steps > 0 && !dep_rect.is_empty() {
            step_layer_fluid_coupled(
                layer,
                cw,
                ch,
                req.evolve_steps,
                &params,
                Some(dep_rect),
                ext_alum.as_ref(),
            )
        } else {
            (PixelRect::empty(), 0)
        };
        let dirty_rect = dep_rect.union(step_rect).clamp_to_canvas(cw, ch);
        reclaimed += hibernate_excess_fluid_tiles_protected(layer, max_tiles, Some(dirty_rect));
        let delta_rgba = layer.render_rect_delta_rgba(dirty_rect, &pre_snap, cw, ch);
        let active_fluid_tiles = layer.fluid_tiles.len();
        (
            InkStrokeOutcome {
                dirty_rect,
                active_fluid_tiles,
                reclaimed_tiles: reclaimed,
                reservoir_remaining: None,
                wet_merge_clamped_ratio,
                effective_ink_density: req.ink_amount.clamp(0.05, 1.0),
                leash_report: None,
            },
            delta_rgba,
        )
    }

    pub fn step_active_tiles(&mut self, substeps: usize) -> (PixelRect, usize, usize) {
        let mut dirty = PixelRect::empty();
        let mut reclaimed = 0usize;
        let mut remaining = 0usize;
        let (cw, ch) = (self.canvas_w, self.canvas_h);
        let params = self.step_params;

        for layer in self.layers.values_mut() {
            if !layer.fluid_tiles.is_empty() {
                let (d, rec) = step_layer_fluid(layer, cw, ch, substeps, &params);
                dirty = dirty.union(d);
                reclaimed += rec;
                remaining += layer.fluid_tiles.len();
            }
        }
        (dirty.clamp_to_canvas(cw, ch), reclaimed, remaining)
    }

    pub fn dry_all_layers(&mut self, max_steps: usize) -> (PixelRect, usize) {
        let mut dirty = PixelRect::empty();
        let mut reclaimed = 0usize;
        let (cw, ch) = (self.canvas_w, self.canvas_h);
        let params = self.step_params;

        for layer in self.layers.values_mut() {
            if !layer.fluid_tiles.is_empty() {
                let (d, rec) = dry_layer_completely(layer, cw, ch, &params, max_steps);
                dirty = dirty.union(d);
                reclaimed += rec;
            }
        }
        (dirty.clamp_to_canvas(cw, ch), reclaimed)
    }

    /// 吸墨纸/宣纸吸浮水（Blot）：抽离指定图层多余积水至可控半干窗口，不提前固着游离墨粒，便于激发清晰撞水回流。
    pub fn blot_layer(
        &mut self,
        layer_id: &str,
        blot_strength: f32,
    ) -> (PixelRect, usize, LayerWetnessReport) {
        let cw = self.canvas_w;
        let ch = self.canvas_h;
        if let Some(layer) = self.layers.get_mut(layer_id) {
            let (dirty, touched) = two_phase_fluid::blot_layer_water(layer, cw, ch, blot_strength);
            let full_rect = PixelRect {
                x0: 0,
                y0: 0,
                x1: cw as i32,
                y1: ch as i32,
            };
            let report = layer.query_wetness_window(full_rect, cw, ch);
            (dirty, touched, report)
        } else {
            (
                PixelRect::empty(),
                0,
                LayerWetnessReport {
                    mean_water: 0.0,
                    max_water: 0.0,
                    wet_px: 0,
                    semi_dry_px: 0,
                    dry_px: 0,
                    phase: "dry".to_string(),
                    recommended_technique: "积墨/干皴/重勾（纸面已干透，叠墨不晕不浑）".to_string(),
                    estimated_semi_dry_seconds: 0.0,
                },
            )
        }
    }

    /// 对全画布所有图层执行吸浮水（Blot），返回 `(dirty_rect, touched_tiles, aggregated_report)`。
    pub fn blot_all_layers(
        &mut self,
        blot_strength: f32,
    ) -> (PixelRect, usize, LayerWetnessReport) {
        let cw = self.canvas_w;
        let ch = self.canvas_h;
        let mut dirty = PixelRect::empty();
        let mut total_touched = 0usize;
        let mut max_w = 0.0f32;
        let mut sum_mean = 0.0f64;
        let mut wet_px = 0u32;
        let mut semi_dry_px = 0u32;
        let mut dry_px = 0u32;
        let mut active_layers = 0u32;
        for layer in self.layers.values_mut() {
            let (d, touched) = two_phase_fluid::blot_layer_water(layer, cw, ch, blot_strength);
            dirty = dirty.union(d);
            total_touched += touched;
            let full_rect = PixelRect {
                x0: 0,
                y0: 0,
                x1: cw as i32,
                y1: ch as i32,
            };
            let rep = layer.query_wetness_window(full_rect, cw, ch);
            if rep.wet_px > 0 || rep.semi_dry_px > 0 || rep.dry_px > 0 {
                max_w = max_w.max(rep.max_water);
                sum_mean += f64::from(rep.mean_water);
                wet_px = wet_px.saturating_add(rep.wet_px);
                semi_dry_px = semi_dry_px.saturating_add(rep.semi_dry_px);
                dry_px = dry_px.saturating_add(rep.dry_px);
                active_layers += 1;
            }
        }
        let mean_w = if active_layers > 0 {
            (sum_mean / f64::from(active_layers)) as f32
        } else {
            0.0
        };
        let (phase, rec) = if max_w >= 0.72 || (wet_px > semi_dry_px * 2 && mean_w >= 0.55) {
            (
                "saturated",
                "饱和极湿（泼墨/撞色/大面积水晕；若要精细破墨可提高 blot_strength 或继续风干）",
            )
        } else if mean_w >= 0.36 || wet_px > semi_dry_px {
            ("wet", "湿润期（可浓破淡/淡破浓/撞水，羽状渗化活跃）")
        } else if mean_w >= 0.12 || semi_dry_px > 0 {
            (
                "semi_dry_optimal",
                "黄金半干破墨/撞水窗口（吸去浮水而游离墨未固着，撞水回流/水花最清晰）",
            )
        } else {
            ("dry", "干透期（适合积墨、干皴、重勾与书法题款）")
        };
        let report = LayerWetnessReport {
            mean_water: (mean_w * 1000.0).round() / 1000.0,
            max_water: (max_w * 1000.0).round() / 1000.0,
            wet_px,
            semi_dry_px,
            dry_px,
            phase: phase.to_string(),
            recommended_technique: rec.to_string(),
            estimated_semi_dry_seconds: 0.0,
        };
        (dirty.clamp_to_canvas(cw, ch), total_touched, report)
    }

    /// V4.8 P1-3：按秒推进指定图层的自然风干蒸发，返回 `(dirty_rect, reclaimed_tiles, LayerWetnessReport)`。
    pub fn advance_drying(
        &mut self,
        layer_id: &str,
        seconds: f32,
    ) -> (PixelRect, usize, LayerWetnessReport) {
        let cw = self.canvas_w;
        let ch = self.canvas_h;
        let params = self.step_params;
        // 同步推进光谱图层蒸发与干透烘焙（支持积墨 dry-over-dry 与真实湿度窗口收敛）
        if let Some(sw) = self.spectral_layers.get_mut(layer_id) {
            if !sw.fluids.is_empty() {
                let sec = seconds.max(0.0);
                let before_tiles = sw.fluids.len();
                let steps = ((sec / 0.15).ceil() as usize).clamp(1, 24);
                let dt_s = (sec / (steps as f32)).clamp(0.02, 0.25);
                sw.step_fluid(steps, dt_s, true);
                let mut reclaimed = 0usize;
                if sec >= 15.0 {
                    sw.dry_all_to_fixture(1.0);
                    reclaimed = before_tiles;
                }
                let full_rect = PixelRect {
                    x0: 0,
                    y0: 0,
                    x1: cw as i32,
                    y1: ch as i32,
                };
                if !self.layers.contains_key(layer_id) {
                    let report = self.query_wetness_window(layer_id, full_rect);
                    return (full_rect, reclaimed, report);
                }
            }
        }
        if let Some(layer) = self.layers.get_mut(layer_id) {
            let (dirty, rec) =
                two_phase_fluid::advance_drying_layer(layer, cw, ch, &params, seconds);
            let full_rect = PixelRect {
                x0: 0,
                y0: 0,
                x1: cw as i32,
                y1: ch as i32,
            };
            let report = layer.query_wetness_window(full_rect, cw, ch);
            (dirty, rec, report)
        } else {
            (
                PixelRect::empty(),
                0,
                LayerWetnessReport {
                    mean_water: 0.0,
                    max_water: 0.0,
                    wet_px: 0,
                    semi_dry_px: 0,
                    dry_px: 0,
                    phase: "dry".to_string(),
                    recommended_technique: "积墨/干皴/重勾（纸面已干透，叠墨不晕不浑）".to_string(),
                    estimated_semi_dry_seconds: 0.0,
                },
            )
        }
    }

    /// V4.8 P1-3：按秒推进全画布所有图层的自然风干蒸发，返回 `(dirty_rect, reclaimed_tiles, aggregated_report)`。
    pub fn advance_drying_all(&mut self, seconds: f32) -> (PixelRect, usize, LayerWetnessReport) {
        let cw = self.canvas_w;
        let ch = self.canvas_h;
        let params = self.step_params;
        let mut dirty = PixelRect::empty();
        let mut total_rec = 0usize;
        let mut max_w = 0.0f32;
        let mut sum_mean = 0.0f64;
        let mut wet_px = 0u32;
        let mut semi_dry_px = 0u32;
        let mut dry_px = 0u32;
        let mut active_layers = 0u32;
        let full_rect_all = PixelRect {
            x0: 0,
            y0: 0,
            x1: cw as i32,
            y1: ch as i32,
        };
        for sw in self.spectral_layers.values_mut() {
            if !sw.fluids.is_empty() {
                let sec = seconds.max(0.0);
                let before_tiles = sw.fluids.len();
                let steps = ((sec / 0.15).ceil() as usize).clamp(1, 24);
                let dt_s = (sec / (steps as f32)).clamp(0.02, 0.25);
                sw.step_fluid(steps, dt_s, true);
                if sec >= 15.0 {
                    sw.dry_all_to_fixture(1.0);
                    total_rec = total_rec.saturating_add(before_tiles);
                }
                dirty = dirty.union(full_rect_all);
            }
        }
        for layer in self.layers.values_mut() {
            let (d, rec) = two_phase_fluid::advance_drying_layer(layer, cw, ch, &params, seconds);
            dirty = dirty.union(d);
            total_rec += rec;
            let full_rect = PixelRect {
                x0: 0,
                y0: 0,
                x1: cw as i32,
                y1: ch as i32,
            };
            let rep = layer.query_wetness_window(full_rect, cw, ch);
            if rep.wet_px > 0 || rep.semi_dry_px > 0 || rep.dry_px > 0 {
                max_w = max_w.max(rep.max_water);
                sum_mean += f64::from(rep.mean_water);
                wet_px = wet_px.saturating_add(rep.wet_px);
                semi_dry_px = semi_dry_px.saturating_add(rep.semi_dry_px);
                dry_px = dry_px.saturating_add(rep.dry_px);
                active_layers += 1;
            }
        }
        let mean_w = if active_layers > 0 {
            (sum_mean / f64::from(active_layers)) as f32
        } else {
            0.0
        };
        let (phase, rec) = if max_w >= 0.72 || (wet_px > semi_dry_px * 2 && mean_w >= 0.55) {
            (
                "saturated",
                "泼墨/湿底自然融合（当前含水极饱，慎用精细线描）",
            )
        } else if semi_dry_px > 0 && (semi_dry_px >= wet_px || (0.14..=0.52).contains(&mean_w)) {
            (
                "semi_dry_optimal",
                "破墨/撞水/撞粉黄金窗口（七八分干，渗而不糊）",
            )
        } else if wet_px > 0 {
            (
                "wet",
                "湿破墨/淡墨衔接（可轻笔点染或稍候 2~4 步进入半干窗口）",
            )
        } else {
            ("dry", "积墨/干皴/重勾（纸面已干透，叠墨不晕不浑）")
        };
        (
            dirty.clamp_to_canvas(cw, ch),
            total_rec,
            LayerWetnessReport {
                mean_water: (mean_w * 1000.0).round() / 1000.0,
                max_water: (max_w * 1000.0).round() / 1000.0,
                wet_px,
                semi_dry_px,
                dry_px,
                phase: phase.to_string(),
                recommended_technique: rec.to_string(),
                estimated_semi_dry_seconds: if phase == "saturated" || phase == "wet" {
                    xuan_substrate::estimate_semi_dry_seconds(mean_w, 0.008)
                } else {
                    0.0
                },
            },
        )
    }

    pub fn total_active_fluid_tiles(&self) -> usize {
        self.layers.values().map(|l| l.fluid_tiles.len()).sum()
    }

    /// V5.6：查询指定图层的轻量化物理引擎遥测快照（活跃湿瓦片/固着瓦片/胶矾瓦片数、内存估算与平均含水率）。
    pub fn query_layer_stats(&self, layer_id: &str) -> LayerInkStats {
        let Some(layer) = self.layers.get(layer_id) else {
            return LayerInkStats::default();
        };
        let active_fluid_tiles = layer.fluid_tiles.len();
        let fixture_tiles = layer.fixture_tiles.len();
        let alum_tiles = layer.alum_tiles.len();
        let estimated_memory_bytes = layer.estimated_memory_bytes();
        let mut sum_peak_w = 0.0f64;
        for (_, ft) in layer.fluid_tiles.iter() {
            sum_peak_w += f64::from(ft.max_water);
        }
        let mean_tile_peak_water = if active_fluid_tiles > 0 {
            ((sum_peak_w / active_fluid_tiles as f64) as f32 * 1000.0).round() / 1000.0
        } else {
            0.0
        };
        let total_inked_tiles = active_fluid_tiles.max(fixture_tiles);
        let wet_tile_ratio = if total_inked_tiles > 0 {
            ((active_fluid_tiles as f32 / total_inked_tiles as f32).clamp(0.0, 1.0) * 1000.0)
                .round()
                / 1000.0
        } else {
            0.0
        };
        LayerInkStats {
            active_fluid_tiles,
            fixture_tiles,
            alum_tiles,
            estimated_memory_bytes,
            mean_tile_peak_water,
            wet_tile_ratio,
        }
    }

    pub fn composite_active_fluid_onto_rgb24(
        &self,
        out_w: u32,
        out_h: u32,
        rgb_buf: &mut [u8],
    ) -> usize {
        if out_w == 0 || out_h == 0 || self.canvas_w == 0 || self.canvas_h == 0 {
            return 0;
        }
        if rgb_buf.len() < (out_w as usize) * (out_h as usize) * 3 {
            return 0;
        }
        let sx = self.canvas_w as f32 / out_w as f32;
        let sy = self.canvas_h as f32 / out_h as f32;
        let inv_sx = out_w as f32 / self.canvas_w as f32;
        let inv_sy = out_h as f32 / self.canvas_h as f32;
        let ow = out_w as usize;
        let ts = tile_field::TILE_SIZE as i32;
        let mut touched = 0usize;

        for layer in self.layers.values() {
            if layer.fluid_tiles.is_empty() {
                continue;
            }
            for (coord, fl) in layer.fluid_tiles.iter() {
                if fl.max_water < tile_field::DRY_WATER_THRESHOLD {
                    continue;
                }
                let (ox, oy) = coord.origin_px();
                let x0 = ((ox.max(0) as f32 * inv_sx).floor() as u32).min(out_w);
                let y0 = ((oy.max(0) as f32 * inv_sy).floor() as u32).min(out_h);
                let x1 = (((ox + ts).min(self.canvas_w as i32).max(0) as f32 * inv_sx).ceil()
                    as u32)
                    .min(out_w);
                let y1 = (((oy + ts).min(self.canvas_h as i32).max(0) as f32 * inv_sy).ceil()
                    as u32)
                    .min(out_h);
                for py in y0..y1 {
                    let cy = ((py as f32 + 0.5) * sy) as i32 - oy;
                    if !(0..ts).contains(&cy) {
                        continue;
                    }
                    let tile_row = cy as usize * tile_field::TILE_SIZE;
                    let out_row = py as usize * ow;
                    for px in x0..x1 {
                        let cx = ((px as f32 + 0.5) * sx) as i32 - ox;
                        if !(0..ts).contains(&cx) {
                            continue;
                        }
                        let tidx = tile_row + cx as usize;
                        let w = fl.water[tidx];
                        let m = fl.pigment_mass[tidx];
                        if w < 0.015 && m < 1e-4 {
                            continue;
                        }
                        let off = (out_row + px as usize) * 3;
                        let mut dr = f32::from(rgb_buf[off]) * (1.0 / 255.0);
                        let mut dg = f32::from(rgb_buf[off + 1]) * (1.0 / 255.0);
                        let mut db = f32::from(rgb_buf[off + 2]) * (1.0 / 255.0);

                        if m > 1e-4 {
                            let wet_vis = (w * 0.65).clamp(0.06, 0.48);
                            let a = (1.0 - libm::expf(-m * 2.15)).clamp(0.0, 1.0) * wet_vis;
                            let pr = fl.pigment_r[tidx].clamp(0.0, 1.0);
                            let pg = fl.pigment_g[tidx].clamp(0.0, 1.0);
                            let pb = fl.pigment_b[tidx].clamp(0.0, 1.0);
                            let opq = f32::from(fl.opaque_weight[tidx]) * (1.0 / 255.0);
                            let chroma = pr.max(pg).max(pb) - pr.min(pg).min(pb);
                            let (mr, mg, mb) = if opq <= 1e-4 && chroma > 0.08 {
                                let bl_mix = ((chroma - 0.08) / 0.16).clamp(0.0, 1.0);
                                let lr = dr * (1.0 - a + a * pr);
                                let lg = dg * (1.0 - a + a * pg);
                                let lb = db * (1.0 - a + a * pb);
                                let br = dr * libm::powf(pr.max(0.04), a * 0.92);
                                let bg = dg * libm::powf(pg.max(0.04), a * 0.92);
                                let bb = db * libm::powf(pb.max(0.04), a * 0.92);
                                (
                                    lr + (br - lr) * bl_mix,
                                    lg + (bg - lg) * bl_mix,
                                    lb + (bb - lb) * bl_mix,
                                )
                            } else {
                                (
                                    dr * (1.0 - a + a * pr),
                                    dg * (1.0 - a + a * pg),
                                    db * (1.0 - a + a * pb),
                                )
                            };
                            if opq > 1e-4 {
                                let km_hide =
                                    (1.0 - libm::expf(-a * (1.15 + 2.45 * opq))).clamp(0.0, 0.94);
                                let kr = dr * (1.0 - km_hide) * (0.35 + 0.65 * pr) + pr * km_hide;
                                let kg = dg * (1.0 - km_hide) * (0.35 + 0.65 * pg) + pg * km_hide;
                                let kb = db * (1.0 - km_hide) * (0.35 + 0.65 * pb) + pb * km_hide;
                                let t = (0.25 + 0.75 * opq).clamp(0.0, 0.96);
                                dr = mr + (kr - mr) * t;
                                dg = mg + (kg - mg) * t;
                                db = mb + (kb - mb) * t;
                            } else {
                                dr = mr;
                                dg = mg;
                                db = mb;
                            }
                            touched += 1;
                        } else if w > 0.015 {
                            let halo = (w * 0.085).min(0.075);
                            dr *= 1.0 - halo;
                            dg *= 1.0 - halo;
                            db *= 1.0 - halo * 0.88;
                            touched += 1;
                        }

                        rgb_buf[off] = (dr.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        rgb_buf[off + 1] = (dg.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        rgb_buf[off + 2] = (db.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    }
                }
            }
        }
        touched
    }

    pub fn estimated_memory_bytes(&self) -> usize {
        let legacy: usize = self
            .layers
            .values()
            .map(LayerXuanState::estimated_memory_bytes)
            .sum();
        let spectral: usize = self
            .spectral_layers
            .values()
            .map(spectral_engine::SpectralInkWorld::estimated_memory_bytes)
            .sum();
        legacy + spectral
    }
}

/// 对光谱引擎输入控制点执行 Catmull-Rom 物理弧长重采样，确保 2 点直线与 50 点曲线产出完全连续一致的 XPBD 轨迹。
fn resample_stroke_points_for_spectral(
    points: &[StrokeSamplePoint],
    canvas: spectral_engine::CanvasPhysicalSpec,
    step_mm: f32,
    max_samples: usize,
) -> Vec<StrokeSamplePoint> {
    if points.len() <= 1 {
        return points.to_vec();
    }
    let step_mm = step_mm.max(0.12);
    let n = points.len();
    let mut seg_lens_mm = Vec::with_capacity(n - 1);
    let mut total_mm = 0.0f32;
    for i in 0..(n - 1) {
        let dx = canvas.px_to_mm(points[i + 1].x - points[i].x);
        let dy = canvas.px_to_mm(points[i + 1].y - points[i].y);
        let d = (dx * dx + dy * dy).sqrt();
        seg_lens_mm.push(d);
        total_mm += d;
    }
    if total_mm <= step_mm * 0.5 {
        return points.to_vec();
    }
    let eff_step_mm = (total_mm / (max_samples.saturating_sub(1).max(1) as f32)).max(step_mm);

    #[inline]
    fn cr(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
        let t2 = t * t;
        let t3 = t2 * t;
        0.5 * ((2.0 * p1)
            + (-p0 + p2) * t
            + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
            + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
    }

    let mut out =
        Vec::with_capacity(((total_mm / eff_step_mm).ceil() as usize + n).min(max_samples + 4));
    out.push(points[0]);
    for i in 0..(n - 1) {
        let p0 = &points[i.saturating_sub(1)];
        let p1 = &points[i];
        let p2 = &points[i + 1];
        let p3 = &points[(i + 2).min(n - 1)];
        let seg_mm = seg_lens_mm[i];
        let steps = ((seg_mm / eff_step_mm).ceil() as usize).max(1);
        for s in 1..=steps {
            let t = (s as f32) / (steps as f32);
            let (x, y) = if n == 2 {
                (p1.x + (p2.x - p1.x) * t, p1.y + (p2.y - p1.y) * t)
            } else {
                (cr(p0.x, p1.x, p2.x, p3.x, t), cr(p0.y, p1.y, p2.y, p3.y, t))
            };
            let pressure = p1.pressure + (p2.pressure - p1.pressure) * t;
            let tilt_x = p1.tilt_x + (p2.tilt_x - p1.tilt_x) * t;
            let tilt_y = p1.tilt_y + (p2.tilt_y - p1.tilt_y) * t;
            let time_ms = match (p1.time_ms, p2.time_ms) {
                (Some(a), Some(b)) => Some(a + (b - a) * t),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            let roll_deg = match (p1.roll_deg, p2.roll_deg) {
                (Some(a), Some(b)) => Some(a + (b - a) * t),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            let width = match (p1.width, p2.width) {
                (Some(a), Some(b)) => Some(a + (b - a) * t),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            out.push(StrokeSamplePoint {
                x,
                y,
                pressure,
                tilt_x,
                tilt_y,
                time_ms,
                roll_deg,
                dwell_ms: if s == steps { p2.dwell_ms } else { None },
                width,
                nib_ar: p1.nib_ar.or(p2.nib_ar),
                nib_angle_deg: p1.nib_angle_deg.or(p2.nib_angle_deg),
                ..Default::default()
            });
        }
    }
    out
}

fn hash_str(s: &str) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}
