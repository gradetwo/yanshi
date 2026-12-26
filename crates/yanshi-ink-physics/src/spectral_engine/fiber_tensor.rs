//! 宣纸真三维长纤维孔隙张量场与 16 KB 稀疏按需烘焙瓦片 `SubstrateTile`（蓝图问题 5）。
//!
//! 完全工作在物理毫米坐标系 $\mathbf{X}_{\text{mm}}$，采用像素尺度积分守恒的高斯卷积核
//! $\widetilde{\psi}_m(d_\perp; \Delta x)$，保证 1K 与 4K 分辨率下宏观等效导水张量一致。

use crate::spectral_engine::km8::{CanvasPhysicalSpec, PaperPhysicalSpec, TILE_PIXELS, TILE_SIZE};
use crate::tile_field::splitmix64;
use std::sync::OnceLock;

/// 单瓦片按需烘焙的宣纸微结构张量与高度场（精确 16 KB / Tile）。
#[repr(C, align(64))]
#[derive(Clone)]
pub struct SubstrateTile {
    /// 映射 `[0.2, 4.0]` 导水张量 $D_{xx}$ 分量（4 KB）。
    pub d_xx_u8: [u8; TILE_PIXELS],
    /// 映射 `[0.2, 4.0]` 导水张量 $D_{yy}$ 分量（4 KB）。
    pub d_yy_u8: [u8; TILE_PIXELS],
    /// 映射 `[-1.5, 1.5]` 导水张量 $D_{xy}$ 交叉项（4 KB）。
    pub d_xy_i8: [i8; TILE_PIXELS],
    /// 纸面微凹凸高度场 $H_{\text{paper}}(\mathbf{x}) \in [0, 1]$（4 KB，驱动析粒与干笔飞白）。
    pub height_u8: [u8; TILE_PIXELS],
}

const _: () = assert!(core::mem::size_of::<SubstrateTile>() == 16 * 1024);

const D_DIAG_MIN: f32 = 0.2;
const D_DIAG_MAX: f32 = 4.0;
const D_XY_MAX: f32 = 1.5;

const EXP_LUT_N: usize = 512;
const EXP_LUT_MAX: f32 = 10.0;
const EXP_LUT_SCALE: f32 = (EXP_LUT_N as f32) / EXP_LUT_MAX;

/// 获取确定性 `exp(-x)` 查找表引用（在热循环外调用一次，零内环原子检查）。
#[inline(always)]
pub(crate) fn exp_neg_lut() -> &'static [f32; EXP_LUT_N + 1] {
    static LUT: OnceLock<[f32; EXP_LUT_N + 1]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut table = [0.0f32; EXP_LUT_N + 1];
        let step = EXP_LUT_MAX / (EXP_LUT_N as f32);
        for (i, slot) in table.iter_mut().enumerate() {
            *slot = libm::expf(-(i as f32) * step);
        }
        table
    })
}

/// 确定性快速 `exp(-x)`（覆盖 `x in [0, 10]`，跨 native/wasm32 逐位一致）。
#[inline(always)]
pub(crate) fn exp_neg_fast_lut(lut: &[f32; EXP_LUT_N + 1], x: f32) -> f32 {
    if x <= 0.0 {
        return 1.0;
    }
    if x >= EXP_LUT_MAX {
        return 0.0;
    }
    let pos = x * EXP_LUT_SCALE;
    let idx = pos as usize;
    let frac = pos - idx as f32;
    let a = lut[idx];
    let b = lut[idx + 1];
    a + (b - a) * frac
}

impl SubstrateTile {
    #[inline(always)]
    pub fn d_xx(&self, idx: usize) -> f32 {
        D_DIAG_MIN + (self.d_xx_u8[idx] as f32) * ((D_DIAG_MAX - D_DIAG_MIN) / 255.0)
    }

    #[inline(always)]
    pub fn d_yy(&self, idx: usize) -> f32 {
        D_DIAG_MIN + (self.d_yy_u8[idx] as f32) * ((D_DIAG_MAX - D_DIAG_MIN) / 255.0)
    }

    #[inline(always)]
    pub fn d_xy(&self, idx: usize) -> f32 {
        (self.d_xy_i8[idx] as f32) * (D_XY_MAX / 127.0)
    }

    #[inline(always)]
    pub fn height(&self, idx: usize) -> f32 {
        (self.height_u8[idx] as f32) * (1.0 / 255.0)
    }
}

#[inline(always)]
fn hash_u01(seed: u64, a: i64, b: i64, c: u64) -> f32 {
    let mut h = seed ^ ((a as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    h ^= (b as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= c.wrapping_mul(0x94D0_49BB_1331_11EB);
    let r = splitmix64(h);
    ((r >> 40) as f32) * (1.0 / 16_777_216.0)
}

#[inline(always)]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 像素尺度积分守恒的解析高斯纤维核：
/// $\int_{-\infty}^\infty \widetilde{\psi}_m(d_\perp; \Delta x)\,dd_\perp = \sqrt{\pi} w_m$（对任意 DPI 严格守恒）。
#[inline(always)]
pub fn analytic_fiber_kernel(d_perp: f32, w_m: f32, dx_mm: f32) -> f32 {
    let sigma_px = 0.45 * dx_mm;
    let var = w_m * w_m + sigma_px * sigma_px;
    let norm = w_m / var.sqrt();
    norm * libm::expf(-(d_perp * d_perp) / var)
}

/// 洒金宣泊松金箔掩码查询（毫米坐标系，粒径 1.5..5.5 mm）。
#[inline]
pub fn gold_fleck_mask_mm(seed: u64, x_mm: f32, y_mm: f32) -> bool {
    const CELL_MM: f32 = 14.0;
    let gx = libm::floorf(x_mm / CELL_MM) as i64;
    let gy = libm::floorf(y_mm / CELL_MM) as i64;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let cx = gx + dx;
            let cy = gy + dy;
            if hash_u01(seed ^ 0x601D_F1EC, cx, cy, 0) > 0.24 {
                continue;
            }
            let px = (cx as f32 + hash_u01(seed ^ 0x601D_F1EC, cx, cy, 1)) * CELL_MM;
            let py = (cy as f32 + hash_u01(seed ^ 0x601D_F1EC, cx, cy, 2)) * CELL_MM;
            let ang = hash_u01(seed ^ 0x601D_F1EC, cx, cy, 3) * core::f32::consts::PI;
            let rx = 0.75 + 2.0 * hash_u01(seed ^ 0x601D_F1EC, cx, cy, 4);
            let ry = 0.75 + 2.0 * hash_u01(seed ^ 0x601D_F1EC, cx, cy, 5);
            let ddx = x_mm - px;
            let ddy = y_mm - py;
            let ca = libm::cosf(ang);
            let sa = libm::sinf(ang);
            let lx = (ddx * ca + ddy * sa).abs();
            let ly = (-ddx * sa + ddy * ca).abs();
            // 略带切角的手撕金箔多边形
            if lx <= rx && ly <= ry && (lx / rx + ly / ry) <= 1.65 {
                return true;
            }
        }
    }
    false
}

/// 按需烘焙单个 64×64 瓦片的 `SubstrateTile`（16 KB），严格保证张量对称正定。
pub fn bake_substrate_tile(
    seed: u64,
    tx: i32,
    ty: i32,
    canvas: CanvasPhysicalSpec,
    paper: PaperPhysicalSpec,
) -> Box<SubstrateTile> {
    bake_substrate_tile_with_options(seed, tx, ty, canvas, paper, false)
}

/// 可选加强竹帘纹横向各向异性（`laid_anisotropy_boost = true`）的基底瓦片烘焙。
pub fn bake_substrate_tile_with_options(
    seed: u64,
    tx: i32,
    ty: i32,
    canvas: CanvasPhysicalSpec,
    paper: PaperPhysicalSpec,
    laid_anisotropy_boost: bool,
) -> Box<SubstrateTile> {
    let mut tile = Box::new(SubstrateTile {
        d_xx_u8: [0u8; TILE_PIXELS],
        d_yy_u8: [0u8; TILE_PIXELS],
        d_xy_i8: [0i8; TILE_PIXELS],
        height_u8: [0u8; TILE_PIXELS],
    });

    let dx_mm = canvas.dx_mm();
    let inv_dx_mm = 1.0 / dx_mm;
    let tile_x0_px = tx * (TILE_SIZE as i32);
    let tile_y0_px = ty * (TILE_SIZE as i32);

    if paper.is_silk_weave {
        // 绢本正交经纬丝束编织张量
        let pitch = paper.screen_pitch_mm.max(0.08);
        let inv_pitch_pi = core::f32::consts::PI / pitch;
        let chi = 0.45 * paper.anisotropy_ratio;
        let mut weft_row = [0.0f32; TILE_SIZE];
        for (lx, slot) in weft_row.iter_mut().enumerate() {
            let px = tile_x0_px + lx as i32;
            let x_mm = (px as f32 + 0.5) * dx_mm;
            let cx = libm::cosf(x_mm * inv_pitch_pi);
            *slot = cx * cx;
        }
        for ly in 0..TILE_SIZE {
            let py = tile_y0_px + ly as i32;
            let y_mm = (py as f32 + 0.5) * dx_mm;
            let cy = libm::cosf(y_mm * inv_pitch_pi);
            let warp = cy * cy;
            let d_xx = (0.55 + chi * warp).clamp(D_DIAG_MIN, D_DIAG_MAX);
            let d_xx_q = (((d_xx - D_DIAG_MIN) / (D_DIAG_MAX - D_DIAG_MIN)) * 255.0 + 0.5) as u8;
            let row_base = ly * TILE_SIZE;
            for lx in 0..TILE_SIZE {
                let weft = weft_row[lx];
                let d_yy = (0.55 + chi * weft).clamp(D_DIAG_MIN, D_DIAG_MAX);
                let h = (0.28 + 0.36 * warp + 0.36 * weft).clamp(0.0, 1.0);
                let idx = row_base + lx;
                tile.d_xx_u8[idx] = d_xx_q;
                tile.d_yy_u8[idx] =
                    (((d_yy - D_DIAG_MIN) / (D_DIAG_MAX - D_DIAG_MIN)) * 255.0 + 0.5) as u8;
                tile.d_xy_i8[idx] = 0;
                tile.height_u8[idx] = (h * 255.0 + 0.5) as u8;
            }
        }
        return tile;
    }

    // 宣纸/皮纸：在 2.5 mm 宏网格上按每根纤维的逐扫描线精确区段散射累加
    const MACRO_CELL_MM: f32 = 2.5;
    const FIBERS_PER_CELL: usize = 4;
    let x0_mm = (tile_x0_px as f32) * dx_mm;
    let y0_mm = (tile_y0_px as f32) * dx_mm;
    let x1_mm = ((tile_x0_px + TILE_SIZE as i32) as f32) * dx_mm;
    let y1_mm = ((tile_y0_px + TILE_SIZE as i32) as f32) * dx_mm;

    let pad_cells = ((paper.fiber_len_mm * 0.5) / MACRO_CELL_MM).ceil() as i64;
    let pad_cells = pad_cells.clamp(1, 3);
    let gx0 = libm::floorf(x0_mm / MACRO_CELL_MM) as i64 - pad_cells;
    let gx1 = libm::floorf(x1_mm / MACRO_CELL_MM) as i64 + pad_cells;
    let gy0 = libm::floorf(y0_mm / MACRO_CELL_MM) as i64 - pad_cells;
    let gy1 = libm::floorf(y1_mm / MACRO_CELL_MM) as i64 + pad_cells;

    let mut d_xx_acc = [0.0f32; TILE_PIXELS];
    let mut d_yy_acc = [0.0f32; TILE_PIXELS];
    let mut d_xy_acc = [0.0f32; TILE_PIXELS];
    let mut fiber_sum_acc = [0.0f32; TILE_PIXELS];

    let exp_lut = exp_neg_lut();
    let chi_scale = 0.42 * paper.anisotropy_ratio;
    let sigma_px = 0.45 * dx_mm;
    let sigma_px2 = sigma_px * sigma_px;
    let tile_max_idx = (TILE_SIZE - 1) as i32;

    for cy in gy0..=gy1 {
        for cx in gx0..=gx1 {
            for k in 0..FIBERS_PER_CELL {
                let base = (k as u64) * 8;
                let fx = (cx as f32 + hash_u01(seed, cx, cy, base)) * MACRO_CELL_MM;
                let fy = (cy as f32 + hash_u01(seed, cx, cy, base + 1)) * MACRO_CELL_MM;
                // 近似 Von Mises 分布（主轴沿竹帘水平方向略有集中）
                let u1 = hash_u01(seed, cx, cy, base + 2);
                let u2 = hash_u01(seed, cx, cy, base + 3);
                let raw_ang = (u1 - 0.5) * core::f32::consts::PI;
                let phi = raw_ang * (0.65 + 0.35 * u2);
                let len = paper.fiber_len_mm * (0.65 + 0.70 * hash_u01(seed, cx, cy, base + 4));
                let half_w =
                    paper.fiber_half_width_mm * (0.75 + 0.55 * hash_u01(seed, cx, cy, base + 5));
                let bend = (hash_u01(seed, cx, cy, base + 6) - 0.5) * 0.32;
                let strength = 0.65 + 0.70 * hash_u01(seed, cx, cy, base + 7);

                let tx_f = libm::cosf(phi);
                let ty_f = libm::sinf(phi);
                let half_len = 0.5 * len;
                let cutoff = 3.0 * (half_w + sigma_px);
                let max_perp = cutoff + bend.abs();
                let ext_x = tx_f.abs() * half_len + ty_f.abs() * max_perp;
                let ext_y = ty_f.abs() * half_len + tx_f.abs() * max_perp;

                // 快速瓦片级包围盒剔除
                if fx + ext_x < x0_mm
                    || fx - ext_x > x1_mm
                    || fy + ext_y < y0_mm
                    || fy - ext_y > y1_mm
                {
                    continue;
                }

                let lx0 = (((fx - ext_x - x0_mm) * inv_dx_mm - 0.5).floor() as i32)
                    .clamp(0, tile_max_idx) as usize;
                let lx1 = (((fx + ext_x - x0_mm) * inv_dx_mm - 0.5).ceil() as i32)
                    .clamp(0, tile_max_idx) as usize;
                let ly0 = (((fy - ext_y - y0_mm) * inv_dx_mm - 0.5).floor() as i32)
                    .clamp(0, tile_max_idx) as usize;
                let ly1 = (((fy + ext_y - y0_mm) * inv_dx_mm - 0.5).ceil() as i32)
                    .clamp(0, tile_max_idx) as usize;

                let inv_half_len = 1.0 / half_len;
                let var = half_w * half_w + sigma_px2;
                let inv_var = 1.0 / var;
                let norm = half_w / var.sqrt();
                let norm_str = norm * strength;
                let w_mul = chi_scale * norm_str;
                let w_xx = w_mul * tx_f * tx_f;
                let w_yy = w_mul * ty_f * ty_f;
                let w_xy = w_mul * tx_f * ty_f;

                let rx_start = x0_mm + (lx0 as f32 + 0.5) * dx_mm - fx;
                let d_along = dx_mm * tx_f;
                let d_perp_step = -dx_mm * ty_f;
                let inv_d_along = if d_along.abs() > 1e-6 {
                    1.0 / d_along
                } else {
                    0.0
                };
                let inv_d_perp = if d_perp_step.abs() > 1e-6 {
                    1.0 / d_perp_step
                } else {
                    0.0
                };
                let span_x = (lx1 - lx0) as f32;

                for ly in ly0..=ly1 {
                    let ry = y0_mm + (ly as f32 + 0.5) * dx_mm - fy;
                    let along0 = rx_start * tx_f + ry * ty_f;
                    let base_perp0 = -rx_start * ty_f + ry * tx_f;

                    // 逐扫描线精确一维线性不等式裁剪：将斜向纤维 AABB 迭代量缩减 5x–8x
                    let mut t_lo = 0.0f32;
                    let mut t_hi = span_x;
                    if inv_d_along != 0.0 {
                        let a0 = (-half_len - along0) * inv_d_along;
                        let a1 = (half_len - along0) * inv_d_along;
                        t_lo = t_lo.max(a0.min(a1));
                        t_hi = t_hi.min(a0.max(a1));
                    } else if along0.abs() >= half_len {
                        continue;
                    }
                    if inv_d_perp != 0.0 {
                        let p0 = (-max_perp - base_perp0) * inv_d_perp;
                        let p1 = (max_perp - base_perp0) * inv_d_perp;
                        t_lo = t_lo.max(p0.min(p1));
                        t_hi = t_hi.min(p0.max(p1));
                    } else if base_perp0.abs() > max_perp {
                        continue;
                    }
                    if t_lo > t_hi {
                        continue;
                    }

                    let off0 = (t_lo.floor().max(0.0) as usize).min(lx1 - lx0);
                    let off1 = (t_hi.ceil().max(0.0) as usize).min(lx1 - lx0);
                    let slx0 = lx0 + off0;
                    let slx1 = lx0 + off1;

                    let row_base = ly * TILE_SIZE;
                    let mut along = along0 + d_along * (off0 as f32);
                    let mut base_perp = base_perp0 + d_perp_step * (off0 as f32);

                    for lx in slx0..=slx1 {
                        let xi = along * inv_half_len;
                        let xi_abs = xi.abs();
                        if xi_abs < 1.0 {
                            let perp = base_perp - bend * (1.0 - xi * xi);
                            if perp.abs() <= cutoff {
                                let g = exp_neg_fast_lut(exp_lut, perp * perp * inv_var);
                                let end_fade = if xi_abs <= 0.75 {
                                    1.0
                                } else {
                                    smoothstep(1.0, 0.75, xi_abs)
                                };
                                let a = g * end_fade;
                                let idx = row_base + lx;
                                d_xx_acc[idx] += w_xx * a;
                                d_yy_acc[idx] += w_yy * a;
                                d_xy_acc[idx] += w_xy * a;
                                fiber_sum_acc[idx] += norm_str * a;
                            }
                        }
                        along += d_along;
                        base_perp += d_perp_step;
                    }
                }
            }
        }
    }

    let inv_lian_pi = core::f32::consts::PI / paper.screen_pitch_mm.max(0.2);
    let chi_lian = 0.14 * paper.anisotropy_ratio.min(2.5);
    const INV_DIAG_SPAN: f32 = 255.0 / (D_DIAG_MAX - D_DIAG_MIN);
    const INV_XY_MAX: f32 = 127.0 / D_XY_MAX;

    for ly in 0..TILE_SIZE {
        let py = tile_y0_px + ly as i32;
        let y_mm = (py as f32 + 0.5) * dx_mm;
        let lian_c = libm::cosf(y_mm * inv_lian_pi);
        let lian_wave = lian_c * lian_c;
        let (base_dxx, base_dyy) = if laid_anisotropy_boost {
            // 加强竹帘纹横向导水（约 1.8x-2.1x 横纵比），且严格基于全局 y_mm 保证零瓦片接缝
            (1.12 + chi_lian * 1.60 * lian_wave, 0.56)
        } else {
            (0.78 + chi_lian * lian_wave, 0.78)
        };
        let base_h = 0.34 + 0.14 * lian_wave;
        let row_base = ly * TILE_SIZE;
        for lx in 0..TILE_SIZE {
            let idx = row_base + lx;
            // 严格对称正定性保护：|D_xy| <= 0.85 * sqrt(D_xx * D_yy)
            let d_xx = (base_dxx + d_xx_acc[idx]).clamp(D_DIAG_MIN, D_DIAG_MAX);
            let d_yy = (base_dyy + d_yy_acc[idx]).clamp(D_DIAG_MIN, D_DIAG_MAX);
            let xy_lim = (0.85 * (d_xx * d_yy).sqrt()).min(D_XY_MAX);
            let d_xy = d_xy_acc[idx].clamp(-xy_lim, xy_lim);

            // 纤维脊部高、纤维间微谷低（驱动析粒沉降与飞白挂纸）
            let h = (base_h + 0.52 * (1.0 - exp_neg_fast_lut(exp_lut, 0.9 * fiber_sum_acc[idx])))
                .clamp(0.0, 1.0);

            tile.d_xx_u8[idx] = ((d_xx - D_DIAG_MIN) * INV_DIAG_SPAN + 0.5) as u8;
            tile.d_yy_u8[idx] = ((d_yy - D_DIAG_MIN) * INV_DIAG_SPAN + 0.5) as u8;
            tile.d_xy_i8[idx] = (d_xy * INV_XY_MAX).round().clamp(-127.0, 127.0) as i8;
            tile.height_u8[idx] = (h * 255.0 + 0.5) as u8;
        }
    }

    tile
}

/// GPU 基底烘焙所需的预计算纤维段参数（与 `bake_substrate_tile` 逐位同源）。
#[derive(Debug, Clone, Copy)]
pub struct PrecomputedFiberParam {
    pub fx: f32,
    pub fy: f32,
    pub tx_f: f32,
    pub ty_f: f32,
    pub inv_half_len: f32,
    pub bend: f32,
    pub cutoff: f32,
    pub inv_var: f32,
    pub w_xx: f32,
    pub w_yy: f32,
    pub w_xy: f32,
    pub norm_str: f32,
}

impl SubstrateTile {
    /// 将 16 KB 基底瓦片打包为 4096 个 `u32`（`d_xx | (d_yy<<8) | (d_xy<<16) | (height<<24)`），供 GPU 读取。
    pub fn write_packed_u32_into(&self, dst: &mut Vec<u32>) {
        dst.reserve(TILE_PIXELS);
        for i in 0..TILE_PIXELS {
            let xx = self.d_xx_u8[i] as u32;
            let yy = (self.d_yy_u8[i] as u32) << 8;
            let xy = ((self.d_xy_i8[i] as u8) as u32) << 16;
            let h = (self.height_u8[i] as u32) << 24;
            dst.push(xx | yy | xy | h);
        }
    }

    /// 从 GPU 烘焙输出的 4096 个打包 `u32` 还原 `SubstrateTile`（16 KB）。
    pub fn from_packed_u32_slice(packed: &[u32]) -> Box<Self> {
        let mut tile = Box::new(Self {
            d_xx_u8: [0u8; TILE_PIXELS],
            d_yy_u8: [0u8; TILE_PIXELS],
            d_xy_i8: [0i8; TILE_PIXELS],
            height_u8: [0u8; TILE_PIXELS],
        });
        for (i, &v) in packed.iter().take(TILE_PIXELS).enumerate() {
            tile.d_xx_u8[i] = (v & 0xFF) as u8;
            tile.d_yy_u8[i] = ((v >> 8) & 0xFF) as u8;
            tile.d_xy_i8[i] = ((v >> 16) & 0xFF) as u8 as i8;
            tile.height_u8[i] = ((v >> 24) & 0xFF) as u8;
        }
        tile
    }
}

/// 收集覆盖 `(tx, ty)` 瓦片的全部宣纸纤维参数（供 GPU 批量烘焙，零重复随机哈希逻辑）。
pub fn collect_tile_fibers(
    seed: u64,
    tx: i32,
    ty: i32,
    canvas: CanvasPhysicalSpec,
    paper: PaperPhysicalSpec,
    out: &mut Vec<PrecomputedFiberParam>,
) {
    if paper.is_silk_weave {
        return;
    }
    const MACRO_CELL_MM: f32 = 2.5;
    const FIBERS_PER_CELL: usize = 4;
    let dx_mm = canvas.dx_mm();
    let tile_x0_px = tx * (TILE_SIZE as i32);
    let tile_y0_px = ty * (TILE_SIZE as i32);
    let x0_mm = (tile_x0_px as f32) * dx_mm;
    let y0_mm = (tile_y0_px as f32) * dx_mm;
    let x1_mm = ((tile_x0_px + TILE_SIZE as i32) as f32) * dx_mm;
    let y1_mm = ((tile_y0_px + TILE_SIZE as i32) as f32) * dx_mm;

    let pad_cells = (((paper.fiber_len_mm * 0.5) / MACRO_CELL_MM).ceil() as i64).clamp(1, 3);
    let gx0 = libm::floorf(x0_mm / MACRO_CELL_MM) as i64 - pad_cells;
    let gx1 = libm::floorf(x1_mm / MACRO_CELL_MM) as i64 + pad_cells;
    let gy0 = libm::floorf(y0_mm / MACRO_CELL_MM) as i64 - pad_cells;
    let gy1 = libm::floorf(y1_mm / MACRO_CELL_MM) as i64 + pad_cells;

    let chi_scale = 0.42 * paper.anisotropy_ratio;
    let sigma_px = 0.45 * dx_mm;
    let sigma_px2 = sigma_px * sigma_px;

    for cy in gy0..=gy1 {
        for cx in gx0..=gx1 {
            for k in 0..FIBERS_PER_CELL {
                let base = (k as u64) * 8;
                let fx = (cx as f32 + hash_u01(seed, cx, cy, base)) * MACRO_CELL_MM;
                let fy = (cy as f32 + hash_u01(seed, cx, cy, base + 1)) * MACRO_CELL_MM;
                let u1 = hash_u01(seed, cx, cy, base + 2);
                let u2 = hash_u01(seed, cx, cy, base + 3);
                let raw_ang = (u1 - 0.5) * core::f32::consts::PI;
                let phi = raw_ang * (0.65 + 0.35 * u2);
                let len = paper.fiber_len_mm * (0.65 + 0.70 * hash_u01(seed, cx, cy, base + 4));
                let half_w =
                    paper.fiber_half_width_mm * (0.75 + 0.55 * hash_u01(seed, cx, cy, base + 5));
                let bend = (hash_u01(seed, cx, cy, base + 6) - 0.5) * 0.32;
                let strength = 0.65 + 0.70 * hash_u01(seed, cx, cy, base + 7);

                let tx_f = libm::cosf(phi);
                let ty_f = libm::sinf(phi);
                let half_len = 0.5 * len;
                let cutoff = 3.0 * (half_w + sigma_px);
                let max_perp = cutoff + bend.abs();
                let ext_x = tx_f.abs() * half_len + ty_f.abs() * max_perp;
                let ext_y = ty_f.abs() * half_len + tx_f.abs() * max_perp;

                if fx + ext_x < x0_mm
                    || fx - ext_x > x1_mm
                    || fy + ext_y < y0_mm
                    || fy - ext_y > y1_mm
                {
                    continue;
                }

                let inv_half_len = 1.0 / half_len;
                let var = half_w * half_w + sigma_px2;
                let inv_var = 1.0 / var;
                let norm = half_w / var.sqrt();
                let norm_str = norm * strength;
                let w_mul = chi_scale * norm_str;
                out.push(PrecomputedFiberParam {
                    fx,
                    fy,
                    tx_f,
                    ty_f,
                    inv_half_len,
                    bend,
                    cutoff,
                    inv_var,
                    w_xx: w_mul * tx_f * tx_f,
                    w_yy: w_mul * ty_f * ty_f,
                    w_xy: w_mul * tx_f * ty_f,
                    norm_str,
                });
            }
        }
    }
}
