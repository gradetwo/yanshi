//! 模块 3：宣纸 3D 纤维微地形 + 表层活跃湿墨 / 底层固着纤维双层结构（V4.4）。
//!
//! 升级要点：
//! - 非正交各向同性生宣纤维高度场（23°/71° 旋转长纤维束 + 37° 旋转纸浆粒），彻底消除正交网格感；
//! - `ink_mass_to_alpha` 1025 项 L1 查找表（`OnceLock`），比尔-朗伯映射零 `expf` 开销；
//! - `LayerPreStrokeSnapshot` + `render_rect_delta_rgba` 增量 Delta 导出，彻底根除脏矩形重复叠黑；
//! - `generate_xuan_paper_rgba_with_base` 暖米色无网格手工宣纤维底纸并支持与自定义基准色融合。

use crate::pigment_alum::AlumTile;
use crate::tile_field::{
    grid_hash_2d, smoothstep, PixelRect, SparseTileGrid, TileCoord, TILE_PIXELS, TILE_SIZE,
};
use crate::two_phase_fluid::InkFluidTile;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// 宣纸物理介质类型。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XuanPaperKind {
    /// 生宣：高吸水性、强纤维各向异性、明显水晕与真飞白。
    XuanRaw,
    /// 半生熟宣：中等吸水与扩散，兼顾写意与工笔。
    XuanSemi,
    /// 熟宣（矾宣）：低吸水性、极弱扩散、细腻平滑适合工笔。
    XuanSized,
    /// 皮纸/麻纸：强长纤维纹理、极强飞白颗粒感。
    PiPaper,
    /// 仿古旧宣：温润包浆与自然纤维丝，略柔于新生宣但保留清润渗化与零扫描杂点。
    XuanAged,
}

impl XuanPaperKind {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "xuan_semi" | "semi" | "half_sized" | "半生熟" | "半熟宣" => Self::XuanSemi,
            "xuan_sized" | "sized" | "shuxuan" | "熟宣" | "矾宣" => Self::XuanSized,
            "pi_paper" | "pizhi" | "ma_zhi" | "皮纸" | "麻纸" => Self::PiPaper,
            "xuan_aged" | "aged_xuan" | "antique_xuan" | "antique" | "antique_tea" | "仿古宣"
            | "旧宣" => Self::XuanAged,
            _ => Self::XuanRaw,
        }
    }
}

/// 宣纸微结构物理参数（按 tile 坐标确定性程序生成，零全图贴图内存开销）。
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaperSubstrateSpec {
    pub paper_type: XuanPaperKind,
    /// 纤维走向各向异性 `0.0..=1.0`（生宣 0.55，皮纸 0.72，熟宣 0.15）。
    pub fiber_anisotropy: f32,
    /// 3D 纸面微地形起伏幅度 `0.0..=1.0`（控制枯笔真飞白与矿物凹谷沉降）。
    pub roughness_amp: f32,
    /// 表层水墨向底层纤维固着速率（生宣 0.18，半生熟 0.10，熟宣 0.03）。
    pub absorb_rate: f32,
    /// 毛细渗流阈值 τ_cap（生宣 0.01，半生熟 0.06，熟宣 0.25）。
    pub capillary_thresh: f32,
    /// 水分自然蒸发速率。
    pub evap_rate: f32,
}

impl PaperSubstrateSpec {
    pub const fn from_kind(kind: XuanPaperKind) -> Self {
        match kind {
            XuanPaperKind::XuanRaw => Self {
                paper_type: XuanPaperKind::XuanRaw,
                fiber_anisotropy: 0.55,
                roughness_amp: 0.78,
                absorb_rate: 0.18,
                capillary_thresh: 0.01,
                evap_rate: 0.008,
            },
            XuanPaperKind::XuanSemi => Self {
                paper_type: XuanPaperKind::XuanSemi,
                fiber_anisotropy: 0.35,
                roughness_amp: 0.48,
                absorb_rate: 0.10,
                capillary_thresh: 0.06,
                evap_rate: 0.009,
            },
            XuanPaperKind::XuanSized => Self {
                paper_type: XuanPaperKind::XuanSized,
                fiber_anisotropy: 0.15,
                roughness_amp: 0.22,
                absorb_rate: 0.035,
                capillary_thresh: 0.25,
                evap_rate: 0.010,
            },
            XuanPaperKind::PiPaper => Self {
                paper_type: XuanPaperKind::PiPaper,
                fiber_anisotropy: 0.72,
                roughness_amp: 0.92,
                absorb_rate: 0.20,
                capillary_thresh: 0.015,
                evap_rate: 0.008,
            },
            XuanPaperKind::XuanAged => Self {
                paper_type: XuanPaperKind::XuanAged,
                fiber_anisotropy: 0.58,
                roughness_amp: 0.72,
                absorb_rate: 0.15,
                capillary_thresh: 0.018,
                evap_rate: 0.0085,
            },
        }
    }
}

impl Default for PaperSubstrateSpec {
    fn default() -> Self {
        Self::from_kind(XuanPaperKind::XuanRaw)
    }
}

/// 快速整数格点双线性噪声（无 `floorf`，跨平台 100% 确定性）。
#[inline]
fn fast_grid_noise(x: i32, y: i32, shift_x: u32, shift_y: u32, seed: u64) -> f32 {
    let gx = x >> shift_x;
    let gy = y >> shift_y;
    let mx = (1i32 << shift_x) - 1;
    let my = (1i32 << shift_y) - 1;
    let fx = (x & mx) as f32 * (1.0 / (1i32 << shift_x) as f32);
    let fy = (y & my) as f32 * (1.0 / (1i32 << shift_y) as f32);
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let v00 = grid_hash_2d(gx, gy, seed);
    let v10 = grid_hash_2d(gx + 1, gy, seed);
    let v01 = grid_hash_2d(gx, gy + 1, seed);
    let v11 = grid_hash_2d(gx + 1, gy + 1, seed);
    let a = v00 + (v10 - v00) * ux;
    let b = v01 + (v11 - v01) * ux;
    a + (b - a) * uy
}

/// 纯定点旋转坐标（cos/sin 放大 256 倍，零浮点三角函数），彻底打破水平/垂直正交周期网格。
#[inline]
fn rot_23(x: i32, y: i32) -> (i32, i32) {
    // cos(23°) ≈ 236/256, sin(23°) ≈ 100/256
    ((x * 236 - y * 100) >> 8, (x * 100 + y * 236) >> 8)
}

#[inline]
fn rot_71(x: i32, y: i32) -> (i32, i32) {
    // cos(71°) ≈ 83/256, sin(71°) ≈ 242/256
    ((x * 83 - y * 242) >> 8, (x * 242 + y * 83) >> 8)
}

#[inline]
fn rot_37(x: i32, y: i32) -> (i32, i32) {
    // cos(37°) ≈ 204/256, sin(37°) ≈ 154/256
    ((x * 204 - y * 154) >> 8, (x * 154 + y * 204) >> 8)
}

/// 确定性采样无网格各向同性宣纸 3D 微地形高度 `h(x, y) ∈ [0.0, 1.0]`（V4.4 需求 5）。
///
/// 由两组非正交随机角度（23° 与 71°）的长纤维束与 37° 旋转纸浆微粒叠加而成，
/// 彻底消除正交编织网格纹与周期性平铺感。
#[inline]
pub fn sample_paper_height(x: i32, y: i32, spec: &PaperSubstrateSpec, seed: u64) -> f32 {
    let (u1, v1) = rot_23(x, y);
    let (u2, v2) = rot_71(x + 17, y - 31);
    let (u3, v3) = rot_37(x - 11, y + 23);
    let f1 = fast_grid_noise(u1, v1, 3, 1, seed ^ 0xA1B2_C3D4);
    let f2 = fast_grid_noise(u2, v2, 4, 1, seed ^ 0x5E6F_7081);
    let grain = fast_grid_noise(u3, v3, 1, 1, seed ^ 0x9988_7766);

    let raw_h = f1 * 0.40 + f2 * 0.36 + grain * 0.24;
    let amp = spec.roughness_amp.clamp(0.1, 1.0);
    (0.5 + (raw_h - 0.5) * (0.45 + 1.15 * amp)).clamp(0.0, 1.0)
}

/// 极速单次纸纹采样（用于笔锋边缘咬纸纹与热循环，同样使用非正交旋转避免网格感）。
#[inline]
pub fn sample_paper_height_fast(x: i32, y: i32, spec: &PaperSubstrateSpec, seed: u64) -> f32 {
    let (u1, v1) = rot_23(x, y);
    let (u2, v2) = rot_71(x + 13, y - 19);
    let f1 = fast_grid_noise(u1, v1, 3, 1, seed ^ 0xA1B2_C3D4);
    let f2 = fast_grid_noise(u2, v2, 3, 1, seed ^ 0x5E6F_7081);
    let raw_h = f1 * 0.54 + f2 * 0.46;
    let amp = spec.roughness_amp.clamp(0.1, 1.0);
    (0.5 + (raw_h - 0.5) * (0.45 + 1.10 * amp)).clamp(0.0, 1.0)
}

/// V4.5 像素级高频宣纸微纤维脉络采样 `v(x, y) ∈ [0.0, 1.0]`（非正交旋转，零网格感）。
/// 用于笔触边缘有机纤维咬边微扰动与双相毛细微渗丝缕导通率。
#[inline]
pub fn sample_micro_vein_fast(x: i32, y: i32, seed: u64) -> f32 {
    let (u1, v1) = rot_23(x + 7, y - 5);
    let (u2, v2) = rot_71(x - 11, y + 13);
    let f1 = fast_grid_noise(u1, v1, 2, 0, seed ^ 0x6B2D_91F3);
    let f2 = fast_grid_noise(u2, v2, 1, 2, seed ^ 0xC419_3E5A);
    let fine = grid_hash_2d(x, y, seed ^ 0x9F11_2C7B);
    (f1 * 0.45 + f2 * 0.40 + fine * 0.15).clamp(0.0, 1.0)
}

/// 融合单遍采样宣纸高度与高频微纤维脉络（复用非正交旋转坐标，热循环减少 ~65% 哈希开销）。
#[inline]
pub fn sample_paper_height_and_vein_fast(
    x: i32,
    y: i32,
    spec: &PaperSubstrateSpec,
    seed: u64,
) -> (f32, f32) {
    let (u1, v1) = rot_23(x, y);
    let (u2, v2) = rot_71(x + 13, y - 19);
    let f1 = fast_grid_noise(u1, v1, 3, 1, seed ^ 0xA1B2_C3D4);
    let f2 = fast_grid_noise(u2, v2, 3, 1, seed ^ 0x5E6F_7081);
    let raw_h = f1 * 0.54 + f2 * 0.46;
    let amp = spec.roughness_amp.clamp(0.1, 1.0);
    let paper_h = (0.5 + (raw_h - 0.5) * (0.45 + 1.10 * amp)).clamp(0.0, 1.0);
    let fine1 = grid_hash_2d(u1 >> 1, v1, seed ^ 0x6B2D_91F3);
    let fine2 = grid_hash_2d(u2, v2 >> 1, seed ^ 0xC419_3E5A);
    let vein = (fine1 * 0.52 + fine2 * 0.48).clamp(0.0, 1.0);
    (paper_h, vein)
}

/// 枯笔飞白真物理挂墨掩码（结合含水、压力与 3D 纸面微地形高度 `h`）。
#[inline]
pub fn dry_brush_grazing_mask(water: f32, pressure: f32, paper_h: f32, roughness_amp: f32) -> f32 {
    let wetness_supply = (water * 0.72 + pressure * 0.48).clamp(0.0, 1.2);
    if wetness_supply >= 0.78 {
        return 1.0;
    }
    let dryness = ((0.78 - wetness_supply) / 0.78).clamp(0.0, 1.0);
    let cutoff = (0.18 + dryness * (0.48 + 0.24 * roughness_amp)).clamp(0.05, 0.86);
    smoothstep(cutoff - 0.12, cutoff + 0.12, paper_h)
}

/// `FixtureTile::mass` 量化上限（`u16::MAX` 对应 `6.0`，精度 `9.15e-5`）。
const FIX_MASS_MAX: f32 = 6.0;
const FIX_MASS_TO_U16: f32 = 65535.0 / FIX_MASS_MAX;
const FIX_MASS_FROM_U16: f32 = FIX_MASS_MAX / 65535.0;

/// 底层已固着纤维颜料瓦片（紧凑量化存储：单瓦片仅 ~24KB，比 f32 版省 70% 内存！）。
#[derive(Clone, Debug)]
pub struct FixtureTile {
    pub pigment_r: [u8; TILE_PIXELS],
    pub pigment_g: [u8; TILE_PIXELS],
    pub pigment_b: [u8; TILE_PIXELS],
    pub opaque_weight: [u8; TILE_PIXELS],
    /// 已固着颜料光学密度（量化到 `0..=65535` 对应 `0.0..=6.0`）。
    pub mass_q: [u16; TILE_PIXELS],
    pub max_mass_q: u16,
}

impl Default for FixtureTile {
    fn default() -> Self {
        Self {
            pigment_r: [0; TILE_PIXELS],
            pigment_g: [0; TILE_PIXELS],
            pigment_b: [0; TILE_PIXELS],
            opaque_weight: [0; TILE_PIXELS],
            mass_q: [0; TILE_PIXELS],
            max_mass_q: 0,
        }
    }
}

impl FixtureTile {
    #[inline]
    pub fn mass(&self, idx: usize) -> f32 {
        f32::from(self.mass_q[idx]) * FIX_MASS_FROM_U16
    }

    #[inline]
    pub fn pigment_r_f32(&self, idx: usize) -> f32 {
        f32::from(self.pigment_r[idx]) * (1.0 / 255.0)
    }

    #[inline]
    pub fn pigment_g_f32(&self, idx: usize) -> f32 {
        f32::from(self.pigment_g[idx]) * (1.0 / 255.0)
    }

    #[inline]
    pub fn pigment_b_f32(&self, idx: usize) -> f32 {
        f32::from(self.pigment_b[idx]) * (1.0 / 255.0)
    }

    #[inline]
    pub fn opaque_f32(&self, idx: usize) -> f32 {
        f32::from(self.opaque_weight[idx]) * (1.0 / 255.0)
    }

    #[inline]
    pub fn deposit_fixed(&mut self, idx: usize, dm: f32, r: f32, g: f32, b: f32, is_opaque: f32) {
        if dm <= 1e-5 {
            return;
        }
        let old_m = self.mass(idx);
        let new_m = (old_m + dm).min(FIX_MASS_MAX);
        let inv = 1.0 / new_m.max(1e-6);
        let nr = (self.pigment_r_f32(idx) * old_m + r * dm) * inv;
        let ng = (self.pigment_g_f32(idx) * old_m + g * dm) * inv;
        let nb = (self.pigment_b_f32(idx) * old_m + b * dm) * inv;
        let no = (self.opaque_f32(idx) * old_m + is_opaque * dm) * inv;

        self.pigment_r[idx] = (nr.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        self.pigment_g[idx] = (ng.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        self.pigment_b[idx] = (nb.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        self.opaque_weight[idx] = (no.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        let mq = (new_m * FIX_MASS_TO_U16 + 0.5).clamp(0.0, 65535.0) as u16;
        self.mass_q[idx] = mq;
        if mq > self.max_mass_q {
            self.max_mass_q = mq;
        }
    }
}

/// V4.4 需求 0（方案 A）：落笔前脏矩形总墨量快照，用于精确计算增量 Delta RGBA8。
#[derive(Clone, Debug)]
pub struct LayerPreStrokeSnapshot {
    pub rect: PixelRect,
    pub total_m: Vec<f32>,
    pub premul_r: Vec<f32>,
    pub premul_g: Vec<f32>,
    pub premul_b: Vec<f32>,
}

/// 单个图层绑定的完整双层宣纸物理状态（全部采用稀疏 64×64 瓦片）。
#[derive(Clone, Debug)]
pub struct LayerXuanState {
    pub spec: PaperSubstrateSpec,
    pub seed: u64,
    pub fluid_tiles: SparseTileGrid<InkFluidTile>,
    pub fixture_tiles: SparseTileGrid<FixtureTile>,
    pub alum_tiles: SparseTileGrid<AlumTile>,
    pub(crate) fiber_cache:
        std::collections::HashMap<TileCoord, Box<crate::two_phase_fluid::CoarseFiberField>>,
    pub(crate) fiber_cache_k_dt: f32,
}

impl LayerXuanState {
    pub fn new(spec: PaperSubstrateSpec, seed: u64) -> Self {
        Self {
            spec,
            seed,
            fluid_tiles: SparseTileGrid::new(),
            fixture_tiles: SparseTileGrid::new(),
            alum_tiles: SparseTileGrid::new(),
            fiber_cache: std::collections::HashMap::new(),
            fiber_cache_k_dt: -1.0,
        }
    }

    pub fn estimated_memory_bytes(&self) -> usize {
        self.fluid_tiles.estimated_bytes()
            + self.fixture_tiles.estimated_bytes()
            + self.alum_tiles.estimated_bytes()
    }

    /// 捕获指定矩形落笔前的累计墨量快照（V4.4 需求 0 方案 A）。
    pub fn snapshot_rect(
        &self,
        rect: PixelRect,
        canvas_w: u32,
        canvas_h: u32,
    ) -> LayerPreStrokeSnapshot {
        let r = rect.clamp_to_canvas(canvas_w, canvas_h);
        if r.is_empty() {
            return LayerPreStrokeSnapshot {
                rect: PixelRect::empty(),
                total_m: Vec::new(),
                premul_r: Vec::new(),
                premul_g: Vec::new(),
                premul_b: Vec::new(),
            };
        }
        let w = r.width();
        let h = r.height();
        let len = w * h;
        let mut total_m = vec![0.0f32; len];
        let mut premul_r = vec![0.0f32; len];
        let mut premul_g = vec![0.0f32; len];
        let mut premul_b = vec![0.0f32; len];

        let tx0 = r.x0.div_euclid(TILE_SIZE as i32);
        let tx1 = (r.x1 - 1).div_euclid(TILE_SIZE as i32);
        let ty0 = r.y0.div_euclid(TILE_SIZE as i32);
        let ty1 = (r.y1 - 1).div_euclid(TILE_SIZE as i32);

        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let coord = TileCoord::new(tx, ty);
                let fix = self.fixture_tiles.get(coord);
                let flu = self.fluid_tiles.get(coord);
                if fix.is_none() && flu.is_none() {
                    continue;
                }
                let (ox, oy) = coord.origin_px();
                let lx0 = (r.x0 - ox).max(0) as usize;
                let ly0 = (r.y0 - oy).max(0) as usize;
                let lx1 = (r.x1 - ox).min(TILE_SIZE as i32) as usize;
                let ly1 = (r.y1 - oy).min(TILE_SIZE as i32) as usize;

                for ly in ly0..ly1 {
                    let py = (oy + ly as i32 - r.y0) as usize;
                    let row_tile = ly * TILE_SIZE;
                    let row_out = py * w;
                    for lx in lx0..lx1 {
                        let tidx = row_tile + lx;
                        let mut m_sum = 0.0f32;
                        let (mut sr, mut sg, mut sb) = (0.0f32, 0.0f32, 0.0f32);
                        if let Some(ft) = fix {
                            if ft.mass_q[tidx] > 0 {
                                let m = ft.mass(tidx);
                                m_sum += m;
                                sr += ft.pigment_r_f32(tidx) * m;
                                sg += ft.pigment_g_f32(tidx) * m;
                                sb += ft.pigment_b_f32(tidx) * m;
                            }
                        }
                        if let Some(fl) = flu {
                            let m = fl.pigment_mass[tidx];
                            if m > 1e-4 {
                                m_sum += m;
                                sr += fl.pigment_r[tidx] * m;
                                sg += fl.pigment_g[tidx] * m;
                                sb += fl.pigment_b[tidx] * m;
                            }
                        }
                        if m_sum > 1e-4 {
                            let px = (ox + lx as i32 - r.x0) as usize;
                            let oidx = row_out + px;
                            total_m[oidx] = m_sum;
                            premul_r[oidx] = sr;
                            premul_g[oidx] = sg;
                            premul_b[oidx] = sb;
                        }
                    }
                }
            }
        }

        LayerPreStrokeSnapshot {
            rect: r,
            total_m,
            premul_r,
            premul_g,
            premul_b,
        }
    }

    /// 导出相对 `snap` 的精确增量 Delta RGBA8（V4.4 需求 0 方案 A）。
    /// 未新增墨量的历史像素严格保持 RGBA=(0,0,0,0)，彻底杜绝脏矩形二次叠黑。
    pub fn render_rect_delta_rgba(
        &self,
        rect: PixelRect,
        snap: &LayerPreStrokeSnapshot,
        canvas_w: u32,
        canvas_h: u32,
    ) -> Vec<u8> {
        let r = rect.clamp_to_canvas(canvas_w, canvas_h);
        if r.is_empty() {
            return Vec::new();
        }
        let w = r.width();
        let h = r.height();
        let mut rgba = vec![0u8; w * h * 4];
        let sr = snap.rect;
        let sw = sr.width();

        let tx0 = r.x0.div_euclid(TILE_SIZE as i32);
        let tx1 = (r.x1 - 1).div_euclid(TILE_SIZE as i32);
        let ty0 = r.y0.div_euclid(TILE_SIZE as i32);
        let ty1 = (r.y1 - 1).div_euclid(TILE_SIZE as i32);

        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let coord = TileCoord::new(tx, ty);
                let fix = self.fixture_tiles.get(coord);
                let flu = self.fluid_tiles.get(coord);
                if fix.is_none() && flu.is_none() {
                    continue;
                }
                let (ox, oy) = coord.origin_px();
                let lx0 = (r.x0 - ox).max(0) as usize;
                let ly0 = (r.y0 - oy).max(0) as usize;
                let lx1 = (r.x1 - ox).min(TILE_SIZE as i32) as usize;
                let ly1 = (r.y1 - oy).min(TILE_SIZE as i32) as usize;

                for ly in ly0..ly1 {
                    let gy = oy + ly as i32;
                    let py = (gy - r.y0) as usize;
                    let row_tile = ly * TILE_SIZE;
                    let row_out = py * w;
                    let in_snap_y = !sr.is_empty() && gy >= sr.y0 && gy < sr.y1;
                    let snap_row = if in_snap_y {
                        (gy - sr.y0) as usize * sw
                    } else {
                        0
                    };

                    for lx in lx0..lx1 {
                        let tidx = row_tile + lx;
                        let mut new_m = 0.0f32;
                        let (mut nr, mut ng, mut nb) = (0.0f32, 0.0f32, 0.0f32);
                        if let Some(ft) = fix {
                            if ft.mass_q[tidx] > 0 {
                                let m = ft.mass(tidx);
                                new_m += m;
                                nr += ft.pigment_r_f32(tidx) * m;
                                ng += ft.pigment_g_f32(tidx) * m;
                                nb += ft.pigment_b_f32(tidx) * m;
                            }
                        }
                        if let Some(fl) = flu {
                            let m = fl.pigment_mass[tidx];
                            if m > 1e-4 {
                                new_m += m;
                                nr += fl.pigment_r[tidx] * m;
                                ng += fl.pigment_g[tidx] * m;
                                nb += fl.pigment_b[tidx] * m;
                            }
                        }
                        if new_m <= 1e-4 {
                            continue;
                        }

                        let gx = ox + lx as i32;
                        let (old_m, old_r, old_g, old_b) = if in_snap_y && gx >= sr.x0 && gx < sr.x1
                        {
                            let sidx = snap_row + (gx - sr.x0) as usize;
                            (
                                snap.total_m[sidx],
                                snap.premul_r[sidx],
                                snap.premul_g[sidx],
                                snap.premul_b[sidx],
                            )
                        } else {
                            (0.0, 0.0, 0.0, 0.0)
                        };

                        let dm = new_m - old_m;
                        if dm <= 1e-4 {
                            continue;
                        }

                        // 精确反向合成：使 (1 - a_old) * (1 - a_delta) = (1 - a_new)
                        let a_new = ink_mass_to_alpha(new_m);
                        let a_delta = if old_m <= 1e-5 {
                            a_new
                        } else {
                            let a_old = ink_mass_to_alpha(old_m);
                            if a_old < 1e-5 {
                                a_new
                            } else if a_old >= 0.999 {
                                0.0
                            } else {
                                ((a_new - a_old) / (1.0 - a_old)).clamp(0.0, 1.0)
                            }
                        };
                        if a_delta <= 1e-4 {
                            continue;
                        }

                        let dr = ((nr - old_r).max(0.0) / dm).clamp(0.0, 1.0);
                        let dg = ((ng - old_g).max(0.0) / dm).clamp(0.0, 1.0);
                        let db = ((nb - old_b).max(0.0) / dm).clamp(0.0, 1.0);

                        let px = (gx - r.x0) as usize;
                        let off = (row_out + px) * 4;
                        rgba[off] = (dr * 255.0 + 0.5) as u8;
                        rgba[off + 1] = (dg * 255.0 + 0.5) as u8;
                        rgba[off + 2] = (db * 255.0 + 0.5) as u8;
                        rgba[off + 3] = (a_delta * 255.0 + 0.5) as u8;
                    }
                }
            }
        }
        rgba
    }

    /// 将指定区域内 `fixture_tiles + fluid_tiles` 以光学 `InkMultiply` / Kubelka-Munk 模型
    /// 合成到外部 RGBA8 画布缓冲区（`base_rgba` 提供底纸/已有图层像素，`out_rgba` 输出合成结果）。
    pub fn composite_rect_over_base(
        &self,
        rect: PixelRect,
        canvas_w: u32,
        canvas_h: u32,
        base_rgba: &[u8],
        out_rgba: &mut [u8],
    ) {
        let r = rect.clamp_to_canvas(canvas_w, canvas_h);
        if r.is_empty() {
            return;
        }
        let cw = canvas_w as usize;
        let tx0 = r.x0.div_euclid(TILE_SIZE as i32);
        let tx1 = (r.x1 - 1).div_euclid(TILE_SIZE as i32);
        let ty0 = r.y0.div_euclid(TILE_SIZE as i32);
        let ty1 = (r.y1 - 1).div_euclid(TILE_SIZE as i32);

        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let coord = TileCoord::new(tx, ty);
                let fix = self.fixture_tiles.get(coord);
                let flu = self.fluid_tiles.get(coord);
                if fix.is_none() && flu.is_none() {
                    continue;
                }
                let (ox, oy) = coord.origin_px();
                let lx0 = (r.x0 - ox).max(0) as usize;
                let ly0 = (r.y0 - oy).max(0) as usize;
                let lx1 = (r.x1 - ox).min(TILE_SIZE as i32) as usize;
                let ly1 = (r.y1 - oy).min(TILE_SIZE as i32) as usize;

                for ly in ly0..ly1 {
                    let py = (oy + ly as i32) as usize;
                    let row_tile = ly * TILE_SIZE;
                    let row_img = py * cw;
                    for lx in lx0..lx1 {
                        let idx = row_tile + lx;
                        let px = (ox + lx as i32) as usize;
                        let off = (row_img + px) * 4;

                        let mut dr = f32::from(base_rgba[off]) * (1.0 / 255.0);
                        let mut dg = f32::from(base_rgba[off + 1]) * (1.0 / 255.0);
                        let mut db = f32::from(base_rgba[off + 2]) * (1.0 / 255.0);
                        let da = f32::from(base_rgba[off + 3]) * (1.0 / 255.0);

                        if let Some(ft) = fix {
                            if ft.mass_q[idx] > 0 {
                                let m = ft.mass(idx);
                                let a = ink_mass_to_alpha(m);
                                (dr, dg, db) = blend_ink_optical(
                                    dr,
                                    dg,
                                    db,
                                    ft.pigment_r_f32(idx),
                                    ft.pigment_g_f32(idx),
                                    ft.pigment_b_f32(idx),
                                    a,
                                    ft.opaque_f32(idx),
                                );
                            }
                        }

                        if let Some(fl) = flu {
                            let m = fl.pigment_mass[idx];
                            let w = fl.water[idx];
                            if m > 1e-4 {
                                let a = ink_mass_to_alpha(m);
                                (dr, dg, db) = blend_ink_optical(
                                    dr,
                                    dg,
                                    db,
                                    fl.pigment_r[idx].clamp(0.0, 1.0),
                                    fl.pigment_g[idx].clamp(0.0, 1.0),
                                    fl.pigment_b[idx].clamp(0.0, 1.0),
                                    a,
                                    f32::from(fl.opaque_weight[idx]) * (1.0 / 255.0),
                                );
                            } else if w > 0.02 {
                                let halo = (w * 0.045).min(0.045);
                                dr *= 1.0 - halo;
                                dg *= 1.0 - halo;
                                db *= 1.0 - halo * 0.85;
                            }
                        }

                        out_rgba[off] = (dr.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        out_rgba[off + 1] = (dg.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        out_rgba[off + 2] = (db.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        out_rgba[off + 3] = (da.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    }
                }
            }
        }
    }

    /// 导出局部区域为独立透明前景 RGBA8（用于作为 `ImportImage` / `InkMultiply` 图元提交到渲染管线）。
    pub fn render_rect_transparent_rgba(
        &self,
        rect: PixelRect,
        canvas_w: u32,
        canvas_h: u32,
    ) -> Vec<u8> {
        let r = rect.clamp_to_canvas(canvas_w, canvas_h);
        if r.is_empty() {
            return Vec::new();
        }
        let w = r.width();
        let h = r.height();
        let mut rgba = vec![0u8; w * h * 4];
        let tx0 = r.x0.div_euclid(TILE_SIZE as i32);
        let tx1 = (r.x1 - 1).div_euclid(TILE_SIZE as i32);
        let ty0 = r.y0.div_euclid(TILE_SIZE as i32);
        let ty1 = (r.y1 - 1).div_euclid(TILE_SIZE as i32);

        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let coord = TileCoord::new(tx, ty);
                let fix = self.fixture_tiles.get(coord);
                let flu = self.fluid_tiles.get(coord);
                if fix.is_none() && flu.is_none() {
                    continue;
                }
                let (ox, oy) = coord.origin_px();
                let lx0 = (r.x0 - ox).max(0) as usize;
                let ly0 = (r.y0 - oy).max(0) as usize;
                let lx1 = (r.x1 - ox).min(TILE_SIZE as i32) as usize;
                let ly1 = (r.y1 - oy).min(TILE_SIZE as i32) as usize;

                for ly in ly0..ly1 {
                    let py = oy + ly as i32 - r.y0;
                    let row_tile = ly * TILE_SIZE;
                    let row_out = py as usize * w;
                    for lx in lx0..lx1 {
                        let idx = row_tile + lx;
                        let px = ox + lx as i32 - r.x0;
                        let mut total_m = 0.0f32;
                        let (mut sr, mut sg, mut sb) = (0.0f32, 0.0f32, 0.0f32);
                        if let Some(ft) = fix {
                            if ft.mass_q[idx] > 0 {
                                let m = ft.mass(idx);
                                total_m += m;
                                sr += ft.pigment_r_f32(idx) * m;
                                sg += ft.pigment_g_f32(idx) * m;
                                sb += ft.pigment_b_f32(idx) * m;
                            }
                        }
                        if let Some(fl) = flu {
                            let m = fl.pigment_mass[idx];
                            if m > 1e-4 {
                                total_m += m;
                                sr += fl.pigment_r[idx] * m;
                                sg += fl.pigment_g[idx] * m;
                                sb += fl.pigment_b[idx] * m;
                            }
                        }
                        if total_m > 1e-4 {
                            let inv = 1.0 / total_m;
                            let a = ink_mass_to_alpha(total_m);
                            let off = (row_out + px as usize) * 4;
                            rgba[off] = ((sr * inv).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                            rgba[off + 1] = ((sg * inv).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                            rgba[off + 2] = ((sb * inv).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                            rgba[off + 3] = (a * 255.0 + 0.5) as u8;
                        }
                    }
                }
            }
        }
        rgba
    }
}

/// 校准后的比尔-朗伯水墨质量→光学不透明度映射（V4.4 1025 项 L1 查找表，零 `expf` 开销）。
#[inline]
pub fn ink_mass_to_alpha(mass: f32) -> f32 {
    static LUT: OnceLock<[f32; 1025]> = OnceLock::new();
    if mass <= 1e-5 {
        return 0.0;
    }
    if mass >= 4.0 {
        return 1.0;
    }
    let table = LUT.get_or_init(|| {
        let mut arr = [0.0f32; 1025];
        for (i, slot) in arr.iter_mut().enumerate() {
            let m = i as f32 * (4.0 / 1024.0);
            let hi = (m - 0.32).max(0.0);
            let optical_depth = m * 1.58 + hi * hi * 4.4;
            *slot = (1.0 - libm::expf(-optical_depth)).clamp(0.0, 1.0);
        }
        arr
    });
    let scaled = mass * 256.0;
    let idx = scaled as usize;
    let frac = scaled - idx as f32;
    table[idx] + (table[idx + 1] - table[idx]) * frac
}

/// 程序化生成暖米色无网格手工宣纸基底 RGBA8（支持 `XuanAged` 仿古宣包浆、非正交长纤维丝）。
pub fn generate_xuan_paper_rgba(
    w: u32,
    h: u32,
    kind: XuanPaperKind,
    seed: u64,
    aging_patina: f32,
) -> Vec<u8> {
    let patina = aging_patina.clamp(0.0, 1.0);
    let base_rgb = match kind {
        XuanPaperKind::XuanRaw => [246, 241, 231],
        XuanPaperKind::XuanSemi => [248, 244, 236],
        XuanPaperKind::XuanSized => [250, 247, 240],
        XuanPaperKind::PiPaper => [243, 236, 222],
        XuanPaperKind::XuanAged => [
            (238.0 - patina * 14.0) as u8,
            (227.0 - patina * 18.0) as u8,
            (204.0 - patina * 24.0) as u8,
        ],
    };
    generate_xuan_paper_rgba_with_base(w, h, kind, seed, aging_patina, base_rgb)
}

/// 在用户自定义基准色 `base_rgb` 上叠加 ±3~6 灰阶的无网格非正交手工生宣纤维纹理（V4.4 需求 5 + 第五节补充 1）。
pub fn generate_xuan_paper_rgba_with_base(
    w: u32,
    h: u32,
    kind: XuanPaperKind,
    seed: u64,
    aging_patina: f32,
    base_rgb: [u8; 3],
) -> Vec<u8> {
    let w_usize = w as usize;
    let h_usize = h as usize;
    let mut out = vec![255u8; w_usize * h_usize * 4];
    let patina = aging_patina.clamp(0.0, 1.0);
    let base_r = f32::from(base_rgb[0]);
    let base_g = f32::from(base_rgb[1]);
    let base_b = f32::from(base_rgb[2]);
    let spec = PaperSubstrateSpec::from_kind(kind);
    let aged_boost = if kind == XuanPaperKind::XuanAged {
        0.35 + 0.65 * patina
    } else {
        patina * 0.25
    };
    let fiber_amp = 4.5 + 3.2 * spec.roughness_amp;
    let row_bytes = w_usize * 4;
    let fill_row = |y: usize, row_slice: &mut [u8]| {
        let yi = y as i32;
        let g_bias = aged_boost * 0.8;
        let b_bias = aged_boost * 1.8;
        let do_crease = kind == XuanPaperKind::XuanAged && patina > 0.15;
        for x in 0..w_usize {
            let xi = x as i32;
            let (u1, v1) = rot_23(xi, yi);
            let (u2, v2) = rot_71(xi + 17, yi - 31);
            let (u3, v3) = rot_37(xi - 11, yi + 23);
            let fiber_a = fast_grid_noise(u1, v1, 4, 1, seed ^ 0xA1B2_C3D4);
            let fiber_b = fast_grid_noise(u2, v2, 4, 1, seed ^ 0x5E6F_7081);
            let grain = fast_grid_noise(u3, v3, 2, 2, seed ^ 0x9988_7766);
            let cloud = fast_grid_noise(u1 >> 1, v1 >> 1, 6, 5, seed ^ 0x1357_9BDF);
            let strand = ((fiber_a * 0.44 + fiber_b * 0.36 + grain * 0.20) - 0.5) * fiber_amp;
            let warm_patch = (cloud - 0.5) * (8.5 * aged_boost);
            let crease = if do_crease {
                let c_noise = fast_grid_noise(u2, v2, 7, 3, seed ^ 0x2468_ACE0);
                ((c_noise - 0.5) * 4.0 * patina).clamp(-2.8, 2.8)
            } else {
                0.0
            };
            let delta = strand + warm_patch + crease;
            let off = x * 4;
            row_slice[off] = (base_r + delta).clamp(0.0, 255.0) as u8;
            row_slice[off + 1] = (base_g + delta * 0.96 - g_bias).clamp(0.0, 255.0) as u8;
            row_slice[off + 2] = (base_b + delta * 0.86 - b_bias).clamp(0.0, 255.0) as u8;
            row_slice[off + 3] = 255;
        }
    };
    #[cfg(feature = "parallel")]
    {
        use rayon::prelude::*;
        if row_bytes > 0 && h_usize >= 64 {
            out.par_chunks_mut(row_bytes)
                .enumerate()
                .for_each(|(y, row_slice)| fill_row(y, row_slice));
        } else if row_bytes > 0 {
            for (y, row_slice) in out.chunks_mut(row_bytes).enumerate() {
                fill_row(y, row_slice);
            }
        }
    }
    #[cfg(not(feature = "parallel"))]
    if row_bytes > 0 {
        for (y, row_slice) in out.chunks_mut(row_bytes).enumerate() {
            fill_row(y, row_slice);
        }
    }
    out
}

/// 光学叠墨混合：透明水墨/植物色走 Multiply 吸收，不透明矿物粉质（石青/蛤粉）按 `opaque_weight` 混合常规覆盖。
#[inline]
#[allow(clippy::too_many_arguments)]
fn blend_ink_optical(
    dr: f32,
    dg: f32,
    db: f32,
    sr: f32,
    sg: f32,
    sb: f32,
    alpha: f32,
    opaque_weight: f32,
) -> (f32, f32, f32) {
    let a = alpha.clamp(0.0, 1.0);
    let mr = dr * (1.0 - a + a * sr);
    let mg = dg * (1.0 - a + a * sg);
    let mb = db * (1.0 - a + a * sb);
    if opaque_weight <= 1e-4 {
        return (mr, mg, mb);
    }
    let or = dr * (1.0 - a) + sr * a;
    let og = dg * (1.0 - a) + sg * a;
    let ob = db * (1.0 - a) + sb * a;
    let t = opaque_weight.clamp(0.0, 0.85);
    (mr + (or - mr) * t, mg + (og - mg) * t, mb + (ob - mb) * t)
}
