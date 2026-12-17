//! `yanshi-ink-physics`：稀疏 64×64 瓦片确定性国画水墨物理引擎 V4。
//!
//! 统一供 `yanshi-server`、`yanshi-timelapse` 与 `yanshi-wasm` 复用：
//! 1. `bristle3d`：3D 弹性笔毫束力学与非对称水滴/散锋光栅化；
//! 2. `two_phase_fluid`：水—烟双相毛细渗流、干湿边界破墨与瓦片干燥回收；
//! 3. `xuan_substrate`：宣纸 3D 纤维微地形 + 表层湿墨 / 底层固着双层结构；
//! 4. `reservoir`：有状态笔肚蓄墨—耗墨—蘸墨状态机；
//! 5. `pigment_alum`：矿物质颜料凹谷沉降（Granulation）与胶矾留白阻流掩码。

pub mod bristle3d;
pub mod pigment_alum;
pub mod reservoir;
pub mod rhythm;
pub mod tile_field;
pub mod two_phase_fluid;
pub mod xuan_substrate;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use bristle3d::{
    rasterize_stroke_buffer, BristleProfile, BristleRasterConfig, EntryStyle, ExitStyle,
    StrokeSamplePoint,
};
use pigment_alum::{stamp_alum_rect, stamp_alum_stroke, PigmentPhysicsSpec};
use reservoir::{BrushReservoirState, DipInkParams};
use tile_field::{splitmix64, PixelRect};
use two_phase_fluid::{
    deposit_stroke_to_layer_with_mode, dry_layer_completely, hibernate_excess_fluid_tiles,
    step_layer_fluid, step_layer_fluid_scoped, AdvectionMode, FluidStepParams,
};
use xuan_substrate::{LayerXuanState, PaperSubstrateSpec, XuanPaperKind};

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
}

/// 一次物理笔触提交的结果摘要。
#[derive(Clone, Debug)]
pub struct InkStrokeOutcome {
    pub dirty_rect: PixelRect,
    pub active_fluid_tiles: usize,
    pub reclaimed_tiles: usize,
    pub reservoir_remaining: Option<BrushReservoirState>,
}

/// 文档级确定性水墨物理世界（按 `layer_id` 隔离双层宣纸瓦片，按 `brush_slot` 管理蓄墨器）。
#[derive(Clone, Debug)]
pub struct InkPhysicsWorld {
    pub doc_seed: u64,
    pub canvas_w: u32,
    pub canvas_h: u32,
    pub step_params: FluidStepParams,
    layers: BTreeMap<String, LayerXuanState>,
    reservoirs: BTreeMap<String, BrushReservoirState>,
}

impl InkPhysicsWorld {
    pub fn new(doc_seed: u64, canvas_w: u32, canvas_h: u32) -> Self {
        Self {
            doc_seed,
            canvas_w,
            canvas_h,
            step_params: FluidStepParams::default(),
            layers: BTreeMap::new(),
            reservoirs: BTreeMap::new(),
        }
    }

    /// 确保图层存在（按 `paper_kind` 初始化宣纸物理基底）。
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

    /// 获取只读图层状态。
    pub fn layer(&self, layer_id: &str) -> Option<&LayerXuanState> {
        self.layers.get(layer_id)
    }

    /// 获取可变图层状态。
    pub fn layer_mut(&mut self, layer_id: &str) -> Option<&mut LayerXuanState> {
        self.layers.get_mut(layer_id)
    }

    /// 执行一次蘸墨操作（模块 4），重置或更新指定笔槽的蓄墨器状态。
    pub fn dip_ink(&mut self, params: &DipInkParams) -> BrushReservoirState {
        let state = BrushReservoirState::from_dip(params);
        self.reservoirs
            .insert(params.brush_slot.clone(), state.clone());
        state
    }

    /// 读取指定笔槽当前蓄墨状态。
    pub fn reservoir(&self, brush_slot: &str) -> Option<&BrushReservoirState> {
        self.reservoirs.get(brush_slot)
    }

    /// 在指定图层涂布折线胶矾阻流掩码（模块 5）。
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

    /// 在指定图层涂布矩形胶矾阻流掩码（模块 5）。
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
        let params = self.step_params;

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
            }
        };

        let pigment_name = if req.use_reservoir && !temp_res.pigment_id.is_empty() {
            temp_res.pigment_id.as_str()
        } else {
            req.pigment_type
        };
        let pigment = PigmentPhysicsSpec::resolve(pigment_name);
        let paper_spec = self
            .layers
            .get(req.layer_id)
            .map(|l| l.spec)
            .unwrap_or_else(|| PaperSubstrateSpec::from_kind(req.paper_kind));

        let raster_cfg = BristleRasterConfig {
            profile: BristleProfile::for_brush(req.brush_name, req.size_px),
            pigment,
            paper: paper_spec,
            seed: stroke_seed,
            canvas_w: cw,
            canvas_h: ch,
            ink_density: 1.18,
            asymmetric_feather: req.asymmetric_feather,
            entry_style: req.entry_style,
            exit_style: req.exit_style,
            splay_boost: req.splay_boost,
        };

        let deposit_buf = rasterize_stroke_buffer(req.points, &raster_cfg, &mut temp_res);
        let layer = self.ensure_layer(req.layer_id, req.paper_kind);
        let dep_rect = deposit_stroke_to_layer_with_mode(
            layer,
            &deposit_buf,
            req.po_mo_wet_gate,
            req.advection_mode,
        );
        // 标记本笔触及瓦片的最新序号，供活跃瓦片池 LRU 自动休眠回收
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
        let (step_rect, mut reclaimed) = if req.evolve_steps > 0 {
            step_layer_fluid_scoped(layer, cw, ch, req.evolve_steps, &params, Some(dep_rect))
        } else {
            (PixelRect::empty(), 0)
        };
        reclaimed += hibernate_excess_fluid_tiles(layer, 64);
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
        }
    }

    /// 推进所有图层上的活跃流体瓦片（供 `yanshi-timelapse` 逐帧湿墨晕染步进使用）。
    /// 返回 `(合并脏区, 回收瓦片数, 剩余活跃瓦片数)`。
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

    /// 将所有图层的剩余湿墨演化至彻底干透定影（保证延时末帧与静态 `export_png` MAE = 0.0）。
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

    /// 当前活跃（尚未干透）的流体瓦片总数。
    pub fn total_active_fluid_tiles(&self) -> usize {
        self.layers.values().map(|l| l.fluid_tiles.len()).sum()
    }

    /// 估算整个物理世界常驻堆内存（字节，用于验证单文档 `<= 48MB` 红线）。
    pub fn estimated_memory_bytes(&self) -> usize {
        self.layers
            .values()
            .map(LayerXuanState::estimated_memory_bytes)
            .sum()
    }
}

fn hash_str(s: &str) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}
