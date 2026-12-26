//! 4 槽双相浅水—退化多孔介质（PME/Richards）半隐式有限体积流体求解器与 4 色确定性并行调度
//! （蓝图问题 2、问题 3、问题 9）。
//!
//! 关键硬约束：
//! - 单活跃湿瓦片 `SpectralFluidTile` 严格 `<= 256 KB`（静态编译期断言 ~220.5 KB）；
//! - 机器精度质量守恒（跨 64×64 瓦片边界使用完全对称的共享边界面通量）；
//! - 1 核与 N 核 Rayon 4 色棋盘格并行结果 100% 位级一致（Bit-Exact）。

use std::collections::BTreeMap;

#[cfg(feature = "parallel")]
use rayon::prelude::*;

use crate::spectral_engine::fiber_tensor::{exp_neg_fast_lut, exp_neg_lut, SubstrateTile};
use crate::spectral_engine::km8::{
    CanvasPhysicalSpec, PaperPhysicalSpec, SimMode, SpectralFixtureTile, TileSlotSpec, KM_BANDS,
    TILE_PIXELS, TILE_SIZE,
};
use crate::tile_field::TileCoord;

pub const MAX_TILE_SLOTS: usize = 4;

/// CPU 与 WGPU (WGSL) 1:1 字节级共享的物理常量 Uniform（64 Bytes, 16B 对齐）。
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug)]
pub struct FluidStepUniforms {
    pub dt_s: f32,
    pub dx_mm: f32,
    pub inv_dx: f32,
    pub inv_dx2: f32,
    pub g_eff: f32,
    pub nu_drag_0: f32,
    pub h_cap_max_mm: f32,
    pub d0_cap_mm2_s: f32,
    pub pme_exponent_m: f32,
    pub evap_base_mm_s: f32,
    pub evap_rim_boost: f32,
    pub hyst_kappa: f32,
    pub active_tile_count: u32,
    pub color_pass_id: u32,
    pub sim_mode_flags: u32,
    pub k_vert_mm_s: f32,
}

const _: () = assert!(core::mem::size_of::<FluidStepUniforms>() == 64);

impl FluidStepUniforms {
    pub fn from_specs(
        canvas: CanvasPhysicalSpec,
        paper: PaperPhysicalSpec,
        dt_s: f32,
        sim_mode: SimMode,
        evaporation_enabled: bool,
    ) -> Self {
        let dt_s = if dt_s.is_finite() {
            dt_s.clamp(0.0, 10.0)
        } else {
            0.0
        };
        let dx = canvas.dx_mm();
        let inv_dx = 1.0 / dx;
        let d0_eff = canvas.pme_numerical_viscosity_comp(paper.d0_cap_mm2_s);
        Self {
            dt_s,
            dx_mm: dx,
            inv_dx,
            inv_dx2: inv_dx * inv_dx,
            g_eff: 420.0,
            nu_drag_0: 0.045,
            h_cap_max_mm: paper.h_cap_max_mm,
            d0_cap_mm2_s: d0_eff,
            pme_exponent_m: paper.pme_exponent_m,
            evap_base_mm_s: if evaporation_enabled { 4.5e-4 } else { 0.0 },
            evap_rim_boost: if evaporation_enabled { 2.2e-3 } else { 0.0 },
            hyst_kappa: 0.35,
            active_tile_count: 0,
            color_pass_id: 0,
            sim_mode_flags: if sim_mode == SimMode::FitSmoothOracle {
                1
            } else {
                0
            },
            k_vert_mm_s: paper.k_vert_mm_s,
        }
    }

    pub const FLAG_DRY_BAND_PINNING: u32 = 2;

    #[inline(always)]
    pub fn is_smooth_oracle(&self) -> bool {
        (self.sim_mode_flags & 1) != 0
    }

    #[inline(always)]
    pub fn is_dry_band_pinning(&self) -> bool {
        (self.sim_mode_flags & Self::FLAG_DRY_BAND_PINNING) != 0
    }

    /// 导出 64 字节小端字节数组，供 WGPU `queue.write_buffer` 直接上传。
    pub fn to_le_bytes(&self) -> [u8; 64] {
        let mut out = [0u8; 64];
        let f_fields = [
            self.dt_s,
            self.dx_mm,
            self.inv_dx,
            self.inv_dx2,
            self.g_eff,
            self.nu_drag_0,
            self.h_cap_max_mm,
            self.d0_cap_mm2_s,
            self.pme_exponent_m,
            self.evap_base_mm_s,
            self.evap_rim_boost,
            self.hyst_kappa,
        ];
        for (i, v) in f_fields.iter().enumerate() {
            out[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
        }
        out[48..52].copy_from_slice(&self.active_tile_count.to_le_bytes());
        out[52..56].copy_from_slice(&self.color_pass_id.to_le_bytes());
        out[56..60].copy_from_slice(&self.sim_mode_flags.to_le_bytes());
        out[60..64].copy_from_slice(&self.k_vert_mm_s.to_le_bytes());
        out
    }
}

/// 4 槽双相 SoA 湿流体瓦片（严格 `<= 256 KB`，实测约 `220.6 KB`）。
#[repr(C, align(64))]
#[derive(Clone)]
pub struct SpectralFluidTile {
    // 1. 水动力双层场 (4 * 16 KB = 64 KB)
    pub h_surf: [f32; TILE_PIXELS],
    pub u_x: [f32; TILE_PIXELS],
    pub u_y: [f32; TILE_PIXELS],
    pub theta_cap: [f32; TILE_PIXELS],

    // 2. 4 槽双相颜料质量场 (8 * 16 KB = 128 KB)
    pub c_mobile: [[f32; TILE_PIXELS]; MAX_TILE_SLOTS],
    pub c_pinned: [[f32; TILE_PIXELS]; MAX_TILE_SLOTS],

    // 3. 孔隙滞后与胶矾演化状态场 (28 KB)
    pub theta_max_hist: [u16; TILE_PIXELS],
    pub pore_clog: [u16; TILE_PIXELS],
    pub wet_age_ds: [u16; TILE_PIXELS],
    pub active_mask: [u8; TILE_PIXELS],

    // 4. 瓦片级 4 槽描述符 (< 0.5 KB)
    pub slots: [TileSlotSpec; MAX_TILE_SLOTS],
    pub sleeping: bool,
}

const _: () = assert!(core::mem::size_of::<SpectralFluidTile>() <= 256 * 1024);

/// 清水先行锋面迁移动度（借鉴 Hanmo `smoothstep(0.0, 0.1, ex)`）：
/// 当孔隙超额含水量 `ex_th` 极薄时，清水先于墨粒向前毛细渗开，自然形成「墨骨深、水晕淡」的宣纸边晕。
#[inline]
pub fn clear_water_front_mobility(ex_th: f32) -> f32 {
    let t = (ex_th / 0.10).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl SpectralFluidTile {
    /// 计算 64×64 瓦片内 4×4 个 16×16 子块的湿润活跃位掩码（bit `gy*4 + gx`），
    /// 供细粒度稀疏调度跳过完全干燥的 16×16 子块，且当边缘像素仍湿时自动置位相邻子块。
    pub fn active_subgroups_16x16(&self) -> u16 {
        if self.sleeping {
            return 0;
        }
        let mut mask: u16 = 0;
        for gy in 0..4usize {
            let y0 = gy * 16;
            for gx in 0..4usize {
                let x0 = gx * 16;
                let mut wet = false;
                let mut edge_w = false;
                let mut edge_e = false;
                let mut edge_n = false;
                let mut edge_s = false;
                for ly in y0..(y0 + 16) {
                    let row = ly * TILE_SIZE;
                    for lx in x0..(x0 + 16) {
                        let ti = row + lx;
                        if self.h_surf[ti] > 1e-7 || self.theta_cap[ti] > 1e-7 {
                            wet = true;
                            if lx == x0 {
                                edge_w = true;
                            }
                            if lx == x0 + 15 {
                                edge_e = true;
                            }
                            if ly == y0 {
                                edge_n = true;
                            }
                            if ly == y0 + 15 {
                                edge_s = true;
                            }
                        }
                    }
                }
                if wet {
                    mask |= 1u16 << (gy * 4 + gx);
                    if edge_w && gx > 0 {
                        mask |= 1u16 << (gy * 4 + (gx - 1));
                    }
                    if edge_e && gx < 3 {
                        mask |= 1u16 << (gy * 4 + (gx + 1));
                    }
                    if edge_n && gy > 0 {
                        mask |= 1u16 << ((gy - 1) * 4 + gx);
                    }
                    if edge_s && gy < 3 {
                        mask |= 1u16 << ((gy + 1) * 4 + gx);
                    }
                }
            }
        }
        mask
    }
}

impl SpectralFluidTile {
    pub fn new(initial_clog: f32) -> Box<Self> {
        let clog_u16 = (initial_clog.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
        Box::new(Self {
            h_surf: [0.0; TILE_PIXELS],
            u_x: [0.0; TILE_PIXELS],
            u_y: [0.0; TILE_PIXELS],
            theta_cap: [0.0; TILE_PIXELS],
            c_mobile: [[0.0; TILE_PIXELS]; MAX_TILE_SLOTS],
            c_pinned: [[0.0; TILE_PIXELS]; MAX_TILE_SLOTS],
            theta_max_hist: [0; TILE_PIXELS],
            pore_clog: [clog_u16; TILE_PIXELS],
            wet_age_ds: [0; TILE_PIXELS],
            active_mask: [0; TILE_PIXELS],
            slots: [TileSlotSpec::empty(); MAX_TILE_SLOTS],
            sleeping: true,
        })
    }

    #[inline(always)]
    pub fn clog_at(&self, idx: usize) -> f32 {
        (self.pore_clog[idx] as f32) * (1.0 / 65535.0)
    }

    #[inline(always)]
    pub fn theta_hist_at(&self, idx: usize) -> f32 {
        (self.theta_max_hist[idx] as f32) * (1.0 / 65535.0)
    }

    /// 瓦片内指定槽位总颜料质量（悬浮 + 沉降）。
    pub fn slot_total_mass(&self, slot: usize) -> f32 {
        let mut s = 0.0f32;
        for i in 0..TILE_PIXELS {
            s += self.c_mobile[slot][i] + self.c_pinned[slot][i];
        }
        s
    }

    /// 瓦片内总水量 [mm]（各像素 `h_surf + H_c * theta_cap` 之和）。
    /// 检测瓦片 2 像素外圈是否有活跃水分（用于 GPU 多步驻留前按需预分配邻接流体瓦片）。
    pub fn border_is_wet(&self) -> bool {
        if self.sleeping {
            return false;
        }
        for x in 0..TILE_SIZE {
            for y in [0usize, 1, TILE_SIZE - 2, TILE_SIZE - 1] {
                let i = y * TILE_SIZE + x;
                if self.h_surf[i] > 1e-5 || self.theta_cap[i] > 1e-4 {
                    return true;
                }
            }
        }
        for y in 2..(TILE_SIZE - 2) {
            for x in [0usize, 1, TILE_SIZE - 2, TILE_SIZE - 1] {
                let i = y * TILE_SIZE + x;
                if self.h_surf[i] > 1e-5 || self.theta_cap[i] > 1e-4 {
                    return true;
                }
            }
        }
        false
    }

    pub fn total_water_depth_sum(&self, h_cap_max_mm: f32) -> f64 {
        let mut sum = 0.0f64;
        for i in 0..TILE_PIXELS {
            sum += self.h_surf[i] as f64 + (h_cap_max_mm as f64) * (self.theta_cap[i] as f64);
        }
        sum
    }

    /// 瓦片内 4 槽总颜料质量之和。
    pub fn total_pigment_mass_sum(&self) -> f64 {
        let mut sum = 0.0f64;
        for k in 0..MAX_TILE_SLOTS {
            if !self.slots[k].is_active() {
                continue;
            }
            for i in 0..TILE_PIXELS {
                sum += self.c_mobile[k][i] as f64 + self.c_pinned[k][i] as f64;
            }
        }
        sum
    }

    /// 快速判定引入 `pigment_id` 时是否会触发 4 槽溢出（用于在需要时按需懒加载 68 KB FixtureTile）。
    #[inline]
    pub fn needs_slot_eviction(&self, pigment_id: u16) -> bool {
        for k in 0..MAX_TILE_SLOTS {
            if !self.slots[k].is_active() || self.slots[k].pigment_id == pigment_id {
                return false;
            }
        }
        true
    }

    /// 为新颜料分配或无损投影槽位（蓝图 §3.2 最小误差两级归并策略）。
    /// 当传入 `Some(fixture)` 且 4 槽已满时，优先将悬浮质量最小的旧槽精确烘焙到 68 KB `SpectralFixtureTile`
    /// 再分配纯净新槽，彻底避免修改已有槽光谱导致跨瓦片边界颜色突变（Tile Seam Color Jump）。
    pub fn ensure_pigment_slot(
        &mut self,
        incoming: TileSlotSpec,
        incoming_mass_hint: f32,
        fixture: Option<&mut SpectralFixtureTile>,
    ) -> usize {
        self.ensure_pigment_slot_protected(incoming, incoming_mass_hint, fixture, 0)
    }

    /// 带 `protected_mask` 保护位掩码的槽位分配：禁止驱逐同笔/同批次刚申请的颜料槽，
    /// 彻底避免三色调墨（如胡粉+胭脂）在 4 槽溢出瓦片内互相驱逐并错写到同一槽位导致 64×64 方块突变。
    pub fn ensure_pigment_slot_protected(
        &mut self,
        incoming: TileSlotSpec,
        incoming_mass_hint: f32,
        fixture: Option<&mut SpectralFixtureTile>,
        protected_mask: u8,
    ) -> usize {
        // 1. 优先命中同 pigment_id
        for k in 0..MAX_TILE_SLOTS {
            if self.slots[k].is_active() && self.slots[k].pigment_id == incoming.pigment_id {
                return k;
            }
        }
        // 2. 命中空槽
        for k in 0..MAX_TILE_SLOTS {
            if !self.slots[k].is_active() {
                self.slots[k] = incoming;
                self.slots[k].active = 1;
                return k;
            }
        }
        // 3. 第 5 种颜料溢出：有 FixtureTile 时将悬浮质量最小的非保护旧槽无损烘焙进干底并腾出纯净新槽
        if let Some(fix) = fixture {
            let mut evict_k = usize::MAX;
            let mut best_mob = f32::INFINITY;
            let mut best_tot = f32::INFINITY;
            for k in 0..MAX_TILE_SLOTS {
                if (protected_mask & (1u8 << k)) != 0 {
                    continue;
                }
                let mut mob_sum = 0.0f32;
                let mut pin_sum = 0.0f32;
                for i in 0..TILE_PIXELS {
                    mob_sum += self.c_mobile[k][i];
                    pin_sum += self.c_pinned[k][i];
                }
                let tot_sum = mob_sum + pin_sum;
                if evict_k == usize::MAX
                    || mob_sum < best_mob - 1e-6
                    || ((mob_sum - best_mob).abs() <= 1e-6 && tot_sum < best_tot)
                {
                    best_mob = mob_sum;
                    best_tot = tot_sum;
                    evict_k = k;
                }
            }
            if evict_k == usize::MAX {
                // 所有 4 个槽位均受保护时，优先选择传输特征最接近的槽位而非盲目覆盖槽位 0
                let mut best_dist = f32::INFINITY;
                evict_k = 0;
                for k in 0..MAX_TILE_SLOTS {
                    let d = self.slots[k].transport_distance(&incoming);
                    if d < best_dist {
                        best_dist = d;
                        evict_k = k;
                    }
                }
            }
            let spec = self.slots[evict_k];
            for i in 0..TILE_PIXELS {
                let m = self.c_pinned[evict_k][i] + self.c_mobile[evict_k][i];
                if m > 1e-7 {
                    let mut k_l = [0.0f32; KM_BANDS];
                    let mut s_l = [0.0f32; KM_BANDS];
                    for b in 0..KM_BANDS {
                        k_l[b] = m * spec.k_spec[b];
                        s_l[b] = m * spec.s_spec[b];
                    }
                    fix.bake_pixel_layer(i, k_l, s_l, 1.0, (m * spec.glue_fraction).min(0.6));
                    let seal = fix.glue_seal(i);
                    let cur_clog = self.clog_at(i);
                    let next_clog = 1.0 - (1.0 - cur_clog) * (1.0 - seal * 0.45);
                    self.pore_clog[i] = (next_clog.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
                }
            }
            self.c_mobile[evict_k].fill(0.0);
            self.c_pinned[evict_k].fill(0.0);
            self.slots[evict_k] = incoming;
            self.slots[evict_k].active = 1;
            return evict_k;
        }
        // 4. 无 FixtureTile 回退（仅直接单元测试）：同样遵守 protected_mask，避免同批次互逐错槽
        for k in 0..MAX_TILE_SLOTS {
            if (protected_mask & (1u8 << k)) != 0 {
                continue;
            }
            let mut mob_sum = 0.0f32;
            let mut pin_sum = 0.0f32;
            for i in 0..TILE_PIXELS {
                mob_sum += self.c_mobile[k][i];
                pin_sum += self.c_pinned[k][i];
            }
            if mob_sum < 1e-5 && pin_sum < 1e-6 {
                self.c_mobile[k].fill(0.0);
                self.c_pinned[k].fill(0.0);
                self.slots[k] = incoming;
                self.slots[k].active = 1;
                return k;
            }
        }
        let mut best_k = 0usize;
        let mut best_dist = f32::INFINITY;
        for k in 0..MAX_TILE_SLOTS {
            if (protected_mask & (1u8 << k)) != 0 {
                continue;
            }
            let d = self.slots[k].transport_distance(&incoming);
            if d < best_dist {
                best_dist = d;
                best_k = k;
            }
        }
        if !best_dist.is_finite() {
            for k in 0..MAX_TILE_SLOTS {
                let d = self.slots[k].transport_distance(&incoming);
                if d < best_dist {
                    best_dist = d;
                    best_k = k;
                }
            }
        }
        let existing_mass = self.slot_total_mass(best_k).max(1e-6);
        let w_inc = (incoming_mass_hint.max(1e-6)) / (existing_mass + incoming_mass_hint.max(1e-6));
        self.slots[best_k].merge_linear_km(&incoming, w_inc);
        best_k
    }

    /// 将当前瓦片内全部湿颜料烘焙到 68 KB `SpectralFixtureTile` 并清空湿层。
    pub fn bake_to_fixture(&mut self, fixture: &mut SpectralFixtureTile, micro_cov_scale: f32) {
        let cov_base = micro_cov_scale.clamp(0.15, 1.0);
        for i in 0..TILE_PIXELS {
            let mut k_tot = [0.0f32; KM_BANDS];
            let mut s_tot = [0.0f32; KM_BANDS];
            let mut glue_tot = 0.0f32;
            let mut any = false;
            for k in 0..MAX_TILE_SLOTS {
                if !self.slots[k].is_active() {
                    continue;
                }
                let m = self.c_mobile[k][i] + self.c_pinned[k][i];
                if m > 1e-7 {
                    any = true;
                    let spec = &self.slots[k];
                    for b in 0..KM_BANDS {
                        k_tot[b] += m * spec.k_spec[b];
                        s_tot[b] += m * spec.s_spec[b];
                    }
                    glue_tot += m * spec.glue_fraction;
                    self.c_mobile[k][i] = 0.0;
                    self.c_pinned[k][i] = 0.0;
                }
            }
            if any {
                // 湿润越充分微孔覆盖率越接近 1.0；干叠积墨留出细微纤维透底微孔
                let wet_factor = (self.theta_hist_at(i) * 1.4).clamp(0.0, 1.0);
                let cov = (cov_base + (1.0 - cov_base) * wet_factor).clamp(0.25, 1.0);
                fixture.bake_pixel_layer(i, k_tot, s_tot, cov, glue_tot.clamp(0.0, 0.75));
                // 同步回写干胶封孔率供后续复笔/积墨清晰边缘使用
                let seal = fixture.glue_seal(i);
                let cur_clog = self.clog_at(i);
                let next_clog = 1.0 - (1.0 - cur_clog) * (1.0 - seal * 0.45);
                self.pore_clog[i] = (next_clog.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
            }
            self.h_surf[i] = 0.0;
            self.u_x[i] = 0.0;
            self.u_y[i] = 0.0;
            self.theta_cap[i] = 0.0;
            self.wet_age_ds[i] = 0;
            self.active_mask[i] = 0;
        }
        for k in 0..MAX_TILE_SLOTS {
            self.slots[k] = TileSlotSpec::empty();
        }
        self.sleeping = true;
    }
}

/// 68×68 Halo L1 Cache 草稿缓冲（行步长 72 以保证 32B/64B 对齐，约 19.6 KB/场）。
pub const HALO_PAD: usize = 2;
pub const HALO_DIM: usize = TILE_SIZE + 2 * HALO_PAD; // 68
pub const HALO_STRIDE: usize = 72; // 72 * 4B = 288B (32B aligned)
pub const HALO_BUF_LEN: usize = HALO_STRIDE * HALO_DIM; // 4896 floats = 19.58 KB

#[repr(C, align(64))]
pub struct TileSimdScratch {
    pub h_surf: [f32; HALO_BUF_LEN],
    pub theta: [f32; HALO_BUF_LEN],
    pub theta_tilde: [f32; HALO_BUF_LEN],
    pub theta_next: [f32; HALO_BUF_LEN],
    pub rhs: [f32; HALO_BUF_LEN],
    pub d_xx: [f32; HALO_BUF_LEN],
    pub d_yy: [f32; HALO_BUF_LEN],
    pub d_xy: [f32; HALO_BUF_LEN],
    pub clog: [f32; HALO_BUF_LEN],
    pub height: [f32; HALO_BUF_LEN],
    pub u_x: [f32; HALO_BUF_LEN],
    pub u_y: [f32; HALO_BUF_LEN],
    pub vcap_x: [f32; HALO_BUF_LEN],
    pub vcap_y: [f32; HALO_BUF_LEN],
    pub c_mob: [f32; HALO_BUF_LEN],
    // 16x16 粗网格（2 级瓦片多重网格 V-Cycle 加速长距离水势传导）
    pub coarse_theta: [f32; 16 * 16],
    pub coarse_rhs: [f32; 16 * 16],
    // 复用的边界面通量与导水系数缓冲（避免每瓦片步进在栈上清零 ~133 KB）
    pub fx_h: [f32; (TILE_SIZE + 1) * TILE_SIZE],
    pub fy_h: [f32; TILE_SIZE * (TILE_SIZE + 1)],
    pub ax_face: [f32; (TILE_SIZE + 1) * TILE_SIZE],
    pub ay_face: [f32; TILE_SIZE * (TILE_SIZE + 1)],
    pub fx_th: [f32; (TILE_SIZE + 1) * TILE_SIZE],
    pub fy_th: [f32; TILE_SIZE * (TILE_SIZE + 1)],
    pub fx_c: [f32; (TILE_SIZE + 1) * TILE_SIZE],
    pub fy_c: [f32; TILE_SIZE * (TILE_SIZE + 1)],
}

impl TileSimdScratch {
    pub fn new() -> Box<Self> {
        Box::new(Self {
            h_surf: [0.0; HALO_BUF_LEN],
            theta: [0.0; HALO_BUF_LEN],
            theta_tilde: [0.0; HALO_BUF_LEN],
            theta_next: [0.0; HALO_BUF_LEN],
            rhs: [0.0; HALO_BUF_LEN],
            d_xx: [0.8; HALO_BUF_LEN],
            d_yy: [0.8; HALO_BUF_LEN],
            d_xy: [0.0; HALO_BUF_LEN],
            clog: [0.0; HALO_BUF_LEN],
            height: [0.5; HALO_BUF_LEN],
            u_x: [0.0; HALO_BUF_LEN],
            u_y: [0.0; HALO_BUF_LEN],
            vcap_x: [0.0; HALO_BUF_LEN],
            vcap_y: [0.0; HALO_BUF_LEN],
            c_mob: [0.0; HALO_BUF_LEN],
            coarse_theta: [0.0; 16 * 16],
            coarse_rhs: [0.0; 16 * 16],
            fx_h: [0.0; (TILE_SIZE + 1) * TILE_SIZE],
            fy_h: [0.0; TILE_SIZE * (TILE_SIZE + 1)],
            ax_face: [0.0; (TILE_SIZE + 1) * TILE_SIZE],
            ay_face: [0.0; TILE_SIZE * (TILE_SIZE + 1)],
            fx_th: [0.0; (TILE_SIZE + 1) * TILE_SIZE],
            fy_th: [0.0; TILE_SIZE * (TILE_SIZE + 1)],
            fx_c: [0.0; (TILE_SIZE + 1) * TILE_SIZE],
            fy_c: [0.0; TILE_SIZE * (TILE_SIZE + 1)],
        })
    }
}

#[inline(always)]
pub fn morton_code_u32(tx: i32, ty: i32) -> u64 {
    let mut x = (tx as i64 + 32768) as u64;
    let mut y = (ty as i64 + 32768) as u64;
    x = (x | (x << 16)) & 0x0000_FFFF_0000_FFFF;
    x = (x | (x << 8)) & 0x00FF_00FF_00FF_00FF;
    x = (x | (x << 4)) & 0x0F0F_0F0F_0F0F_0F0F;
    x = (x | (x << 2)) & 0x3333_3333_3333_3333;
    x = (x | (x << 1)) & 0x5555_5555_5555_5555;

    y = (y | (y << 16)) & 0x0000_FFFF_0000_FFFF;
    y = (y | (y << 8)) & 0x00FF_00FF_00FF_00FF;
    y = (y | (y << 4)) & 0x0F0F_0F0F_0F0F_0F0F;
    y = (y | (y << 2)) & 0x3333_3333_3333_3333;
    y = (y | (y << 1)) & 0x5555_5555_5555_5555;
    x | (y << 1)
}

#[inline(always)]
pub fn tile_color_id(coord: TileCoord) -> usize {
    (((coord.tx.rem_euclid(2)) as usize) << 1) | ((coord.ty.rem_euclid(2)) as usize)
}

#[inline(always)]
fn pow_one_minus_1p35_lut() -> &'static [f32; 513] {
    static LUT: std::sync::OnceLock<[f32; 513]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [0.0f32; 513];
        for (i, slot) in t.iter_mut().enumerate() {
            let u = 1.0 - (i as f32) * (1.0 / 512.0);
            *slot = libm::powf(u.max(0.0), 1.35);
        }
        t
    })
}

#[inline(always)]
fn pow_one_minus_1p35_fast(lut: &[f32; 513], x: f32) -> f32 {
    let idx = (x.clamp(0.0, 1.0) * 512.0 + 0.5) as usize;
    lut[idx.min(512)]
}

#[inline(always)]
fn fast_pow_m(x: f32, m: f32) -> f32 {
    if (m - 2.0).abs() < 1e-5 {
        x * x
    } else if (m - 3.0).abs() < 1e-5 {
        x * x * x
    } else if (m - 2.5).abs() < 1e-5 {
        x * x * x.sqrt()
    } else if (m - 1.5).abs() < 1e-5 {
        x * x.sqrt()
    } else {
        libm::powf(x, m)
    }
}

#[inline(always)]
fn pme_mobility(theta: f32, m: f32, smooth_oracle: bool) -> f32 {
    if smooth_oracle {
        let reg = (theta * theta + 1e-6).sqrt();
        fast_pow_m(reg, m)
    } else if theta <= 1e-6 {
        0.0
    } else {
        fast_pow_m(theta.min(1.5), m)
    }
}

#[inline(always)]
fn minmod(a: f32, b: f32) -> f32 {
    if a * b <= 0.0 {
        0.0
    } else if a.abs() < b.abs() {
        a
    } else {
        b
    }
}

/// 跨 64×64 瓦片边界的严格守恒交换增量包（仅记录相邻瓦片共享边界面通量，保证位级确定性与 0 质量漂移）。
#[derive(Clone)]
struct TileStepResult {
    coord: TileCoord,
    /// 向东/西/南/北四个相邻瓦片溢出的边界面水量与颜料量（用于在规范序归约阶段加到邻居瓦片，确保跨界严格守恒）。
    spill_east_h: [f32; TILE_SIZE],
    spill_west_h: [f32; TILE_SIZE],
    spill_south_h: [f32; TILE_SIZE],
    spill_north_h: [f32; TILE_SIZE],
    spill_east_theta: [f32; TILE_SIZE],
    spill_west_theta: [f32; TILE_SIZE],
    spill_south_theta: [f32; TILE_SIZE],
    spill_north_theta: [f32; TILE_SIZE],
    spill_east_c: [[f32; TILE_SIZE]; MAX_TILE_SLOTS],
    spill_west_c: [[f32; TILE_SIZE]; MAX_TILE_SLOTS],
    spill_south_c: [[f32; TILE_SIZE]; MAX_TILE_SLOTS],
    spill_north_c: [[f32; TILE_SIZE]; MAX_TILE_SLOTS],
    slots_snapshot: [TileSlotSpec; MAX_TILE_SLOTS],
}

/// 执行单步全图层 4 槽双相浅水 + 退化 PME 半隐式有限体积演化。
///
/// 采用 **4 色棋盘格分组 + Morton 码排序 + 共享边界面通量守恒更新**：
/// - 同一颜色内瓦片互不相邻，可安全并发计算；
/// - 1 线程与 N 线程输出逐位一致（Bit-Exact）；
/// - 蒸发关闭时，全画布水与 4 槽颜料总质量误差严格 `< 1e-6`。
pub fn step_spectral_fluid_world(
    tiles: &mut BTreeMap<TileCoord, Box<SpectralFluidTile>>,
    substrates: &BTreeMap<TileCoord, Box<SubstrateTile>>,
    uniforms: FluidStepUniforms,
    paper: PaperPhysicalSpec,
    max_tx: i32,
    max_ty: i32,
) {
    step_spectral_fluid_world_with_fixtures(
        tiles, substrates, None, None, uniforms, paper, max_tx, max_ty,
    );
}

/// 带固着瓦片引用的 4 色确定性并行双相 PME 步进：跨瓦片第 5 色溢出时无损烘焙到 `fixtures`，杜绝瓦片边界色差接缝。
#[allow(clippy::too_many_arguments)]
pub fn step_spectral_fluid_world_with_fixtures(
    tiles: &mut BTreeMap<TileCoord, Box<SpectralFluidTile>>,
    substrates: &BTreeMap<TileCoord, Box<SubstrateTile>>,
    mut fixtures: Option<&mut BTreeMap<TileCoord, Box<SpectralFixtureTile>>>,
    gold_ctx: Option<(u64, CanvasPhysicalSpec)>,
    uniforms: FluidStepUniforms,
    paper: PaperPhysicalSpec,
    max_tx: i32,
    max_ty: i32,
) {
    // 1. 预处理：确定性唤醒可能需要接收跨界通量的相邻空瓦片
    let mut to_wake: Vec<TileCoord> = Vec::new();
    for (&coord, tile) in tiles.iter() {
        if tile.sleeping {
            continue;
        }
        let mut edge_e = false;
        let mut edge_w = false;
        let mut edge_n = false;
        let mut edge_s = false;
        for j in 0..TILE_SIZE {
            if tile.h_surf[j * TILE_SIZE + (TILE_SIZE - 1)]
                + tile.theta_cap[j * TILE_SIZE + (TILE_SIZE - 1)]
                > 1e-4
            {
                edge_e = true;
            }
            if tile.h_surf[j * TILE_SIZE] + tile.theta_cap[j * TILE_SIZE] > 1e-4 {
                edge_w = true;
            }
            if tile.h_surf[j] + tile.theta_cap[j] > 1e-4 {
                edge_n = true;
            }
            if tile.h_surf[(TILE_SIZE - 1) * TILE_SIZE + j]
                + tile.theta_cap[(TILE_SIZE - 1) * TILE_SIZE + j]
                > 1e-4
            {
                edge_s = true;
            }
        }
        if edge_e && coord.tx + 1 < max_tx {
            let n = TileCoord {
                tx: coord.tx + 1,
                ty: coord.ty,
            };
            if !tiles.contains_key(&n) {
                to_wake.push(n);
            }
        }
        if edge_w && coord.tx > 0 {
            let n = TileCoord {
                tx: coord.tx - 1,
                ty: coord.ty,
            };
            if !tiles.contains_key(&n) {
                to_wake.push(n);
            }
        }
        if edge_n && coord.ty > 0 {
            let n = TileCoord {
                tx: coord.tx,
                ty: coord.ty - 1,
            };
            if !tiles.contains_key(&n) {
                to_wake.push(n);
            }
        }
        if edge_s && coord.ty + 1 < max_ty {
            let n = TileCoord {
                tx: coord.tx,
                ty: coord.ty + 1,
            };
            if !tiles.contains_key(&n) {
                to_wake.push(n);
            }
        }
    }
    to_wake.sort_by_key(|c| morton_code_u32(c.tx, c.ty));
    to_wake.dedup();
    for c in to_wake {
        let mut t = SpectralFluidTile::new(paper.initial_clog);
        if paper.has_gold_flecks {
            if let Some((seed, canvas)) = gold_ctx {
                let x0 = c.tx * (TILE_SIZE as i32);
                let y0 = c.ty * (TILE_SIZE as i32);
                let gold_clog = (0.995f32 * 65535.0 + 0.5) as u16;
                for ly in 0..TILE_SIZE {
                    for lx in 0..TILE_SIZE {
                        let (xm, ym) = canvas.pixel_center_mm(x0 + lx as i32, y0 + ly as i32);
                        if crate::spectral_engine::fiber_tensor::gold_fleck_mask_mm(seed, xm, ym) {
                            t.pore_clog[ly * TILE_SIZE + lx] = gold_clog;
                        }
                    }
                }
            }
        }
        t.sleeping = false;
        tiles.insert(c, t);
    }

    // 2. 按 4 色棋盘格分组并按 Morton 码排序
    let mut color_buckets: [Vec<TileCoord>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    for (&coord, tile) in tiles.iter() {
        if !tile.sleeping {
            color_buckets[tile_color_id(coord)].push(coord);
        }
    }
    for bucket in &mut color_buckets {
        bucket.sort_by_key(|c| morton_code_u32(c.tx, c.ty));
    }

    // 3. 依次对 4 种颜色执行确定性并行求解（同色内无邻接竞态）
    for color in 0..4 {
        let coords = &color_buckets[color];
        if coords.is_empty() {
            continue;
        }
        let mut u_pass = uniforms;
        u_pass.color_pass_id = color as u32;
        u_pass.active_tile_count = coords.len() as u32;

        // 将本色瓦片移出以实现零分配原地并发更新（其余 3 色留在 tiles 中只读共享，无邻接竞态）
        let mut color_tiles: Vec<(TileCoord, Box<SpectralFluidTile>)> =
            Vec::with_capacity(coords.len());
        for &coord in coords {
            if let Some(t) = tiles.remove(&coord) {
                color_tiles.push((coord, t));
            }
        }
        let neighbor_tiles: &BTreeMap<TileCoord, Box<SpectralFluidTile>> = &*tiles;

        let results: Vec<TileStepResult> = {
            #[cfg(feature = "parallel")]
            {
                color_tiles
                    .par_iter_mut()
                    .map(|(coord, tile)| {
                        step_one_tile_inplace(*coord, tile, neighbor_tiles, substrates, u_pass)
                    })
                    .collect()
            }
            #[cfg(not(feature = "parallel"))]
            {
                color_tiles
                    .iter_mut()
                    .map(|(coord, tile)| {
                        step_one_tile_inplace(*coord, tile, neighbor_tiles, substrates, u_pass)
                    })
                    .collect()
            }
        };

        for (coord, tile) in color_tiles {
            tiles.insert(coord, tile);
        }

        // 按 Morton 规范序将跨界净通量严格守恒地叠加到对应邻居瓦片
        for res in results {
            let coord = res.coord;

            // East neighbor (tx + 1, ty) receives spill_east_* at lx = 0
            if coord.tx + 1 < max_tx {
                let n = TileCoord {
                    tx: coord.tx + 1,
                    ty: coord.ty,
                };
                if let Some(nt) = tiles.get_mut(&n) {
                    apply_border_spill(
                        n,
                        nt,
                        fixtures.as_deref_mut(),
                        gold_ctx,
                        paper,
                        &res.spill_east_h,
                        &res.spill_east_theta,
                        &res.spill_east_c,
                        &res.slots_snapshot,
                        BorderSide::West,
                    );
                }
            }
            // West neighbor (tx - 1, ty) receives spill_west_* at lx = TILE_SIZE - 1
            if coord.tx > 0 {
                let n = TileCoord {
                    tx: coord.tx - 1,
                    ty: coord.ty,
                };
                if let Some(nt) = tiles.get_mut(&n) {
                    apply_border_spill(
                        n,
                        nt,
                        fixtures.as_deref_mut(),
                        gold_ctx,
                        paper,
                        &res.spill_west_h,
                        &res.spill_west_theta,
                        &res.spill_west_c,
                        &res.slots_snapshot,
                        BorderSide::East,
                    );
                }
            }
            // South neighbor (tx, ty + 1) receives spill_south_* at ly = 0
            if coord.ty + 1 < max_ty {
                let n = TileCoord {
                    tx: coord.tx,
                    ty: coord.ty + 1,
                };
                if let Some(nt) = tiles.get_mut(&n) {
                    apply_border_spill(
                        n,
                        nt,
                        fixtures.as_deref_mut(),
                        gold_ctx,
                        paper,
                        &res.spill_south_h,
                        &res.spill_south_theta,
                        &res.spill_south_c,
                        &res.slots_snapshot,
                        BorderSide::North,
                    );
                }
            }
            // North neighbor (tx, ty - 1) receives spill_north_* at ly = TILE_SIZE - 1
            if coord.ty > 0 {
                let n = TileCoord {
                    tx: coord.tx,
                    ty: coord.ty - 1,
                };
                if let Some(nt) = tiles.get_mut(&n) {
                    apply_border_spill(
                        n,
                        nt,
                        fixtures.as_deref_mut(),
                        gold_ctx,
                        paper,
                        &res.spill_north_h,
                        &res.spill_north_theta,
                        &res.spill_north_c,
                        &res.slots_snapshot,
                        BorderSide::South,
                    );
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum BorderSide {
    West,
    East,
    North,
    South,
}

#[allow(clippy::too_many_arguments)]
fn apply_border_spill(
    neighbor_coord: TileCoord,
    neighbor: &mut SpectralFluidTile,
    mut fixtures: Option<&mut BTreeMap<TileCoord, Box<SpectralFixtureTile>>>,
    gold_ctx: Option<(u64, CanvasPhysicalSpec)>,
    paper: PaperPhysicalSpec,
    spill_h: &[f32; TILE_SIZE],
    spill_theta: &[f32; TILE_SIZE],
    spill_c: &[[f32; TILE_SIZE]; MAX_TILE_SLOTS],
    src_slots: &[TileSlotSpec; MAX_TILE_SLOTS],
    side: BorderSide,
) {
    let mut any_spill = false;
    'chk: for j in 0..TILE_SIZE {
        if spill_h[j].abs() > 1e-12 || spill_theta[j].abs() > 1e-12 {
            any_spill = true;
            break;
        }
        for k in 0..MAX_TILE_SLOTS {
            if src_slots[k].is_active() && spill_c[k][j].abs() > 1e-12 {
                any_spill = true;
                break 'chk;
            }
        }
    }
    if !any_spill {
        return;
    }
    neighbor.sleeping = false;
    let mut slot_map = [usize::MAX; MAX_TILE_SLOTS];
    let mut protected_mask: u8 = 0;
    for k in 0..MAX_TILE_SLOTS {
        if !src_slots[k].is_active() {
            continue;
        }
        let mut tot = 0.0f32;
        for j in 0..TILE_SIZE {
            tot += spill_c[k][j].abs();
        }
        if tot > 1e-12 {
            let fix_opt = if neighbor.needs_slot_eviction(src_slots[k].pigment_id) {
                fixtures.as_deref_mut().map(|fm| {
                    fm.entry(neighbor_coord)
                        .or_insert_with(|| {
                            let mut tile = SpectralFixtureTile::new_from_paper(paper.base_spectrum);
                            if paper.has_gold_flecks {
                                if let Some((seed, canvas)) = gold_ctx {
                                    let gold = PaperPhysicalSpec::gold_fleck_spectrum();
                                    let x0 = neighbor_coord.tx * (TILE_SIZE as i32);
                                    let y0 = neighbor_coord.ty * (TILE_SIZE as i32);
                                    for ly in 0..TILE_SIZE {
                                        for lx in 0..TILE_SIZE {
                                            let (xm, ym) = canvas.pixel_center_mm(
                                                x0 + lx as i32,
                                                y0 + ly as i32,
                                            );
                                            if crate::spectral_engine::fiber_tensor::gold_fleck_mask_mm(
                                                seed, xm, ym,
                                            ) {
                                                tile.write_pixel_spectrum(
                                                    ly * TILE_SIZE + lx,
                                                    gold,
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                            tile
                        })
                        .as_mut()
                })
            } else {
                None
            };
            let dst_slot =
                neighbor.ensure_pigment_slot_protected(src_slots[k], tot, fix_opt, protected_mask);
            slot_map[k] = dst_slot;
            if dst_slot < MAX_TILE_SLOTS {
                protected_mask |= 1u8 << dst_slot;
            }
        }
    }
    for j in 0..TILE_SIZE {
        let idx = match side {
            BorderSide::West => j * TILE_SIZE,
            BorderSide::East => j * TILE_SIZE + (TILE_SIZE - 1),
            BorderSide::North => j,
            BorderSide::South => (TILE_SIZE - 1) * TILE_SIZE + j,
        };
        neighbor.h_surf[idx] = (neighbor.h_surf[idx] + spill_h[j]).max(0.0);
        neighbor.theta_cap[idx] = (neighbor.theta_cap[idx] + spill_theta[j]).max(0.0);
        let hist_u16 = (neighbor.theta_cap[idx].clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
        if hist_u16 > neighbor.theta_max_hist[idx] {
            neighbor.theta_max_hist[idx] = hist_u16;
        }
        for k in 0..MAX_TILE_SLOTS {
            let dst_k = slot_map[k];
            if dst_k < MAX_TILE_SLOTS && spill_c[k][j] != 0.0 {
                neighbor.c_mobile[dst_k][idx] =
                    (neighbor.c_mobile[dst_k][idx] + spill_c[k][j]).max(0.0);
            }
        }
    }
}

std::thread_local! {
    static PME_TILE_SCRATCH: std::cell::RefCell<Box<TileSimdScratch>> =
        std::cell::RefCell::new(TileSimdScratch::new());
}

/// 在 `68x68` Halo L1 Scratchpad 上执行单个 64×64 瓦片的完整半隐式浅水 + 退化 PME + 4 槽色谱分离步进。
fn step_one_tile_inplace(
    coord: TileCoord,
    tile: &mut SpectralFluidTile,
    tiles: &BTreeMap<TileCoord, Box<SpectralFluidTile>>,
    substrates: &BTreeMap<TileCoord, Box<SubstrateTile>>,
    u: FluidStepUniforms,
) -> TileStepResult {
    PME_TILE_SCRATCH.with(|cell| {
        let mut s_guard = cell.borrow_mut();
        step_one_tile_inplace_with_scratch(coord, tile, tiles, substrates, u, &mut s_guard)
    })
}

fn step_one_tile_inplace_with_scratch(
    coord: TileCoord,
    tile: &mut SpectralFluidTile,
    tiles: &BTreeMap<TileCoord, Box<SpectralFluidTile>>,
    substrates: &BTreeMap<TileCoord, Box<SubstrateTile>>,
    u: FluidStepUniforms,
    s: &mut TileSimdScratch,
) -> TileStepResult {
    // 1. Gather 64x64 主区 + 2px Halo 到 L1 Scratchpad
    let sample_fluid = |tx: i32, ty: i32| -> Option<&SpectralFluidTile> {
        tiles.get(&TileCoord { tx, ty }).map(|b| b.as_ref())
    };
    let sample_sub = |tx: i32, ty: i32| -> Option<&SubstrateTile> {
        substrates.get(&TileCoord { tx, ty }).map(|b| b.as_ref())
    };

    let n_w = sample_fluid(coord.tx - 1, coord.ty);
    let n_e = sample_fluid(coord.tx + 1, coord.ty);
    let n_n = sample_fluid(coord.tx, coord.ty - 1);
    let n_s = sample_fluid(coord.tx, coord.ty + 1);
    let sub_c = sample_sub(coord.tx, coord.ty);
    let sub_w = sample_sub(coord.tx - 1, coord.ty);
    let sub_e = sample_sub(coord.tx + 1, coord.ty);
    let sub_n = sample_sub(coord.tx, coord.ty - 1);
    let sub_s = sample_sub(coord.tx, coord.ty + 1);

    let mut any_h_surf = false;
    let mut any_theta = false;
    let mut wet_y0 = TILE_SIZE;
    let mut wet_y1 = 0usize;
    // 无分支主区 64x64 快速收集
    if let Some(st) = sub_c {
        for ly in 0..TILE_SIZE {
            let hi_row = (ly + HALO_PAD) * HALO_STRIDE + HALO_PAD;
            let ti_row = ly * TILE_SIZE;
            for lx in 0..TILE_SIZE {
                let hi = hi_row + lx;
                let ti = ti_row + lx;
                let h = tile.h_surf[ti];
                let th = tile.theta_cap[ti];
                if h > 1e-8 {
                    any_h_surf = true;
                    if ly < wet_y0 {
                        wet_y0 = ly;
                    }
                    if ly > wet_y1 {
                        wet_y1 = ly;
                    }
                }
                if th > 1e-7 {
                    any_theta = true;
                    if ly < wet_y0 {
                        wet_y0 = ly;
                    }
                    if ly > wet_y1 {
                        wet_y1 = ly;
                    }
                } else if tile.active_mask[ti] != 0 {
                    if ly < wet_y0 {
                        wet_y0 = ly;
                    }
                    if ly > wet_y1 {
                        wet_y1 = ly;
                    }
                }
                s.h_surf[hi] = h;
                s.theta[hi] = th;
                s.theta_tilde[hi] = (th - u.hyst_kappa * tile.theta_hist_at(ti)).max(0.0);
                s.u_x[hi] = tile.u_x[ti];
                s.u_y[hi] = tile.u_y[ti];
                s.clog[hi] = tile.clog_at(ti);
                s.d_xx[hi] = st.d_xx(ti);
                s.d_yy[hi] = st.d_yy(ti);
                s.d_xy[hi] = st.d_xy(ti);
                s.height[hi] = st.height(ti);
            }
        }
    } else {
        for ly in 0..TILE_SIZE {
            let hi_row = (ly + HALO_PAD) * HALO_STRIDE + HALO_PAD;
            let ti_row = ly * TILE_SIZE;
            for lx in 0..TILE_SIZE {
                let hi = hi_row + lx;
                let ti = ti_row + lx;
                let h = tile.h_surf[ti];
                let th = tile.theta_cap[ti];
                if h > 1e-8 {
                    any_h_surf = true;
                    if ly < wet_y0 {
                        wet_y0 = ly;
                    }
                    if ly > wet_y1 {
                        wet_y1 = ly;
                    }
                }
                if th > 1e-7 {
                    any_theta = true;
                    if ly < wet_y0 {
                        wet_y0 = ly;
                    }
                    if ly > wet_y1 {
                        wet_y1 = ly;
                    }
                } else if tile.active_mask[ti] != 0 {
                    if ly < wet_y0 {
                        wet_y0 = ly;
                    }
                    if ly > wet_y1 {
                        wet_y1 = ly;
                    }
                }
                s.h_surf[hi] = h;
                s.theta[hi] = th;
                s.theta_tilde[hi] = (th - u.hyst_kappa * tile.theta_hist_at(ti)).max(0.0);
                s.u_x[hi] = tile.u_x[ti];
                s.u_y[hi] = tile.u_y[ti];
                s.clog[hi] = tile.clog_at(ti);
                s.d_xx[hi] = 1.0;
                s.d_yy[hi] = 1.0;
                s.d_xy[hi] = 0.0;
                s.height[hi] = 0.5;
            }
        }
    }

    // 仅填充 2px 外圈 Halo 边带与四角（总计 528 像素）
    let tile_ref: &SpectralFluidTile = &*tile;
    let mut fill_halo_px = |gx: usize, gy: usize| {
        let lx = gx as i32 - HALO_PAD as i32;
        let ly = gy as i32 - HALO_PAD as i32;
        let hi = gy * HALO_STRIDE + gx;
        let (ft_opt, st_opt, ix, iy) = if lx < 0 && ly >= 0 && ly < TILE_SIZE as i32 {
            (n_w, sub_w, (TILE_SIZE as i32 + lx) as usize, ly as usize)
        } else if lx >= TILE_SIZE as i32 && ly >= 0 && ly < TILE_SIZE as i32 {
            (n_e, sub_e, (lx - TILE_SIZE as i32) as usize, ly as usize)
        } else if ly < 0 && lx >= 0 && lx < TILE_SIZE as i32 {
            (n_n, sub_n, lx as usize, (TILE_SIZE as i32 + ly) as usize)
        } else if ly >= TILE_SIZE as i32 && lx >= 0 && lx < TILE_SIZE as i32 {
            (n_s, sub_s, lx as usize, (ly - TILE_SIZE as i32) as usize)
        } else {
            let clx = lx.clamp(0, TILE_SIZE as i32 - 1) as usize;
            let cly = ly.clamp(0, TILE_SIZE as i32 - 1) as usize;
            (Some(tile_ref), sub_c, clx, cly)
        };
        let ti = iy * TILE_SIZE + ix;
        if let Some(ft) = ft_opt {
            let h = ft.h_surf[ti];
            let th = ft.theta_cap[ti];
            if h > 1e-8 || th > 1e-7 {
                if h > 1e-8 {
                    any_h_surf = true;
                }
                if th > 1e-7 {
                    any_theta = true;
                }
                let cly = ly.clamp(0, TILE_SIZE as i32 - 1) as usize;
                if cly < wet_y0 {
                    wet_y0 = cly;
                }
                if cly > wet_y1 {
                    wet_y1 = cly;
                }
            }
            s.h_surf[hi] = h;
            s.theta[hi] = th;
            s.theta_tilde[hi] = (th - u.hyst_kappa * ft.theta_hist_at(ti)).max(0.0);
            s.u_x[hi] = ft.u_x[ti];
            s.u_y[hi] = ft.u_y[ti];
            s.clog[hi] = ft.clog_at(ti);
        } else {
            let clx = lx.clamp(0, TILE_SIZE as i32 - 1) as usize;
            let cly = ly.clamp(0, TILE_SIZE as i32 - 1) as usize;
            let cti = cly * TILE_SIZE + clx;
            let h = tile_ref.h_surf[cti];
            if h > 1e-8 {
                any_h_surf = true;
            }
            let th = tile_ref.theta_cap[cti];
            if th > 1e-7 {
                any_theta = true;
            }
            s.h_surf[hi] = h;
            s.theta[hi] = th;
            s.theta_tilde[hi] = (th - u.hyst_kappa * tile_ref.theta_hist_at(cti)).max(0.0);
            s.u_x[hi] = 0.0;
            s.u_y[hi] = 0.0;
            s.clog[hi] = tile_ref.clog_at(cti);
        }
        if let Some(st) = st_opt {
            s.d_xx[hi] = st.d_xx(ti);
            s.d_yy[hi] = st.d_yy(ti);
            s.d_xy[hi] = st.d_xy(ti);
            s.height[hi] = st.height(ti);
        } else {
            s.d_xx[hi] = 1.0;
            s.d_yy[hi] = 1.0;
            s.d_xy[hi] = 0.0;
            s.height[hi] = 0.5;
        }
        s.rhs[hi] = 0.0;
    };
    for gy in 0..HALO_PAD {
        for gx in 0..HALO_DIM {
            fill_halo_px(gx, gy);
        }
    }
    for gy in (TILE_SIZE + HALO_PAD)..HALO_DIM {
        for gx in 0..HALO_DIM {
            fill_halo_px(gx, gy);
        }
    }
    for gy in HALO_PAD..(TILE_SIZE + HALO_PAD) {
        for gx in 0..HALO_PAD {
            fill_halo_px(gx, gy);
        }
        for gx in (TILE_SIZE + HALO_PAD)..HALO_DIM {
            fill_halo_px(gx, gy);
        }
    }

    let dt = u.dt_s;
    let inv_dx = u.inv_dx;
    let inv_dx2 = u.inv_dx2;
    let hc = u.h_cap_max_mm.max(1e-4);
    let smooth = u.is_smooth_oracle();
    const H_EPS: f32 = 0.004;

    let pow_lut = pow_one_minus_1p35_lut();
    let exp_lut = exp_neg_lut();
    let mut spill_east_h = [0.0f32; TILE_SIZE];
    let mut spill_west_h = [0.0f32; TILE_SIZE];
    let mut spill_south_h = [0.0f32; TILE_SIZE];
    let mut spill_north_h = [0.0f32; TILE_SIZE];
    let (ay0, ay1) = if smooth {
        (0usize, TILE_SIZE - 1)
    } else if wet_y0 <= wet_y1 {
        (wet_y0.saturating_sub(1), (wet_y1 + 1).min(TILE_SIZE - 1))
    } else {
        (TILE_SIZE, 0usize)
    };

    if any_h_surf {
        let fx_lo = ay0 * (TILE_SIZE + 1);
        let fx_hi = (ay1 + 1) * (TILE_SIZE + 1);
        let fy_lo = ay0 * TILE_SIZE;
        let fy_hi = (ay1 + 2) * TILE_SIZE;
        s.fx_h[fx_lo..fx_hi].fill(0.0);
        s.fy_h[fy_lo..fy_hi].fill(0.0);
        let max_v = 0.45 * u.dx_mm / dt.max(1e-5);
        // 2. 表层自由浅水动量隐式阻尼更新（无条件稳定，绝不因薄水膜刚性爆炸）
        for ly in ay0..=ay1 {
            let gy = ly + HALO_PAD;
            let hi_row = gy * HALO_STRIDE + HALO_PAD;
            let ti_row = ly * TILE_SIZE;
            for lx in 0..TILE_SIZE {
                let hi = hi_row + lx;
                let ti = ti_row + lx;
                let h = s.h_surf[hi];
                if h < 1e-6 {
                    tile.u_x[ti] = 0.0;
                    tile.u_y[ti] = 0.0;
                    continue;
                }
                // 表面张力在水膜厚于纤维微起伏时自动拉平液面，仅在极薄水缘保留生宣纤维有机导流
                let topo_scale = 0.0022 / (1.0 + 35.0 * h);
                let dh_dx = 0.5
                    * inv_dx
                    * ((s.h_surf[hi + 1] + topo_scale * s.height[hi + 1])
                        - (s.h_surf[hi - 1] + topo_scale * s.height[hi - 1]));
                let dh_dy = 0.5
                    * inv_dx
                    * ((s.h_surf[hi + HALO_STRIDE] + topo_scale * s.height[hi + HALO_STRIDE])
                        - (s.h_surf[hi - HALO_STRIDE] + topo_scale * s.height[hi - HALO_STRIDE]));
                let drag = dt * u.nu_drag_0 * (1.0 + 1.5 * s.clog[hi]) / (h * h + H_EPS * H_EPS);
                let inv_denom = 1.0 / (1.0 + drag);
                let ux = ((s.u_x[hi] - dt * u.g_eff * dh_dx) * inv_denom).clamp(-max_v, max_v);
                let uy = ((s.u_y[hi] - dt * u.g_eff * dh_dy) * inv_denom).clamp(-max_v, max_v);
                tile.u_x[ti] = ux;
                tile.u_y[ti] = uy;
                s.u_x[hi] = ux;
                s.u_y[hi] = uy;
            }
        }

        // 3. 保正上风有限体积法更新表层水深 h_surf（仅通过界面通量更新，严格守恒）
        for ly in ay0..=ay1 {
            let gy = ly + HALO_PAD;
            for lx in 0..=TILE_SIZE {
                let gx = lx + HALO_PAD;
                let hi_r = gy * HALO_STRIDE + gx;
                let hi_l = hi_r - 1;
                if s.h_surf[hi_l] <= 1e-8 && s.h_surf[hi_r] <= 1e-8 {
                    continue;
                }
                let u_face = 0.5 * (s.u_x[hi_l] + s.u_x[hi_r]);
                let h_up = if u_face >= 0.0 {
                    s.h_surf[hi_l]
                } else {
                    s.h_surf[hi_r]
                };
                let mut flux = u_face * h_up * dt * inv_dx;
                if flux > 0.0 {
                    flux = flux.min(0.45 * s.h_surf[hi_l]);
                } else {
                    flux = -(-flux).min(0.45 * s.h_surf[hi_r]);
                }
                if (lx == 0 && n_w.is_none()) || (lx == TILE_SIZE && n_e.is_none()) {
                    flux = 0.0;
                }
                s.fx_h[ly * (TILE_SIZE + 1) + lx] = flux;
            }
        }
        for ly in ay0..=(ay1 + 1) {
            let gy = ly + HALO_PAD;
            for lx in 0..TILE_SIZE {
                let gx = lx + HALO_PAD;
                let hi_d = gy * HALO_STRIDE + gx;
                let hi_u = hi_d - HALO_STRIDE;
                if s.h_surf[hi_u] <= 1e-8 && s.h_surf[hi_d] <= 1e-8 {
                    continue;
                }
                let v_face = 0.5 * (s.u_y[hi_u] + s.u_y[hi_d]);
                let h_up = if v_face >= 0.0 {
                    s.h_surf[hi_u]
                } else {
                    s.h_surf[hi_d]
                };
                let mut flux = v_face * h_up * dt * inv_dx;
                if flux > 0.0 {
                    flux = flux.min(0.45 * s.h_surf[hi_u]);
                } else {
                    flux = -(-flux).min(0.45 * s.h_surf[hi_d]);
                }
                if (ly == 0 && n_n.is_none()) || (ly == TILE_SIZE && n_s.is_none()) {
                    flux = 0.0;
                }
                s.fy_h[ly * TILE_SIZE + lx] = flux;
            }
        }

        if ay0 > 0 {
            let hi_row = (ay0 - 1 + HALO_PAD) * HALO_STRIDE + HALO_PAD;
            s.rhs[hi_row..(hi_row + TILE_SIZE)].fill(0.0);
            s.theta_next[hi_row..(hi_row + TILE_SIZE)].fill(0.0);
        }
        if ay1 + 1 < TILE_SIZE {
            let hi_row = (ay1 + 1 + HALO_PAD) * HALO_STRIDE + HALO_PAD;
            s.rhs[hi_row..(hi_row + TILE_SIZE)].fill(0.0);
            s.theta_next[hi_row..(hi_row + TILE_SIZE)].fill(0.0);
        }
        let inv_hc = 1.0 / hc;
        let evap_dt = u.evap_base_mm_s * 1.4 * dt;
        for ly in ay0..=ay1 {
            let hi_row = (ly + HALO_PAD) * HALO_STRIDE + HALO_PAD;
            let ti_row = ly * TILE_SIZE;
            let fx_row = ly * (TILE_SIZE + 1);
            let fy_row = ly * TILE_SIZE;
            for lx in 0..TILE_SIZE {
                let hi = hi_row + lx;
                let ti = ti_row + lx;
                let f_w = s.fx_h[fx_row + lx];
                let f_e = s.fx_h[fx_row + lx + 1];
                let f_n = s.fy_h[fy_row + lx];
                let f_s = s.fy_h[fy_row + TILE_SIZE + lx];
                let net_x = (if lx == 0 { f_w.min(0.0) } else { f_w })
                    - (if lx == TILE_SIZE - 1 {
                        f_e.max(0.0)
                    } else {
                        f_e
                    });
                let net_y = (if ly == 0 { f_n.min(0.0) } else { f_n })
                    - (if ly == TILE_SIZE - 1 {
                        f_s.max(0.0)
                    } else {
                        f_s
                    });
                let h = (s.h_surf[hi] + net_x + net_y).max(0.0);
                let th = s.theta[hi];
                let open = (1.0 - s.clog[hi]).max(0.0);
                let room_mm = ((1.0 - th).max(0.0)) * hc;
                let infil = if h > 1e-7 && room_mm > 1e-7 {
                    let rate = u.k_vert_mm_s
                        * open
                        * (h / (h + 0.012))
                        * pow_one_minus_1p35_fast(pow_lut, th);
                    (rate * dt).min(h).min(room_mm)
                } else {
                    0.0
                };
                let evap_s = evap_dt.min((h - infil).max(0.0));
                tile.h_surf[ti] = (h - infil - evap_s).max(0.0);
                let th_after_infil = th + infil * inv_hc;
                s.rhs[hi] = th_after_infil;
                s.theta_next[hi] = th_after_infil;
            }
            spill_west_h[ly] = (-s.fx_h[fx_row]).max(0.0);
            spill_east_h[ly] = s.fx_h[fx_row + TILE_SIZE].max(0.0);
        }
        for lx in 0..TILE_SIZE {
            spill_north_h[lx] = if ay0 == 0 {
                (-s.fy_h[lx]).max(0.0)
            } else {
                0.0
            };
            spill_south_h[lx] = if ay1 == TILE_SIZE - 1 {
                s.fy_h[TILE_SIZE * TILE_SIZE + lx].max(0.0)
            } else {
                0.0
            };
        }
    } else {
        tile.u_x.fill(0.0);
        tile.u_y.fill(0.0);
        for ly in 0..TILE_SIZE {
            let hi_row = (ly + HALO_PAD) * HALO_STRIDE + HALO_PAD;
            for lx in 0..TILE_SIZE {
                let hi = hi_row + lx;
                let th = s.theta[hi];
                s.rhs[hi] = th;
                s.theta_next[hi] = th;
            }
        }
    }

    // 5. 纸内孔隙退化 PME 半隐式 M-矩阵求解（2 级瓦片多重网格 64x64 <-> 16x16）
    // 预计算各边界面冻结非线性导水系数 A_x, A_y >= 0
    let diff_scale = u.d0_cap_mm2_s * dt * inv_dx2;
    let mut any_face_active = false;

    if diff_scale > 0.0 && (any_theta || smooth) && ay0 <= ay1 {
        let ax_lo = ay0 * (TILE_SIZE + 1);
        let ax_hi = (ay1 + 1) * (TILE_SIZE + 1);
        let ay_lo = ay0 * TILE_SIZE;
        let ay_hi = (ay1 + 2) * TILE_SIZE;
        s.ax_face[ax_lo..ax_hi].fill(0.0);
        s.ay_face[ay_lo..ay_hi].fill(0.0);
        for ly in ay0..=ay1 {
            let gy = ly + HALO_PAD;
            for lx in 0..=TILE_SIZE {
                let gx = lx + HALO_PAD;
                let hi_r = gy * HALO_STRIDE + gx;
                let hi_l = hi_r - 1;
                let th_avg = 0.5 * (s.theta[hi_l] + s.theta[hi_r]);
                if !smooth && th_avg <= 1e-7 {
                    continue;
                }
                if (lx == 0 && n_w.is_none()) || (lx == TILE_SIZE && n_e.is_none()) {
                    continue;
                }
                let mob = pme_mobility(th_avg, u.pme_exponent_m, smooth);
                let open = 1.0 - 0.5 * (s.clog[hi_l] + s.clog[hi_r]);
                let dxx = 0.5 * (s.d_xx[hi_l] + s.d_xx[hi_r]);
                let a = (diff_scale * open.max(0.0) * mob * dxx).max(0.0);
                if a > 0.0 {
                    s.ax_face[ly * (TILE_SIZE + 1) + lx] = a;
                    any_face_active = true;
                }
            }
        }
        for ly in ay0..=(ay1 + 1) {
            let gy = ly + HALO_PAD;
            for lx in 0..TILE_SIZE {
                let gx = lx + HALO_PAD;
                let hi_d = gy * HALO_STRIDE + gx;
                let hi_u = hi_d - HALO_STRIDE;
                let th_avg = 0.5 * (s.theta[hi_u] + s.theta[hi_d]);
                if !smooth && th_avg <= 1e-7 {
                    continue;
                }
                if (ly == 0 && n_n.is_none()) || (ly == TILE_SIZE && n_s.is_none()) {
                    continue;
                }
                let mob = pme_mobility(th_avg, u.pme_exponent_m, smooth);
                let open = 1.0 - 0.5 * (s.clog[hi_u] + s.clog[hi_d]);
                let dyy = 0.5 * (s.d_yy[hi_u] + s.d_yy[hi_d]);
                let a = (diff_scale * open.max(0.0) * mob * dyy).max(0.0);
                if a > 0.0 {
                    s.ay_face[ly * TILE_SIZE + lx] = a;
                    any_face_active = true;
                }
            }
        }
    }

    // 5a. 细网格前光滑（2 次红黑 Gauss-Seidel，M-矩阵严格对角占优）
    let smooth_fine = |s: &mut TileSimdScratch| {
        for parity in 0..2 {
            for ly in ay0..=ay1 {
                let gy = ly + HALO_PAD;
                let lx_start = (ly + parity) & 1;
                let mut lx = lx_start;
                let ax_row = ly * (TILE_SIZE + 1);
                let ay_row = ly * TILE_SIZE;
                while lx < TILE_SIZE {
                    let gx = lx + HALO_PAD;
                    let hi = gy * HALO_STRIDE + gx;
                    let aw = s.ax_face[ax_row + lx];
                    let ae = s.ax_face[ax_row + lx + 1];
                    let an = s.ay_face[ay_row + lx];
                    let as_ = s.ay_face[ay_row + TILE_SIZE + lx];
                    let a_sum = aw + ae + an + as_;
                    if a_sum == 0.0 {
                        s.theta_next[hi] = s.rhs[hi].max(0.0);
                        lx += 2;
                        continue;
                    }
                    let diag = 1.0 + a_sum;
                    let sum_n = aw * s.theta_next[hi - 1]
                        + ae * s.theta_next[hi + 1]
                        + an * s.theta_next[hi - HALO_STRIDE]
                        + as_ * s.theta_next[hi + HALO_STRIDE];
                    s.theta_next[hi] = ((s.rhs[hi] + sum_n) / diag).max(0.0);
                    lx += 2;
                }
            }
        }
    };

    // 始终拷贝 Halo 到 theta_next，避免 !any_face_active 时 Deegan 蒸发读到线程局部旧残值
    for gy in 0..HALO_PAD {
        for gx in 0..HALO_DIM {
            let hi = gy * HALO_STRIDE + gx;
            s.theta_next[hi] = s.theta[hi];
        }
    }
    for gy in (TILE_SIZE + HALO_PAD)..HALO_DIM {
        for gx in 0..HALO_DIM {
            let hi = gy * HALO_STRIDE + gx;
            s.theta_next[hi] = s.theta[hi];
        }
    }
    for gy in HALO_PAD..(TILE_SIZE + HALO_PAD) {
        for gx in 0..HALO_PAD {
            let hi = gy * HALO_STRIDE + gx;
            s.theta_next[hi] = s.theta[hi];
        }
        for gx in (TILE_SIZE + HALO_PAD)..HALO_DIM {
            let hi = gy * HALO_STRIDE + gx;
            s.theta_next[hi] = s.theta[hi];
        }
    }
    if any_face_active {
        smooth_fine(s);
        smooth_fine(s);

        // 5b. 2 级瓦片多重网格粗网格修正（16×16 粗网格，4 次松弛打通长距离水势）
        let cy0 = ay0 >> 2;
        let cy1 = ay1 >> 2;
        s.coarse_rhs.fill(0.0);
        s.coarse_theta.fill(0.0);
        for cy in cy0..=cy1 {
            for cx in 0..16 {
                let mut sum_r = 0.0f32;
                for dy in 0..4 {
                    let ly = cy * 4 + dy;
                    if ly < ay0 || ly > ay1 {
                        continue;
                    }
                    let gy = ly + HALO_PAD;
                    let ax_row = ly * (TILE_SIZE + 1);
                    let ay_row = ly * TILE_SIZE;
                    for dx in 0..4 {
                        let lx = cx * 4 + dx;
                        let gx = lx + HALO_PAD;
                        let hi = gy * HALO_STRIDE + gx;
                        let aw = s.ax_face[ax_row + lx];
                        let ae = s.ax_face[ax_row + lx + 1];
                        let an = s.ay_face[ay_row + lx];
                        let as_ = s.ay_face[ay_row + TILE_SIZE + lx];
                        let res = s.rhs[hi]
                            - ((1.0 + aw + ae + an + as_) * s.theta_next[hi]
                                - aw * s.theta_next[hi - 1]
                                - ae * s.theta_next[hi + 1]
                                - an * s.theta_next[hi - HALO_STRIDE]
                                - as_ * s.theta_next[hi + HALO_STRIDE]);
                        sum_r += res;
                    }
                }
                s.coarse_rhs[cy * 16 + cx] = sum_r * 0.0625;
                s.coarse_theta[cy * 16 + cx] = 0.0;
            }
        }
        let coarse_a = (diff_scale * 0.0625).min(0.8);
        for _ in 0..4 {
            for cy in 0..16 {
                for cx in 0..16 {
                    let ci = cy * 16 + cx;
                    let mut sum_n = 0.0f32;
                    let mut cnt = 0.0f32;
                    if cx > 0 {
                        sum_n += s.coarse_theta[ci - 1];
                        cnt += 1.0;
                    }
                    if cx + 1 < 16 {
                        sum_n += s.coarse_theta[ci + 1];
                        cnt += 1.0;
                    }
                    if cy > 0 {
                        sum_n += s.coarse_theta[ci - 16];
                        cnt += 1.0;
                    }
                    if cy + 1 < 16 {
                        sum_n += s.coarse_theta[ci + 16];
                        cnt += 1.0;
                    }
                    s.coarse_theta[ci] =
                        (s.coarse_rhs[ci] + coarse_a * sum_n) / (1.0 + cnt * coarse_a);
                }
            }
        }
        for cy in 0..16 {
            for cx in 0..16 {
                let corr = s.coarse_theta[cy * 16 + cx];
                if corr.abs() < 1e-8 {
                    continue;
                }
                for dy in 0..4 {
                    let ly = cy * 4 + dy;
                    if ly < ay0 || ly > ay1 {
                        continue;
                    }
                    let gy = ly + HALO_PAD;
                    for dx in 0..4 {
                        let gx = cx * 4 + dx + HALO_PAD;
                        let hi = gy * HALO_STRIDE + gx;
                        s.theta_next[hi] = (s.theta_next[hi] + 0.5 * corr).max(0.0);
                    }
                }
            }
        }
        // 后光滑
        smooth_fine(s);
        smooth_fine(s);
    }

    // 6. 用收敛后的 theta_next 计算严格守恒的孔隙边界面通量（含滞后与 D_xy 斜率限制）
    let mut spill_east_theta = [0.0f32; TILE_SIZE];
    let mut spill_west_theta = [0.0f32; TILE_SIZE];
    let mut spill_south_theta = [0.0f32; TILE_SIZE];
    let mut spill_north_theta = [0.0f32; TILE_SIZE];

    if any_face_active {
        let fx_lo = ay0 * (TILE_SIZE + 1);
        let fx_hi = (ay1 + 1) * (TILE_SIZE + 1);
        let fy_lo = ay0 * TILE_SIZE;
        let fy_hi = (ay1 + 2) * TILE_SIZE;
        s.fx_th[fx_lo..fx_hi].fill(0.0);
        s.fy_th[fy_lo..fy_hi].fill(0.0);
        for ly in ay0..=ay1 {
            let gy = ly + HALO_PAD;
            let fx_row = ly * (TILE_SIZE + 1);
            for lx in 0..=TILE_SIZE {
                let a = s.ax_face[fx_row + lx];
                if a == 0.0 {
                    continue;
                }
                let gx = lx + HALO_PAD;
                let hi_r = gy * HALO_STRIDE + gx;
                let hi_l = hi_r - 1;
                let dxy = 0.5 * (s.d_xy[hi_l] + s.d_xy[hi_r]);
                let pot_l = (s.theta_next[hi_l]
                    - u.hyst_kappa * (s.theta[hi_l] - s.theta_tilde[hi_l]).max(0.0))
                .max(0.0);
                let pot_r = (s.theta_next[hi_r]
                    - u.hyst_kappa * (s.theta[hi_r] - s.theta_tilde[hi_r]).max(0.0))
                .max(0.0);
                let dth_dy_l =
                    0.5 * (s.theta_next[hi_l + HALO_STRIDE] - s.theta_next[hi_l - HALO_STRIDE]);
                let dth_dy_r =
                    0.5 * (s.theta_next[hi_r + HALO_STRIDE] - s.theta_next[hi_r - HALO_STRIDE]);
                let dth_dy = minmod(dth_dy_l, dth_dy_r);
                let mut flux = a * ((pot_l - pot_r) - 0.35 * dxy * dth_dy);
                if flux > 0.0 {
                    flux = flux.min(0.45 * s.rhs[hi_l]);
                } else {
                    flux = -(-flux).min(0.45 * s.rhs[hi_r]);
                }
                s.fx_th[fx_row + lx] = flux;
            }
        }
        for ly in ay0..=(ay1 + 1) {
            let gy = ly + HALO_PAD;
            let fy_row = ly * TILE_SIZE;
            for lx in 0..TILE_SIZE {
                let a = s.ay_face[fy_row + lx];
                if a == 0.0 {
                    continue;
                }
                let gx = lx + HALO_PAD;
                let hi_d = gy * HALO_STRIDE + gx;
                let hi_u = hi_d - HALO_STRIDE;
                let dxy = 0.5 * (s.d_xy[hi_u] + s.d_xy[hi_d]);
                let pot_u = (s.theta_next[hi_u]
                    - u.hyst_kappa * (s.theta[hi_u] - s.theta_tilde[hi_u]).max(0.0))
                .max(0.0);
                let pot_d = (s.theta_next[hi_d]
                    - u.hyst_kappa * (s.theta[hi_d] - s.theta_tilde[hi_d]).max(0.0))
                .max(0.0);
                let dth_dx_u = 0.5 * (s.theta_next[hi_u + 1] - s.theta_next[hi_u - 1]);
                let dth_dx_d = 0.5 * (s.theta_next[hi_d + 1] - s.theta_next[hi_d - 1]);
                let dth_dx = minmod(dth_dx_u, dth_dx_d);
                let mut flux = a * ((pot_u - pot_d) - 0.35 * dxy * dth_dx);
                if flux > 0.0 {
                    flux = flux.min(0.45 * s.rhs[hi_u]);
                } else {
                    flux = -(-flux).min(0.45 * s.rhs[hi_d]);
                }
                s.fy_th[fy_row + lx] = flux;
            }
        }
    }

    if ay0 <= ay1 {
        for ly in ay0..=ay1 {
            let gy = ly + HALO_PAD;
            let fx_row = ly * (TILE_SIZE + 1);
            let fy_row = ly * TILE_SIZE;
            for lx in 0..TILE_SIZE {
                let gx = lx + HALO_PAD;
                let hi = gy * HALO_STRIDE + gx;
                let ti = fy_row + lx;
                let (f_w, f_e, f_n, f_s) = if any_face_active {
                    (
                        s.fx_th[fx_row + lx],
                        s.fx_th[fx_row + lx + 1],
                        s.fy_th[fy_row + lx],
                        s.fy_th[fy_row + TILE_SIZE + lx],
                    )
                } else {
                    (0.0, 0.0, 0.0, 0.0)
                };
                let net_x = (if lx == 0 { f_w.min(0.0) } else { f_w })
                    - (if lx == TILE_SIZE - 1 {
                        f_e.max(0.0)
                    } else {
                        f_e
                    });
                let net_y = (if ly == 0 { f_n.min(0.0) } else { f_n })
                    - (if ly == TILE_SIZE - 1 {
                        f_s.max(0.0)
                    } else {
                        f_s
                    });
                let mut th_new = (s.rhs[hi] + net_x + net_y).max(0.0);

                // 记录局部毛细流速与径向膨胀通量速率（供 4 槽色谱分离与冲墨再悬浮使用）
                s.vcap_x[hi] = 0.5 * (f_w.abs() + f_e.abs()) * u.dx_mm / dt.max(1e-5);
                s.vcap_y[hi] = 0.5 * (f_n.abs() + f_s.abs()) * u.dx_mm / dt.max(1e-5);

                // Deegan 接触线楔形蒸发（驱动真实咖啡环边缘聚集）
                if u.evap_base_mm_s > 0.0 && th_new > 1e-6 {
                    let gx_th = 0.5 * (s.theta_next[hi + 1] - s.theta_next[hi - 1]);
                    let gy_th =
                        0.5 * (s.theta_next[hi + HALO_STRIDE] - s.theta_next[hi - HALO_STRIDE]);
                    let grad_mag = (gx_th * gx_th + gy_th * gy_th).sqrt();
                    let evap_mm = (u.evap_base_mm_s + u.evap_rim_boost * grad_mag)
                        * (th_new / (th_new + 0.02))
                        * dt;
                    th_new = (th_new - evap_mm / hc).max(0.0);
                }

                tile.theta_cap[ti] = th_new;
                let hist_u16 = (th_new.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
                if hist_u16 > tile.theta_max_hist[ti] {
                    tile.theta_max_hist[ti] = hist_u16;
                }
                if tile.h_surf[ti] + hc * th_new > 1e-5 {
                    let age_inc = (dt * 100.0).round().max(1.0) as u16;
                    tile.wet_age_ds[ti] = tile.wet_age_ds[ti].saturating_add(age_inc);
                    tile.active_mask[ti] = 1;
                } else {
                    tile.active_mask[ti] = 0;
                }
            }
            if any_face_active {
                spill_west_theta[ly] = (-s.fx_th[fx_row]).max(0.0);
                spill_east_theta[ly] = s.fx_th[fx_row + TILE_SIZE].max(0.0);
            }
        }
        if any_face_active {
            if ay0 == 0 {
                for lx in 0..TILE_SIZE {
                    spill_north_theta[lx] = (-s.fy_th[lx]).max(0.0);
                }
            }
            if ay1 == TILE_SIZE - 1 {
                for lx in 0..TILE_SIZE {
                    spill_south_theta[lx] = s.fy_th[TILE_SIZE * TILE_SIZE + lx].max(0.0);
                }
            }
        }
    }

    // 7. 4 槽尺寸选择性色谱分离输运 + 纸谷析粒沉降 + 清水冲墨再悬浮（严格质量守恒）
    let mut spill_east_c = [[0.0f32; TILE_SIZE]; MAX_TILE_SLOTS];
    let mut spill_west_c = [[0.0f32; TILE_SIZE]; MAX_TILE_SLOTS];
    let mut spill_south_c = [[0.0f32; TILE_SIZE]; MAX_TILE_SLOTS];
    let mut spill_north_c = [[0.0f32; TILE_SIZE]; MAX_TILE_SLOTS];

    for k in 0..MAX_TILE_SLOTS {
        if !tile.slots[k].is_active() {
            continue;
        }
        let spec = tile.slots[k];
        // Gather 槽 k 悬浮相到 L1 Scratchpad（按 pigment_id 匹配邻居同颜料槽）
        let find_neighbor_slot = |nt: Option<&SpectralFluidTile>| -> Option<usize> {
            let nt = nt?;
            (0..MAX_TILE_SLOTS)
                .find(|&nk| nt.slots[nk].is_active() && nt.slots[nk].pigment_id == spec.pigment_id)
        };
        let nw_k = find_neighbor_slot(n_w);
        let ne_k = find_neighbor_slot(n_e);
        let nn_k = find_neighbor_slot(n_n);
        let ns_k = find_neighbor_slot(n_s);

        s.c_mob.fill(0.0);
        let mut c_y0 = TILE_SIZE;
        let mut c_y1 = 0usize;
        for ly in 0..TILE_SIZE {
            let hi_row = (ly + HALO_PAD) * HALO_STRIDE + HALO_PAD;
            let ti_row = ly * TILE_SIZE;
            let src_row = &tile.c_mobile[k][ti_row..(ti_row + TILE_SIZE)];
            s.c_mob[hi_row..(hi_row + TILE_SIZE)].copy_from_slice(src_row);
            for &v in src_row {
                if v > 0.0 {
                    if ly < c_y0 {
                        c_y0 = ly;
                    }
                    if ly > c_y1 {
                        c_y1 = ly;
                    }
                    break;
                }
            }
        }
        if let (Some(ft), Some(nk)) = (n_w, nw_k) {
            for ly in 0..TILE_SIZE {
                let hi_row = (ly + HALO_PAD) * HALO_STRIDE;
                let ti_row = ly * TILE_SIZE + (TILE_SIZE - HALO_PAD);
                for d in 0..HALO_PAD {
                    let v = ft.c_mobile[nk][ti_row + d];
                    s.c_mob[hi_row + d] = v;
                    if v > 0.0 {
                        if ly < c_y0 {
                            c_y0 = ly;
                        }
                        if ly > c_y1 {
                            c_y1 = ly;
                        }
                    }
                }
            }
        }
        if let (Some(ft), Some(nk)) = (n_e, ne_k) {
            for ly in 0..TILE_SIZE {
                let hi_row = (ly + HALO_PAD) * HALO_STRIDE + HALO_PAD + TILE_SIZE;
                let ti_row = ly * TILE_SIZE;
                for d in 0..HALO_PAD {
                    let v = ft.c_mobile[nk][ti_row + d];
                    s.c_mob[hi_row + d] = v;
                    if v > 0.0 {
                        if ly < c_y0 {
                            c_y0 = ly;
                        }
                        if ly > c_y1 {
                            c_y1 = ly;
                        }
                    }
                }
            }
        }
        if let (Some(ft), Some(nk)) = (n_n, nn_k) {
            for d in 0..HALO_PAD {
                let hi_row = d * HALO_STRIDE + HALO_PAD;
                let ti_row = (TILE_SIZE - HALO_PAD + d) * TILE_SIZE;
                let src_row = &ft.c_mobile[nk][ti_row..(ti_row + TILE_SIZE)];
                s.c_mob[hi_row..(hi_row + TILE_SIZE)].copy_from_slice(src_row);
                for &v in src_row {
                    if v > 0.0 {
                        c_y0 = 0;
                        break;
                    }
                }
            }
        }
        if let (Some(ft), Some(nk)) = (n_s, ns_k) {
            for d in 0..HALO_PAD {
                let hi_row = (HALO_PAD + TILE_SIZE + d) * HALO_STRIDE + HALO_PAD;
                let ti_row = d * TILE_SIZE;
                let src_row = &ft.c_mobile[nk][ti_row..(ti_row + TILE_SIZE)];
                s.c_mob[hi_row..(hi_row + TILE_SIZE)].copy_from_slice(src_row);
                for &v in src_row {
                    if v > 0.0 {
                        if c_y0 == TILE_SIZE {
                            c_y0 = TILE_SIZE - 1;
                        }
                        c_y1 = TILE_SIZE - 1;
                        break;
                    }
                }
            }
        }

        let any_c_mob = c_y0 <= c_y1;
        let (cy_lo, cy_hi) = if any_c_mob {
            (c_y0.saturating_sub(1), (c_y1 + 1).min(TILE_SIZE - 1))
        } else {
            (TILE_SIZE, 0usize)
        };

        // 用与水层完全同源的边界面水通量驱动颜料传输（杜绝干地飞墨 + 实现孔喉筛分色谱分离）
        if any_c_mob {
            s.fx_c[(cy_lo * (TILE_SIZE + 1))..((cy_hi + 1) * (TILE_SIZE + 1))].fill(0.0);
            s.fy_c[(cy_lo * TILE_SIZE)..((cy_hi + 2) * TILE_SIZE)].fill(0.0);

            for ly in cy_lo..=cy_hi {
                let gy = ly + HALO_PAD;
                for lx in 0..=TILE_SIZE {
                    let gx = lx + HALO_PAD;
                    let hi_r = gy * HALO_STRIDE + gx;
                    let hi_l = hi_r - 1;
                    if s.c_mob[hi_l] == 0.0 && s.c_mob[hi_r] == 0.0 {
                        continue;
                    }
                    let fh = if any_h_surf && ly >= ay0 && ly <= ay1 {
                        s.fx_h[ly * (TILE_SIZE + 1) + lx]
                    } else {
                        0.0
                    };
                    let fth = if any_face_active && ly >= ay0 && ly <= ay1 {
                        s.fx_th[ly * (TILE_SIZE + 1) + lx]
                    } else {
                        0.0
                    };

                    let w_l = s.h_surf[hi_l] + hc * s.theta[hi_l];
                    let w_r = s.h_surf[hi_r] + hc * s.theta[hi_r];

                    // 有效传输水通量：表层水乘以 surf_mobility，孔隙毛细水乘以 pore_pass_alpha
                    let eff_flux = spec.surf_mobility * fh + spec.pore_pass_alpha * (hc * fth);
                    let mut fc = if eff_flux > 0.0 && w_l > 1e-6 {
                        let frac = (eff_flux / w_l).clamp(0.0, 0.45);
                        s.c_mob[hi_l] * frac
                    } else if eff_flux < 0.0 && w_r > 1e-6 {
                        let frac = (-eff_flux / w_r).clamp(0.0, 0.45);
                        -s.c_mob[hi_r] * frac
                    } else {
                        0.0
                    };
                    // 微观布朗扩散 + 湿膜自由晕融（破墨：仅在两侧均湿且存在显著浓度阶跃时打开表层水膜扩散）
                    if w_l > 1e-5
                        && w_r > 1e-5
                        && (spec.diffusivity_mm2_s > 0.0 || spec.surf_mobility > 0.0)
                    {
                        let h_min = s.h_surf[hi_l].min(s.h_surf[hi_r]);
                        let c_l = s.c_mob[hi_l];
                        let c_r = s.c_mob[hi_r];
                        let c_max = c_l.max(c_r);
                        let contrast = if c_max > 1e-4 {
                            (c_max - c_l.min(c_r)) / c_max
                        } else {
                            0.0
                        };
                        let pomo_gate = ((contrast - 0.50) / 0.35).clamp(0.0, 1.0);
                        let wet_film_fac = ((h_min - 0.015) / 0.025).clamp(0.0, 1.0) * pomo_gate;
                        let eff_pass = spec.pore_pass_alpha
                            + wet_film_fac * (spec.surf_mobility - spec.pore_pass_alpha).max(0.0);
                        let d_coef = (spec.diffusivity_mm2_s * eff_pass * dt * inv_dx2
                            + 0.14 * spec.surf_mobility * wet_film_fac * dt * inv_dx2)
                            .min(0.16);
                        fc += d_coef * (c_l - c_r);
                    }
                    if fc > 0.0 {
                        fc = fc.min(0.45 * s.c_mob[hi_l]);
                    } else {
                        fc = -(-fc).min(0.45 * s.c_mob[hi_r]);
                    }
                    if lx == 0 && n_w.is_none() {
                        fc = 0.0;
                    }
                    if lx == TILE_SIZE && n_e.is_none() {
                        fc = 0.0;
                    }
                    s.fx_c[ly * (TILE_SIZE + 1) + lx] = fc;
                }
            }
            for ly in cy_lo..=(cy_hi + 1) {
                let gy = ly + HALO_PAD;
                for lx in 0..TILE_SIZE {
                    let gx = lx + HALO_PAD;
                    let hi_d = gy * HALO_STRIDE + gx;
                    let hi_u = hi_d - HALO_STRIDE;
                    if s.c_mob[hi_u] == 0.0 && s.c_mob[hi_d] == 0.0 {
                        continue;
                    }
                    let fh = if any_h_surf && ly >= ay0 && ly <= ay1 + 1 {
                        s.fy_h[ly * TILE_SIZE + lx]
                    } else {
                        0.0
                    };
                    let fth = if any_face_active && ly >= ay0 && ly <= ay1 + 1 {
                        s.fy_th[ly * TILE_SIZE + lx]
                    } else {
                        0.0
                    };

                    let w_u = s.h_surf[hi_u] + hc * s.theta[hi_u];
                    let w_d = s.h_surf[hi_d] + hc * s.theta[hi_d];
                    let eff_flux = spec.surf_mobility * fh + spec.pore_pass_alpha * (hc * fth);
                    let mut fc = if eff_flux > 0.0 && w_u > 1e-6 {
                        let frac = (eff_flux / w_u).clamp(0.0, 0.45);
                        s.c_mob[hi_u] * frac
                    } else if eff_flux < 0.0 && w_d > 1e-6 {
                        let frac = (-eff_flux / w_d).clamp(0.0, 0.45);
                        -s.c_mob[hi_d] * frac
                    } else {
                        0.0
                    };
                    if w_u > 1e-5
                        && w_d > 1e-5
                        && (spec.diffusivity_mm2_s > 0.0 || spec.surf_mobility > 0.0)
                    {
                        let h_min = s.h_surf[hi_u].min(s.h_surf[hi_d]);
                        let c_u = s.c_mob[hi_u];
                        let c_d = s.c_mob[hi_d];
                        let c_max = c_u.max(c_d);
                        let contrast = if c_max > 1e-4 {
                            (c_max - c_u.min(c_d)) / c_max
                        } else {
                            0.0
                        };
                        let pomo_gate = ((contrast - 0.50) / 0.35).clamp(0.0, 1.0);
                        let wet_film_fac = ((h_min - 0.015) / 0.025).clamp(0.0, 1.0) * pomo_gate;
                        let eff_pass = spec.pore_pass_alpha
                            + wet_film_fac * (spec.surf_mobility - spec.pore_pass_alpha).max(0.0);
                        let d_coef = (spec.diffusivity_mm2_s * eff_pass * dt * inv_dx2
                            + 0.14 * spec.surf_mobility * wet_film_fac * dt * inv_dx2)
                            .min(0.16);
                        fc += d_coef * (c_u - c_d);
                    }
                    if fc > 0.0 {
                        fc = fc.min(0.45 * s.c_mob[hi_u]);
                    } else {
                        fc = -(-fc).min(0.45 * s.c_mob[hi_d]);
                    }
                    if ly == 0 && n_n.is_none() {
                        fc = 0.0;
                    }
                    if ly == TILE_SIZE && n_s.is_none() {
                        fc = 0.0;
                    }
                    s.fy_c[ly * TILE_SIZE + lx] = fc;
                }
            }
        }

        // 悬浮相更新 + 纸谷析粒指数沉降 + 清水冲墨剪切再悬浮（仅遍历含流动颜料或含水行）
        let upd_y0 = if any_c_mob && ay0 <= ay1 {
            cy_lo.min(ay0)
        } else if any_c_mob {
            cy_lo
        } else {
            ay0
        };
        let upd_y1 = if any_c_mob && ay0 <= ay1 {
            cy_hi.max(ay1)
        } else if any_c_mob {
            cy_hi
        } else {
            ay1
        };
        if upd_y0 <= upd_y1 {
            for ly in upd_y0..=upd_y1 {
                let gy = ly + HALO_PAD;
                let in_c = any_c_mob && ly >= cy_lo && ly <= cy_hi;
                let fx_row = ly * (TILE_SIZE + 1);
                let fy_row = ly * TILE_SIZE;
                for lx in 0..TILE_SIZE {
                    let gx = lx + HALO_PAD;
                    let hi = gy * HALO_STRIDE + gx;
                    let ti = fy_row + lx;
                    let (f_w, f_e, f_n, f_s) = if in_c {
                        (
                            s.fx_c[fx_row + lx],
                            s.fx_c[fx_row + lx + 1],
                            s.fy_c[fy_row + lx],
                            s.fy_c[fy_row + TILE_SIZE + lx],
                        )
                    } else {
                        (0.0, 0.0, 0.0, 0.0)
                    };
                    let net_x = (if lx == 0 { f_w.min(0.0) } else { f_w })
                        - (if lx == TILE_SIZE - 1 {
                            f_e.max(0.0)
                        } else {
                            f_e
                        });
                    let net_y = (if ly == 0 { f_n.min(0.0) } else { f_n })
                        - (if ly == TILE_SIZE - 1 {
                            f_s.max(0.0)
                        } else {
                            f_s
                        });

                    let mut mob = (s.c_mob[hi] + net_x + net_y).max(0.0);
                    let mut pin = tile.c_pinned[k][ti];
                    if mob <= 1e-8 && pin <= 1e-8 {
                        tile.c_mobile[k][ti] = mob;
                        tile.c_pinned[k][ti] = pin;
                        continue;
                    }

                    let u2 = tile.u_x[ti] * tile.u_x[ti] + tile.u_y[ti] * tile.u_y[ti];
                    let v2 = if ly >= ay0 && ly <= ay1 {
                        s.vcap_x[hi] * s.vcap_x[hi] + s.vcap_y[hi] * s.vcap_y[hi]
                    } else {
                        0.0
                    };
                    let surf_speed = if u2 > 0.0 { u2.sqrt() } else { 0.0 };
                    let cap_speed = if v2 > 0.0 { v2.sqrt() } else { 0.0 };
                    let speed = surf_speed + 0.85 * cap_speed;
                    let h_cur = tile.h_surf[ti];
                    let th_cur = tile.theta_cap[ti];

                    // 纸谷析粒指数沉降（湿水膜尚厚时延缓沉降并抑制过度干炭颗粒感，让破墨自然化开）
                    if mob > 1e-8 {
                        let wet_suspend = 1.0 / (1.0 + 6.0 * h_cur);
                        let dense_smooth = 1.0 / (1.0 + 2.2 * (mob + pin));
                        let valley_amp = spec.valley_affinity
                            * (0.20 + 0.80 * wet_suspend)
                            * (0.18 + 0.82 * dense_smooth);
                        let valley_boost = 1.0 + valley_amp * (1.0 - s.height[hi]);
                        let mut sigma_eff = spec.settling_rate_s * valley_boost * wet_suspend
                            / (1.0 + speed * 0.08);
                        if u.is_dry_band_pinning() {
                            let age_s = (tile.wet_age_ds[ti] as f32) * 0.01;
                            if age_s > 0.0 {
                                sigma_eff *= 1.0 + 0.55 * (age_s / (0.6 + age_s));
                            }
                            // 干湿带颜料钉扎：仅在表层水消退且处于退缩干湿带窗口内才计算高斯钉扎项
                            if h_cur < 0.005 && th_cur > 0.01 && th_cur < 0.36 {
                                let rim_dry = 1.0 - h_cur * 200.0;
                                let d_th = (th_cur - 0.13) * (1.0 / 0.075);
                                let dry_band = rim_dry * exp_neg_fast_lut(exp_lut, d_th * d_th);
                                sigma_eff += (2.6 + 3.2 * spec.settling_rate_s.min(1.5)) * dry_band;
                            }
                        }
                        let settle_amt = mob * (1.0 - exp_neg_fast_lut(exp_lut, sigma_eff * dt));
                        mob -= settle_amt;
                        pin += settle_amt;
                    }

                    // 清水冲墨与毛细回流剪切再悬浮（表层水流冲刷 + 高含水孔隙径向涌流）
                    if pin > 1e-8 && (h_cur > 0.003 || th_cur > 0.35) && speed > 0.15 {
                        let h_eff = (h_cur + 0.4 * hc * th_cur).max(0.008);
                        let tau_shear = 0.045 * speed / (h_eff + 0.015);
                        if tau_shear > spec.tau_crit_pa {
                            let age_s = (tile.wet_age_ds[ti] as f32) * 0.01;
                            let gel_decay = exp_neg_fast_lut(exp_lut, age_s * 0.125);
                            let ero_rate = 3.5
                                * (1.0 - spec.staining_affinity)
                                * gel_decay
                                * (tau_shear - spec.tau_crit_pa);
                            let resusp_amt = pin * (1.0 - exp_neg_fast_lut(exp_lut, ero_rate * dt));
                            pin -= resusp_amt;
                            mob += resusp_amt;
                        }
                    }

                    tile.c_mobile[k][ti] = mob;
                    tile.c_pinned[k][ti] = pin;
                }
                if in_c {
                    spill_west_c[k][ly] = (-s.fx_c[fx_row]).max(0.0);
                    spill_east_c[k][ly] = s.fx_c[fx_row + TILE_SIZE].max(0.0);
                }
            }
        }
        if any_c_mob {
            if cy_lo == 0 {
                for lx in 0..TILE_SIZE {
                    spill_north_c[k][lx] = (-s.fy_c[lx]).max(0.0);
                }
            }
            if cy_hi == TILE_SIZE - 1 {
                for lx in 0..TILE_SIZE {
                    spill_south_c[k][lx] = s.fy_c[TILE_SIZE * TILE_SIZE + lx].max(0.0);
                }
            }
        }
    }

    // 检查瓦片是否已完全干透可休眠
    let mut max_w = 0.0f32;
    for i in 0..TILE_PIXELS {
        let w = tile.h_surf[i] + hc * tile.theta_cap[i];
        if w > max_w {
            max_w = w;
        }
    }
    tile.sleeping = max_w < 1e-6;

    TileStepResult {
        coord,
        spill_east_h,
        spill_west_h,
        spill_south_h,
        spill_north_h,
        spill_east_theta,
        spill_west_theta,
        spill_south_theta,
        spill_north_theta,
        spill_east_c,
        spill_west_c,
        spill_south_c,
        spill_north_c,
        slots_snapshot: tile.slots,
    }
}
