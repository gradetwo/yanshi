//! 宣纸真三维长纤维孔隙张量场与 16 KB 稀疏按需烘焙瓦片 `SubstrateTile`（蓝图问题 5）。
//!
//! 完全工作在物理毫米坐标系 $\mathbf{X}_{\text{mm}}$，采用像素尺度积分守恒的高斯卷积核
//! $\widetilde{\psi}_m(d_\perp; \Delta x)$，保证 1K 与 4K 分辨率下宏观等效导水张量一致。

use crate::spectral_engine::km8::{
    CanvasPhysicalSpec, PaperPhysicalSpec, TILE_PIXELS, TILE_SIZE,
};
use crate::tile_field::splitmix64;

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

#[derive(Clone, Copy)]
struct FiberSegment {
    cx: f32,
    cy: f32,
    tx: f32,
    ty: f32,
    half_len: f32,
    half_width: f32,
    bend: f32,
    strength: f32,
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
    let mut tile = Box::new(SubstrateTile {
        d_xx_u8: [0u8; TILE_PIXELS],
        d_yy_u8: [0u8; TILE_PIXELS],
        d_xy_i8: [0i8; TILE_PIXELS],
        height_u8: [0u8; TILE_PIXELS],
    });

    let dx_mm = canvas.dx_mm();
    let tile_x0_px = tx * (TILE_SIZE as i32);
    let tile_y0_px = ty * (TILE_SIZE as i32);

    if paper.is_silk_weave {
        // 绢本正交经纬丝束编织张量
        let pitch = paper.screen_pitch_mm.max(0.08);
        let inv_pitch_pi = core::f32::consts::PI / pitch;
        let chi = 0.45 * paper.anisotropy_ratio;
        for ly in 0..TILE_SIZE {
            let py = tile_y0_px + ly as i32;
            let y_mm = (py as f32 + 0.5) * dx_mm;
            let cy = libm::cosf(y_mm * inv_pitch_pi);
            let warp = cy * cy;
            for lx in 0..TILE_SIZE {
                let px = tile_x0_px + lx as i32;
                let x_mm = (px as f32 + 0.5) * dx_mm;
                let cx = libm::cosf(x_mm * inv_pitch_pi);
                let weft = cx * cx;
                let d_xx = (0.55 + chi * warp).clamp(D_DIAG_MIN, D_DIAG_MAX);
                let d_yy = (0.55 + chi * weft).clamp(D_DIAG_MIN, D_DIAG_MAX);
                let h = (0.28 + 0.36 * warp + 0.36 * weft).clamp(0.0, 1.0);
                let idx = ly * TILE_SIZE + lx;
                tile.d_xx_u8[idx] =
                    (((d_xx - D_DIAG_MIN) / (D_DIAG_MAX - D_DIAG_MIN)) * 255.0 + 0.5) as u8;
                tile.d_yy_u8[idx] =
                    (((d_yy - D_DIAG_MIN) / (D_DIAG_MAX - D_DIAG_MIN)) * 255.0 + 0.5) as u8;
                tile.d_xy_i8[idx] = 0;
                tile.height_u8[idx] = (h * 255.0 + 0.5) as u8;
            }
        }
        return tile;
    }

    // 宣纸/皮纸：在 2.5 mm 宏网格上预收集覆盖本瓦片及外扩 1 宏格的长纤维段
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

    let mut fibers: Vec<FiberSegment> = Vec::with_capacity(
        ((gx1 - gx0 + 1).max(0) * (gy1 - gy0 + 1).max(0)) as usize * FIBERS_PER_CELL,
    );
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
                let half_w = paper.fiber_half_width_mm
                    * (0.75 + 0.55 * hash_u01(seed, cx, cy, base + 5));
                let bend = (hash_u01(seed, cx, cy, base + 6) - 0.5) * 0.32;
                let strength = 0.65 + 0.70 * hash_u01(seed, cx, cy, base + 7);
                fibers.push(FiberSegment {
                    cx: fx,
                    cy: fy,
                    tx: libm::cosf(phi),
                    ty: libm::sinf(phi),
                    half_len: 0.5 * len,
                    half_width: half_w,
                    bend,
                    strength,
                });
            }
        }
    }

    let inv_lian_pi = core::f32::consts::PI / paper.screen_pitch_mm.max(0.2);
    let chi_scale = 0.42 * paper.anisotropy_ratio;
    let chi_lian = 0.14 * paper.anisotropy_ratio.min(2.5);

    for ly in 0..TILE_SIZE {
        let py = tile_y0_px + ly as i32;
        let y_mm = (py as f32 + 0.5) * dx_mm;
        let lian_c = libm::cosf(y_mm * inv_lian_pi);
        let lian_wave = lian_c * lian_c;
        for lx in 0..TILE_SIZE {
            let px = tile_x0_px + lx as i32;
            let x_mm = (px as f32 + 0.5) * dx_mm;

            let mut d_xx = 0.78 + chi_lian * lian_wave;
            let mut d_yy = 0.78;
            let mut d_xy = 0.0f32;
            let mut fiber_sum = 0.0f32;

            for f in &fibers {
                let rx = x_mm - f.cx;
                let ry = y_mm - f.cy;
                // 快速包围盒剪枝
                if rx.abs() > f.half_len + 0.8 || ry.abs() > f.half_len + 0.8 {
                    continue;
                }
                let along = rx * f.tx + ry * f.ty;
                let xi = along / f.half_len;
                if xi.abs() >= 1.0 {
                    continue;
                }
                let perp = -rx * f.ty + ry * f.tx - f.bend * (1.0 - xi * xi);
                let cutoff = 3.0 * (f.half_width + 0.45 * dx_mm);
                if perp.abs() > cutoff {
                    continue;
                }
                let psi = analytic_fiber_kernel(perp, f.half_width, dx_mm)
                    * smoothstep(1.0, 0.75, xi.abs());
                let w = chi_scale * f.strength * psi;
                d_xx += w * f.tx * f.tx;
                d_yy += w * f.ty * f.ty;
                d_xy += w * f.tx * f.ty;
                fiber_sum += psi * f.strength;
            }

            // 严格对称正定性保护：|D_xy| <= 0.85 * sqrt(D_xx * D_yy)
            d_xx = d_xx.clamp(D_DIAG_MIN, D_DIAG_MAX);
            d_yy = d_yy.clamp(D_DIAG_MIN, D_DIAG_MAX);
            let xy_lim = (0.85 * (d_xx * d_yy).sqrt()).min(D_XY_MAX);
            d_xy = d_xy.clamp(-xy_lim, xy_lim);

            // 纤维脊部高、纤维间微谷低（驱动析粒沉降与飞白挂纸）
            let h = (0.34 + 0.14 * lian_wave + 0.52 * (1.0 - libm::expf(-0.9 * fiber_sum)))
                .clamp(0.0, 1.0);

            let idx = ly * TILE_SIZE + lx;
            tile.d_xx_u8[idx] =
                (((d_xx - D_DIAG_MIN) / (D_DIAG_MAX - D_DIAG_MIN)) * 255.0 + 0.5) as u8;
            tile.d_yy_u8[idx] =
                (((d_yy - D_DIAG_MIN) / (D_DIAG_MAX - D_DIAG_MIN)) * 255.0 + 0.5) as u8;
            tile.d_xy_i8[idx] = ((d_xy / D_XY_MAX) * 127.0).round().clamp(-127.0, 127.0) as i8;
            tile.height_u8[idx] = (h * 255.0 + 0.5) as u8;
        }
    }

    tile
}
