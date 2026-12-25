//! 模块 2：稀疏 64×64 瓦片水—烟双相毛细渗流与水痕沉积引擎（V4.4 高性能优化版）。

use crate::bristle3d::StrokeDepositBuffer;
use crate::tile_field::{
    grid_hash_2d, smoothstep, value_noise_2d, PixelRect, TileCoord, DRY_WATER_THRESHOLD,
    TILE_PIXELS, TILE_SIZE,
};
use crate::xuan_substrate::{
    sample_gold_fleck_repel, sample_micro_vein_fast, sample_paper_height_fast, FixtureTile,
    InkGlueKind, LayerXuanState, PaperSubstrateSpec, XuanPaperKind,
};

#[cfg(feature = "parallel")]
use rayon::prelude::*;

#[inline]
fn xuan_fiber_vein(gx: i32, gy: i32, align: f32, aniso: f32, seed: u64) -> f32 {
    let f1 = grid_hash_2d(gx >> 2, gy >> 1, seed ^ 0x51A7_9C31);
    let f2 = grid_hash_2d(gx >> 1, gy >> 2, seed ^ 0xA3E2_17F9);
    let fine = grid_hash_2d(gx >> 1, gy >> 1, seed ^ 0x7731_C9B5);
    let raw = f1 * 0.42 + f2 * 0.38 + fine * 0.20;
    let channel = smoothstep(0.26, 0.74, raw);
    let dir_gain = (0.35 + 1.95 * align * align) * aniso.max(0.72);
    (0.16 + channel * 3.10 * dir_gain).clamp(0.16, 4.20)
}

#[derive(Clone, Debug)]
pub struct InkFluidTile {
    pub water: [f32; TILE_PIXELS],
    pub pigment_r: [f32; TILE_PIXELS],
    pub pigment_g: [f32; TILE_PIXELS],
    pub pigment_b: [f32; TILE_PIXELS],
    pub pigment_mass: [f32; TILE_PIXELS],
    pub granulation: [u8; TILE_PIXELS],
    pub diffusivity: [u8; TILE_PIXELS],
    pub opaque_weight: [u8; TILE_PIXELS],
    pub settling: [u8; TILE_PIXELS],
    pub staining: [u8; TILE_PIXELS],
    pub wet_gate_strength: [u8; TILE_PIXELS],
    pub edge_barrier: [u8; TILE_PIXELS],
    pub max_water: f32,
    pub max_barrier: u8,
    pub max_wet_gate: u8,
    pub max_granulation: u8,
    pub last_touched_seq: u64,
}

impl Default for InkFluidTile {
    fn default() -> Self {
        Self {
            water: [0.0; TILE_PIXELS],
            pigment_r: [0.0; TILE_PIXELS],
            pigment_g: [0.0; TILE_PIXELS],
            pigment_b: [0.0; TILE_PIXELS],
            pigment_mass: [0.0; TILE_PIXELS],
            granulation: [46; TILE_PIXELS],
            diffusivity: [158; TILE_PIXELS],
            opaque_weight: [0; TILE_PIXELS],
            settling: [92; TILE_PIXELS],
            staining: [140; TILE_PIXELS],
            wet_gate_strength: [0; TILE_PIXELS],
            edge_barrier: [0; TILE_PIXELS],
            max_water: 0.0,
            max_barrier: 0,
            max_wet_gate: 0,
            max_granulation: 46,
            last_touched_seq: 0,
        }
    }
}

#[inline]
fn f32_to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

#[inline]
fn u8_to_f32(v: u8) -> f32 {
    f32::from(v) * (1.0 / 255.0)
}

impl InkFluidTile {
    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub fn deposit_wet(
        &mut self,
        idx: usize,
        add_water: f32,
        add_mass: f32,
        r: f32,
        g: f32,
        b: f32,
        granulation: f32,
        diffusivity: f32,
        opaque_weight: f32,
        wet_gate: f32,
    ) {
        self.deposit_wet_v44(
            idx,
            add_water,
            add_mass,
            r,
            g,
            b,
            granulation,
            diffusivity,
            opaque_weight,
            wet_gate,
            0.0,
            0.0,
            0.0,
        );
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub fn deposit_wet_v44(
        &mut self,
        idx: usize,
        add_water: f32,
        add_mass: f32,
        r: f32,
        g: f32,
        b: f32,
        granulation: f32,
        diffusivity: f32,
        opaque_weight: f32,
        wet_gate: f32,
        edge_barrier: f32,
        wet_overlap_ceiling: f32,
        fixed_mass: f32,
    ) -> bool {
        self.deposit_wet_v44_with_fixed_luma(
            idx,
            add_water,
            add_mass,
            r,
            g,
            b,
            granulation,
            diffusivity,
            opaque_weight,
            wet_gate,
            edge_barrier,
            wet_overlap_ceiling,
            fixed_mass,
            0.0,
        )
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub fn deposit_wet_v44_with_fixed_luma(
        &mut self,
        idx: usize,
        add_water: f32,
        add_mass: f32,
        r: f32,
        g: f32,
        b: f32,
        granulation: f32,
        diffusivity: f32,
        opaque_weight: f32,
        wet_gate: f32,
        edge_barrier: f32,
        wet_overlap_ceiling: f32,
        fixed_mass: f32,
        fixed_luma: f32,
    ) -> bool {
        let prev_w = self.water[idx];
        let mut clamped = false;
        let ceil = wet_overlap_ceiling.clamp(0.0, 1.0);
        let new_w = if ceil > 1e-3 && prev_w > 0.01 {
            let add_w = (prev_w + add_water).min(2.4);
            let merge_bonus = if ceil >= 0.95 { 0.02 } else { 0.08 };
            let merged_w = prev_w.max(add_water) + merge_bonus * prev_w.min(add_water);
            (add_w + (merged_w - add_w) * ceil).min(2.4)
        } else if prev_w > 0.01 && add_water > 1e-5 {
            // Soft MAX-blend water saturation cap above 0.95 prevents repeated wet strokes from flooding
            let raw_sum = prev_w + add_water;
            if raw_sum <= 0.95 {
                raw_sum
            } else {
                let max_w = prev_w.max(add_water);
                let min_w = prev_w.min(add_water);
                let blend = ((raw_sum - 0.95) / 0.85).clamp(0.0, 1.0);
                let soft_max = (max_w + 0.30 * min_w).min(1.85);
                (raw_sum + (soft_max - raw_sum) * blend).min(1.85)
            }
        } else {
            (prev_w + add_water).min(2.4)
        };
        self.water[idx] = new_w;
        if new_w > self.max_water {
            self.max_water = new_w;
        }
        let eb_u8 = f32_to_u8(edge_barrier);
        if eb_u8 > self.edge_barrier[idx] {
            self.edge_barrier[idx] = eb_u8;
            if eb_u8 > self.max_barrier {
                self.max_barrier = eb_u8;
            }
        }
        if add_mass > 1e-6 {
            let old_m = self.pigment_mass[idx];
            let new_luma = 0.299 * r + 0.587 * g + 0.114 * b;
            let old_fluid_luma = if old_m > 1e-5 {
                0.299 * self.pigment_r[idx]
                    + 0.587 * self.pigment_g[idx]
                    + 0.114 * self.pigment_b[idx]
            } else {
                new_luma
            };
            // 同层浅色/矿物底色（如赭石地）或淡湿墨底上落重碳黑墨时，碳黑具有强光学覆盖优势，
            // 不被底层不同色相/高明度的已固着底色扣除沉积量，避免跨入赭石边界瞬间被冲成浅灰。
            let dark_over_light_fixed = if fixed_mass > 1e-4 {
                smoothstep(0.08, 0.26, fixed_luma - new_luma) * smoothstep(0.26, 0.12, new_luma)
            } else {
                0.0
            };
            let dark_over_pale_wash = if old_m > 1e-5 || fixed_mass > 1e-4 {
                let pale_base = old_m + fixed_mass;
                let new_conc = add_mass / (add_water + 0.08);
                let concentrated_ink =
                    smoothstep(0.85, 1.55, new_conc) * smoothstep(0.45, 0.85, add_mass);
                let heavier_ink = smoothstep(1.35, 2.50, add_mass / pale_base.max(0.08));
                concentrated_ink * heavier_ink * smoothstep(0.28, 0.14, new_luma)
            } else {
                0.0
            };
            let dark_dom = dark_over_light_fixed.max(dark_over_pale_wash * 0.85);
            // 不透明重矿物质石色（胡粉/朱砂/石青/石绿）具有强物理遮盖力，压覆在已固着深墨或赭石底上不被底层扣除
            let opaque_mineral_dom = smoothstep(0.50, 0.80, opaque_weight);
            let cover_dom = dark_dom.max(opaque_mineral_dom * 0.90);
            // V12.0 P0-4：透气天花板（Soft Saturation Ceiling）
            // 湿墨或已固着淡墨层叠（ceil ∈ [0.35, 0.95)）按渐近余量增长，3–4 笔淡灰墨叠加保持清透积墨而不成死黑煤球
            let new_m = if ceil > 1e-3 && (prev_w > 0.01 || fixed_mass > 1e-4) {
                let fixed_relief = (0.92 * dark_over_light_fixed).max(0.88 * opaque_mineral_dom);
                let eff_fixed = fixed_mass * (1.0 - fixed_relief);
                let total_old = old_m + eff_fixed;
                let base_max = total_old.max(add_mass);
                let target_total = if ceil >= 0.95 {
                    base_max
                } else if ceil >= 0.78 {
                    // 浓墨湿叠渐近天花板：避免 3-4 遍 ink_wet_merge (ceil=0.78~0.88) 累加至 4.0 塌陷成死黑柏油
                    let velvet_cap =
                        (1.55 - 0.35 * ((ceil - 0.78) / 0.17).clamp(0.0, 1.0)).max(base_max);
                    let headroom = (velvet_cap - base_max).max(0.0);
                    let step = total_old.min(add_mass)
                        * (1.0 - 0.82 * ceil).clamp(0.04, 0.25)
                        * (headroom / velvet_cap.max(0.25)).clamp(0.0, 1.0);
                    (base_max + step).min(velvet_cap)
                } else {
                    let breathable_cap = (1.35 - 0.85 * ceil).clamp(0.56, 1.25);
                    if base_max >= breathable_cap {
                        (base_max + 0.04 * (1.0 - ceil) * total_old.min(add_mass)).min(4.0)
                    } else {
                        let headroom = (breathable_cap - base_max).max(0.0);
                        let step_frac = (headroom / breathable_cap.max(0.15)) * (1.0 - 0.52 * ceil);
                        (base_max + total_old.min(add_mass) * step_frac).min(breathable_cap)
                    }
                };
                let mut res_m = (target_total - eff_fixed).max(old_m).min(4.0);
                // 浓焦墨压入浅色/淡湿底、或不透明石色压覆深墨底时，保证足量沉积核心而不被天花板截断
                if cover_dom > 0.05 {
                    let dom_floor = (add_mass * (0.86 + 0.14 * cover_dom)).min(4.0);
                    if res_m < dom_floor {
                        res_m = dom_floor;
                    }
                }
                if total_old > 1e-4 && res_m + 1e-4 < (old_m + add_mass).min(4.0) {
                    clamped = true;
                }
                res_m
            } else {
                (old_m + add_mass).min(4.0)
            };
            let eff_add = (new_m - old_m).max(0.0);
            if eff_add > 1e-6 {
                // V5.6 性能优化：首触像素（old_m <= 1e-6）直接写入，跳过除法与 6 通道加权混合
                if old_m <= 1e-6 {
                    self.pigment_r[idx] = r;
                    self.pigment_g[idx] = g;
                    self.pigment_b[idx] = b;
                    let ng_u8 = f32_to_u8(granulation);
                    self.granulation[idx] = ng_u8;
                    if ng_u8 > self.max_granulation {
                        self.max_granulation = ng_u8;
                    }
                    self.diffusivity[idx] = f32_to_u8(diffusivity);
                    self.opaque_weight[idx] = f32_to_u8(opaque_weight);
                } else {
                    let inv = 1.0 / new_m.max(1e-6);
                    // 碳黑颜料（压浅底）与不透明重石色（压深底）在混色时赋予合理光学覆盖权重
                    let tint_dom = (smoothstep(0.10, 0.30, old_fluid_luma - new_luma)
                        * smoothstep(0.24, 0.10, new_luma))
                    .max(opaque_mineral_dom * 0.85);
                    let col_w_new = eff_add * (1.0 + 2.4 * tint_dom);
                    let col_inv = 1.0 / (old_m + col_w_new).max(1e-6);
                    self.pigment_r[idx] = (self.pigment_r[idx] * old_m + r * col_w_new) * col_inv;
                    self.pigment_g[idx] = (self.pigment_g[idx] * old_m + g * col_w_new) * col_inv;
                    self.pigment_b[idx] = (self.pigment_b[idx] * old_m + b * col_w_new) * col_inv;
                    let ng =
                        (u8_to_f32(self.granulation[idx]) * old_m + granulation * eff_add) * inv;
                    let nd =
                        (u8_to_f32(self.diffusivity[idx]) * old_m + diffusivity * eff_add) * inv;
                    let no = (u8_to_f32(self.opaque_weight[idx]) * old_m + opaque_weight * eff_add)
                        * inv;
                    let ng_u8 = f32_to_u8(ng);
                    self.granulation[idx] = ng_u8;
                    if ng_u8 > self.max_granulation {
                        self.max_granulation = ng_u8;
                    }
                    self.diffusivity[idx] = f32_to_u8(nd);
                    self.opaque_weight[idx] = f32_to_u8(no);
                }
            }
            let wg_u8 = f32_to_u8(wet_gate);
            if wg_u8 > self.wet_gate_strength[idx] {
                self.wet_gate_strength[idx] = wg_u8;
                if wg_u8 > self.max_wet_gate {
                    self.max_wet_gate = wg_u8;
                }
            }
            self.pigment_mass[idx] = new_m;
        }
        clamped
    }

    /// 高速清零复用（V5.6：仅清零 water/pigment_mass 32KB 及按需清除活跃标志通道，省去 60KB 冗余 memset）。
    #[inline]
    pub fn reset_for_reuse(&mut self) {
        self.water.fill(0.0);
        self.pigment_mass.fill(0.0);
        if self.max_granulation > 90 {
            self.granulation.fill(46);
        }
        if self.max_barrier > 0 {
            self.edge_barrier.fill(0);
            self.max_barrier = 0;
        }
        if self.max_wet_gate > 0 {
            self.wet_gate_strength.fill(0);
            self.max_wet_gate = 0;
        }
        self.max_water = 0.0;
        self.max_granulation = 46;
        self.last_touched_seq = 0;
    }

    #[inline]
    fn border_wet_flags(&self, thresh: f32) -> (bool, bool, bool, bool) {
        let mut top = false;
        let mut bot = false;
        let mut left = false;
        let mut right = false;
        if self.water.iter().take(TILE_SIZE).any(|&w| w > thresh) {
            top = true;
        }
        let bot_off = (TILE_SIZE - 1) * TILE_SIZE;
        if self.water[bot_off..bot_off + TILE_SIZE]
            .iter()
            .any(|&w| w > thresh)
        {
            bot = true;
        }
        for y in 0..TILE_SIZE {
            if self.water[y * TILE_SIZE] > thresh {
                left = true;
                break;
            }
        }
        for y in 0..TILE_SIZE {
            if self.water[y * TILE_SIZE + (TILE_SIZE - 1)] > thresh {
                right = true;
                break;
            }
        }
        (left, right, top, bot)
    }
}

#[derive(Copy, Clone, Debug)]
pub struct FluidStepParams {
    pub dt: f32,
    pub wet_gate_lo: f32,
    pub wet_gate_hi: f32,
    pub coffee_ring_strength: f32,
    /// V4.4 破墨核保形强度（0..1）：抑制均匀高斯糊化、保留纤维毛刺渗化并严禁穿透笔锋锁边。
    pub pomo_core_sharpness: f32,
    /// 破墨湿区毛细扩散半径（像素，0.0 表示自动默认；>0 按比例驱动湿区宽域晕散）。
    pub pomo_diffusion_radius_px: f32,
    /// 破墨湿区羽化柔和度（0..1，受 `1 - pomo_core_sharpness` 调制；消除趁湿破墨锯齿剪纸硬边）。
    pub pomo_feather_softness: f32,
    /// V4.5 湿碰湿回渗/水线（backrun）边界强度（0..1，默认 0.35）。
    pub backrun_strength: f32,
    /// 独立平滑水渍锐边（backrun rim）强度（0..1，`None` 表示不启用额外平滑水渍沉淀）。
    pub backrun_rim_strength: Option<f32>,
    /// 独立平滑水渍锐边带宽（像素，0.5..4.0，`None` 默认 `1.5`）。
    pub backrun_rim_width_px: Option<f32>,
    /// V4.6 墨胶与烟粒类型（松烟 / 油烟 / 宿墨 / 积墨）。
    pub ink_glue: InkGlueKind,
    /// V4.8 P1-3 画案微倾角流挂方向（度，0°=+X 右，90°=+Y 下）与重力强度（0.0..=1.0）。
    pub gravity_angle_deg: f32,
    pub gravity_strength: f32,
}

impl Default for FluidStepParams {
    fn default() -> Self {
        Self {
            dt: 0.25,
            wet_gate_lo: 0.04,
            wet_gate_hi: 0.20,
            coffee_ring_strength: 0.18,
            pomo_core_sharpness: 0.0,
            pomo_diffusion_radius_px: 0.0,
            pomo_feather_softness: 0.0,
            backrun_strength: 0.35,
            backrun_rim_strength: None,
            backrun_rim_width_px: None,
            ink_glue: InkGlueKind::Default,
            gravity_angle_deg: 90.0,
            gravity_strength: 0.0,
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdvectionMode {
    #[default]
    Normal,
    ZhuangShui,
    ZhuangFen,
}

impl AdvectionMode {
    pub fn parse(s: Option<&str>) -> Self {
        match s.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some(
                "zhuang_shui" | "zhuangshui" | "water_push" | "撞水" | "shui_po_mo" | "水破墨",
            ) => Self::ZhuangShui,
            Some("zhuang_fen" | "zhuangfen" | "powder_push" | "撞粉") => Self::ZhuangFen,
            _ => Self::Normal,
        }
    }
}

pub fn deposit_stroke_to_layer(
    layer: &mut LayerXuanState,
    buf: &StrokeDepositBuffer,
    po_mo_wet_gate: bool,
) -> PixelRect {
    deposit_stroke_to_layer_full(layer, buf, po_mo_wet_gate, AdvectionMode::Normal, 0.0)
}

pub fn deposit_stroke_to_layer_with_mode(
    layer: &mut LayerXuanState,
    buf: &StrokeDepositBuffer,
    po_mo_wet_gate: bool,
    mode: AdvectionMode,
) -> PixelRect {
    deposit_stroke_to_layer_full(layer, buf, po_mo_wet_gate, mode, 0.0)
}

pub fn deposit_stroke_to_layer_full(
    layer: &mut LayerXuanState,
    buf: &StrokeDepositBuffer,
    po_mo_wet_gate: bool,
    mode: AdvectionMode,
    wet_overlap_ceiling: f32,
) -> PixelRect {
    deposit_stroke_to_layer_tracked(layer, buf, po_mo_wet_gate, mode, wet_overlap_ceiling).0
}

/// 沉积笔触/块面到流体层，并返回 `(dirty_rect, wet_merge_clamped_ratio)`。
pub fn deposit_stroke_to_layer_tracked(
    layer: &mut LayerXuanState,
    buf: &StrokeDepositBuffer,
    po_mo_wet_gate: bool,
    mode: AdvectionMode,
    wet_overlap_ceiling: f32,
) -> (PixelRect, f32) {
    deposit_stroke_to_layer_with_repulsion(
        layer,
        buf,
        po_mo_wet_gate,
        mode,
        wet_overlap_ceiling,
        0.0,
    )
}

/// 沉积笔触/块面到流体层，支持生宣「水渍排斥边（water_backrun_strength）」：
/// 当后笔落入前笔未干清水晕边缘时，在交界处形成自然透明水痕与微暗墨线而不糊成一团。
pub fn deposit_stroke_to_layer_with_repulsion(
    layer: &mut LayerXuanState,
    buf: &StrokeDepositBuffer,
    po_mo_wet_gate: bool,
    mode: AdvectionMode,
    wet_overlap_ceiling: f32,
    water_backrun_strength: f32,
) -> (PixelRect, f32) {
    deposit_stroke_to_layer_with_wet_physics(
        layer,
        buf,
        po_mo_wet_gate,
        mode,
        wet_overlap_ceiling,
        water_backrun_strength,
        0.0,
    )
}

/// 湿墨交互沉积：支持画布级 wetness + pigment_density 双通道水压梯度排斥（湿接破墨浅亮过渡带，干后积墨保持干爽叠色）。
#[allow(clippy::too_many_arguments)]
pub fn deposit_stroke_to_layer_with_wet_physics(
    layer: &mut LayerXuanState,
    buf: &StrokeDepositBuffer,
    po_mo_wet_gate: bool,
    mode: AdvectionMode,
    wet_overlap_ceiling: f32,
    water_backrun_strength: f32,
    wet_repulsion: f32,
) -> (PixelRect, f32) {
    let w_repel = water_backrun_strength.clamp(0.0, 1.0);
    let wet_repel = wet_repulsion.clamp(0.0, 1.0);
    let r = buf.rect;
    if r.is_empty() {
        return (PixelRect::empty(), 0.0);
    }
    let rw = r.width();
    let opq = if buf.is_opaque_mineral { 0.72 } else { 0.0 };
    let wg = if po_mo_wet_gate { 1.0 } else { 0.0 };
    let ceil = wet_overlap_ceiling.clamp(0.0, 1.0);

    let tx0 = r.x0.div_euclid(TILE_SIZE as i32);
    let tx1 = (r.x1 - 1).div_euclid(TILE_SIZE as i32);
    let ty0 = r.y0.div_euclid(TILE_SIZE as i32);
    let ty1 = (r.y1 - 1).div_euclid(TILE_SIZE as i32);

    let mut act_x0 = i32::MAX;
    let mut act_y0 = i32::MAX;
    let mut act_x1 = i32::MIN;
    let mut act_y1 = i32::MIN;
    let mut deposited_ink_px = 0u32;
    let mut clamped_ink_px = 0u32;

    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            let coord = TileCoord::new(tx, ty);
            let (ox, oy) = coord.origin_px();
            let lx0 = (r.x0 - ox).max(0) as usize;
            let ly0 = (r.y0 - oy).max(0) as usize;
            let lx1 = (r.x1 - ox).min(TILE_SIZE as i32) as usize;
            let ly1 = (r.y1 - oy).min(TILE_SIZE as i32) as usize;

            let has_eb = buf.has_edge_barrier;
            if layer.fluid_tiles.get(coord).is_none() {
                let mut touched = false;
                'scan: for ly in ly0..ly1 {
                    let by = (oy + ly as i32 - r.y0) as usize * rw;
                    for lx in lx0..lx1 {
                        let bidx = by + (ox + lx as i32 - r.x0) as usize;
                        if buf.water[bidx] > 1e-5
                            || buf.pigment_mass[bidx] > 1e-5
                            || (has_eb && buf.edge_barrier[bidx] > 1e-4)
                        {
                            touched = true;
                            break 'scan;
                        }
                    }
                }
                if !touched {
                    continue;
                }
            }

            let alum_tile = layer.alum_tiles.get(coord);
            let fixed_tile = layer.fixture_tiles.get(coord);
            // V5.5 性能优化：新建湿润瓦片优先从 FLUID_TILE_POOL 复用，闭环消除 116KB 反复堆分配
            let fluid = if layer.fluid_tiles.get(coord).is_some() {
                layer.fluid_tiles.get_mut(coord).unwrap()
            } else {
                let recycled = FLUID_TILE_POOL.with(|cell| cell.borrow_mut().pop());
                let tile = if let Some(mut t) = recycled {
                    t.reset_for_reuse();
                    t
                } else {
                    Box::<InkFluidTile>::default()
                };
                layer.fluid_tiles.insert_boxed(coord, tile);
                layer.fluid_tiles.get_mut(coord).unwrap()
            };

            for ly in ly0..ly1 {
                let gy = oy + ly as i32;
                let by = (gy - r.y0) as usize * rw;
                let row_tile = ly * TILE_SIZE;
                for lx in lx0..lx1 {
                    let gx = ox + lx as i32;
                    let bx = (gx - r.x0) as usize;
                    let bidx = by + bx;
                    let w = buf.water[bidx];
                    let m = buf.pigment_mass[bidx];
                    let eb = if has_eb { buf.edge_barrier[bidx] } else { 0.0 };
                    if w <= 1e-5 && m <= 1e-5 && eb <= 1e-4 {
                        continue;
                    }
                    let tidx = row_tile + lx;
                    let mut resist =
                        alum_tile.map_or(1.0, |at| (1.0 - at.get(tidx)).clamp(0.0, 1.0));
                    if layer.spec.paper_type == XuanPaperKind::GoldFleckXuan {
                        let gf = sample_gold_fleck_repel(gx, gy, layer.seed);
                        if gf > 0.05 {
                            resist *= (1.0 - gf * 0.94).clamp(0.0, 1.0);
                        }
                    }
                    if resist <= 1e-4 {
                        continue;
                    }
                    let fixed_m = fixed_tile.map_or(0.0, |ft| ft.mass(tidx));
                    let mut add_m = m * resist;
                    let prev_m_before = fluid.pigment_mass[tidx];
                    let prev_w_pre = fluid.water[tidx];
                    let prev_tot_m = prev_m_before + fixed_m;
                    // 常规湿碰湿（如焦墨/浓墨切入尚湿的淡墨底）自然交界毛细柔化：
                    // 同时计入旧墨固着量 fixed_m（淡墨演化后大量墨粒已固着，但宣纸仍湿润），
                    // 在交界处激活局部湿门控 + 多尺度纤维羽化 + 补水，驱动后续 14 步沿生宣脉络真正晕散 6–12px。
                    let mut wet_pomo_diff_boost = 0.0f32;
                    if !po_mo_wet_gate
                        && wet_repel <= 1e-3
                        && prev_w_pre > 0.12
                        && prev_tot_m > 0.005
                        && add_m > 0.015
                        && w <= 0.62
                    {
                        let prev_conc_pre = prev_tot_m / (prev_w_pre + 0.08);
                        let new_conc_pre = add_m / (w + 0.05);
                        if prev_conc_pre < 0.72 && new_conc_pre > prev_conc_pre + 0.55 {
                            let wet_s = smoothstep(0.12, 0.34, prev_w_pre);
                            let gate_u8 = (wet_s * 250.0).round().clamp(175.0, 250.0) as u8;
                            if gate_u8 > fluid.wet_gate_strength[tidx] {
                                fluid.wet_gate_strength[tidx] = gate_u8;
                                if gate_u8 > fluid.max_wet_gate {
                                    fluid.max_wet_gate = gate_u8;
                                }
                            }
                            // 湿底重墨交界毛细羽化与补水推墨：
                            // 1) 保护重墨核心（cov >= 0.78）维持乌黑沉实，不被淡湿底冲灰；
                            // 2) 强化外缘全宽带（含低 w 外圈）的纤维毛细羽化与补水，彻底化解焦墨切入淡湿底的弧形叠边。
                            let cov_here = buf.coverage[bidx];
                            let core_solid = smoothstep(0.80, 0.98, cov_here);
                            let fx5 = gx as f32 * 0.20;
                            let fy5 = gy as f32 * 0.20;
                            let ix5 = fx5.floor() as i32;
                            let iy5 = fy5.floor() as i32;
                            let tx5 = fx5 - ix5 as f32;
                            let ty5 = fy5 - iy5 as f32;
                            let n00 =
                                crate::tile_field::grid_hash_2d(ix5, iy5, layer.seed ^ 0x3A7E_119D);
                            let n10 = crate::tile_field::grid_hash_2d(
                                ix5 + 1,
                                iy5,
                                layer.seed ^ 0x3A7E_119D,
                            );
                            let n01 = crate::tile_field::grid_hash_2d(
                                ix5,
                                iy5 + 1,
                                layer.seed ^ 0x3A7E_119D,
                            );
                            let n11 = crate::tile_field::grid_hash_2d(
                                ix5 + 1,
                                iy5 + 1,
                                layer.seed ^ 0x3A7E_119D,
                            );
                            let coarse_n = (n00 + (n10 - n00) * tx5) * (1.0 - ty5)
                                + (n01 + (n11 - n01) * tx5) * ty5;
                            let fx3 = gx as f32 * (1.0 / 3.0);
                            let fy3 = gy as f32 * (1.0 / 3.0);
                            let ix3 = fx3.floor() as i32;
                            let iy3 = fy3.floor() as i32;
                            let tx3 = fx3 - ix3 as f32;
                            let ty3 = fy3 - iy3 as f32;
                            let m00 =
                                crate::tile_field::grid_hash_2d(ix3, iy3, layer.seed ^ 0x5B3A_91D7);
                            let m10 = crate::tile_field::grid_hash_2d(
                                ix3 + 1,
                                iy3,
                                layer.seed ^ 0x5B3A_91D7,
                            );
                            let m01 = crate::tile_field::grid_hash_2d(
                                ix3,
                                iy3 + 1,
                                layer.seed ^ 0x5B3A_91D7,
                            );
                            let m11 = crate::tile_field::grid_hash_2d(
                                ix3 + 1,
                                iy3 + 1,
                                layer.seed ^ 0x5B3A_91D7,
                            );
                            let mid_n = (m00 + (m10 - m00) * tx3) * (1.0 - ty3)
                                + (m01 + (m11 - m01) * tx3) * ty3;
                            let fiber_w = ((coarse_n - 0.5) * 0.34 + (mid_n - 0.5) * 0.16)
                                * (1.0 - core_solid);
                            let edge_t =
                                1.0 - smoothstep(0.05, 0.96, (cov_here + fiber_w).clamp(0.0, 1.0));
                            let feather_cut = (edge_t * wet_s * 0.62).clamp(0.0, 0.68);
                            let core_melt =
                                (0.04 * wet_s * (1.0 - core_solid) * (0.75 + 0.45 * coarse_n))
                                    .clamp(0.0, 0.08);
                            add_m *= (1.0 - feather_cut) * (1.0 - core_melt);
                            // 核心向边缘递减补水，形成由焦墨向湿淡底外推的水势梯度，避免外圈高水反向挤压出硬边
                            let cap_water = (0.42 - 0.18 * edge_t) * wet_s;
                            fluid.water[tidx] = (fluid.water[tidx] + cap_water).min(1.0);
                            wet_pomo_diff_boost = 0.42 * wet_s;
                        }
                    }
                    // 积墨法（干叠重墨）：当浓/焦墨叠落于已固着重墨区时，按生宣纤维微起伏保留透气微光，避免多层重墨压死发闷
                    if !po_mo_wet_gate
                        && prev_w_pre <= 0.08
                        && fixed_m > 0.48
                        && add_m > 0.35
                        && w <= 0.48
                    {
                        let crest_c = crate::tile_field::grid_hash_2d(
                            gx.div_euclid(4),
                            gy.div_euclid(4),
                            layer.seed ^ 0x6D2B_79F5,
                        );
                        let crest_f = crate::tile_field::grid_hash_2d(
                            gx.div_euclid(2),
                            gy.div_euclid(2),
                            layer.seed ^ 0x9E37_79B9,
                        );
                        let breath_n = crest_c * 0.62 + crest_f * 0.38;
                        let stack_s = smoothstep(0.48, 1.15, fixed_m);
                        // 纸峰略减滞留以透出底层墨光，纸谷略增沉降以拉出黑中层次（0.84..1.05）
                        let jimo_mul =
                            1.0 + stack_s * ((0.52 - breath_n) * 0.30).clamp(-0.16, 0.06);
                        add_m *= jimo_mul;
                    }
                    if (w_repel > 1e-3 || wet_repel > 1e-3) && add_m > 1e-5 {
                        let prev_w_here = fluid.water[tidx];
                        if w_repel > 1e-3 && prev_w_here > 0.06 && prev_w_here < 0.78 {
                            let prev_conc = prev_m_before / (prev_w_here + 0.08);
                            if prev_conc < 0.42 {
                                let fringe_band = smoothstep(0.06, 0.22, prev_w_here)
                                    * (1.0 - smoothstep(0.42, 0.78, prev_w_here));
                                let repel_cut = (fringe_band * w_repel * 0.72).clamp(0.0, 0.78);
                                add_m *= 1.0 - repel_cut;
                            } else if prev_w_here > 0.18 && prev_w_here < 0.45 {
                                add_m *= 1.0 + 0.14 * w_repel;
                            }
                        }
                        // 画布级湿墨双向水压排斥（水推留白 + 毛绒破墨晕边）：
                        // 仅当旧墨尚湿（prev_w_here > 0.10）且处于两笔湿接交界带时生效；
                        // 旧墨已干（prev_w_here <= 0.10）时零排斥，保持积墨/皴擦干爽叠色。
                        if wet_repel > 1e-3 && prev_w_here > 0.10 && w > 0.08 {
                            let cov_here = buf.coverage[bidx];
                            // 多尺度平滑双线性宣纸纤维扰动：打破几何圆弧与方块台阶，令水推留白随纤维脉络自然起伏羽化
                            let fx5 = gx as f32 * 0.20;
                            let fy5 = gy as f32 * 0.20;
                            let ix5 = fx5.floor() as i32;
                            let iy5 = fy5.floor() as i32;
                            let tx5 = fx5 - ix5 as f32;
                            let ty5 = fy5 - iy5 as f32;
                            let c00 =
                                crate::tile_field::grid_hash_2d(ix5, iy5, layer.seed ^ 0x3A7E_119D);
                            let c10 = crate::tile_field::grid_hash_2d(
                                ix5 + 1,
                                iy5,
                                layer.seed ^ 0x3A7E_119D,
                            );
                            let c01 = crate::tile_field::grid_hash_2d(
                                ix5,
                                iy5 + 1,
                                layer.seed ^ 0x3A7E_119D,
                            );
                            let c11 = crate::tile_field::grid_hash_2d(
                                ix5 + 1,
                                iy5 + 1,
                                layer.seed ^ 0x3A7E_119D,
                            );
                            let coarse_n = (c00 + (c10 - c00) * tx5) * (1.0 - ty5)
                                + (c01 + (c11 - c01) * tx5) * ty5;
                            let fx3 = gx as f32 * (1.0 / 3.0);
                            let fy3 = gy as f32 * (1.0 / 3.0);
                            let ix3 = fx3.floor() as i32;
                            let iy3 = fy3.floor() as i32;
                            let tx3 = fx3 - ix3 as f32;
                            let ty3 = fy3 - iy3 as f32;
                            let m00 =
                                crate::tile_field::grid_hash_2d(ix3, iy3, layer.seed ^ 0x5B3A_91D7);
                            let m10 = crate::tile_field::grid_hash_2d(
                                ix3 + 1,
                                iy3,
                                layer.seed ^ 0x5B3A_91D7,
                            );
                            let m01 = crate::tile_field::grid_hash_2d(
                                ix3,
                                iy3 + 1,
                                layer.seed ^ 0x5B3A_91D7,
                            );
                            let m11 = crate::tile_field::grid_hash_2d(
                                ix3 + 1,
                                iy3 + 1,
                                layer.seed ^ 0x5B3A_91D7,
                            );
                            let mid_n = (m00 + (m10 - m00) * tx3) * (1.0 - ty3)
                                + (m01 + (m11 - m01) * tx3) * ty3;
                            let fiber_warp = (coarse_n - 0.5) * 0.28 + (mid_n - 0.5) * 0.14;
                            let cov_w = (cov_here + fiber_warp).clamp(0.0, 1.0);
                            let interface_band = smoothstep(0.02, 0.36, cov_w)
                                * (1.0 - smoothstep(0.32, 0.90, cov_w));
                            let wet_avail =
                                smoothstep(0.10, 0.34, prev_w_here) * smoothstep(0.08, 0.30, w);
                            if interface_band > 1e-3 && wet_avail > 1e-3 && prev_m_before > 1e-4 {
                                let fiber_mod = 0.58 + 0.54 * coarse_n + 0.30 * mid_n;
                                let push_factor =
                                    (interface_band * wet_avail * wet_repel * 0.62 * fiber_mod)
                                        .clamp(0.0, 0.68);
                                // 颜料染色附着力调制：重矿物（低 staining）易被撞水推开形成外晕，植物透明色（高 staining）更耐冲刷
                                let stain_resist = (1.22 - 0.52 * u8_to_f32(fluid.staining[tidx]))
                                    .clamp(0.70, 1.15);
                                let pushed_old = (prev_m_before
                                    * (push_factor * 0.50 * stain_resist))
                                    .min(prev_m_before * 0.62);
                                fluid.pigment_mass[tidx] = (prev_m_before - pushed_old).max(0.0);
                                add_m *= 1.0 - push_factor * 0.42;
                                // 柔和注水增压，驱动后续毛细扩散把湿接弧缝自然羽化为绒边
                                fluid.water[tidx] =
                                    (fluid.water[tidx] + 0.20 * push_factor).min(1.0);
                                // 12 邻域各向同性质量守恒外推（含对角邻域）：消除十字轴向偏置，形成毛绒破墨圈
                                if pushed_old > 1e-4 {
                                    let old_r = fluid.pigment_r[tidx];
                                    let old_g = fluid.pigment_g[tidx];
                                    let old_b = fluid.pigment_b[tidx];
                                    let mut n_slots = [(0usize, 0.0f32); 12];
                                    let mut n_cnt = 0usize;
                                    let mut w_sum = 0.0f32;
                                    for &(dx, dy, dist_w) in &[
                                        (-1i32, 0, 1.0f32),
                                        (1, 0, 1.0),
                                        (0, -1, 1.0),
                                        (0, 1, 1.0),
                                        (-1, -1, 0.72),
                                        (1, -1, 0.72),
                                        (-1, 1, 0.72),
                                        (1, 1, 0.72),
                                        (-2, 0, 0.55),
                                        (2, 0, 0.55),
                                        (0, -2, 0.55),
                                        (0, 2, 0.55),
                                    ] {
                                        let nlx = lx as i32 + dx;
                                        let nly = ly as i32 + dy;
                                        if nlx < 0
                                            || nlx >= TILE_SIZE as i32
                                            || nly < 0
                                            || nly >= TILE_SIZE as i32
                                        {
                                            continue;
                                        }
                                        let ngx = gx + dx;
                                        let ngy = gy + dy;
                                        let ncov = if ngx >= r.x0
                                            && ngx < r.x1
                                            && ngy >= r.y0
                                            && ngy < r.y1
                                        {
                                            buf.coverage
                                                [(ngy - r.y0) as usize * rw + (ngx - r.x0) as usize]
                                        } else {
                                            0.0
                                        };
                                        if ncov + 0.03 < cov_here {
                                            let ntidx = nly as usize * TILE_SIZE + nlx as usize;
                                            if fluid.water[ntidx] > 0.06 {
                                                let vein_w = 0.60
                                                    + 0.78
                                                        * crate::tile_field::grid_hash_2d(
                                                            ngx.div_euclid(2),
                                                            ngy.div_euclid(2),
                                                            layer.seed ^ 0xA21C_77E3,
                                                        );
                                                let wt = (cov_here - ncov) * vein_w * dist_w;
                                                n_slots[n_cnt] = (ntidx, wt);
                                                n_cnt += 1;
                                                w_sum += wt;
                                            }
                                        }
                                    }
                                    if n_cnt > 0 && w_sum > 1e-5 {
                                        let inv_ws = (pushed_old * 0.76) / w_sum;
                                        for &(ntidx, wt) in &n_slots[..n_cnt] {
                                            let dm_push = wt * inv_ws;
                                            let nm_old = fluid.pigment_mass[ntidx];
                                            let nm_new = nm_old + dm_push;
                                            if nm_new > 1e-6 {
                                                let inv_n = 1.0 / nm_new;
                                                fluid.pigment_r[ntidx] = (fluid.pigment_r[ntidx]
                                                    * nm_old
                                                    + old_r * dm_push)
                                                    * inv_n;
                                                fluid.pigment_g[ntidx] = (fluid.pigment_g[ntidx]
                                                    * nm_old
                                                    + old_g * dm_push)
                                                    * inv_n;
                                                fluid.pigment_b[ntidx] = (fluid.pigment_b[ntidx]
                                                    * nm_old
                                                    + old_b * dm_push)
                                                    * inv_n;
                                            }
                                            fluid.pigment_mass[ntidx] = nm_new;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    let fixed_luma = fixed_tile.map_or(0.0, |ft| {
                        if ft.mass_q[tidx] > 0 {
                            0.299 * ft.pigment_r_f32(tidx)
                                + 0.587 * ft.pigment_g_f32(tidx)
                                + 0.114 * ft.pigment_b_f32(tidx)
                        } else {
                            0.0
                        }
                    });
                    let was_clamped = fluid.deposit_wet_v44_with_fixed_luma(
                        tidx,
                        w * resist,
                        add_m,
                        buf.pigment_r[bidx],
                        buf.pigment_g[bidx],
                        buf.pigment_b[bidx],
                        buf.granulation,
                        (buf.diffusivity + wet_pomo_diff_boost).min(0.95),
                        opq,
                        wg,
                        eb,
                        ceil,
                        fixed_m,
                        fixed_luma,
                    );
                    if add_m > 1e-6 {
                        let new_m_after = fluid.pigment_mass[tidx];
                        let eff_add_p = (new_m_after - prev_m_before).max(0.0);
                        if prev_m_before <= 1e-6 {
                            fluid.settling[tidx] = f32_to_u8(buf.settling);
                            fluid.staining[tidx] = f32_to_u8(buf.staining);
                        } else if eff_add_p > 1e-6 {
                            let inv_m = 1.0 / new_m_after.max(1e-6);
                            let ns = (u8_to_f32(fluid.settling[tidx]) * prev_m_before
                                + buf.settling * eff_add_p)
                                * inv_m;
                            let nst = (u8_to_f32(fluid.staining[tidx]) * prev_m_before
                                + buf.staining * eff_add_p)
                                * inv_m;
                            fluid.settling[tidx] = f32_to_u8(ns);
                            fluid.staining[tidx] = f32_to_u8(nst);
                        }
                    }
                    if add_m > 1e-4 {
                        deposited_ink_px += 1;
                        if was_clamped {
                            clamped_ink_px += 1;
                        }
                    }
                    act_x0 = act_x0.min(gx);
                    act_y0 = act_y0.min(gy);
                    act_x1 = act_x1.max(gx + 1);
                    act_y1 = act_y1.max(gy + 1);
                }
            }
        }
    }

    let mut out_rect = if act_x0 < act_x1 && act_y0 < act_y1 {
        PixelRect {
            x0: act_x0,
            y0: act_y0,
            x1: act_x1,
            y1: act_y1,
        }
    } else {
        PixelRect::empty()
    };

    if mode != AdvectionMode::Normal {
        let cx = (r.x0 + r.x1) as f32 * 0.5;
        let cy = (r.y0 + r.y1) as f32 * 0.5;
        let drop_rad = (r.width().min(r.height()) as f32 * 0.5).max(4.0);
        // V5.0 P1-5：水破墨（ZhuangShui）增强径向反冲外推并在 4–10px 外圈形成自然水痕聚墨环；撞粉（ZhuangFen）提升表层浮色张力
        let push_dist = if mode == AdvectionMode::ZhuangShui {
            6.5f32
        } else {
            4.0f32
        };
        let push_frac = if mode == AdvectionMode::ZhuangShui {
            0.88f32
        } else {
            0.72f32
        };
        let mut pushed: Vec<(f32, f32, f32, f32, f32, f32, f32)> = Vec::new();
        let rw_i = r.width() as i32;
        let rh_i = r.height() as i32;
        for by in 0..rh_i {
            let gy = r.y0 + by;
            let row_b = by as usize * rw;
            for bx in 0..rw_i {
                let bidx = row_b + bx as usize;
                let cov = buf.coverage[bidx];
                if cov < 0.12 {
                    continue;
                }
                let gx = r.x0 + bx;
                let tc = TileCoord::new(
                    gx.div_euclid(TILE_SIZE as i32),
                    gy.div_euclid(TILE_SIZE as i32),
                );
                let lx = gx.rem_euclid(TILE_SIZE as i32) as usize;
                let ly = gy.rem_euclid(TILE_SIZE as i32) as usize;
                let tidx = ly * TILE_SIZE + lx;
                let dx = gx as f32 - cx;
                let dy = gy as f32 - cy;
                let d = (dx * dx + dy * dy).sqrt();
                let (ux_p, uy_p) = if d < 0.25 {
                    (0.707_106_77, 0.707_106_77)
                } else {
                    (dx / d, dy / d)
                };
                // 水破墨时，清水反冲推动现有湿墨 + 局部松动半干已固着墨粒，使其聚向外圈 4–10px 水痕环
                let ring_target_dist = if mode == AdvectionMode::ZhuangShui {
                    (drop_rad + 5.5 - d).clamp(4.5, 9.5)
                } else {
                    push_dist
                };
                if mode == AdvectionMode::ZhuangShui && buf.water[bidx] > 0.25 {
                    if let Some(fix_t) = layer.fixture_tiles.get_mut(tc) {
                        let fm = fix_t.mass(tidx);
                        if fm > 1e-4 {
                            let (fr, fg, fb, fopq) = fix_t.color_and_opaque(tidx);
                            let mineral_lift_mul = if fopq > 0.30 { 1.15 } else { 0.88 };
                            let loosened = fm * (cov * 0.56 * mineral_lift_mul).clamp(0.0, 0.72);
                            if loosened > 1e-5 {
                                let nx = gx as f32 + ux_p * ring_target_dist;
                                let ny = gy as f32 + uy_p * ring_target_dist;
                                pushed.push((nx, ny, loosened * 1.18, fr, fg, fb, fopq));
                                fix_t.scale_mass(tidx, ((fm - loosened) / fm).clamp(0.0, 1.0));
                            }
                        }
                    }
                }
                if let Some(ft) = layer.fluid_tiles.get_mut(tc) {
                    let cur_m = ft.pigment_mass[tidx];
                    if cur_m > 1e-4 && ft.water[tidx] > 0.04 {
                        let stain_resist = if mode == AdvectionMode::ZhuangShui {
                            (1.0 - 0.55 * u8_to_f32(ft.staining[tidx])).clamp(0.45, 1.0)
                        } else {
                            1.0
                        };
                        let moved = cur_m * (cov * push_frac * stain_resist).clamp(0.0, 0.92);
                        if moved > 1e-5 {
                            let nx = gx as f32 + ux_p * ring_target_dist;
                            let ny = gy as f32 + uy_p * ring_target_dist;
                            let ring_boost = if mode == AdvectionMode::ZhuangShui {
                                1.16
                            } else {
                                1.0
                            };
                            pushed.push((
                                nx,
                                ny,
                                moved * ring_boost,
                                ft.pigment_r[tidx],
                                ft.pigment_g[tidx],
                                ft.pigment_b[tidx],
                                u8_to_f32(ft.opaque_weight[tidx]),
                            ));
                            ft.pigment_mass[tidx] = (cur_m - moved).max(0.0);
                            if mode == AdvectionMode::ZhuangFen {
                                ft.deposit_wet(
                                    tidx,
                                    0.0,
                                    cov * 0.68,
                                    246.0 / 255.0,
                                    243.0 / 255.0,
                                    236.0 / 255.0,
                                    0.58,
                                    0.28,
                                    0.88,
                                    1.0,
                                );
                            }
                        }
                    }
                }
            }
        }
        // 双线性 2x2 平滑散射（消除撞水/撞粉点散射摩尔纹与棋盘噪点）
        for (nxf, nyf, moved, pr, pg, pb, opq_p) in pushed {
            let ix0 = nxf.floor() as i32;
            let iy0 = nyf.floor() as i32;
            let fx = (nxf - ix0 as f32).clamp(0.0, 1.0);
            let fy = (nyf - iy0 as f32).clamp(0.0, 1.0);
            let taps = [
                (ix0, iy0, (1.0 - fx) * (1.0 - fy)),
                (ix0 + 1, iy0, fx * (1.0 - fy)),
                (ix0, iy0 + 1, (1.0 - fx) * fy),
                (ix0 + 1, iy0 + 1, fx * fy),
            ];
            for (nx, ny, w_tap) in taps {
                if w_tap <= 1e-4 {
                    continue;
                }
                let tc = TileCoord::new(
                    nx.div_euclid(TILE_SIZE as i32),
                    ny.div_euclid(TILE_SIZE as i32),
                );
                let lx = nx.rem_euclid(TILE_SIZE as i32) as usize;
                let ly = ny.rem_euclid(TILE_SIZE as i32) as usize;
                let tidx = ly * TILE_SIZE + lx;
                let resist = layer
                    .alum_tiles
                    .get(tc)
                    .map_or(1.0, |at| (1.0 - at.get(tidx)).clamp(0.0, 1.0));
                if resist <= 1e-4 {
                    continue;
                }
                let ft = layer
                    .fluid_tiles
                    .get_or_insert_with(tc, InkFluidTile::default);
                ft.deposit_wet(
                    tidx,
                    0.08 * w_tap * resist,
                    moved * w_tap * resist,
                    pr,
                    pg,
                    pb,
                    0.28,
                    0.62,
                    opq_p,
                    if mode == AdvectionMode::ZhuangFen {
                        1.0
                    } else {
                        0.0
                    },
                );
            }
            out_rect = out_rect.union(PixelRect {
                x0: ix0 - 1,
                y0: iy0 - 1,
                x1: ix0 + 3,
                y1: iy0 + 3,
            });
        }
    }
    let clamped_ratio = if deposited_ink_px > 0 {
        (clamped_ink_px as f32 / deposited_ink_px as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (out_rect, clamped_ratio)
}

const HALO_W: usize = TILE_SIZE + 2;
const HALO_LEN: usize = HALO_W * HALO_W;

struct TileHaloInput {
    coord: TileCoord,
    water: [f32; HALO_LEN],
    pigment_mass: [f32; HALO_LEN],
    pigment_r: [f32; HALO_LEN],
    pigment_g: [f32; HALO_LEN],
    pigment_b: [f32; HALO_LEN],
    granulation: [u8; HALO_LEN],
    diffusivity: [u8; HALO_LEN],
    opaque_weight: [u8; HALO_LEN],
    settling: [u8; TILE_PIXELS],
    staining: [u8; TILE_PIXELS],
    wet_gate: [u8; HALO_LEN],
    edge_barrier: [u8; HALO_LEN],
    alum: [u8; HALO_LEN],
    has_barrier: bool,
    has_wet_gate: bool,
    has_mineral: bool,
    has_alum: bool,
}

const COARSE_W: usize = 17;

#[derive(Clone, Debug)]
pub(crate) struct CoarseFiberField {
    cos_c: [f32; COARSE_W * COARSE_W],
    sin_c: [f32; COARSE_W * COARSE_W],
    k_nb_c: [[f32; 8]; COARSE_W * COARSE_W],
    paper_h_halo_q: [u8; HALO_LEN],
    /// V4.5 像素级各向异性微纤维导通率 Halo 缓存（已展开为 f32 ∈ [0.25, 1.85]，NB8_OFF 直接索引零坐标换算）。
    vein_halo: [f32; HALO_LEN],
}

impl CoarseFiberField {
    #[cfg(test)]
    #[inline]
    pub(crate) fn paper_h_at(&self, lx: usize, ly: usize) -> f32 {
        u8_to_f32(self.paper_h_halo_q[(ly + 1) * HALO_W + (lx + 1)])
    }
}

fn build_coarse_fiber_field(
    coord: TileCoord,
    spec: &PaperSubstrateSpec,
    k_dt: f32,
    seed: u64,
) -> Box<CoarseFiberField> {
    let aniso = spec.fiber_anisotropy.clamp(0.0, 1.0);
    let (ox, oy) = coord.origin_px();
    let mut field = Box::new(CoarseFiberField {
        cos_c: [1.0f32; COARSE_W * COARSE_W],
        sin_c: [0.0f32; COARSE_W * COARSE_W],
        k_nb_c: [[0.0f32; 8]; COARSE_W * COARSE_W],
        paper_h_halo_q: [128u8; HALO_LEN],
        vein_halo: [1.0f32; HALO_LEN],
    });
    for cy in 0..COARSE_W {
        let gy = (oy + (cy as i32) * 4) as f32 * 0.06;
        let row = cy * COARSE_W;
        for cx in 0..COARSE_W {
            let gx = (ox + (cx as i32) * 4) as f32 * 0.06;
            let ang = value_noise_2d(gx, gy, seed ^ 0x3141_5926) * core::f32::consts::PI;
            let ca = libm::cosf(ang);
            let sa = libm::sinf(ang);
            let idx = row + cx;
            field.cos_c[idx] = ca;
            field.sin_c[idx] = sa;
            for (ni, &(dx, dy, w_nb)) in NB8.iter().enumerate() {
                let inv_l = if dx != 0 && dy != 0 {
                    0.707_106_77
                } else {
                    1.0
                };
                let align = ((dx as f32 * ca + dy as f32 * sa) * inv_l).abs();
                let k_fiber = 1.0 - aniso * 0.42 + aniso * 0.82 * align;
                field.k_nb_c[idx][ni] = k_fiber * w_nb * k_dt;
            }
        }
    }
    let vein_mod = (0.28 + 0.92 * aniso).clamp(0.25, 1.0);
    // V4.6.1：连同 1px Halo 外环按真实世界坐标 (ox + hx - 1, oy + hy - 1) 采样纤维脉络，
    // 保证相邻 64x64 瓦片在交界处流出/流入通量严格对称，消除高含水宽笔跨瓦片暗缝。
    for hy in 0..HALO_W {
        let gy = oy + hy as i32 - 1;
        let hrow = hy * HALO_W;
        for hx in 0..HALO_W {
            let gx = ox + hx as i32 - 1;
            let h = sample_paper_height_fast(gx, gy, spec, seed);
            field.paper_h_halo_q[hrow + hx] = f32_to_u8(h);
            let mv = sample_micro_vein_fast(gx, gy, seed);
            let raw_v = (mv * 0.72 + (1.0 - h) * 0.28).clamp(0.0, 1.0);
            let centered = (0.47 + (raw_v - 0.5) * (1.35 * vein_mod)).clamp(0.0, 1.0);
            field.vein_halo[hrow + hx] = 0.25 + centered * 1.60;
        }
    }
    field
}

struct TileStepOutput {
    coord: TileCoord,
    fluid: Box<InkFluidTile>,
    fixture: Option<Box<FixtureTile>>,
    wrote_fix: bool,
}

impl TileHaloInput {
    fn new_boxed() -> Box<Self> {
        Box::new(Self {
            coord: TileCoord::new(0, 0),
            water: [0.0; HALO_LEN],
            pigment_mass: [0.0; HALO_LEN],
            pigment_r: [0.0; HALO_LEN],
            pigment_g: [0.0; HALO_LEN],
            pigment_b: [0.0; HALO_LEN],
            granulation: [46; HALO_LEN],
            diffusivity: [158; HALO_LEN],
            opaque_weight: [0; HALO_LEN],
            settling: [92; TILE_PIXELS],
            staining: [140; TILE_PIXELS],
            wet_gate: [0; HALO_LEN],
            edge_barrier: [0; HALO_LEN],
            alum: [0; HALO_LEN],
            has_barrier: false,
            has_wet_gate: false,
            has_mineral: false,
            has_alum: false,
        })
    }
}

#[derive(Clone, Copy)]
struct DiffLutEntry {
    gamma: f32,
    mob_mul: f32,
    fine_gamma: f32,
    fine_gamma_smooth: f32,
    coarse_lo: f32,
    coarse_inv: f32,
}

#[inline]
fn diff_lut_for_glue(kind: InkGlueKind) -> &'static [DiffLutEntry; 256] {
    static LUTS: std::sync::OnceLock<[[DiffLutEntry; 256]; 6]> = std::sync::OnceLock::new();
    let table = LUTS.get_or_init(|| {
        let muls = [1.0f32, 0.85, 1.06, 0.28, 0.85, 1.32];
        let mut out = [[DiffLutEntry {
            gamma: 0.5,
            mob_mul: 0.875,
            fine_gamma: 0.75,
            fine_gamma_smooth: 0.843_75,
            coarse_lo: 0.11,
            coarse_inv: 5.263_158,
        }; 256]; 6];
        for (gi, &gmul) in muls.iter().enumerate() {
            for (d, slot) in out[gi].iter_mut().enumerate() {
                let gamma = (u8_to_f32(d as u8) * gmul).clamp(0.05, 1.0);
                let inv_g = 1.0 - gamma;
                let fg = ((gamma - 0.35) * 5.0).clamp(0.0, 1.0);
                *slot = DiffLutEntry {
                    gamma,
                    mob_mul: 0.55 + 0.65 * gamma,
                    fine_gamma: fg,
                    fine_gamma_smooth: fg * fg * (3.0 - 2.0 * fg),
                    coarse_lo: 0.03 + inv_g * 0.16,
                    coarse_inv: 1.0 / (0.13 + inv_g * 0.12),
                };
            }
        }
        out
    });
    let idx = match kind {
        InkGlueKind::Default => 0,
        InkGlueKind::SongYan => 1,
        InkGlueKind::YouYan => 2,
        InkGlueKind::SuMo => 3,
        InkGlueKind::JiMo => 4,
        InkGlueKind::ZhangMo => 5,
    };
    &table[idx]
}

thread_local! {
    static HALO_SCRATCH: std::cell::RefCell<Box<TileHaloInput>> =
        std::cell::RefCell::new(TileHaloInput::new_boxed());
    static PERM_SCALE_SCRATCH: std::cell::RefCell<Box<[(f32, f32); HALO_LEN]>> =
        std::cell::RefCell::new(Box::new([(1.0f32, 0.0f32); HALO_LEN]));
    static FLUID_TILE_POOL: std::cell::RefCell<Vec<Box<InkFluidTile>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn fill_tile_halo(
    inp: &mut TileHaloInput,
    layer: &LayerXuanState,
    coord: TileCoord,
    canvas_w: u32,
    canvas_h: u32,
    ext_alum: Option<&std::collections::HashMap<TileCoord, [u8; TILE_PIXELS]>>,
) {
    let prev_barrier = inp.has_barrier;
    let prev_wet_gate = inp.has_wet_gate;
    let prev_alum = inp.has_alum;
    inp.coord = coord;
    inp.has_barrier = false;
    inp.has_wet_gate = false;
    inp.has_mineral = false;
    inp.has_alum = false;
    if prev_barrier {
        inp.edge_barrier.fill(0);
    }
    if prev_wet_gate {
        inp.wet_gate.fill(0);
    }
    if prev_alum {
        inp.alum.fill(0);
    }

    let (ox, oy) = coord.origin_px();
    let cw = canvas_w as i32;
    let ch = canvas_h as i32;

    if let Some(center) = layer.fluid_tiles.get(coord) {
        inp.has_barrier |= center.max_barrier > 0;
        inp.has_wet_gate |= center.max_wet_gate > 0;
        inp.has_mineral |= center.max_granulation > 90;
        for ly in 0..TILE_SIZE {
            let src = ly * TILE_SIZE;
            let dst = (ly + 1) * HALO_W + 1;
            let w_src = &center.water[src..src + TILE_SIZE];
            let m_src = &center.pigment_mass[src..src + TILE_SIZE];
            // V6.6 稀疏行剪枝：空水空墨行仅清零 water/pigment_mass，跳过 6 通道辅助数组拷贝（每空行省 960B 带宽）
            let row_active = w_src.iter().any(|&w| w > 0.0) || m_src.iter().any(|&m| m > 0.0);
            if !row_active {
                inp.water[dst..dst + TILE_SIZE].fill(0.0);
                inp.pigment_mass[dst..dst + TILE_SIZE].fill(0.0);
                inp.settling[src..src + TILE_SIZE].fill(92);
                inp.staining[src..src + TILE_SIZE].fill(140);
                continue;
            }
            inp.water[dst..dst + TILE_SIZE].copy_from_slice(w_src);
            inp.pigment_mass[dst..dst + TILE_SIZE].copy_from_slice(m_src);
            inp.pigment_r[dst..dst + TILE_SIZE]
                .copy_from_slice(&center.pigment_r[src..src + TILE_SIZE]);
            inp.pigment_g[dst..dst + TILE_SIZE]
                .copy_from_slice(&center.pigment_g[src..src + TILE_SIZE]);
            inp.pigment_b[dst..dst + TILE_SIZE]
                .copy_from_slice(&center.pigment_b[src..src + TILE_SIZE]);
            inp.granulation[dst..dst + TILE_SIZE]
                .copy_from_slice(&center.granulation[src..src + TILE_SIZE]);
            inp.diffusivity[dst..dst + TILE_SIZE]
                .copy_from_slice(&center.diffusivity[src..src + TILE_SIZE]);
            inp.opaque_weight[dst..dst + TILE_SIZE]
                .copy_from_slice(&center.opaque_weight[src..src + TILE_SIZE]);
            inp.settling[src..src + TILE_SIZE]
                .copy_from_slice(&center.settling[src..src + TILE_SIZE]);
            inp.staining[src..src + TILE_SIZE]
                .copy_from_slice(&center.staining[src..src + TILE_SIZE]);
            if center.max_wet_gate > 0 {
                inp.wet_gate[dst..dst + TILE_SIZE]
                    .copy_from_slice(&center.wet_gate_strength[src..src + TILE_SIZE]);
            }
            if center.max_barrier > 0 {
                inp.edge_barrier[dst..dst + TILE_SIZE]
                    .copy_from_slice(&center.edge_barrier[src..src + TILE_SIZE]);
            }
        }
    } else {
        for ly in 0..TILE_SIZE {
            let src = ly * TILE_SIZE;
            let dst = (ly + 1) * HALO_W + 1;
            inp.water[dst..dst + TILE_SIZE].fill(0.0);
            inp.pigment_mass[dst..dst + TILE_SIZE].fill(0.0);
            inp.settling[src..src + TILE_SIZE].fill(92);
            inp.staining[src..src + TILE_SIZE].fill(140);
        }
    }
    if let Some(at) = layer.alum_tiles.get(coord) {
        inp.has_alum = true;
        for ly in 0..TILE_SIZE {
            let src = ly * TILE_SIZE;
            let dst = (ly + 1) * HALO_W + 1;
            inp.alum[dst..dst + TILE_SIZE].copy_from_slice(&at.mask[src..src + TILE_SIZE]);
        }
    }
    if let Some(ext) = ext_alum.and_then(|m| m.get(&coord)) {
        inp.has_alum = true;
        for ly in 0..TILE_SIZE {
            let src = ly * TILE_SIZE;
            let dst = (ly + 1) * HALO_W + 1;
            for lx in 0..TILE_SIZE {
                let v = ext[src + lx];
                if v > inp.alum[dst + lx] {
                    inp.alum[dst + lx] = v;
                }
            }
        }
    }

    // V5.4 性能优化：预取 8 邻域瓦片指针（将每瓦片 ~780 次 HashMap 查询骤降至 <=8 次），
    // 并对顶/底 64px 连续边使用 copy_from_slice 向量化拷贝。
    let has_layer_alum = !layer.alum_tiles.is_empty();
    let fetch_nb = |dx: i32, dy: i32| {
        let nc = TileCoord::new(coord.tx + dx, coord.ty + dy);
        let ft = layer.fluid_tiles.get(nc);
        let at = if has_layer_alum {
            layer.alum_tiles.get(nc).map(|t| &t.mask)
        } else {
            None
        };
        let ext = ext_alum.and_then(|m| m.get(&nc));
        (ft, at, ext)
    };

    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn copy_one_resolved(
        inp: &mut TileHaloInput,
        hidx: usize,
        ft: Option<&InkFluidTile>,
        at: Option<&[u8; TILE_PIXELS]>,
        ext: Option<&[u8; TILE_PIXELS]>,
        tidx: usize,
        gx: i32,
        gy: i32,
        cw: i32,
        ch: i32,
    ) {
        if gx < 0 || gy < 0 || gx >= cw || gy >= ch {
            inp.water[hidx] = 0.0;
            inp.pigment_mass[hidx] = 0.0;
            inp.alum[hidx] = 255;
            inp.has_alum = true;
            return;
        }
        if let Some(ft) = ft {
            inp.water[hidx] = ft.water[tidx];
            inp.pigment_mass[hidx] = ft.pigment_mass[tidx];
            inp.pigment_r[hidx] = ft.pigment_r[tidx];
            inp.pigment_g[hidx] = ft.pigment_g[tidx];
            inp.pigment_b[hidx] = ft.pigment_b[tidx];
            let gr = ft.granulation[tidx];
            inp.granulation[hidx] = gr;
            if gr > 90 {
                inp.has_mineral = true;
            }
            inp.diffusivity[hidx] = ft.diffusivity[tidx];
            inp.opaque_weight[hidx] = ft.opaque_weight[tidx];
            let wg = ft.wet_gate_strength[tidx];
            inp.wet_gate[hidx] = wg;
            if wg > 0 {
                inp.has_wet_gate = true;
            }
            let eb = ft.edge_barrier[tidx];
            inp.edge_barrier[hidx] = eb;
            if eb > 0 {
                inp.has_barrier = true;
            }
        } else {
            inp.water[hidx] = 0.0;
            inp.pigment_mass[hidx] = 0.0;
            inp.granulation[hidx] = 46;
            inp.diffusivity[hidx] = 158;
            inp.opaque_weight[hidx] = 0;
            inp.wet_gate[hidx] = 0;
            inp.edge_barrier[hidx] = 0;
        }
        let mut a = at.map_or(0u8, |m| m[tidx]);
        if let Some(em) = ext {
            a = a.max(em[tidx]);
        }
        inp.alum[hidx] = a;
        if a > 0 {
            inp.has_alum = true;
        }
    }

    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn copy_horiz_edge(
        inp: &mut TileHaloInput,
        dst_start: usize,
        src_start: usize,
        ft: Option<&InkFluidTile>,
        at: Option<&[u8; TILE_PIXELS]>,
        ext: Option<&[u8; TILE_PIXELS]>,
        ox: i32,
        gy: i32,
        cw: i32,
        ch: i32,
    ) {
        if gy >= 0 && gy < ch && ox >= 0 && ox + TILE_SIZE as i32 <= cw {
            if let Some(ft) = ft {
                inp.water[dst_start..dst_start + TILE_SIZE]
                    .copy_from_slice(&ft.water[src_start..src_start + TILE_SIZE]);
                inp.pigment_mass[dst_start..dst_start + TILE_SIZE]
                    .copy_from_slice(&ft.pigment_mass[src_start..src_start + TILE_SIZE]);
                inp.pigment_r[dst_start..dst_start + TILE_SIZE]
                    .copy_from_slice(&ft.pigment_r[src_start..src_start + TILE_SIZE]);
                inp.pigment_g[dst_start..dst_start + TILE_SIZE]
                    .copy_from_slice(&ft.pigment_g[src_start..src_start + TILE_SIZE]);
                inp.pigment_b[dst_start..dst_start + TILE_SIZE]
                    .copy_from_slice(&ft.pigment_b[src_start..src_start + TILE_SIZE]);
                inp.granulation[dst_start..dst_start + TILE_SIZE]
                    .copy_from_slice(&ft.granulation[src_start..src_start + TILE_SIZE]);
                if ft.max_granulation > 90 {
                    inp.has_mineral = true;
                }
                inp.diffusivity[dst_start..dst_start + TILE_SIZE]
                    .copy_from_slice(&ft.diffusivity[src_start..src_start + TILE_SIZE]);
                inp.opaque_weight[dst_start..dst_start + TILE_SIZE]
                    .copy_from_slice(&ft.opaque_weight[src_start..src_start + TILE_SIZE]);
                if ft.max_wet_gate > 0 {
                    inp.wet_gate[dst_start..dst_start + TILE_SIZE]
                        .copy_from_slice(&ft.wet_gate_strength[src_start..src_start + TILE_SIZE]);
                    inp.has_wet_gate = true;
                } else {
                    inp.wet_gate[dst_start..dst_start + TILE_SIZE].fill(0);
                }
                if ft.max_barrier > 0 {
                    inp.edge_barrier[dst_start..dst_start + TILE_SIZE]
                        .copy_from_slice(&ft.edge_barrier[src_start..src_start + TILE_SIZE]);
                    inp.has_barrier = true;
                } else {
                    inp.edge_barrier[dst_start..dst_start + TILE_SIZE].fill(0);
                }
            } else {
                inp.water[dst_start..dst_start + TILE_SIZE].fill(0.0);
                inp.pigment_mass[dst_start..dst_start + TILE_SIZE].fill(0.0);
                inp.granulation[dst_start..dst_start + TILE_SIZE].fill(46);
                inp.diffusivity[dst_start..dst_start + TILE_SIZE].fill(158);
                inp.opaque_weight[dst_start..dst_start + TILE_SIZE].fill(0);
                inp.wet_gate[dst_start..dst_start + TILE_SIZE].fill(0);
                inp.edge_barrier[dst_start..dst_start + TILE_SIZE].fill(0);
            }
            if at.is_none() && ext.is_none() {
                inp.alum[dst_start..dst_start + TILE_SIZE].fill(0);
            } else {
                for lx in 0..TILE_SIZE {
                    let mut a = at.map_or(0u8, |m| m[src_start + lx]);
                    if let Some(em) = ext {
                        a = a.max(em[src_start + lx]);
                    }
                    inp.alum[dst_start + lx] = a;
                    if a > 0 {
                        inp.has_alum = true;
                    }
                }
            }
        } else {
            for lx in 0..TILE_SIZE {
                copy_one_resolved(
                    inp,
                    dst_start + lx,
                    ft,
                    at,
                    ext,
                    src_start + lx,
                    ox + lx as i32,
                    gy,
                    cw,
                    ch,
                );
            }
        }
    }

    let (nw_ft, nw_at, nw_ext) = fetch_nb(-1, -1);
    let (n_ft, n_at, n_ext) = fetch_nb(0, -1);
    let (ne_ft, ne_at, ne_ext) = fetch_nb(1, -1);
    let (sw_ft, sw_at, sw_ext) = fetch_nb(-1, 1);
    let (s_ft, s_at, s_ext) = fetch_nb(0, 1);
    let (se_ft, se_at, se_ext) = fetch_nb(1, 1);
    let (w_ft, w_at, w_ext) = fetch_nb(-1, 0);
    let (e_ft, e_at, e_ext) = fetch_nb(1, 0);

    // 4 corners
    copy_one_resolved(
        inp,
        0,
        nw_ft,
        nw_at,
        nw_ext,
        (TILE_SIZE - 1) * TILE_SIZE + (TILE_SIZE - 1),
        ox - 1,
        oy - 1,
        cw,
        ch,
    );
    copy_one_resolved(
        inp,
        HALO_W - 1,
        ne_ft,
        ne_at,
        ne_ext,
        (TILE_SIZE - 1) * TILE_SIZE,
        ox + TILE_SIZE as i32,
        oy - 1,
        cw,
        ch,
    );
    copy_one_resolved(
        inp,
        (HALO_W - 1) * HALO_W,
        sw_ft,
        sw_at,
        sw_ext,
        TILE_SIZE - 1,
        ox - 1,
        oy + TILE_SIZE as i32,
        cw,
        ch,
    );
    copy_one_resolved(
        inp,
        (HALO_W - 1) * HALO_W + (HALO_W - 1),
        se_ft,
        se_at,
        se_ext,
        0,
        ox + TILE_SIZE as i32,
        oy + TILE_SIZE as i32,
        cw,
        ch,
    );

    // Top & bottom 64px horizontal edges
    copy_horiz_edge(
        inp,
        1,
        (TILE_SIZE - 1) * TILE_SIZE,
        n_ft,
        n_at,
        n_ext,
        ox,
        oy - 1,
        cw,
        ch,
    );
    copy_horiz_edge(
        inp,
        (HALO_W - 1) * HALO_W + 1,
        0,
        s_ft,
        s_at,
        s_ext,
        ox,
        oy + TILE_SIZE as i32,
        cw,
        ch,
    );

    // Left & right 64px vertical edges
    for ly in 0..TILE_SIZE {
        let hy = ly + 1;
        let gy = oy + ly as i32;
        copy_one_resolved(
            inp,
            hy * HALO_W,
            w_ft,
            w_at,
            w_ext,
            ly * TILE_SIZE + (TILE_SIZE - 1),
            ox - 1,
            gy,
            cw,
            ch,
        );
        copy_one_resolved(
            inp,
            hy * HALO_W + (HALO_W - 1),
            e_ft,
            e_at,
            e_ext,
            ly * TILE_SIZE,
            ox + TILE_SIZE as i32,
            gy,
            cw,
            ch,
        );
    }
    if ox + TILE_SIZE as i32 > cw || oy + TILE_SIZE as i32 > ch {
        for ly in 0..TILE_SIZE {
            let gy = oy + ly as i32;
            let row = (ly + 1) * HALO_W + 1;
            for lx in 0..TILE_SIZE {
                let gx = ox + lx as i32;
                if gx >= cw || gy >= ch {
                    inp.alum[row + lx] = 255;
                    inp.has_alum = true;
                }
            }
        }
    }
}

const INV_NB_LEN: [f32; 8] = [
    1.0,
    1.0,
    1.0,
    1.0,
    0.707_106_77,
    0.707_106_77,
    0.707_106_77,
    0.707_106_77,
];
const NB8: [(isize, isize, f32); 8] = [
    (-1, 0, 1.0),
    (1, 0, 1.0),
    (0, -1, 1.0),
    (0, 1, 1.0),
    (-1, -1, 0.55),
    (1, -1, 0.55),
    (-1, 1, 0.55),
    (1, 1, 0.55),
];

const OPP_NB8: [usize; 8] = [1, 0, 3, 2, 7, 6, 5, 4];

const NB8_OFF: [isize; 8] = [
    -1,
    1,
    -(HALO_W as isize),
    HALO_W as isize,
    -(HALO_W as isize) - 1,
    -(HALO_W as isize) + 1,
    HALO_W as isize - 1,
    HALO_W as isize + 1,
];

#[inline]
fn barrier_transmission(src_barrier: u8, dst_barrier: u8, dst_water: f32) -> f32 {
    if src_barrier == 0 && dst_barrier == 0 {
        return 1.0;
    }
    let b = u8_to_f32(src_barrier.max(dst_barrier));
    let dry_factor = 1.0 - 0.18 * smoothstep(0.03, 0.10, dst_water);
    (1.0 - b * dry_factor).clamp(0.015, 1.0)
}

/// V4.5 含水量非线性毛细渗透率 + 胶墨黏度耦合（零 powf 纯多项式高速实现）：
/// - 干枯（w <= 0.18）：几乎不渗（~0.03..0.08）
/// - 中润（w = 0.45）：温和微渗 2-3.5px
/// - 高水（w = 0.72..0.95）：非线性跃升，水先行拉出 5-15px 不规则纤维微渗与柔和梯度
#[inline]
fn nonlinear_capillary_perm(w: f32, m: f32, paper_aniso: f32) -> f32 {
    let wc = w.clamp(0.0, 2.4);
    // 胶墨黏度：浓墨/焦墨（低水高墨）黏度高阻力大，淡墨/饱水（高水低墨）黏度低渗透快
    let water_frac = wc / (wc + m * 0.75 + 1e-4);
    // 严格非线性渗透率（~w^2.4）：低水/残湿(<0.40)收敛平缓，高水(0.72..0.95)非线性跃升
    let w2 = wc * wc;
    let wet_drive = smoothstep(0.08, 0.30, wc) * (0.28 + 1.72 * water_frac * water_frac);
    let nl = 0.02 + wet_drive * (0.45 + 10.5 * w2 * wc);
    let paper_scale = 0.45 + 0.90 * paper_aniso;
    (nl * paper_scale).clamp(0.02, 32.0)
}

#[inline]
fn glue_physics_muls(kind: InkGlueKind) -> (f32, f32, f32) {
    match kind {
        InkGlueKind::Default => (1.0f32, 1.0f32, 1.0f32),
        // 松烟：收敛沉稳、固着快
        InkGlueKind::SongYan => (0.78, 1.25, 0.85),
        // 油烟：柔润轻晕
        InkGlueKind::YouYan => (1.08, 0.94, 1.06),
        // 宿墨：脱胶沉黑核心（炭粒滞留）+ 低粘清水外晕大幅分离扩散
        InkGlueKind::SuMo => (1.38, 0.78, 0.28),
        // 积墨：固着稳健、层层透底
        InkGlueKind::JiMo => (0.90, 1.12, 0.85),
        // V6.0 涨墨：极高水分漫延 + 中低墨粒平流，留骨晕边
        InkGlueKind::ZhangMo => (1.52, 0.68, 1.32),
    }
}

/// 单瓦片 4 条 1px 边界的精确 8 邻域 `perm_scale` 缓存，保证相邻 64x64 瓦片在交界处
/// 流出/流入通量严格守恒，彻底消除多笔湿墨叠染时的 64px 十字网格接缝。
#[derive(Clone)]
struct TileBorderPerm {
    top: [(f32, f32); TILE_SIZE],
    bot: [(f32, f32); TILE_SIZE],
    left: [(f32, f32); TILE_SIZE],
    right: [(f32, f32); TILE_SIZE],
}

impl Default for TileBorderPerm {
    fn default() -> Self {
        Self {
            top: [(0.0, 0.0); TILE_SIZE],
            bot: [(0.0, 0.0); TILE_SIZE],
            left: [(0.0, 0.0); TILE_SIZE],
            right: [(0.0, 0.0); TILE_SIZE],
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_tile_border_perm(
    layer: &LayerXuanState,
    coord: TileCoord,
    fiber: &CoarseFiberField,
    spec: &PaperSubstrateSpec,
    params: &FluidStepParams,
    canvas_w: u32,
    canvas_h: u32,
    ext_alum: Option<&std::collections::HashMap<TileCoord, [u8; TILE_PIXELS]>>,
) -> TileBorderPerm {
    let mut out = TileBorderPerm::default();
    let Some(center) = layer.fluid_tiles.get(coord) else {
        return out;
    };
    let tau_cap = spec.capillary_thresh;
    if center.max_water <= tau_cap {
        return out;
    }
    let aniso = spec.fiber_anisotropy.clamp(0.0, 1.0);
    let (glue_water_mul, _, _) = glue_physics_muls(params.ink_glue);
    let diff_lut = diff_lut_for_glue(params.ink_glue);
    let cw = canvas_w as i32;
    let ch = canvas_h as i32;
    let (ox, oy) = coord.origin_px();

    // 预取 3x3 邻域瓦片（idx = (dy+1)*3 + (dx+1)）
    let mut nb_ft: [Option<&InkFluidTile>; 9] = [None; 9];
    let mut nb_at: [Option<&crate::pigment_alum::AlumTile>; 9] = [None; 9];
    let mut nb_ext: [Option<&[u8; TILE_PIXELS]>; 9] = [None; 9];
    for dy in -1..=1i32 {
        for dx in -1..=1i32 {
            let slot = ((dy + 1) * 3 + (dx + 1)) as usize;
            let tc = TileCoord::new(coord.tx + dx, coord.ty + dy);
            nb_ft[slot] = layer.fluid_tiles.get(tc);
            nb_at[slot] = layer.alum_tiles.get(tc);
            nb_ext[slot] = ext_alum.and_then(|m| m.get(&tc));
        }
    }

    let sample_nb = |nx: i32, ny: i32| -> (f32, u8, u8) {
        let gx = ox + nx;
        let gy = oy + ny;
        if gx < 0 || gy < 0 || gx >= cw || gy >= ch {
            return (0.0, 255, 0);
        }
        let tdx = if nx < 0 {
            -1
        } else if nx >= TILE_SIZE as i32 {
            1
        } else {
            0
        };
        let tdy = if ny < 0 {
            -1
        } else if ny >= TILE_SIZE as i32 {
            1
        } else {
            0
        };
        let lx = (nx - tdx * TILE_SIZE as i32) as usize;
        let ly = (ny - tdy * TILE_SIZE as i32) as usize;
        let tidx = ly * TILE_SIZE + lx;
        let slot = ((tdy + 1) * 3 + (tdx + 1)) as usize;
        let (w, bar) = if let Some(ft) = nb_ft[slot] {
            (ft.water[tidx], ft.edge_barrier[tidx])
        } else {
            (0.0, 0)
        };
        let a_loc = nb_at[slot].map_or(0, |at| at.mask[tidx]);
        let a_ext = nb_ext[slot].map_or(0, |ex| ex[tidx]);
        (w, a_loc.max(a_ext), bar)
    };

    let eval_border_px = |lx: usize, ly: usize| -> (f32, f32) {
        let tidx = ly * TILE_SIZE + lx;
        let wi = center.water[tidx];
        if wi <= tau_cap {
            return (0.0, 0.0);
        }
        let hx = lx + 1;
        let hy = ly + 1;
        let cidx = (hy >> 2) * COARSE_W + (hx >> 2);
        let knb = &fiber.k_nb_c[cidx];
        let perm_i =
            nonlinear_capillary_perm(wi, center.pigment_mass[tidx], aniso) * glue_water_mul;
        let wi_t = wi - tau_cap;
        let bar_i = center.edge_barrier[tidx];
        let mut sum_jw = 0.0f32;
        let mut max_diff = 0.0f32;
        let mut min_nb_w = wi;
        for (ni, &(dx, dy, _)) in NB8.iter().enumerate() {
            let nx = lx as i32 + dx as i32;
            let ny = ly as i32 + dy as i32;
            let (wj, alum_j, bar_j) = sample_nb(nx, ny);
            if wj < min_nb_w {
                min_nb_w = wj;
            }
            let diff = wi_t - wj;
            if diff <= 0.0 {
                continue;
            }
            let resist = 1.0 - u8_to_f32(alum_j);
            if resist <= 1e-4 {
                continue;
            }
            let b_trans = if bar_i > 0 || bar_j > 0 {
                barrier_transmission(bar_i, bar_j, wj)
            } else {
                1.0
            };
            if diff > max_diff {
                max_diff = diff;
            }
            let hnidx = (hy as isize + dy) as usize * HALO_W + (hx as isize + dx) as usize;
            let vn = fiber.vein_halo[hnidx];
            sum_jw += diff * knb[ni] * vn * resist * b_trans;
        }
        sum_jw *= perm_i;
        let mi = center.pigment_mass[tidx];
        let is_ink_core =
            (bar_i <= 2) && (mi > 0.22 || (params.gravity_strength <= 1e-4 && mi > 0.06));
        let max_out = if min_nb_w > 0.10
            && max_diff < wi * 0.55
            && (is_ink_core
                || (params.coffee_ring_strength <= 1e-4
                    && params.backrun_strength <= 1e-4
                    && params.gravity_strength <= 1e-4))
        {
            (wi * 0.48).min(max_diff * 0.45)
        } else {
            wi * 0.48
        };
        let scale = if sum_jw > max_out && sum_jw > 1e-6 {
            max_out / sum_jw
        } else {
            1.0
        };
        let conc_mob = if mi > 1e-5 {
            let d = &diff_lut[center.diffusivity[tidx] as usize];
            (mi / (wi + 1e-4)) * d.mob_mul
        } else {
            0.0
        };
        (perm_i * scale, conc_mob)
    };

    for lx in 0..TILE_SIZE {
        out.top[lx] = eval_border_px(lx, 0);
        out.bot[lx] = eval_border_px(lx, TILE_SIZE - 1);
    }
    out.left[0] = out.top[0];
    out.left[TILE_SIZE - 1] = out.bot[0];
    out.right[0] = out.top[TILE_SIZE - 1];
    out.right[TILE_SIZE - 1] = out.bot[TILE_SIZE - 1];
    for ly in 1..(TILE_SIZE - 1) {
        out.left[ly] = eval_border_px(0, ly);
        out.right[ly] = eval_border_px(TILE_SIZE - 1, ly);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn step_single_tile(
    inp: &TileHaloInput,
    perm_scale: &mut [(f32, f32); HALO_LEN],
    mut out_fluid: Box<InkFluidTile>,
    mut fixture: Option<Box<FixtureTile>>,
    fiber: &CoarseFiberField,
    spec: &PaperSubstrateSpec,
    seed: u64,
    params: &FluidStepParams,
    roi_taper_rect: Option<PixelRect>,
    border_perms: &std::collections::HashMap<TileCoord, TileBorderPerm>,
    canvas_w: u32,
    canvas_h: u32,
) -> TileStepOutput {
    let (ox, oy) = inp.coord.origin_px();
    // V5.1 性能优化：预计算 1D 余弦窗查找表（仅边界瓦片构建，内部瓦片零开销，彻底消除像素内循环 cosf）
    const HALO_TAPER_PX: f32 = 8.0;
    let taper_lut: Option<([f32; TILE_SIZE], [f32; TILE_SIZE])> = roi_taper_rect.and_then(|r| {
        let check_l = r.x0 > 0 && ox < r.x0 + 10;
        let check_r = r.x1 < canvas_w as i32 && ox + TILE_SIZE as i32 > r.x1 - 10;
        let check_t = r.y0 > 0 && oy < r.y0 + 10;
        let check_b = r.y1 < canvas_h as i32 && oy + TILE_SIZE as i32 > r.y1 - 10;
        if !(check_l || check_r || check_t || check_b) {
            return None;
        }
        let mut tx_lut = [1.0f32; TILE_SIZE];
        let mut ty_lut = [1.0f32; TILE_SIZE];
        if check_l || check_r {
            for (lx, slot) in tx_lut.iter_mut().enumerate() {
                let gx = ox + lx as i32;
                let mut d = HALO_TAPER_PX;
                if check_l {
                    d = d.min((gx - r.x0) as f32);
                }
                if check_r {
                    d = d.min((r.x1 - 1 - gx) as f32);
                }
                if d <= 0.0 {
                    *slot = 0.0;
                } else if d < HALO_TAPER_PX {
                    let t = d / HALO_TAPER_PX;
                    *slot = 0.5 * (1.0 - libm::cosf(core::f32::consts::PI * t));
                }
            }
        }
        if check_t || check_b {
            for (ly, slot) in ty_lut.iter_mut().enumerate() {
                let gy = oy + ly as i32;
                let mut d = HALO_TAPER_PX;
                if check_t {
                    d = d.min((gy - r.y0) as f32);
                }
                if check_b {
                    d = d.min((r.y1 - 1 - gy) as f32);
                }
                if d <= 0.0 {
                    *slot = 0.0;
                } else if d < HALO_TAPER_PX {
                    let t = d / HALO_TAPER_PX;
                    *slot = 0.5 * (1.0 - libm::cosf(core::f32::consts::PI * t));
                }
            }
        }
        Some((tx_lut, ty_lut))
    });
    let tau_cap = spec.capillary_thresh;
    let dt = params.dt.clamp(0.05, 0.45);
    let aniso = spec.fiber_anisotropy.clamp(0.0, 1.0);
    let evap = spec.evap_rate * (dt * 4.0);
    // 瓦片级不变量外提：避免 8 邻域热循环内重复 clamp / smoothstep 除法
    let pomo_sharp = params.pomo_core_sharpness.clamp(0.0, 1.0);
    let eff_feather =
        (params.pomo_feather_softness.clamp(0.0, 1.0) * (1.0 - pomo_sharp)).clamp(0.0, 1.0);
    let rad_boost_capped = if params.pomo_diffusion_radius_px > 0.0 {
        (params.pomo_diffusion_radius_px * 0.125).clamp(0.5, 2.0)
    } else {
        1.0
    };
    let eff_wet_hi = (params.wet_gate_hi * (1.0 - 0.45 * eff_feather)).max(0.06);
    let conc_eps = if eff_feather > 0.01 { 0.015 } else { 0.04 };
    let adv_pomo_blend = 0.65 * eff_feather;
    let adv_pomo_mul = (1.65 + 0.35 * eff_feather) * (1.0 - 0.45 * pomo_sharp);
    // 保留更多宣纸纤维脉络方向性（避免高 pomo_diffusion_radius_px 时把毛细绒边抹成光滑塑料剪纸）
    let fick_vein_blend = 0.36 * eff_feather;
    let fick_max_total_frac = (0.34 + 0.14 * eff_feather - 0.22 * pomo_sharp).clamp(0.08, 0.48);
    let fick_gain = (1.35 + 2.15 * eff_feather) * rad_boost_capped;
    let pomo_rim_damp_val = 1.0 - 0.88 * eff_feather;
    let inv_wet_gate_span = 1.0 / (params.wet_gate_hi - params.wet_gate_lo).max(1e-6);
    let inv_pomo_suspend_span = 1.0 / (params.wet_gate_hi + 0.16 - params.wet_gate_lo).max(1e-6);
    let (glue_water_mul, glue_absorb_mul, _) = glue_physics_muls(params.ink_glue);
    let diff_lut = diff_lut_for_glue(params.ink_glue);
    let absorb_base = spec.absorb_rate * (dt * 4.0) * glue_absorb_mul;
    let has_barrier = inp.has_barrier;
    let has_wet_gate = inp.has_wet_gate;
    let has_alum = inp.has_alum;
    let cos_c = &fiber.cos_c;
    let sin_c = &fiber.sin_c;
    let k_nb_c = &fiber.k_nb_c;
    let vein_halo = &fiber.vein_halo;
    let backrun_s = params.backrun_strength.clamp(0.0, 1.0);
    let backrun_rim_s = params.backrun_rim_strength.unwrap_or(0.0).clamp(0.0, 1.0);
    let backrun_rim_w = params.backrun_rim_width_px.unwrap_or(1.5).clamp(0.5, 4.0);
    let backrun_rim_scale = (0.55 + 0.30 * (backrun_rim_w - 0.5) / 3.5).clamp(0.55, 0.90);
    let pomo_core_protect = params.pomo_diffusion_radius_px > 0.0;

    // 每行精确记录湿润或有墨像素的列区间 [x_min, x_max]（空行用 (255, 0) 表示）
    let mut row_x_range = [(255u8, 0u8); HALO_W];
    let mut row_wet_range = [(255u8, 0u8); HALO_W];
    for hy in 0..HALO_W {
        let row = hy * HALO_W;
        let w_slice = &inp.water[row..row + HALO_W];
        let m_slice = &inp.pigment_mass[row..row + HALO_W];
        let mut xmin = 255u8;
        let mut xmax = 0u8;
        let mut wmin = 255u8;
        let mut wmax = 0u8;
        for hx in 0..HALO_W {
            let w = w_slice[hx];
            if w > tau_cap {
                let b = hx as u8;
                if wmin == 255 {
                    wmin = b;
                }
                wmax = b;
                if xmin == 255 {
                    xmin = b;
                }
                xmax = b;
            } else if w > 1e-5 || m_slice[hx] > 1e-5 {
                let b = hx as u8;
                if xmin == 255 {
                    xmin = b;
                }
                xmax = b;
            }
        }
        row_x_range[hy] = (xmin, xmax);
        row_wet_range[hy] = (wmin, wmax);
    }

    // V4.5 & V5.2：每湿润像素预计算一次非线性渗透率 perm_i 并与守恒缩放合并为 perm_scale[idx]；跳过完全在 halo 窗外的行
    let (hy_active_min, hy_active_max) = if let Some(r) = roi_taper_rect {
        let lo = (r.y0 - oy).clamp(0, TILE_SIZE as i32) as usize;
        let hi = ((r.y1 - oy + 1).clamp(0, HALO_W as i32 - 1)) as usize;
        (lo, hi)
    } else {
        (0, HALO_W - 1)
    };
    for (hy, &(wmin, wmax)) in row_wet_range.iter().enumerate() {
        if wmin > wmax || hy < hy_active_min || hy > hy_active_max {
            continue;
        }
        let row = hy * HALO_W;
        let cy = (hy >> 2) * COARSE_W;
        for hx in (wmin as usize)..=(wmax as usize) {
            let idx = row + hx;
            let wi = inp.water[idx];
            if wi <= tau_cap {
                continue;
            }
            let perm_i =
                nonlinear_capillary_perm(wi, inp.pigment_mass[idx], aniso) * glue_water_mul;
            let cidx = cy + (hx >> 2);
            let knb = &k_nb_c[cidx];
            let mut sum_jw = 0.0f32;
            let mut max_diff = 0.0f32;
            let mut min_nb_w = wi;
            let wi_t = wi - tau_cap;
            if !has_alum && !has_barrier && hy > 0 && hy < HALO_W - 1 && hx > 0 && hx < HALO_W - 1 {
                // V4.6 无分支 8 邻域展开：便于 LLVM 自动 SIMD 向量化
                let w0 = inp.water[(idx as isize + NB8_OFF[0]) as usize];
                let w1 = inp.water[(idx as isize + NB8_OFF[1]) as usize];
                let w2 = inp.water[(idx as isize + NB8_OFF[2]) as usize];
                let w3 = inp.water[(idx as isize + NB8_OFF[3]) as usize];
                let w4 = inp.water[(idx as isize + NB8_OFF[4]) as usize];
                let w5 = inp.water[(idx as isize + NB8_OFF[5]) as usize];
                let w6 = inp.water[(idx as isize + NB8_OFF[6]) as usize];
                let w7 = inp.water[(idx as isize + NB8_OFF[7]) as usize];
                let d0 = (wi_t - w0).max(0.0);
                let d1 = (wi_t - w1).max(0.0);
                let d2 = (wi_t - w2).max(0.0);
                let d3 = (wi_t - w3).max(0.0);
                let d4 = (wi_t - w4).max(0.0);
                let d5 = (wi_t - w5).max(0.0);
                let d6 = (wi_t - w6).max(0.0);
                let d7 = (wi_t - w7).max(0.0);
                max_diff = d0.max(d1).max(d2).max(d3).max(d4).max(d5).max(d6).max(d7);
                min_nb_w = w0.min(w1).min(w2).min(w3).min(w4).min(w5).min(w6).min(w7);
                sum_jw = (d0 * knb[0] * vein_halo[(idx as isize + NB8_OFF[0]) as usize]
                    + d1 * knb[1] * vein_halo[(idx as isize + NB8_OFF[1]) as usize]
                    + d2 * knb[2] * vein_halo[(idx as isize + NB8_OFF[2]) as usize]
                    + d3 * knb[3] * vein_halo[(idx as isize + NB8_OFF[3]) as usize])
                    + (d4 * knb[4] * vein_halo[(idx as isize + NB8_OFF[4]) as usize]
                        + d5 * knb[5] * vein_halo[(idx as isize + NB8_OFF[5]) as usize]
                        + d6 * knb[6] * vein_halo[(idx as isize + NB8_OFF[6]) as usize]
                        + d7 * knb[7] * vein_halo[(idx as isize + NB8_OFF[7]) as usize]);
                sum_jw *= perm_i;
            } else {
                let bar_i = inp.edge_barrier[idx];
                for (ni, &(dx, dy, _)) in NB8.iter().enumerate() {
                    let nx = hx as isize + dx;
                    let ny = hy as isize + dy;
                    if nx < 0 || ny < 0 || nx >= HALO_W as isize || ny >= HALO_W as isize {
                        continue;
                    }
                    let nidx = ny as usize * HALO_W + nx as usize;
                    let wj = inp.water[nidx];
                    if wj < min_nb_w {
                        min_nb_w = wj;
                    }
                    let diff = wi_t - wj;
                    if diff <= 0.0 {
                        continue;
                    }
                    let resist = if has_alum {
                        1.0 - u8_to_f32(inp.alum[nidx])
                    } else {
                        1.0
                    };
                    if resist <= 1e-4 {
                        continue;
                    }
                    let b_trans = if has_barrier {
                        barrier_transmission(bar_i, inp.edge_barrier[nidx], wj)
                    } else {
                        1.0
                    };
                    if diff > max_diff {
                        max_diff = diff;
                    }
                    let vn = vein_halo[nidx];
                    sum_jw += diff * knb[ni] * vn * resist * b_trans;
                }
                sum_jw *= perm_i;
            }
            // V10.0 CFL 稳定上界：湿墨内部（8 邻域均已湿润 min_nb_w > 0.10 且非剧烈阶跃）强制按压差 0.45 封顶，
            // 无论是否开启 coffee_ring/backrun/gravity（这些效应仅作用于干湿前沿），彻底根除湿墨笔腹内部的指纹/迷宫式数值振荡
            let is_ink_core = (!has_barrier || inp.edge_barrier[idx] <= 2)
                && (inp.pigment_mass[idx] > 0.22
                    || (params.gravity_strength <= 1e-4 && inp.pigment_mass[idx] > 0.06));
            let max_out = if min_nb_w > 0.10
                && max_diff < wi * 0.55
                && (is_ink_core
                    || (params.coffee_ring_strength <= 1e-4
                        && params.backrun_strength <= 1e-4
                        && params.gravity_strength <= 1e-4))
            {
                (wi * 0.48).min(max_diff * 0.45)
            } else {
                wi * 0.48
            };
            let scale = if sum_jw > max_out && sum_jw > 1e-6 {
                max_out / sum_jw
            } else {
                1.0
            };
            let mi = inp.pigment_mass[idx];
            let conc_mob = if mi > 1e-5 {
                let d = &diff_lut[inp.diffusivity[idx] as usize];
                (mi / (wi + 1e-4)) * d.mob_mul
            } else {
                0.0
            };
            perm_scale[idx] = (perm_i * scale, conc_mob);
        }
    }

    // 用相邻瓦片的精确 8 邻域边界 perm_scale 覆写 1px 光环，保证跨 64px 瓦片边界通量严格守恒
    let c_tx = inp.coord.tx;
    let c_ty = inp.coord.ty;
    if let Some(np) = border_perms.get(&TileCoord::new(c_tx, c_ty - 1)) {
        perm_scale[1..=TILE_SIZE].copy_from_slice(&np.bot);
    }
    if let Some(sp) = border_perms.get(&TileCoord::new(c_tx, c_ty + 1)) {
        let base = (HALO_W - 1) * HALO_W + 1;
        perm_scale[base..base + TILE_SIZE].copy_from_slice(&sp.top);
    }
    if let Some(wp) = border_perms.get(&TileCoord::new(c_tx - 1, c_ty)) {
        for ly in 0..TILE_SIZE {
            perm_scale[(ly + 1) * HALO_W] = wp.right[ly];
        }
    }
    if let Some(ep) = border_perms.get(&TileCoord::new(c_tx + 1, c_ty)) {
        for ly in 0..TILE_SIZE {
            perm_scale[(ly + 1) * HALO_W + (HALO_W - 1)] = ep.left[ly];
        }
    }
    if let Some(nwp) = border_perms.get(&TileCoord::new(c_tx - 1, c_ty - 1)) {
        perm_scale[0] = nwp.bot[TILE_SIZE - 1];
    }
    if let Some(nep) = border_perms.get(&TileCoord::new(c_tx + 1, c_ty - 1)) {
        perm_scale[HALO_W - 1] = nep.bot[0];
    }
    if let Some(swp) = border_perms.get(&TileCoord::new(c_tx - 1, c_ty + 1)) {
        perm_scale[(HALO_W - 1) * HALO_W] = swp.top[TILE_SIZE - 1];
    }
    if let Some(sep) = border_perms.get(&TileCoord::new(c_tx + 1, c_ty + 1)) {
        perm_scale[HALO_W * HALO_W - 1] = sep.top[0];
    }

    let is_jimo = params.ink_glue == InkGlueKind::JiMo;
    let use_paper_h_halo = inp.has_mineral || is_jimo;
    let paper_h_halo_q: Option<&[u8; HALO_LEN]> = if use_paper_h_halo {
        Some(&fiber.paper_h_halo_q)
    } else {
        None
    };

    let grav_str = params.gravity_strength.clamp(0.0, 1.0);
    let has_grav = grav_str > 1e-4;
    let grav_bias: [f32; 8] = if has_grav {
        let rad = params.gravity_angle_deg.to_radians();
        let gx_u = libm::cosf(rad);
        let gy_u = libm::sinf(rad);
        let mut arr = [1.0f32; 8];
        for (ni, &(dx, dy, _)) in NB8.iter().enumerate() {
            let inv_l = if dx != 0 && dy != 0 {
                0.707_106_77
            } else {
                1.0
            };
            let dot = (dx as f32 * gx_u + dy as f32 * gy_u) * inv_l;
            arr[ni] = (1.0 + grav_str * 2.35 * dot).clamp(0.08, 3.25);
        }
        arr
    } else {
        [1.0f32; 8]
    };

    let mut wrote_fix = false;

    for ly in 0..TILE_SIZE {
        let hy = ly + 1;
        let (a0, a1) = row_x_range[hy];
        let (u0, u1) = row_wet_range[hy - 1];
        let (m0, m1) = row_wet_range[hy];
        let (d0, d1) = row_wet_range[hy + 1];
        let mut hmin = a0;
        let mut hmax = a1;
        for &(w0, w1) in &[(u0, u1), (m0, m1), (d0, d1)] {
            if w0 <= w1 {
                hmin = hmin.min(w0.saturating_sub(1));
                hmax = hmax.max((w1 + 1).min((HALO_W - 1) as u8));
            }
        }
        if hmin > hmax {
            continue;
        }
        let lx_start = (hmin as usize).saturating_sub(1).min(TILE_SIZE - 1);
        let lx_end = (hmax as usize).saturating_sub(1).min(TILE_SIZE - 1);
        if lx_start > lx_end {
            continue;
        }
        if let Some((_, ref ty_lut)) = taper_lut {
            if ty_lut[ly] <= 1e-4 && a0 > a1 {
                continue;
            }
        }
        let h_row = hy * HALO_W;
        let t_row = ly * TILE_SIZE;
        let gy = oy + ly as i32;
        let cy_row = (hy >> 2) * COARSE_W;
        let cy_m1_row = ((hy - 1) >> 2) * COARSE_W;
        let cy_p1_row = ((hy + 1) >> 2) * COARSE_W;

        for lx in lx_start..=lx_end {
            let hx = lx + 1;
            let hidx = h_row + hx;
            let tidx = t_row + lx;

            let alum_u8 = if has_alum { inp.alum[hidx] } else { 0 };
            if alum_u8 == 255 {
                continue;
            }
            let wi = inp.water[hidx];
            let mi = inp.pigment_mass[hidx];
            let roi_w = if let Some((ref tx_lut, ref ty_lut)) = taper_lut {
                tx_lut[lx].min(ty_lut[ly])
            } else {
                1.0
            };
            // V5.1 性能优化：halo 窗外像素零扩散开销直通复制
            if roi_w <= 1e-4 {
                if wi > 1e-5 || mi > 1e-5 {
                    out_fluid.water[tidx] = wi;
                    out_fluid.pigment_mass[tidx] = mi;
                    out_fluid.pigment_r[tidx] = inp.pigment_r[hidx];
                    out_fluid.pigment_g[tidx] = inp.pigment_g[hidx];
                    out_fluid.pigment_b[tidx] = inp.pigment_b[hidx];
                    let g_u8 = inp.granulation[hidx];
                    out_fluid.granulation[tidx] = g_u8;
                    if g_u8 > out_fluid.max_granulation {
                        out_fluid.max_granulation = g_u8;
                    }
                    out_fluid.diffusivity[tidx] = inp.diffusivity[hidx];
                    out_fluid.opaque_weight[tidx] = inp.opaque_weight[hidx];
                    out_fluid.settling[tidx] = inp.settling[tidx];
                    out_fluid.staining[tidx] = inp.staining[tidx];
                    let wg_u8 = inp.wet_gate[hidx];
                    out_fluid.wet_gate_strength[tidx] = wg_u8;
                    if wg_u8 > out_fluid.max_wet_gate {
                        out_fluid.max_wet_gate = wg_u8;
                    }
                    let bar = inp.edge_barrier[hidx];
                    out_fluid.edge_barrier[tidx] = bar;
                    if bar > out_fluid.max_barrier {
                        out_fluid.max_barrier = bar;
                    }
                    if wi > out_fluid.max_water {
                        out_fluid.max_water = wi;
                    }
                }
                continue;
            }
            if wi <= 1e-5
                && mi <= 1e-5
                && inp.water[hidx - 1] <= tau_cap
                && inp.water[hidx + 1] <= tau_cap
                && inp.water[hidx - HALO_W] <= tau_cap
                && inp.water[hidx + HALO_W] <= tau_cap
                && inp.water[hidx - HALO_W - 1] <= tau_cap
                && inp.water[hidx - HALO_W + 1] <= tau_cap
                && inp.water[hidx + HALO_W - 1] <= tau_cap
                && inp.water[hidx + HALO_W + 1] <= tau_cap
            {
                continue;
            }

            let resist_i = 1.0 - u8_to_f32(alum_u8);
            let cidx_i = cy_row + (hx >> 2).min(COARSE_W - 1);
            let knb_i = &k_nb_c[cidx_i];
            let (scale_i, mob_i_pre) = perm_scale[hidx];
            let vein_i = vein_halo[hidx];
            let gx = ox + lx as i32;
            let di = &diff_lut[inp.diffusivity[hidx] as usize];
            let (conc_i, gamma_i, fine_carry_i, gran_i) = if mi > 1e-5 {
                let c = if wi > 1e-4 { mi / (wi + 1e-4) } else { 0.0 };
                let wi_st = ((wi - 0.15) * (1.0 / 0.45)).clamp(0.0, 1.0);
                let fc =
                    di.fine_gamma_smooth * (0.78 + 0.22 * (wi_st * wi_st * (3.0 - 2.0 * wi_st)));
                (c, di.gamma, fc, u8_to_f32(inp.granulation[hidx]))
            } else {
                (0.0, 0.62, 0.0, 0.18)
            };
            let wg_i = if has_wet_gate {
                u8_to_f32(inp.wet_gate[hidx])
            } else {
                0.0
            };
            let bar_i = inp.edge_barrier[hidx];
            let h_i = paper_h_halo_q.map_or(0.5, |hb| u8_to_f32(hb[hidx]));

            let mut net_w = wi;
            let mut out_m = 0.0f32;
            let mut in_m = 0.0f32;
            let mut in_r = 0.0f32;
            let mut in_g = 0.0f32;
            let mut in_b = 0.0f32;
            let in_gran: f32;
            let mut in_diff = 0.0f32;
            let in_opq: f32;
            let mut in_wg = 0.0f32;
            let mut dry_nb_count = 0u8;
            let mut backrun_hit = 0.0f32;

            if !has_wet_gate && !has_barrier && !has_alum && paper_h_halo_q.is_none() {
                let wi_fine_ramp = ((wi - 0.003) * (1.0 / 0.027)).clamp(0.0, 1.0);
                let fine_sieve_base = 0.38 + 0.62 * wi_fine_ramp;
                let wi_plus_tau = wi + tau_cap;
                let cx_m1 = (hx - 1) >> 2;
                let cx_0 = hx >> 2;
                let cx_p1 = (hx + 1) >> 2;
                let nb_cidx: [usize; 8] = [
                    cy_row + cx_m1,
                    cy_row + cx_p1,
                    cy_m1_row + cx_0,
                    cy_p1_row + cx_0,
                    cy_m1_row + cx_m1,
                    cy_m1_row + cx_p1,
                    cy_p1_row + cx_m1,
                    cy_p1_row + cx_p1,
                ];
                let mut in_gran_u8 = 0.0f32;
                let mut in_opq_u8 = 0.0f32;
                if wi <= tau_cap {
                    // 干前沿快速路径：当前像素不可能向外渗水，零除法 LUT + 预计算 conc_mob
                    for (ni, &off) in NB8_OFF.iter().enumerate() {
                        let nidx = (hidx as isize + off) as usize;
                        let wj = inp.water[nidx];
                        if wj < 0.02 {
                            dry_nb_count += 1;
                            continue;
                        }
                        if wj > wi_plus_tau {
                            let (ps_j, conc_mob_j) = perm_scale[nidx];
                            let g_mul = if has_grav && wj > 0.35 {
                                1.0 + (grav_bias[OPP_NB8[ni]] - 1.0) * smoothstep(0.35, 0.62, wj)
                            } else {
                                1.0
                            };
                            let jw = (wj - wi_plus_tau)
                                * k_nb_c[nb_cidx[ni]][OPP_NB8[ni]]
                                * vein_i
                                * ps_j
                                * g_mul;
                            net_w += jw;
                            if conc_mob_j > 0.0 {
                                let mj = inp.pigment_mass[nidx];
                                let d = &diff_lut[inp.diffusivity[nidx] as usize];
                                let fine_carry_j = d.fine_gamma
                                    * (0.78 + 0.22 * ((wj - 0.15) * (1.0 / 0.45)).clamp(0.0, 1.0));
                                let fine_sieve = fine_sieve_base * fine_carry_j;
                                let coarse_sieve =
                                    ((wi - d.coarse_lo) * d.coarse_inv).clamp(0.0, 1.0);
                                let eff_sieve = (coarse_sieve * 0.78 + fine_sieve).min(1.0);
                                let jp_in_pair = (jw * conc_mob_j * eff_sieve).min(mj * 0.35);
                                if jp_in_pair > 1e-6 {
                                    in_m += jp_in_pair;
                                    in_r += inp.pigment_r[nidx] * jp_in_pair;
                                    in_g += inp.pigment_g[nidx] * jp_in_pair;
                                    in_b += inp.pigment_b[nidx] * jp_in_pair;
                                    in_gran_u8 += inp.granulation[nidx] as f32 * jp_in_pair;
                                    in_diff += d.gamma * jp_in_pair;
                                    in_opq_u8 += inp.opaque_weight[nidx] as f32 * jp_in_pair;
                                }
                            }
                        }
                    }
                } else {
                    let coarse_lo_i = di.coarse_lo;
                    let coarse_inv_i = di.coarse_inv;
                    let mob_i = mob_i_pre;
                    let wi_minus_tau = wi - tau_cap;
                    let grav_s_i = if has_grav && wi > 0.35 {
                        smoothstep(0.35, 0.62, wi)
                    } else {
                        0.0
                    };
                    let can_backrun = backrun_s > 0.01 && wi > 0.05 && mi > 0.04;
                    let can_nat_fick = wi > 0.14 && mi > 0.002;
                    let nat_out_gate = conc_i > 0.85;
                    let nat_out_thresh = conc_i - 0.42;
                    let nat_in_thresh = (conc_i + 0.42).max(0.85);
                    for (ni, &off) in NB8_OFF.iter().enumerate() {
                        let nidx = (hidx as isize + off) as usize;
                        let wj = inp.water[nidx];
                        if wj < 0.02 {
                            dry_nb_count += 1;
                        }
                        if wi_minus_tau > wj {
                            let g_mul = if grav_s_i > 0.0 {
                                1.0 + (grav_bias[ni] - 1.0) * grav_s_i
                            } else {
                                1.0
                            };
                            let jw =
                                (wi_minus_tau - wj) * knb_i[ni] * vein_halo[nidx] * scale_i * g_mul;
                            net_w -= jw;
                            if mi > 1e-5 {
                                let fine_sieve = (0.38
                                    + 0.62 * ((wj - 0.003) * (1.0 / 0.027)).clamp(0.0, 1.0))
                                    * fine_carry_i;
                                let coarse_sieve =
                                    ((wj - coarse_lo_i) * coarse_inv_i).clamp(0.0, 1.0);
                                let eff_sieve = (coarse_sieve * 0.78 + fine_sieve).min(1.0);
                                out_m += (jw * mob_i * eff_sieve).min(mi * 0.35);
                            }
                        } else if wj > wi_plus_tau {
                            let (ps_j, conc_mob_j) = perm_scale[nidx];
                            let g_mul = if has_grav && wj > 0.35 {
                                1.0 + (grav_bias[OPP_NB8[ni]] - 1.0) * smoothstep(0.35, 0.62, wj)
                            } else {
                                1.0
                            };
                            let jw = (wj - wi_plus_tau)
                                * k_nb_c[nb_cidx[ni]][OPP_NB8[ni]]
                                * vein_i
                                * ps_j
                                * g_mul;
                            net_w += jw;
                            if can_backrun && wj > wi + 0.16 {
                                backrun_hit = backrun_hit.max(((wj - wi - 0.16) * 2.4).min(1.0));
                            }
                            if conc_mob_j > 0.0 {
                                let mj = inp.pigment_mass[nidx];
                                let d = &diff_lut[inp.diffusivity[nidx] as usize];
                                let fine_carry_j = d.fine_gamma
                                    * (0.78 + 0.22 * ((wj - 0.15) * (1.0 / 0.45)).clamp(0.0, 1.0));
                                let fine_sieve = fine_sieve_base * fine_carry_j;
                                let coarse_sieve =
                                    ((wi - d.coarse_lo) * d.coarse_inv).clamp(0.0, 1.0);
                                let eff_sieve = (coarse_sieve * 0.78 + fine_sieve).min(1.0);
                                let jp_in_pair = (jw * conc_mob_j * eff_sieve).min(mj * 0.35);
                                if jp_in_pair > 1e-6 {
                                    in_m += jp_in_pair;
                                    in_r += inp.pigment_r[nidx] * jp_in_pair;
                                    in_g += inp.pigment_g[nidx] * jp_in_pair;
                                    in_b += inp.pigment_b[nidx] * jp_in_pair;
                                    in_gran_u8 += inp.granulation[nidx] as f32 * jp_in_pair;
                                    in_diff += d.gamma * jp_in_pair;
                                    in_opq_u8 += inp.opaque_weight[nidx] as f32 * jp_in_pair;
                                }
                            }
                        }
                        // 常规湿碰湿（未开启 po_mo_wet_gate）双湿墨交界自然菲克扩散：
                        // 仅在双侧均含自由水且均含墨粒、且存在显著浓度差（如淡墨底接焦墨）时沿宣纸脉络双向交融，
                        // 消除达西流反向锁死导致的几何硬弧叠缝，同时保持单笔清晰度与零清晕外溢。
                        if can_nat_fick && wj > 0.14 {
                            let mj = inp.pigment_mass[nidx];
                            if mj > 0.002 {
                                let wj_eps = wj + 1e-4;
                                if nat_out_gate && mj < nat_out_thresh * wj_eps {
                                    let conc_j = mj / wj_eps;
                                    let w_norm = if ni < 4 { 1.0 / 6.2 } else { 0.55 / 6.2 };
                                    let harmonic_w = (wi * wj) / (wi + wj + 1e-5);
                                    let dc = conc_i - conc_j;
                                    let nt = ((dc - 0.42) * (1.0 / 0.50)).clamp(0.0, 1.0);
                                    let nat_s = nt * nt * (3.0 - 2.0 * nt);
                                    let vein_out = vein_halo[nidx];
                                    let fick = (dc
                                        * wi.min(wj)
                                        * di.gamma
                                        * vein_out
                                        * nat_s
                                        * w_norm
                                        * 1.35)
                                        .min(mi * w_norm * 0.65)
                                        .min(dc * harmonic_w * w_norm * 1.65);
                                    out_m += fick;
                                } else if mj > nat_in_thresh * wj_eps {
                                    let conc_j = mj / wj_eps;
                                    let w_norm = if ni < 4 { 1.0 / 6.2 } else { 0.55 / 6.2 };
                                    let harmonic_w = (wi * wj) / (wi + wj + 1e-5);
                                    let dc = conc_j - conc_i;
                                    let nt = ((dc - 0.42) * (1.0 / 0.50)).clamp(0.0, 1.0);
                                    let nat_s = nt * nt * (3.0 - 2.0 * nt);
                                    let d = &diff_lut[inp.diffusivity[nidx] as usize];
                                    let fick = (dc
                                        * wi.min(wj)
                                        * d.gamma
                                        * vein_i
                                        * nat_s
                                        * w_norm
                                        * 1.35)
                                        .min(mj * w_norm * 0.65)
                                        .min(dc * harmonic_w * w_norm * 1.65);
                                    if fick > 1e-6 {
                                        in_m += fick;
                                        in_r += inp.pigment_r[nidx] * fick;
                                        in_g += inp.pigment_g[nidx] * fick;
                                        in_b += inp.pigment_b[nidx] * fick;
                                        in_gran_u8 += inp.granulation[nidx] as f32 * fick;
                                        in_diff += d.gamma * fick;
                                        in_opq_u8 += inp.opaque_weight[nidx] as f32 * fick;
                                    }
                                }
                            }
                        }
                    }
                }
                in_gran = in_gran_u8 * (1.0 / 255.0);
                in_opq = in_opq_u8 * (1.0 / 255.0);
            } else {
                let cx_m1 = (hx - 1) >> 2;
                let cx_0 = hx >> 2;
                let cx_p1 = (hx + 1) >> 2;
                let nb_cidx: [usize; 8] = [
                    cy_row + cx_m1,
                    cy_row + cx_p1,
                    cy_m1_row + cx_0,
                    cy_p1_row + cx_0,
                    cy_m1_row + cx_m1,
                    cy_m1_row + cx_p1,
                    cy_p1_row + cx_m1,
                    cy_p1_row + cx_p1,
                ];
                let wi_minus_tau = wi - tau_cap;
                let wi_plus_tau = wi + tau_cap;
                let wi_ft = ((wi - 0.003) * (1.0 / 0.027)).clamp(0.0, 1.0);
                let wi_fine_sieve_base = 0.38 + 0.62 * (wi_ft * wi_ft * (3.0 - 2.0 * wi_ft));
                let grav_s_i = if has_grav && wi > 0.35 {
                    smoothstep(0.35, 0.62, wi)
                } else {
                    0.0
                };
                let can_backrun = backrun_s > 0.01 && wi > 0.05 && mi > 0.04;
                let mut in_gran_u8 = 0.0f32;
                let mut in_opq_u8 = 0.0f32;
                for (ni, &(dx, dy, w_nb)) in NB8.iter().enumerate() {
                    let nidx = (hidx as isize + NB8_OFF[ni]) as usize;
                    let wj = inp.water[nidx];
                    if wj < 0.02 {
                        dry_nb_count += 1;
                    }

                    let resist_j = if has_alum {
                        1.0 - u8_to_f32(inp.alum[nidx])
                    } else {
                        1.0
                    };
                    let bar_j = if has_barrier {
                        inp.edge_barrier[nidx]
                    } else {
                        0
                    };
                    let mut jp_out_pair = 0.0f32;
                    let mut jp_in_pair = 0.0f32;

                    if wi_minus_tau > wj && resist_j > 1e-4 {
                        let b_trans = if has_barrier {
                            barrier_transmission(bar_i, bar_j, wj)
                        } else {
                            1.0
                        };
                        let vein_j = vein_halo[nidx];
                        let g_mul = if grav_s_i > 0.0 {
                            1.0 + (grav_bias[ni] - 1.0) * grav_s_i
                        } else {
                            1.0
                        };
                        let jw = (wi_minus_tau - wj)
                            * knb_i[ni]
                            * vein_j
                            * resist_j
                            * b_trans
                            * scale_i
                            * g_mul;
                        net_w -= jw;
                        if mi > 1e-5 {
                            let gate = if wg_i > 0.01 {
                                let gt =
                                    ((wj - params.wet_gate_lo) * inv_wet_gate_span).clamp(0.0, 1.0);
                                let g = gt * gt * (3.0 - 2.0 * gt);
                                1.0 - wg_i + wg_i * g
                            } else {
                                1.0
                            };
                            let wj_ft = ((wj - 0.003) * (1.0 / 0.027)).clamp(0.0, 1.0);
                            let fine_sieve = (0.38 + 0.62 * (wj_ft * wj_ft * (3.0 - 2.0 * wj_ft)))
                                * fine_carry_i;
                            let ct = ((wj - di.coarse_lo) * di.coarse_inv).clamp(0.0, 1.0);
                            let coarse_sieve = ct * ct * (3.0 - 2.0 * ct);
                            let sieve = (coarse_sieve * 0.78 + fine_sieve).min(1.0);
                            let pomo_boost = if wg_i > 0.5 && wj > params.wet_gate_hi {
                                let inv_l = INV_NB_LEN[ni];
                                let align_i = ((dx as f32 * cos_c[cidx_i]
                                    + dy as f32 * sin_c[cidx_i])
                                    * inv_l)
                                    .abs();
                                let v_raw = xuan_fiber_vein(
                                    gx + dx as i32,
                                    gy + dy as i32,
                                    align_i,
                                    aniso,
                                    seed,
                                );
                                (v_raw + (1.0 - v_raw) * adv_pomo_blend) * adv_pomo_mul
                            } else {
                                1.0
                            };
                            jp_out_pair +=
                                (jw * mob_i_pre * gate * sieve * pomo_boost).min(mi * 0.35);
                        }
                    }

                    let mj = inp.pigment_mass[nidx];
                    let wg_j = if has_wet_gate {
                        u8_to_f32(inp.wet_gate[nidx])
                    } else {
                        0.0
                    };
                    let d_j = &diff_lut[inp.diffusivity[nidx] as usize];
                    let gamma_j = d_j.gamma;

                    if wj > wi_plus_tau && resist_i > 1e-4 {
                        let b_trans = if has_barrier {
                            barrier_transmission(bar_j, bar_i, wi)
                        } else {
                            1.0
                        };
                        let cidx_j = nb_cidx[ni];
                        let g_mul = if has_grav && wj > 0.35 {
                            1.0 + (grav_bias[OPP_NB8[ni]] - 1.0) * smoothstep(0.35, 0.62, wj)
                        } else {
                            1.0
                        };
                        let (ps_j, conc_mob_j) = perm_scale[nidx];
                        let jw = (wj - wi_plus_tau)
                            * k_nb_c[cidx_j][OPP_NB8[ni]]
                            * vein_i
                            * resist_i
                            * b_trans
                            * ps_j
                            * g_mul;
                        net_w += jw;
                        if can_backrun && wj > wi + 0.16 {
                            backrun_hit = backrun_hit.max(((wj - wi - 0.16) * 2.4).min(1.0));
                        }
                        if mj > 1e-5 {
                            let gate = if wg_j > 0.01 {
                                let gt =
                                    ((wi - params.wet_gate_lo) * inv_wet_gate_span).clamp(0.0, 1.0);
                                let g = gt * gt * (3.0 - 2.0 * gt);
                                1.0 - wg_j + wg_j * g
                            } else {
                                1.0
                            };
                            let wj_st = ((wj - 0.15) * (1.0 / 0.45)).clamp(0.0, 1.0);
                            let fine_carry_j = d_j.fine_gamma_smooth
                                * (0.78 + 0.22 * (wj_st * wj_st * (3.0 - 2.0 * wj_st)));
                            let fine_sieve = wi_fine_sieve_base * fine_carry_j;
                            let ct = ((wi - d_j.coarse_lo) * d_j.coarse_inv).clamp(0.0, 1.0);
                            let coarse_sieve = ct * ct * (3.0 - 2.0 * ct);
                            let sieve = (coarse_sieve * 0.78 + fine_sieve).min(1.0);
                            let pomo_boost = if wg_j > 0.5 && wi > params.wet_gate_hi {
                                let inv_l = INV_NB_LEN[ni];
                                let align_j = (((-dx) as f32 * cos_c[cidx_j]
                                    + (-dy) as f32 * sin_c[cidx_j])
                                    * inv_l)
                                    .abs();
                                let v_raw = xuan_fiber_vein(gx, gy, align_j, aniso, seed);
                                (v_raw + (1.0 - v_raw) * adv_pomo_blend) * adv_pomo_mul
                            } else {
                                1.0
                            };
                            jp_in_pair +=
                                (jw * conc_mob_j * gate * sieve * pomo_boost).min(mj * 0.35);
                        }
                    }

                    let wet_gate_pair = has_wet_gate
                        && wi > eff_wet_hi
                        && wj > eff_wet_hi
                        && (wg_i > 0.5 || wg_j > 0.5);
                    let nat_wet_pair = !wet_gate_pair
                        && wi > 0.16
                        && wj > 0.16
                        && wi.max(wj) > 0.44
                        && mi.max(mj) > 0.03;
                    if (wet_gate_pair || nat_wet_pair)
                        && ((mi > 1e-4 && resist_j > 1e-4) || (mj > 1e-4 && resist_i > 1e-4))
                    {
                        let conc_j = mj / (wj + 1e-4);
                        let w_norm = w_nb * (1.0 / 6.2);
                        let eff_conc_eps = if nat_wet_pair { 0.18 } else { conc_eps };
                        if ((wet_gate_pair && wg_i > 0.5) || nat_wet_pair)
                            && mi > 1e-4
                            && resist_j > 1e-4
                            && conc_i > conc_j + eff_conc_eps
                        {
                            let b_trans = if has_barrier {
                                if bar_j >= 200 || bar_i >= 200 {
                                    0.0
                                } else {
                                    barrier_transmission(bar_i, bar_j, wj)
                                }
                            } else {
                                1.0
                            };
                            if b_trans > 1e-4 {
                                let inv_l = if dx != 0 && dy != 0 {
                                    0.707_106_77
                                } else {
                                    1.0
                                };
                                let align_i = ((dx as f32 * cos_c[cidx_i]
                                    + dy as f32 * sin_c[cidx_i])
                                    * inv_l)
                                    .abs();
                                let vein_raw = xuan_fiber_vein(
                                    gx + dx as i32,
                                    gy + dy as i32,
                                    align_i,
                                    aniso,
                                    seed,
                                );
                                let aniso_fil = (0.76 + 0.36 * align_i * align_i).clamp(0.74, 1.12);
                                let vein_aniso = vein_raw * aniso_fil;
                                // 湿区羽化柔和度：在高湿区平滑各向异性锯齿，让浓破淡/淡破浓呈柔润云雾毛细晕散
                                let vein = vein_aniso + (1.0 - vein_aniso) * fick_vein_blend;
                                let core_damp = if pomo_sharp > 0.01 {
                                    let non_align = 1.0 - align_i * align_i;
                                    (1.0 - 0.62 * pomo_sharp * non_align)
                                        * (1.0 - 0.28 * pomo_sharp)
                                } else {
                                    1.0
                                };
                                // Strictly CFL-stable 8-neighbor Fickian flux (wi, wj > eff_wet_hi => gate == 1.0)
                                let dc = conc_i - conc_j;
                                let harmonic_w = (wi * wj) / (wi + wj + 1e-5);
                                let max_no_overshoot = dc * harmonic_w * w_norm * 1.65;
                                let dense_core_damp =
                                    if pomo_core_protect && conc_i > 0.65 && mi > 0.50 {
                                        let ct = ((conc_i - 0.65) * (1.0 / 0.35)).clamp(0.0, 1.0);
                                        1.0 - 0.58 * (ct * ct * (3.0 - 2.0 * ct))
                                    } else {
                                        1.0
                                    };
                                // 解耦外缘雾散与笔肚内部颗粒：仅在双侧均处湿肚内部时按生宣粗糙度抑制内部平滑，外缘保持满额羽化
                                let interior_grain_protect = if pomo_core_protect
                                    && spec.roughness_amp > 0.35
                                    && wi > 0.18
                                    && wj > 0.18
                                    && mi > 0.08
                                    && mj > 0.08
                                {
                                    let base_prot =
                                        (1.0 - 0.78 * spec.roughness_amp).clamp(0.14, 1.0);
                                    // 高浓度差湿碰湿交界（如淡墨接焦墨）放开局部扩散，柔化硬弧叠缝
                                    if dc > 0.24 {
                                        let seam_t = ((dc - 0.24) * 2.2).clamp(0.0, 1.0);
                                        base_prot + (0.85 - base_prot) * seam_t
                                    } else {
                                        base_prot
                                    }
                                } else {
                                    1.0
                                };
                                // 湿接破墨浓度差交界处沿宣纸脉络毛绒羽化增强
                                let wet_pomo_bloom = if wi > 0.14 && wj > 0.14 && dc > 0.16 {
                                    1.12 + 0.48 * (vein - 0.68).max(0.0)
                                } else {
                                    1.0
                                };
                                let nat_scale = if nat_wet_pair {
                                    let nt = ((dc - 0.18) * (1.0 / 0.42)).clamp(0.0, 1.0);
                                    (nt * nt * (3.0 - 2.0 * nt)) * 0.78
                                } else {
                                    1.0
                                };
                                let fick = (dc
                                    * wi.min(wj)
                                    * gamma_i
                                    * vein
                                    * core_damp
                                    * dense_core_damp
                                    * interior_grain_protect
                                    * wet_pomo_bloom
                                    * nat_scale
                                    * b_trans
                                    * w_norm
                                    * fick_gain)
                                    .min(mi * w_norm * fick_max_total_frac)
                                    .min(max_no_overshoot);
                                jp_out_pair += fick;
                            }
                        } else if ((wet_gate_pair && wg_j > 0.5) || nat_wet_pair)
                            && mj > 1e-4
                            && resist_i > 1e-4
                            && conc_j > conc_i + eff_conc_eps
                        {
                            let b_trans = if has_barrier {
                                if bar_i >= 200 || bar_j >= 200 {
                                    0.0
                                } else {
                                    barrier_transmission(bar_j, bar_i, wi)
                                }
                            } else {
                                1.0
                            };
                            if b_trans > 1e-4 {
                                let cidx_j = nb_cidx[ni];
                                let inv_l = INV_NB_LEN[ni];
                                let align_j = (((-dx) as f32 * cos_c[cidx_j]
                                    + (-dy) as f32 * sin_c[cidx_j])
                                    * inv_l)
                                    .abs();
                                let vein_raw = xuan_fiber_vein(gx, gy, align_j, aniso, seed);
                                let aniso_fil = (0.76 + 0.36 * align_j * align_j).clamp(0.74, 1.12);
                                let vein_aniso = vein_raw * aniso_fil;
                                let vein = vein_aniso + (1.0 - vein_aniso) * fick_vein_blend;
                                let core_damp = if pomo_sharp > 0.01 {
                                    let non_align = 1.0 - align_j * align_j;
                                    (1.0 - 0.62 * pomo_sharp * non_align)
                                        * (1.0 - 0.28 * pomo_sharp)
                                } else {
                                    1.0
                                };
                                // V5.2 湿接湿沿宣纸强脉络定向交融（仅沿高导通主脉微增，保护羽状渗化不规则度）
                                let dc = conc_j - conc_i;
                                let wet_blend_boost = if wi > 0.14 && wj > 0.14 && dc > 0.16 {
                                    let fuzzy = 1.12 + 0.48 * (vein - 0.68).max(0.0);
                                    if vein > 1.06 {
                                        fuzzy * 1.12
                                    } else {
                                        fuzzy
                                    }
                                } else {
                                    1.0
                                };
                                let harmonic_w = (wi * wj) / (wi + wj + 1e-5);
                                let max_no_overshoot = dc * harmonic_w * w_norm * 1.65;
                                let interior_grain_protect = if pomo_core_protect
                                    && spec.roughness_amp > 0.35
                                    && wi > 0.18
                                    && wj > 0.18
                                    && mi > 0.08
                                    && mj > 0.08
                                {
                                    let base_prot =
                                        (1.0 - 0.78 * spec.roughness_amp).clamp(0.14, 1.0);
                                    if dc > 0.24 {
                                        let seam_t = ((dc - 0.24) * 2.2).clamp(0.0, 1.0);
                                        base_prot + (0.85 - base_prot) * seam_t
                                    } else {
                                        base_prot
                                    }
                                } else {
                                    1.0
                                };
                                let nat_scale = if nat_wet_pair {
                                    let nt = ((dc - 0.18) * (1.0 / 0.42)).clamp(0.0, 1.0);
                                    (nt * nt * (3.0 - 2.0 * nt)) * 0.78
                                } else {
                                    1.0
                                };
                                let fick = (dc
                                    * wi.min(wj)
                                    * gamma_j
                                    * vein
                                    * core_damp
                                    * interior_grain_protect
                                    * nat_scale
                                    * b_trans
                                    * w_norm
                                    * fick_gain
                                    * wet_blend_boost)
                                    .min(mj * w_norm * fick_max_total_frac)
                                    .min(max_no_overshoot);
                                jp_in_pair += fick;
                            }
                        }
                    }

                    if let Some(hb) = paper_h_halo_q {
                        if wi > 0.03 && wj > 0.03 {
                            let h_j = u8_to_f32(hb[nidx]);
                            let eff_gran_i = if is_jimo { gran_i.max(0.68) } else { gran_i };
                            let drift_k = if is_jimo { 1.60 } else { 1.32 };
                            let drift_cap = if is_jimo { 0.16 } else { 0.12 };
                            if eff_gran_i > 0.35 && mi > 1e-4 && h_i > h_j + 0.02 && resist_j > 1e-4
                            {
                                let drift = (eff_gran_i * drift_k * (h_i - h_j) * mi * w_nb * dt)
                                    .min(mi * drift_cap);
                                jp_out_pair += drift;
                            }
                            let gran_j = u8_to_f32(inp.granulation[nidx]);
                            let eff_gran_j = if is_jimo { gran_j.max(0.68) } else { gran_j };
                            if eff_gran_j > 0.35 && mj > 1e-4 && h_j > h_i + 0.02 && resist_i > 1e-4
                            {
                                let drift = (eff_gran_j * drift_k * (h_j - h_i) * mj * w_nb * dt)
                                    .min(mj * drift_cap);
                                jp_in_pair += drift;
                            }
                        }
                    }

                    out_m += jp_out_pair;
                    if jp_in_pair > 1e-6 {
                        in_m += jp_in_pair;
                        in_r += inp.pigment_r[nidx] * jp_in_pair;
                        in_g += inp.pigment_g[nidx] * jp_in_pair;
                        in_b += inp.pigment_b[nidx] * jp_in_pair;
                        in_gran_u8 += inp.granulation[nidx] as f32 * jp_in_pair;
                        in_diff += gamma_j * jp_in_pair;
                        in_opq_u8 += inp.opaque_weight[nidx] as f32 * jp_in_pair;
                        in_wg = in_wg.max(wg_j);
                    }
                }
                in_gran = in_gran_u8 * (1.0 / 255.0);
                in_opq = in_opq_u8 * (1.0 / 255.0);
            }

            // V5.1：roi_w 已由上方 1D LUT 查表给出

            let eff_net_w = if roi_w < 0.9999 {
                wi + (net_w - wi) * roi_w
            } else {
                net_w
            };
            let eff_out_m = out_m * roi_w;
            let eff_in_m = in_m * roi_w;
            let rem_m = (mi - eff_out_m).max(0.0);
            let total_m = rem_m + eff_in_m;
            if eff_net_w <= 1e-5 && total_m <= 1e-5 {
                continue;
            }

            let (pr, pg, pb, gran, diff, opq, wg) = if total_m > 1e-6 {
                if eff_in_m == 0.0 {
                    (
                        inp.pigment_r[hidx],
                        inp.pigment_g[hidx],
                        inp.pigment_b[hidx],
                        gran_i,
                        gamma_i,
                        u8_to_f32(inp.opaque_weight[hidx]),
                        wg_i,
                    )
                } else {
                    let inv = 1.0 / total_m;
                    (
                        (inp.pigment_r[hidx] * rem_m + in_r * roi_w) * inv,
                        (inp.pigment_g[hidx] * rem_m + in_g * roi_w) * inv,
                        (inp.pigment_b[hidx] * rem_m + in_b * roi_w) * inv,
                        (gran_i * rem_m + in_gran * roi_w) * inv,
                        (gamma_i * rem_m + in_diff * roi_w) * inv,
                        (u8_to_f32(inp.opaque_weight[hidx]) * rem_m + in_opq * roi_w) * inv,
                        if roi_w > 1e-3 { wg_i.max(in_wg) } else { wg_i },
                    )
                }
            } else {
                (0.0, 0.0, 0.0, 0.18, 0.62, 0.0, 0.0)
            };

            let after_evap_w = (eff_net_w - evap * roi_w).clamp(0.0, 2.4);
            let mut surf_m = total_m;
            if total_m > 1e-5 && roi_w > 1e-4 {
                let paper_h = if paper_h_halo_q.is_some() {
                    h_i
                } else {
                    u8_to_f32(fiber.paper_h_halo_q[hidx])
                };
                let valley_depth = (1.0 - paper_h).clamp(0.0, 1.0);
                let eff_gran_fix = if is_jimo { gran.max(0.58) } else { gran };
                let settle_i = u8_to_f32(inp.settling[tidx]);
                let settle_mul = if valley_depth > 0.22 {
                    (0.76 + 0.72 * settle_i).clamp(0.72, 1.48)
                } else {
                    (0.88 + 0.26 * settle_i).clamp(0.85, 1.15)
                };
                let valley_boost = if eff_gran_fix > 0.35 {
                    ((0.28 + eff_gran_fix * 5.8 * valley_depth * valley_depth) * settle_mul)
                        .clamp(0.22, 6.8)
                } else {
                    let xuan_valley_extra = if pomo_core_protect && spec.roughness_amp > 0.35 {
                        0.32 * spec.roughness_amp
                    } else {
                        0.0
                    };
                    // 纤维峰顶略减固着、谷底强化沉降，多步扩散后笔肚仍保留花墨斑驳透亮感
                    let crest_relief =
                        if pomo_core_protect && spec.roughness_amp > 0.35 && paper_h > 0.60 {
                            (1.0 - (paper_h - 0.60) * 0.72 * spec.roughness_amp).clamp(0.68, 1.0)
                        } else {
                            1.0
                        };
                    (1.0 + (eff_gran_fix + xuan_valley_extra) * 2.4 * valley_depth)
                        * settle_mul
                        * crest_relief
                };
                let eff_pomo_rim_damp = if wg > 0.5 { pomo_rim_damp_val } else { 1.0 };
                let indep_rim = if backrun_rim_s > 0.01 && (1..=6).contains(&dry_nb_count) {
                    let rt = (dry_nb_count as f32 * (1.0 / 5.0)).clamp(0.0, 1.0);
                    let r_smooth = rt * rt * (3.0 - 2.0 * rt);
                    1.0 + backrun_rim_s * 1.35 * backrun_rim_scale * r_smooth
                } else {
                    1.0
                };
                // 淡墨自然晕染边缘抑制人工咖啡环/浅色圆环痕（显式水渍环 backrun_rim_s > 0.01 时不受影响）
                let pale_ring_damp = if backrun_rim_s <= 0.01
                    && spec.roughness_amp > 0.35
                    && total_m < 0.45
                    && after_evap_w > 0.22
                    && total_m < after_evap_w * 0.85
                {
                    let pt = ((total_m - 0.06) * (1.0 / 0.39)).clamp(0.0, 1.0);
                    pt * pt * (3.0 - 2.0 * pt)
                } else {
                    1.0
                };
                let eff_rim_damp = eff_pomo_rim_damp * pale_ring_damp;
                let rim_boost = (if (2..=6).contains(&dry_nb_count) {
                    1.0 + params.coffee_ring_strength * eff_rim_damp * (dry_nb_count as f32 * 0.25)
                } else {
                    1.0
                }) * (1.0 + backrun_hit * backrun_s * 0.55 * eff_rim_damp)
                    * indep_rim;
                // 连续平滑悬浮曲线，消除 wet_gate_hi 处阶跃固着导致的 1-2px 黑边胶囊轮廓环（零除法多项式）
                let pomo_suspend = if wg > 0.5 {
                    let ps_t = ((after_evap_w - params.wet_gate_lo) * inv_pomo_suspend_span)
                        .clamp(0.0, 1.0);
                    1.0 - 0.48 * (ps_t * ps_t * (3.0 - 2.0 * ps_t))
                } else {
                    1.0
                };
                // 高含水时碳粒悬浮在自由水中，固着速率随水分降低（防止高水笔触前 3 步就被过早锁死在笔芯内）
                let wet_suspend = 1.0 - 0.78 * smoothstep(0.16, 0.68, after_evap_w);
                // V5.1 墨分五色双峰碳粒滞留：高浓度墨心（浓墨骨）粗碳粒更快沉降固着，淡墨清晕细胶体继续随水晕开
                let bimodal_core = if opq < 0.25 && total_m > 0.42 && after_evap_w > 0.34 {
                    1.0 + 0.16 * smoothstep(0.42, 0.95, total_m)
                } else {
                    1.0
                };
                // V5.3 积墨“黑中透亮”纸脊透气因子：多层积墨时高纸脊处减缓固着，碳粒自然沉入纸谷，保留宣纸透气肌理
                let jimo_crest = if is_jimo && paper_h > 0.72 {
                    1.0 - 0.14 * smoothstep(0.72, 0.94, paper_h)
                } else {
                    1.0
                };
                // V5.4 宿墨“脱胶分水” & V6.0 涨墨“黑中留骨、外晕清透”双相沉降
                let sumo_sep = match params.ink_glue {
                    InkGlueKind::SuMo => {
                        if total_m > 0.30 {
                            1.0 + 0.32 * smoothstep(0.30, 0.85, total_m)
                        } else if after_evap_w > 0.14 {
                            0.70
                        } else {
                            1.0
                        }
                    }
                    InkGlueKind::ZhangMo => {
                        if total_m > 0.36 {
                            1.0 + 0.42 * smoothstep(0.36, 0.90, total_m)
                        } else if after_evap_w > 0.12 {
                            0.58
                        } else {
                            1.0
                        }
                    }
                    _ => 1.0,
                };
                let absorb_frac = if after_evap_w < DRY_WATER_THRESHOLD {
                    roi_w
                } else {
                    (absorb_base
                        * valley_boost
                        * rim_boost
                        * pomo_suspend
                        * wet_suspend
                        * bimodal_core
                        * jimo_crest
                        * sumo_sep
                        * roi_w)
                        .clamp(0.0, 0.85)
                };
                let dm = total_m * absorb_frac;
                surf_m = (total_m - dm).max(0.0);
                if dm > 1e-6 {
                    fixture
                        .get_or_insert_with(|| Box::new(FixtureTile::default()))
                        .deposit_fixed(tidx, dm, pr, pg, pb, opq);
                    wrote_fix = true;
                }
            }

            if after_evap_w > 1e-5 || surf_m > 1e-5 {
                out_fluid.water[tidx] = after_evap_w;
                out_fluid.pigment_mass[tidx] = surf_m;
                out_fluid.pigment_r[tidx] = pr;
                out_fluid.pigment_g[tidx] = pg;
                out_fluid.pigment_b[tidx] = pb;
                let gran_u8 = f32_to_u8(gran);
                out_fluid.granulation[tidx] = gran_u8;
                if gran_u8 > out_fluid.max_granulation {
                    out_fluid.max_granulation = gran_u8;
                }
                out_fluid.diffusivity[tidx] = f32_to_u8(diff);
                out_fluid.opaque_weight[tidx] = f32_to_u8(opq);
                out_fluid.settling[tidx] = inp.settling[tidx];
                out_fluid.staining[tidx] = inp.staining[tidx];
                let wg_u8 = f32_to_u8(wg);
                out_fluid.wet_gate_strength[tidx] = wg_u8;
                if wg_u8 > out_fluid.max_wet_gate {
                    out_fluid.max_wet_gate = wg_u8;
                }
                out_fluid.edge_barrier[tidx] = bar_i;
                if bar_i > out_fluid.max_barrier {
                    out_fluid.max_barrier = bar_i;
                }
                if after_evap_w > out_fluid.max_water {
                    out_fluid.max_water = after_evap_w;
                }
            }
        }
    }

    TileStepOutput {
        coord: inp.coord,
        fluid: out_fluid,
        fixture,
        wrote_fix,
    }
}

pub fn step_layer_fluid(
    layer: &mut LayerXuanState,
    canvas_w: u32,
    canvas_h: u32,
    substeps: usize,
    params: &FluidStepParams,
) -> (PixelRect, usize) {
    step_layer_fluid_scoped(layer, canvas_w, canvas_h, substeps, params, None)
}

pub fn step_layer_fluid_scoped(
    layer: &mut LayerXuanState,
    canvas_w: u32,
    canvas_h: u32,
    substeps: usize,
    params: &FluidStepParams,
    roi: Option<PixelRect>,
) -> (PixelRect, usize) {
    step_layer_fluid_coupled(layer, canvas_w, canvas_h, substeps, params, roi, None)
}

pub fn step_layer_fluid_coupled(
    layer: &mut LayerXuanState,
    canvas_w: u32,
    canvas_h: u32,
    substeps: usize,
    params: &FluidStepParams,
    roi: Option<PixelRect>,
    ext_alum: Option<&std::collections::HashMap<TileCoord, [u8; TILE_PIXELS]>>,
) -> (PixelRect, usize) {
    let mut dirty = PixelRect::empty();
    let mut reclaimed = 0usize;
    let max_tx = (canvas_w as i32 - 1).div_euclid(TILE_SIZE as i32);
    let max_ty = (canvas_h as i32 - 1).div_euclid(TILE_SIZE as i32);
    let roi_pad = (substeps as i32 + 4).min(24);
    let inner_roi_tiles = roi.map(|r| {
        let tx0 = (r.x0 - roi_pad).div_euclid(TILE_SIZE as i32).max(0);
        let ty0 = (r.y0 - roi_pad).div_euclid(TILE_SIZE as i32).max(0);
        let tx1 = (r.x1 + roi_pad - 1)
            .div_euclid(TILE_SIZE as i32)
            .min(max_tx);
        let ty1 = (r.y1 + roi_pad - 1)
            .div_euclid(TILE_SIZE as i32)
            .min(max_ty);
        (tx0, ty0, tx1, ty1)
    });
    // V5.0.1 P0-1：在本次操作 dirty_rect 基础上允许向湿邻域自动外扩 1-tile halo（+64px），不误触不相连的远端湿笔
    let roi_tiles = inner_roi_tiles.map(|(tx0, ty0, tx1, ty1)| {
        (
            (tx0 - 1).max(0),
            (ty0 - 1).max(0),
            (tx1 + 1).min(max_tx),
            (ty1 + 1).min(max_ty),
        )
    });
    let roi_taper_rect = roi.map(|r| {
        // V5.1 性能优化：毛细 8 邻域每步至多推进 1px，(substeps + 20) 像素级 halo（24..40px）
        // 既远超物理扩散半径 + 8px 余弦窗，又避免唤醒无关远端瓦片
        let halo_px = (substeps as i32 + 20).clamp(24, 40);
        PixelRect {
            x0: (r.x0 - halo_px).max(0),
            y0: (r.y0 - halo_px).max(0),
            x1: (r.x1 + halo_px).min(canvas_w as i32),
            y1: (r.y1 + halo_px).min(canvas_h as i32),
        }
    });

    let k_dt = params.dt.clamp(0.05, 0.45) * 0.92;
    if (layer.fiber_cache_k_dt - k_dt).abs() > 1e-6 {
        layer.fiber_cache.clear();
        layer.fiber_cache_k_dt = k_dt;
    }
    let mut tile_pool: Vec<Box<InkFluidTile>> =
        FLUID_TILE_POOL.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
    // V5.2 性能优化：复用紧凑 Vec<TileCoord> 替代每子步 BTreeSet 节点堆分配
    let mut coords_vec: Vec<TileCoord> = Vec::with_capacity(64);
    let mut missing_fibers: Vec<TileCoord> = Vec::with_capacity(32);
    let mut perm_coords: Vec<TileCoord> = Vec::with_capacity(96);
    let mut border_perms: std::collections::HashMap<TileCoord, TileBorderPerm> =
        std::collections::HashMap::with_capacity(64);
    for _ in 0..substeps {
        if layer.fluid_tiles.is_empty() {
            break;
        }
        let wake_thresh = layer.spec.capillary_thresh + 0.005;
        coords_vec.clear();
        let try_wake = |vec: &mut Vec<TileCoord>, tx: i32, ty: i32| {
            if tx < 0 || ty < 0 || tx > max_tx || ty > max_ty {
                return;
            }
            if let Some((tx0, ty0, tx1, ty1)) = roi_tiles {
                if tx < tx0 || tx > tx1 || ty < ty0 || ty > ty1 {
                    return;
                }
            }
            if let Some(tr) = roi_taper_rect {
                let x0 = tx * TILE_SIZE as i32;
                let y0 = ty * TILE_SIZE as i32;
                if x0 + TILE_SIZE as i32 <= tr.x0
                    || x0 >= tr.x1
                    || y0 + TILE_SIZE as i32 <= tr.y0
                    || y0 >= tr.y1
                {
                    return;
                }
            }
            vec.push(TileCoord::new(tx, ty));
        };

        for (coord, tile) in layer.fluid_tiles.iter() {
            if let Some((tx0, ty0, tx1, ty1)) = inner_roi_tiles {
                if coord.tx < tx0 || coord.tx > tx1 || coord.ty < ty0 || coord.ty > ty1 {
                    continue;
                }
            }
            coords_vec.push(coord);
            if tile.max_water > wake_thresh {
                let (wl, wr, wt, wb) = tile.border_wet_flags(wake_thresh);
                if wl && coord.tx > 0 {
                    try_wake(&mut coords_vec, coord.tx - 1, coord.ty);
                }
                if wr && coord.tx < max_tx {
                    try_wake(&mut coords_vec, coord.tx + 1, coord.ty);
                }
                if wt && coord.ty > 0 {
                    try_wake(&mut coords_vec, coord.tx, coord.ty - 1);
                }
                if wb && coord.ty < max_ty {
                    try_wake(&mut coords_vec, coord.tx, coord.ty + 1);
                }
                if wl && wt && coord.tx > 0 && coord.ty > 0 {
                    try_wake(&mut coords_vec, coord.tx - 1, coord.ty - 1);
                }
                if wr && wt && coord.tx < max_tx && coord.ty > 0 {
                    try_wake(&mut coords_vec, coord.tx + 1, coord.ty - 1);
                }
                if wl && wb && coord.tx > 0 && coord.ty < max_ty {
                    try_wake(&mut coords_vec, coord.tx - 1, coord.ty + 1);
                }
                if wr && wb && coord.tx < max_tx && coord.ty < max_ty {
                    try_wake(&mut coords_vec, coord.tx + 1, coord.ty + 1);
                }
            }
        }
        if coords_vec.is_empty() {
            break;
        }
        coords_vec.sort_unstable();
        coords_vec.dedup();

        let spec = layer.spec;
        let seed = layer.seed;
        missing_fibers.clear();
        missing_fibers.extend(
            coords_vec
                .iter()
                .copied()
                .filter(|c| !layer.fiber_cache.contains_key(c)),
        );
        if !missing_fibers.is_empty() {
            #[cfg(feature = "parallel")]
            let built: Vec<(TileCoord, Box<CoarseFiberField>)> = if missing_fibers.len() >= 4 {
                missing_fibers
                    .par_iter()
                    .map(|&c| (c, build_coarse_fiber_field(c, &spec, k_dt, seed)))
                    .collect()
            } else {
                missing_fibers
                    .iter()
                    .map(|&c| (c, build_coarse_fiber_field(c, &spec, k_dt, seed)))
                    .collect()
            };
            #[cfg(not(feature = "parallel"))]
            let built: Vec<(TileCoord, Box<CoarseFiberField>)> = missing_fibers
                .iter()
                .map(|&c| (c, build_coarse_fiber_field(c, &spec, k_dt, seed)))
                .collect();
            for (c, f) in built {
                layer.fiber_cache.insert(c, f);
            }
        }

        // 预计算活跃瓦片（及相邻湿瓦片）的 1px 边界精确 8 邻域 perm_scale
        perm_coords.clear();
        perm_coords.extend_from_slice(&coords_vec);
        for &c in &coords_vec {
            for dy in -1..=1i32 {
                for dx in -1..=1i32 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nc = TileCoord::new(c.tx + dx, c.ty + dy);
                    if layer
                        .fluid_tiles
                        .get(nc)
                        .is_some_and(|t| t.max_water > spec.capillary_thresh)
                    {
                        perm_coords.push(nc);
                    }
                }
            }
        }
        perm_coords.sort_unstable();
        perm_coords.dedup();
        for &nc in &perm_coords {
            layer
                .fiber_cache
                .entry(nc)
                .or_insert_with(|| build_coarse_fiber_field(nc, &spec, k_dt, seed));
        }
        // 仅对 1px 边界真正含水的瓦片计算边界 perm_scale（内部湿润未达边界的瓦片边界通量恒为 0），并复用 HashMap 桶
        border_perms.clear();
        let has_wet_border = |c: TileCoord| -> bool {
            layer.fluid_tiles.get(c).is_some_and(|t| {
                if t.max_water <= spec.capillary_thresh {
                    return false;
                }
                let (wl, wr, wt, wb) = t.border_wet_flags(spec.capillary_thresh);
                wl || wr || wt || wb
            })
        };
        #[cfg(feature = "parallel")]
        {
            if perm_coords.len() >= 4 {
                let computed: Vec<(TileCoord, TileBorderPerm)> = perm_coords
                    .par_iter()
                    .copied()
                    .filter(|&c| has_wet_border(c))
                    .map(|c| {
                        (
                            c,
                            compute_tile_border_perm(
                                layer,
                                c,
                                &layer.fiber_cache[&c],
                                &spec,
                                params,
                                canvas_w,
                                canvas_h,
                                ext_alum,
                            ),
                        )
                    })
                    .collect();
                border_perms.extend(computed);
            } else {
                for &c in &perm_coords {
                    if has_wet_border(c) {
                        border_perms.insert(
                            c,
                            compute_tile_border_perm(
                                layer,
                                c,
                                &layer.fiber_cache[&c],
                                &spec,
                                params,
                                canvas_w,
                                canvas_h,
                                ext_alum,
                            ),
                        );
                    }
                }
            }
        }
        #[cfg(not(feature = "parallel"))]
        {
            for &c in &perm_coords {
                if has_wet_border(c) {
                    border_perms.insert(
                        c,
                        compute_tile_border_perm(
                            layer,
                            c,
                            &layer.fiber_cache[&c],
                            &spec,
                            params,
                            canvas_w,
                            canvas_h,
                            ext_alum,
                        ),
                    );
                }
            }
        }

        type TileWorkItem = (
            TileCoord,
            Option<Box<InkFluidTile>>,
            Option<Box<FixtureTile>>,
        );
        let work_items: Vec<TileWorkItem> = coords_vec
            .iter()
            .copied()
            .map(|c| {
                let buf = tile_pool.pop();
                let ft = layer.fixture_tiles.remove(c);
                (c, buf, ft)
            })
            .collect();

        let run_tile = |(c, opt_buf, fixture_opt): TileWorkItem| -> TileStepOutput {
            let out_buf = if let Some(mut recycled) = opt_buf {
                recycled.reset_for_reuse();
                recycled
            } else {
                Box::<InkFluidTile>::default()
            };
            HALO_SCRATCH.with(|cell| {
                PERM_SCALE_SCRATCH.with(|pcell| {
                    let mut inp = cell.borrow_mut();
                    let mut pscale = pcell.borrow_mut();
                    fill_tile_halo(&mut inp, layer, c, canvas_w, canvas_h, ext_alum);
                    step_single_tile(
                        &inp,
                        &mut pscale,
                        out_buf,
                        fixture_opt,
                        &layer.fiber_cache[&c],
                        &spec,
                        seed,
                        params,
                        roi_taper_rect,
                        &border_perms,
                        canvas_w,
                        canvas_h,
                    )
                })
            })
        };

        #[cfg(feature = "parallel")]
        let outputs: Vec<TileStepOutput> = if work_items.len() >= 4 {
            work_items.into_par_iter().map(run_tile).collect()
        } else {
            work_items.into_iter().map(run_tile).collect()
        };

        #[cfg(not(feature = "parallel"))]
        let outputs: Vec<TileStepOutput> = work_items.into_iter().map(run_tile).collect();

        for mut out in outputs {
            if let Some(ft) = out.fixture {
                layer.fixture_tiles.replace_boxed(out.coord, ft);
            }
            if out.wrote_fix {
                dirty = dirty.union(PixelRect::from_tile(out.coord));
            }
            if out.fluid.max_water >= DRY_WATER_THRESHOLD {
                if let Some(existing) = layer.fluid_tiles.get(out.coord) {
                    out.fluid.last_touched_seq = existing.last_touched_seq;
                }
                if let Some(old_tile) = layer.fluid_tiles.replace_boxed(out.coord, out.fluid) {
                    tile_pool.push(old_tile);
                }
                dirty = dirty.union(PixelRect::from_tile(out.coord));
            } else {
                let any_rem = out.fluid.pigment_mass.iter().any(|&m| m > 1e-5);
                if any_rem {
                    let ft = layer
                        .fixture_tiles
                        .get_or_insert_with(out.coord, FixtureTile::default);
                    for i in 0..TILE_PIXELS {
                        let m = out.fluid.pigment_mass[i];
                        if m > 1e-5 {
                            ft.deposit_fixed(
                                i,
                                m,
                                out.fluid.pigment_r[i],
                                out.fluid.pigment_g[i],
                                out.fluid.pigment_b[i],
                                u8_to_f32(out.fluid.opaque_weight[i]),
                            );
                        }
                    }
                    dirty = dirty.union(PixelRect::from_tile(out.coord));
                }
                tile_pool.push(out.fluid);
                if let Some(old_tile) = layer.fluid_tiles.remove(out.coord) {
                    tile_pool.push(old_tile);
                    reclaimed += 1;
                }
            }
        }
    }

    if tile_pool.len() > 64 {
        tile_pool.truncate(64);
    }
    FLUID_TILE_POOL.with(|cell| {
        *cell.borrow_mut() = tile_pool;
    });
    (dirty.clamp_to_canvas(canvas_w, canvas_h), reclaimed)
}

/// V4.8 P1-3：按真实时间轴推进单层湿墨的自然风干蒸发与微弱余渗，自动回收已干瓦片。
/// `seconds` 范围 `0.5..=300.0`：约 15~22 秒可将刚落笔的 `saturated` 饱水区蒸发至 `semi_dry_optimal` 黄金半干破墨窗口。
pub fn advance_drying_layer(
    layer: &mut LayerXuanState,
    canvas_w: u32,
    canvas_h: u32,
    params: &FluidStepParams,
    seconds: f32,
) -> (PixelRect, usize) {
    let secs = seconds.clamp(0.5, 300.0);
    if layer.fluid_tiles.is_empty() {
        return (PixelRect::empty(), 0);
    }
    let mut dirty = PixelRect::empty();
    let mut total_reclaimed = 0usize;

    if secs >= 1.5 {
        let mut gentle = *params;
        gentle.dt = (params.dt * 0.55).clamp(0.08, 0.20);
        let (d, rec) = step_layer_fluid(layer, canvas_w, canvas_h, 1, &gentle);
        dirty = dirty.union(d);
        total_reclaimed += rec;
    }

    let evap_scale = (layer.spec.evap_rate / 0.008).clamp(0.85, 1.35);
    let decay = libm::expf(-0.078 * evap_scale * secs).clamp(0.0, 0.99);
    let fix_frac = (1.0 - decay).clamp(0.05, 1.0);

    let coords: Vec<TileCoord> = layer.fluid_tiles.keys().collect();
    // 复用宣纸纸面高度缓存，在自然晾干蒸发阶段驱动矿物质谷底沉淀结粒与干湿边缘锚定
    let k_dt_dry = if layer.fiber_cache_k_dt > 0.0 {
        layer.fiber_cache_k_dt
    } else {
        params.dt.clamp(0.05, 0.45) * 0.92
    };
    for &c in &coords {
        if !layer.fiber_cache.contains_key(&c) {
            layer.fiber_cache.insert(
                c,
                build_coarse_fiber_field(c, &layer.spec, k_dt_dry, layer.seed),
            );
        }
    }

    let mut fix_list: Vec<(usize, f32, f32, f32, f32, f32)> = Vec::with_capacity(256);
    for coord in coords {
        let mut drop_tile = false;
        fix_list.clear();
        let paper_h_q = layer.fiber_cache.get(&coord).map(|f| &f.paper_h_halo_q);
        if let Some(tile) = layer.fluid_tiles.get_mut(coord) {
            let mut new_max_w = 0.0f32;
            let mut has_any = false;
            for ly in 0..TILE_SIZE {
                let row_tile = ly * TILE_SIZE;
                let row_halo = (ly + 1) * HALO_W + 1;
                for lx in 0..TILE_SIZE {
                    let i = row_tile + lx;
                    let w = tile.water[i];
                    let m = tile.pigment_mass[i];
                    if w <= 1e-5 && m <= 1e-5 {
                        continue;
                    }
                    let nw = w * decay;
                    let dm = if nw < DRY_WATER_THRESHOLD {
                        m
                    } else {
                        let gran = u8_to_f32(tile.granulation[i]);
                        let opq = u8_to_f32(tile.opaque_weight[i]);
                        let settling_w = (gran * 0.65 + opq * 0.35).clamp(0.0, 1.0);
                        let valley_mul = if let Some(hq) = paper_h_q {
                            if settling_w > 0.12 {
                                let ph = u8_to_f32(hq[row_halo + lx]);
                                let valley = 1.0 - ph;
                                (1.0 + (valley - 0.5) * 0.72 * settling_w).clamp(0.62, 1.42)
                            } else {
                                1.0
                            }
                        } else {
                            1.0
                        };
                        // 临近干涸的薄水边缘加速固色（微弱毛细收边效应）
                        let rim_mul = if nw < DRY_WATER_THRESHOLD * 3.5 {
                            1.14
                        } else {
                            1.0
                        };
                        (m * (fix_frac * 0.55 * valley_mul * rim_mul)).min(m)
                    };
                    if dm > 1e-6 {
                        fix_list.push((
                            i,
                            dm,
                            tile.pigment_r[i],
                            tile.pigment_g[i],
                            tile.pigment_b[i],
                            u8_to_f32(tile.opaque_weight[i]),
                        ));
                    }
                    let rem_m = (m - dm).max(0.0);
                    if nw < DRY_WATER_THRESHOLD {
                        tile.water[i] = 0.0;
                        tile.pigment_mass[i] = 0.0;
                    } else {
                        tile.water[i] = nw;
                        tile.pigment_mass[i] = rem_m;
                        if nw > new_max_w {
                            new_max_w = nw;
                        }
                        has_any = true;
                    }
                }
            }
            tile.max_water = new_max_w;
            if !fix_list.is_empty() {
                let ft = layer
                    .fixture_tiles
                    .get_or_insert_with(coord, FixtureTile::default);
                for &(idx, dm, r, g, b, opq) in &fix_list {
                    ft.deposit_fixed(idx, dm, r, g, b, opq);
                }
                dirty = dirty.union(PixelRect::from_tile(coord));
            } else if new_max_w > 0.0 {
                dirty = dirty.union(PixelRect::from_tile(coord));
            }
            if !has_any || new_max_w < DRY_WATER_THRESHOLD {
                drop_tile = true;
            }
        }
        if drop_tile {
            if let Some(tile) = layer.fluid_tiles.remove(coord) {
                let ft = layer
                    .fixture_tiles
                    .get_or_insert_with(coord, FixtureTile::default);
                for i in 0..TILE_PIXELS {
                    let m = tile.pigment_mass[i];
                    if m > 1e-5 {
                        ft.deposit_fixed(
                            i,
                            m,
                            tile.pigment_r[i],
                            tile.pigment_g[i],
                            tile.pigment_b[i],
                            u8_to_f32(tile.opaque_weight[i]),
                        );
                    }
                }
                FLUID_TILE_POOL.with(|cell| {
                    let mut pool = cell.borrow_mut();
                    if pool.len() < 64 {
                        pool.push(tile);
                    }
                });
                dirty = dirty.union(PixelRect::from_tile(coord));
                total_reclaimed += 1;
            }
        }
    }
    (dirty.clamp_to_canvas(canvas_w, canvas_h), total_reclaimed)
}

/// 吸墨纸/宣纸吸浮水（Blot）：抽离纸面多余积水至可控半干窗口（`0.16..0.38`），
/// 但**不将游离墨粒提前固着进 `fixture_tiles`**，保留可流动的半干墨膜以激发清晰可控的撞水回流（backrun / 水花）。
pub fn blot_layer_water(
    layer: &mut LayerXuanState,
    canvas_w: u32,
    canvas_h: u32,
    blot_strength: f32,
) -> (PixelRect, usize) {
    let strength = blot_strength.clamp(0.0, 1.0);
    if strength <= 1e-4 || layer.fluid_tiles.is_empty() {
        return (PixelRect::empty(), 0);
    }
    let damp_floor = (0.36 - 0.20 * strength).clamp(0.16, 0.36);
    let remove_frac = (0.72 + 0.26 * strength).clamp(0.0, 0.98);
    let max_rem_excess = (0.28 * (1.0 - 0.65 * strength)).max(0.02);
    let mut dirty = PixelRect::empty();
    let mut touched_tiles = 0usize;

    let coords: Vec<TileCoord> = layer.fluid_tiles.keys().collect();
    for coord in coords {
        if let Some(tile) = layer.fluid_tiles.get_mut(coord) {
            if tile.max_water <= damp_floor {
                continue;
            }
            let mut new_max_w = 0.0f32;
            let mut modified = false;
            for i in 0..TILE_PIXELS {
                let w = tile.water[i];
                if w > damp_floor {
                    let excess = w - damp_floor;
                    let rem_excess = (excess * (1.0 - remove_frac)).min(max_rem_excess);
                    let nw = (damp_floor + rem_excess).max(damp_floor * 0.85);
                    let removed_w = (w - nw).max(0.0);
                    tile.water[i] = nw;
                    // 仅随吸墨纸带走极微量表层浮色，不固着到 fixture_tiles
                    let m = tile.pigment_mass[i];
                    if m > 1e-5 {
                        let stain = u8_to_f32(tile.staining[i]);
                        let lift_frac = (removed_w * 0.08 * (1.0 - 0.55 * stain)).clamp(0.0, 0.14);
                        tile.pigment_mass[i] = (m * (1.0 - lift_frac)).max(0.0);
                    }
                    if nw > new_max_w {
                        new_max_w = nw;
                    }
                    modified = true;
                } else if w > new_max_w {
                    new_max_w = w;
                }
            }
            if modified {
                tile.max_water = new_max_w;
                dirty = dirty.union(PixelRect::from_tile(coord));
                touched_tiles += 1;
            }
        }
    }
    (dirty.clamp_to_canvas(canvas_w, canvas_h), touched_tiles)
}

pub fn dry_layer_completely(
    layer: &mut LayerXuanState,
    canvas_w: u32,
    canvas_h: u32,
    params: &FluidStepParams,
    max_steps: usize,
) -> (PixelRect, usize) {
    let mut dirty = PixelRect::empty();
    let mut total_reclaimed = 0usize;
    if max_steps > 0 && !layer.fluid_tiles.is_empty() {
        let (d, rec) = step_layer_fluid(layer, canvas_w, canvas_h, max_steps, params);
        dirty = dirty.union(d);
        total_reclaimed += rec;
    }
    let remaining_coords: Vec<TileCoord> = layer.fluid_tiles.keys().collect();
    for coord in remaining_coords {
        if let Some(tile) = layer.fluid_tiles.remove(coord) {
            let ft = layer
                .fixture_tiles
                .get_or_insert_with(coord, FixtureTile::default);
            for i in 0..TILE_PIXELS {
                let m = tile.pigment_mass[i];
                if m > 1e-5 {
                    ft.deposit_fixed(
                        i,
                        m,
                        tile.pigment_r[i],
                        tile.pigment_g[i],
                        tile.pigment_b[i],
                        u8_to_f32(tile.opaque_weight[i]),
                    );
                }
            }
            FLUID_TILE_POOL.with(|cell| {
                let mut pool = cell.borrow_mut();
                if pool.len() < 64 {
                    pool.push(tile);
                }
            });
            dirty = dirty.union(PixelRect::from_tile(coord));
            total_reclaimed += 1;
        }
    }
    (dirty.clamp_to_canvas(canvas_w, canvas_h), total_reclaimed)
}

pub fn hibernate_excess_fluid_tiles(layer: &mut LayerXuanState, max_active: usize) -> usize {
    hibernate_excess_fluid_tiles_protected(layer, max_active, None)
}

/// V5.0 P0-1：按「保护当前 dirty_rect（含 1-tile halo）+ 优先淘汰最远且最干瓦片」安全休眠超额活跃流体瓦片。
pub fn hibernate_excess_fluid_tiles_protected(
    layer: &mut LayerXuanState,
    max_active: usize,
    protected_rect: Option<PixelRect>,
) -> usize {
    // 当活跃流体瓦片超过 64 且低于 max_active 时，也主动回收保护区外已干涸（max_water < 0.035）的非活跃瓦片以降低驻留内存
    let dry_outside_mode = layer.fluid_tiles.len() <= max_active;
    if dry_outside_mode && layer.fluid_tiles.len() <= 64 {
        return 0;
    }
    let to_drop = if dry_outside_mode {
        layer.fluid_tiles.len()
    } else {
        layer.fluid_tiles.len() - max_active
    };
    let prot_bounds = protected_rect.filter(|r| !r.is_empty()).map(|r| {
        let tx0 = r.x0.div_euclid(TILE_SIZE as i32) - 1;
        let tx1 = (r.x1 - 1).div_euclid(TILE_SIZE as i32) + 1;
        let ty0 = r.y0.div_euclid(TILE_SIZE as i32) - 1;
        let ty1 = (r.y1 - 1).div_euclid(TILE_SIZE as i32) + 1;
        let cx = (tx0 + tx1) as f32 * 0.5;
        let cy = (ty0 + ty1) as f32 * 0.5;
        (tx0, tx1, ty0, ty1, cx, cy)
    });

    // (water_q 升序 = 越干越先淘汰, neg_dist2 升序 = 越远越先淘汰, seq 升序 = 越久未触碰越先淘汰)
    let mut ranked: Vec<(u32, i64, u64, TileCoord)> = Vec::with_capacity(layer.fluid_tiles.len());
    for (c, t) in layer.fluid_tiles.iter() {
        if let Some((tx0, tx1, ty0, ty1, cx, cy)) = prot_bounds {
            if c.tx >= tx0 && c.tx <= tx1 && c.ty >= ty0 && c.ty <= ty1 {
                // 严禁淘汰当前笔触/块面 dirty_rect（含 1-tile halo）内的瓦片，彻底杜绝 64×64 矩形框
                continue;
            }
            let dx = c.tx as f32 - cx;
            let dy = c.ty as f32 - cy;
            let dist2 = (dx * dx + dy * dy).round() as i64;
            if dry_outside_mode && t.max_water >= 0.035 {
                continue;
            }
            let water_q = (t.max_water.clamp(0.0, 2.4) * 1000.0) as u32;
            ranked.push((water_q, -dist2, t.last_touched_seq, c));
        } else {
            if dry_outside_mode && t.max_water >= 0.035 {
                continue;
            }
            let water_q = (t.max_water.clamp(0.0, 2.4) * 1000.0) as u32;
            ranked.push((water_q, 0, t.last_touched_seq, c));
        }
    }
    if ranked.is_empty() {
        return 0;
    }
    ranked.sort_unstable_by_key(|&(wq, neg_d2, seq, coord)| (neg_d2, wq, seq, coord));
    let mut reclaimed = 0usize;
    for &(_, _, _, coord) in ranked.iter().take(to_drop) {
        if let Some(tile) = layer.fluid_tiles.remove(coord) {
            let ft = layer
                .fixture_tiles
                .get_or_insert_with(coord, FixtureTile::default);
            for i in 0..TILE_PIXELS {
                let m = tile.pigment_mass[i];
                if m > 1e-5 {
                    ft.deposit_fixed(
                        i,
                        m,
                        tile.pigment_r[i],
                        tile.pigment_g[i],
                        tile.pigment_b[i],
                        u8_to_f32(tile.opaque_weight[i]),
                    );
                }
            }
            // V5.5 性能优化：休眠淘汰的流体瓦片回收到 FLUID_TILE_POOL 供后续落笔复用
            FLUID_TILE_POOL.with(|cell| {
                let mut pool = cell.borrow_mut();
                if pool.len() < 64 {
                    pool.push(tile);
                }
            });
            reclaimed += 1;
        }
    }
    reclaimed
}
