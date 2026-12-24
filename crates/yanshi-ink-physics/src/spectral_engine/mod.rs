//! `spectral_engine`：第一性原理水墨物理引擎核心（8 波段 K-M 光学 + 长纤维张量 +
//! 4 槽双相浅水/退化 PME 求解器 + 9×6 XPBD 多簇笔毫 + 2D 双向蓄墨池 + 4 色确定性并行）。

pub mod fiber_tensor;
pub mod grid_reservoir;
pub mod km8;
pub mod pme_fluid;
pub mod smooth_oracle;
pub mod xpbd_bristle;

use std::collections::BTreeMap;

pub use fiber_tensor::{analytic_fiber_kernel, bake_substrate_tile, gold_fleck_mask_mm, SubstrateTile};
pub use grid_reservoir::{GridReservoirState, MAX_BRUSH_PIGMENTS};
pub use km8::{
    km_layer_over_8band, km_layer_over_8band_subpixel, linear_srgb_to_cielab, linear_to_srgb_u8,
    saunderson_observe_8band, spectrum_to_linear_srgb, srgb_u8_to_linear, CanvasPhysicalSpec,
    DualSourceBlendSample, PaperPhysicalSpec, SimMode, SpectralFixtureTile, TileSlotSpec,
    EMPTY_PIGMENT_ID, KM_BANDS, KM_WAVELENGTHS_NM, MERGED_PIGMENT_ID, TILE_PIXELS, TILE_SIZE,
};
pub use pme_fluid::{
    morton_code_u32, step_spectral_fluid_world, tile_color_id, FluidStepUniforms,
    SpectralFluidTile, TileSimdScratch, MAX_TILE_SLOTS,
};
pub use smooth_oracle::{
    barenblatt_seepage_radius_mm, eval_surrogate_pixel_with_jacobian, SurrogatePixelGrad,
    SurrogateStrokeParams,
};
pub use xpbd_bristle::{
    rasterize_swept_ribbons, BrushHandlePoseMm, MultiTuftBristleState, RibbonPixelSample,
    DEFAULT_BRIDGE_PAIRS, NODES_PER_TUFT, NUM_BRIDGES, NUM_TUFTS,
};

use crate::tile_field::TileCoord;
use crate::xuan_substrate::XuanPaperKind;

/// 第一性原理多图层水墨物理世界（DPI 无关毫米-秒制、68 KB 干底 + 220.6 KB 湿瓦片 + 16 KB 纤维张量）。
#[derive(Clone)]
pub struct SpectralInkWorld {
    pub doc_seed: u64,
    pub width_px: u32,
    pub height_px: u32,
    pub canvas: CanvasPhysicalSpec,
    pub paper_kind: XuanPaperKind,
    pub paper_spec: PaperPhysicalSpec,
    pub sim_mode: SimMode,
    pub fixtures: BTreeMap<TileCoord, Box<SpectralFixtureTile>>,
    pub fluids: BTreeMap<TileCoord, Box<SpectralFluidTile>>,
    pub substrates: BTreeMap<TileCoord, Box<SubstrateTile>>,
}

impl SpectralInkWorld {
    pub fn new(
        doc_seed: u64,
        width_px: u32,
        height_px: u32,
        width_mm: f32,
        paper_kind: XuanPaperKind,
    ) -> Self {
        let canvas = CanvasPhysicalSpec::from_pixels_and_width_mm(width_px, height_px, width_mm);
        let paper_spec = PaperPhysicalSpec::for_kind(paper_kind);
        Self {
            doc_seed,
            width_px,
            height_px,
            canvas,
            paper_kind,
            paper_spec,
            sim_mode: SimMode::InteractiveExact,
            fixtures: BTreeMap::new(),
            fluids: BTreeMap::new(),
            substrates: BTreeMap::new(),
        }
    }

    #[inline]
    pub fn max_tx(&self) -> i32 {
        ((self.width_px as usize + TILE_SIZE - 1) / TILE_SIZE) as i32
    }

    #[inline]
    pub fn max_ty(&self) -> i32 {
        ((self.height_px as usize + TILE_SIZE - 1) / TILE_SIZE) as i32
    }

    /// 懒加载 16 KB 宣纸长纤维导水张量瓦片。
    pub fn ensure_substrate_tile(&mut self, coord: TileCoord) -> &SubstrateTile {
        let seed = self.doc_seed;
        let canvas = self.canvas;
        let paper = self.paper_spec;
        &**self
            .substrates
            .entry(coord)
            .or_insert_with(|| bake_substrate_tile(seed, coord.tx, coord.ty, canvas, paper))
    }

    /// 懒加载 68 KB 8 波段马尔可夫干底瓦片（洒金宣自动烘焙金箔金属光谱）。
    /// 估算当前光谱水墨世界占用的堆内存字节数（固着瓦片 + 活跃流体瓦片 + 基底瓦片）。
    pub fn estimated_memory_bytes(&self) -> usize {
        self.fixtures.len() * core::mem::size_of::<SpectralFixtureTile>()
            + self.fluids.len() * core::mem::size_of::<SpectralFluidTile>()
            + self.substrates.len() * core::mem::size_of::<SubstrateTile>()
    }

    pub fn ensure_fixture_tile(&mut self, coord: TileCoord) -> &mut SpectralFixtureTile {
        let seed = self.doc_seed;
        let canvas = self.canvas;
        let paper = self.paper_spec;
        self.fixtures
            .entry(coord)
            .or_insert_with(|| {
                let mut tile = SpectralFixtureTile::new_from_paper(paper.base_spectrum);
                if paper.has_gold_flecks {
                    let gold = PaperPhysicalSpec::gold_fleck_spectrum();
                    let x0 = coord.tx * (TILE_SIZE as i32);
                    let y0 = coord.ty * (TILE_SIZE as i32);
                    for ly in 0..TILE_SIZE {
                        for lx in 0..TILE_SIZE {
                            let (xm, ym) = canvas.pixel_center_mm(x0 + lx as i32, y0 + ly as i32);
                            if gold_fleck_mask_mm(seed, xm, ym) {
                                tile.write_pixel_spectrum(ly * TILE_SIZE + lx, gold);
                            }
                        }
                    }
                }
                tile
            })
            .as_mut()
    }

    /// 懒加载 220.6 KB 4 槽双相湿流体瓦片（洒金宣金箔区自动封孔 `pore_clog = 0.995`）。
    pub fn ensure_fluid_tile(&mut self, coord: TileCoord) -> &mut SpectralFluidTile {
        let _ = self.ensure_substrate_tile(coord);
        let seed = self.doc_seed;
        let canvas = self.canvas;
        let paper = self.paper_spec;
        self.fluids
            .entry(coord)
            .or_insert_with(|| {
                let mut tile = SpectralFluidTile::new(paper.initial_clog);
                if paper.has_gold_flecks {
                    let x0 = coord.tx * (TILE_SIZE as i32);
                    let y0 = coord.ty * (TILE_SIZE as i32);
                    let gold_clog = (0.995f32 * 65535.0 + 0.5) as u16;
                    for ly in 0..TILE_SIZE {
                        for lx in 0..TILE_SIZE {
                            let (xm, ym) = canvas.pixel_center_mm(x0 + lx as i32, y0 + ly as i32);
                            if gold_fleck_mask_mm(seed, xm, ym) {
                                tile.pore_clog[ly * TILE_SIZE + lx] = gold_clog;
                            }
                        }
                    }
                }
                tile
            })
            .as_mut()
    }

    /// 在物理坐标 `(cx_mm, cy_mm)` 滴入水墨/多颜料圆滴（可用于泼墨、撞水、色谱分离及基准验证）。
    pub fn deposit_droplet_mm(
        &mut self,
        cx_mm: f32,
        cy_mm: f32,
        radius_mm: f32,
        h_surf_mm: f32,
        pigments: &[(TileSlotSpec, f32)],
    ) {
        let dx = self.canvas.dx_mm();
        let min_x = (((cx_mm - radius_mm) / dx).floor() as i32).clamp(0, self.width_px as i32 - 1);
        let max_x = (((cx_mm + radius_mm) / dx).ceil() as i32).clamp(0, self.width_px as i32 - 1);
        let min_y = (((cy_mm - radius_mm) / dx).floor() as i32).clamp(0, self.height_px as i32 - 1);
        let max_y = (((cy_mm + radius_mm) / dx).ceil() as i32).clamp(0, self.height_px as i32 - 1);

        let r2 = (radius_mm * radius_mm).max(1e-6);
        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let (xm, ym) = self.canvas.pixel_center_mm(px, py);
                let d2 = (xm - cx_mm) * (xm - cx_mm) + (ym - cy_mm) * (ym - cy_mm);
                if d2 > r2 {
                    continue;
                }
                let w_prof = 1.0 - 0.35 * (d2 / r2);
                let coord = TileCoord {
                    tx: px.div_euclid(TILE_SIZE as i32),
                    ty: py.div_euclid(TILE_SIZE as i32),
                };
                let lx = px.rem_euclid(TILE_SIZE as i32) as usize;
                let ly = py.rem_euclid(TILE_SIZE as i32) as usize;
                let ti = ly * TILE_SIZE + lx;

                let tile = self.ensure_fluid_tile(coord);
                tile.sleeping = false;
                tile.h_surf[ti] += h_surf_mm * w_prof;
                tile.active_mask[ti] = 1;
                for &(spec, mass) in pigments {
                    if mass > 0.0 {
                        let slot = tile.ensure_pigment_slot(spec, mass * w_prof, None);
                        tile.c_mobile[slot][ti] += mass * w_prof;
                    }
                }
            }
        }
    }

    /// 完整执行一笔 9×6 XPBD 多簇笔毫 + 解析扫描带 + 2D 双向蓄墨池传输 + PME 渗流。
    pub fn apply_xpbd_stroke(
        &mut self,
        bristle: &mut MultiTuftBristleState,
        reservoir: &mut GridReservoirState,
        poses: &[BrushHandlePoseMm],
        evolve_steps: usize,
        fluid_dt_s: f32,
        evaporation_enabled: bool,
    ) {
        if poses.is_empty() {
            return;
        }
        let dx = self.canvas.dx_mm();
        let px_area_mm2 = dx * dx;
        let mut samples: Vec<RibbonPixelSample> = Vec::with_capacity(4096);

        bristle.reset_to_pose(poses[0]);
        for &pose in poses.iter().skip(1) {
            let prev = bristle.clone();
            let sat = reservoir.saturation_grid();
            bristle.step_xpbd(pose, &sat, self.sim_mode);
            reservoir.step_internal_capillary(bristle, pose.dt_s);

            rasterize_swept_ribbons(
                &prev,
                bristle,
                self.canvas,
                self.width_px as i32,
                self.height_px as i32,
                &mut samples,
            );

            for s in &samples {
                let coord = TileCoord {
                    tx: s.px.div_euclid(TILE_SIZE as i32),
                    ty: s.py.div_euclid(TILE_SIZE as i32),
                };
                let lx = s.px.rem_euclid(TILE_SIZE as i32) as usize;
                let ly = s.py.rem_euclid(TILE_SIZE as i32) as usize;
                let ti = ly * TILE_SIZE + lx;

                let k = s.tuft_idx as usize;
                let j = s.node_idx as usize;
                let slip_v = (bristle.vel_x[k][j] * bristle.vel_x[k][j]
                    + bristle.vel_y[k][j] * bristle.vel_y[k][j])
                .sqrt();
                let fn_mn = bristle.normal_force[k][j];

                // 准备纸面当前对应颜料悬浮量（支持笔—纸双向沾染回吸）
                let (paper_h, paper_th, mut paper_mob_for_brush, tile_slot_map) = {
                    let tile = self.ensure_fluid_tile(coord);
                    tile.sleeping = false;
                    let mut mob = [0.0f32; MAX_BRUSH_PIGMENTS];
                    let mut smap = [usize::MAX; MAX_BRUSH_PIGMENTS];
                    for bp in 0..MAX_BRUSH_PIGMENTS {
                        if reservoir.brush_pigments[bp].is_active() {
                            let ts = tile.ensure_pigment_slot(
                                reservoir.brush_pigments[bp],
                                0.05,
                                None,
                            );
                            smap[bp] = ts;
                            mob[bp] = tile.c_mobile[ts][ti] * px_area_mm2;
                        }
                    }
                    (tile.h_surf[ti], tile.theta_cap[ti], mob, smap)
                };

                let contact_area = px_area_mm2 * s.coverage;
                let (jw_mm3, dc_by_brush) = reservoir.exchange_with_paper_cell(
                    k,
                    j,
                    fn_mn,
                    slip_v,
                    contact_area,
                    paper_h,
                    paper_th,
                    &paper_mob_for_brush,
                    pose.dt_s.max(1e-3),
                );
                let _ = &mut paper_mob_for_brush;

                let tile = self.ensure_fluid_tile(coord);
                tile.h_surf[ti] = (tile.h_surf[ti] + jw_mm3 / px_area_mm2).max(0.0);
                tile.active_mask[ti] = 1;
                for bp in 0..MAX_BRUSH_PIGMENTS {
                    let ts = tile_slot_map[bp];
                    if ts < MAX_TILE_SLOTS && dc_by_brush[bp] != 0.0 {
                        tile.c_mobile[ts][ti] =
                            (tile.c_mobile[ts][ti] + dc_by_brush[bp] / px_area_mm2).max(0.0);
                    }
                }
            }
        }

        if evolve_steps > 0 {
            self.step_fluid(evolve_steps, fluid_dt_s, evaporation_enabled);
        }
    }

    /// 推进 `steps` 步 4 色确定性并行双相 PME 渗流。
    pub fn step_fluid(&mut self, steps: usize, dt_s: f32, evaporation_enabled: bool) {
        let max_tx = self.max_tx();
        let max_ty = self.max_ty();
        let uniforms = FluidStepUniforms::from_specs(
            self.canvas,
            self.paper_spec,
            dt_s,
            self.sim_mode,
            evaporation_enabled,
        );
        for _ in 0..steps {
            // 预烘焙当前所有活跃瓦片及其 4 邻域的 16 KB 纤维张量瓦片
            let active_coords: Vec<TileCoord> = self
                .fluids
                .iter()
                .filter(|(_, t)| !t.sleeping)
                .map(|(&c, _)| c)
                .collect();
            for c in active_coords {
                self.ensure_substrate_tile(c);
                if c.tx + 1 < max_tx {
                    self.ensure_substrate_tile(TileCoord {
                        tx: c.tx + 1,
                        ty: c.ty,
                    });
                }
                if c.tx > 0 {
                    self.ensure_substrate_tile(TileCoord {
                        tx: c.tx - 1,
                        ty: c.ty,
                    });
                }
                if c.ty + 1 < max_ty {
                    self.ensure_substrate_tile(TileCoord {
                        tx: c.tx,
                        ty: c.ty + 1,
                    });
                }
                if c.ty > 0 {
                    self.ensure_substrate_tile(TileCoord {
                        tx: c.tx,
                        ty: c.ty - 1,
                    });
                }
            }

            step_spectral_fluid_world(
                &mut self.fluids,
                &self.substrates,
                uniforms,
                self.paper_spec,
                max_tx,
                max_ty,
            );
        }
    }

    /// 干透并烘焙所有活跃湿瓦片到 68 KB `SpectralFixtureTile`，随后回收湿瓦片内存。
    pub fn dry_all_to_fixture(&mut self, micro_cov_scale: f32) {
        let coords: Vec<TileCoord> = self.fluids.keys().copied().collect();
        for coord in coords {
            if let Some(mut ft) = self.fluids.remove(&coord) {
                let fix = self.ensure_fixture_tile(coord);
                ft.bake_to_fixture(fix, micro_cov_scale);
            }
        }
    }

    /// 采样单像素经 8 波段 K-M 叠合 + Saunderson 观察后的线性 sRGB。
    pub fn sample_pixel_linear_srgb(&self, px: u32, py: u32) -> [f32; 3] {
        let coord = TileCoord {
            tx: (px as i32).div_euclid(TILE_SIZE as i32),
            ty: (py as i32).div_euclid(TILE_SIZE as i32),
        };
        let lx = (px as i32).rem_euclid(TILE_SIZE as i32) as usize;
        let ly = (py as i32).rem_euclid(TILE_SIZE as i32) as usize;
        let ti = ly * TILE_SIZE + lx;

        let (mut r_int, glue_seal) = if let Some(fix) = self.fixtures.get(&coord) {
            (fix.read_pixel_spectrum(ti), fix.glue_seal(ti))
        } else {
            (self.paper_spec.base_spectrum, 0.0)
        };

        let (mut h_s, mut th) = (0.0f32, 0.0f32);
        if let Some(ft) = self.fluids.get(&coord) {
            h_s = ft.h_surf[ti];
            th = ft.theta_cap[ti];
            let mut k_wet = [0.0f32; KM_BANDS];
            let mut s_wet = [0.0f32; KM_BANDS];
            let mut any = false;
            for k in 0..MAX_TILE_SLOTS {
                if !ft.slots[k].is_active() {
                    continue;
                }
                let m = ft.c_mobile[k][ti] + ft.c_pinned[k][ti];
                if m > 1e-7 {
                    any = true;
                    for b in 0..KM_BANDS {
                        k_wet[b] += m * ft.slots[k].k_spec[b];
                        s_wet[b] += m * ft.slots[k].s_spec[b];
                    }
                }
            }
            if any {
                r_int = km_layer_over_8band(r_int, k_wet, s_wet);
            }
        }
        let r_obs = saunderson_observe_8band(r_int, h_s, th, glue_seal);
        spectrum_to_linear_srgb(r_obs)
    }

    /// 采样单像素 CIELAB `(L*, a*, b*)`。
    pub fn sample_pixel_cielab(&self, px: u32, py: u32) -> [f32; 3] {
        linear_srgb_to_cielab(self.sample_pixel_linear_srgb(px, py))
    }

    /// 直接在物理世界内将矩形区域经 8 波段 K-M + Saunderson 输出为无色偏 sRGB `RGBA8`。
    pub fn render_rect_srgb_rgba8(&self, x0: u32, y0: u32, x1: u32, y1: u32) -> Vec<u8> {
        let x1 = x1.min(self.width_px);
        let y1 = y1.min(self.height_px);
        let w = x1.saturating_sub(x0) as usize;
        let h = y1.saturating_sub(y0) as usize;
        let mut rgba = vec![255u8; w * h * 4];
        for ry in 0..h {
            let py = y0 + ry as u32;
            for rx in 0..w {
                let px = x0 + rx as u32;
                let lin = self.sample_pixel_linear_srgb(px, py);
                let o = (ry * w + rx) * 4;
                rgba[o] = linear_to_srgb_u8(lin[0]);
                rgba[o + 1] = linear_to_srgb_u8(lin[1]);
                rgba[o + 2] = linear_to_srgb_u8(lin[2]);
                rgba[o + 3] = 255;
            }
        }
        rgba
    }

    /// 统计全画布水总体积 [mm³]（用于质量守恒验收）。
    pub fn total_water_volume_mm3(&self) -> f64 {
        let dx = self.canvas.dx_mm() as f64;
        let cell_area = dx * dx;
        let hc = self.paper_spec.h_cap_max_mm;
        self.fluids
            .values()
            .map(|t| t.total_water_depth_sum(hc) * cell_area)
            .sum()
    }

    /// 统计全画布湿层 4 槽颜料总质量（用于质量守恒验收）。
    pub fn total_wet_pigment_mass(&self) -> f64 {
        let dx = self.canvas.dx_mm() as f64;
        let cell_area = dx * dx;
        self.fluids
            .values()
            .map(|t| t.total_pigment_mass_sum() * cell_area)
            .sum()
    }
}

impl core::fmt::Debug for SpectralInkWorld {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SpectralInkWorld")
            .field("doc_seed", &self.doc_seed)
            .field("width_px", &self.width_px)
            .field("height_px", &self.height_px)
            .field("canvas", &self.canvas)
            .field("paper_kind", &self.paper_kind)
            .field("sim_mode", &self.sim_mode)
            .field("fixtures_count", &self.fixtures.len())
            .field("fluids_count", &self.fluids.len())
            .field("substrates_count", &self.substrates.len())
            .finish()
    }
}
