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
    /// 绢本（V4.6）：细密经纬丝织纹理 + 沿经纬向各向异性细腻微渗，适合工笔、院体与宋画。
    SilkWeave,
    /// 洒金宣 / 粉蜡笺（V4.6）：生宣基底上散布斥水金箔片，行笔扫过金片自然露金留白。
    GoldFleckXuan,
}

impl XuanPaperKind {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "xuan_semi" | "semi" | "half_sized" | "半生熟" | "半熟宣" => Self::XuanSemi,
            "xuan_sized" | "sized" | "shuxuan" | "熟宣" | "矾宣" => Self::XuanSized,
            "pi_paper" | "pizhi" | "ma_zhi" | "皮纸" | "麻纸" => Self::PiPaper,
            "xuan_aged" | "aged_xuan" | "antique_xuan" | "antique" | "antique_tea"
            | "antique_hemp_laid" | "仿古宣" | "旧宣" => Self::XuanAged,
            "silk_weave" | "silk" | "juanben" | "绢" | "绢本" | "生绢" | "熟绢" => {
                Self::SilkWeave
            }
            "gold_fleck_xuan" | "sajin" | "sajin_xuan" | "waxed_xuan" | "洒金宣" | "粉蜡笺" => {
                Self::GoldFleckXuan
            }
            _ => Self::XuanRaw,
        }
    }
}

/// 墨胶与烟粒物理类型（V4.6）：控制胶—烟分离、干湿色差与积墨透底层次。
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InkGlueKind {
    #[default]
    Default,
    /// 松烟墨：偏冷青黑、微哑光、毛细渗透收敛、固着快。
    SongYan,
    /// 油烟墨：偏暖褐黑、墨韵清透、边缘柔润微晕。
    YouYan,
    /// 宿墨：隔夜脱胶，炭黑核心沉实不散而清冽水晕大幅外扩分离。
    SuMo,
    /// 积墨：干透后反复叠画仍保留底层透亮层次，避免死黑发腻。
    JiMo,
    /// V6.0 涨墨（王铎/傅山连绵行草）：墨心焦黑留骨不散，外围大清水晕漫延至邻字边界而互不浑浊。
    ZhangMo,
}

impl InkGlueKind {
    pub fn parse(s: Option<&str>) -> Self {
        match s.unwrap_or("").trim().to_ascii_lowercase().as_str() {
            "songyan" | "song_yan" | "pine_soot" | "松烟" | "松烟墨" => Self::SongYan,
            "youyan" | "you_yan" | "oil_soot" | "油烟" | "油烟墨" => Self::YouYan,
            "sumo" | "su_mo" | "aged_ink" | "overnight" | "宿墨" => Self::SuMo,
            "jimo" | "ji_mo" | "layered_ink" | "积墨" => Self::JiMo,
            "zhangmo" | "zhang_mo" | "bloom_ink" | "涨墨" => Self::ZhangMo,
            _ => Self::Default,
        }
    }
}

/// 确定性洒金宣金箔斥水掩码（返回 `0.0..=1.0`，>0.5 为斥水金箔片中心，墨扫过自然露金留白）。
#[inline]
pub fn sample_gold_fleck_repel(x: i32, y: i32, seed: u64) -> f32 {
    // 24x24 像素稀疏抖动晶格，每格约 16% 概率出现一片不规则金箔（直径 2.5~6.5px）
    let cell = 24i32;
    let cx = x.div_euclid(cell);
    let cy = y.div_euclid(cell);
    let h_pres = grid_hash_2d(cx, cy, seed ^ 0x601D_F1EC);
    if h_pres < 0.84 {
        return 0.0;
    }
    let jx = grid_hash_2d(cx, cy, seed ^ 0x1122_3344) * 16.0 + 4.0;
    let jy = grid_hash_2d(cx, cy, seed ^ 0x5566_7788) * 16.0 + 4.0;
    let lx = x.rem_euclid(cell) as f32 - jx;
    let ly = y.rem_euclid(cell) as f32 - jy;
    let ang = grid_hash_2d(cx, cy, seed ^ 0x99AA_BBCC) * std::f32::consts::TAU;
    let (ca, sa) = (libm::cosf(ang), libm::sinf(ang));
    let rx = lx * ca + ly * sa;
    let ry = -lx * sa + ly * ca;
    let half_w = 1.4 + grid_hash_2d(cx, cy, seed ^ 0xCCDD_EEFF) * 2.2;
    let half_h = 1.1 + grid_hash_2d(cx, cy, seed ^ 0x7788_99AA) * 1.9;
    // 方角微不规则金箔切边
    let d = (rx.abs() / half_w).max(ry.abs() / half_h);
    1.0 - smoothstep(0.72, 1.05, d)
}

/// 图层区域干湿度窗口诊断报告（V4.6：辅助判断破墨/撞水/撞粉“七八分干”黄金时机）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayerWetnessReport {
    pub mean_water: f32,
    pub max_water: f32,
    pub wet_px: u32,
    pub semi_dry_px: u32,
    pub dry_px: u32,
    /// `"dry"` | `"semi_dry_optimal"` | `"wet"` | `"saturated"`
    pub phase: String,
    /// 中文创作时机建议
    pub recommended_technique: String,
    /// V5.5：预计还需风干多少秒进入 `semi_dry_optimal` 黄金半干破墨窗口（已达半干或已干透时为 0.0）
    #[serde(default)]
    pub estimated_semi_dry_seconds: f32,
}

/// V5.5：按 `advance_drying_layer` 指数蒸发曲线反推抵达半干窗口（target_w ≈ 0.34）的建议风干秒数。
#[inline]
pub fn estimate_semi_dry_seconds(mean_w: f32, evap_rate: f32) -> f32 {
    if mean_w <= 0.38 {
        return 0.0;
    }
    let evap_scale = (evap_rate / 0.008).clamp(0.85, 1.35);
    let secs = (libm::logf(mean_w / 0.34) / (0.078 * evap_scale)).clamp(0.5, 60.0);
    (secs * 10.0).round() / 10.0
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
            XuanPaperKind::SilkWeave => Self {
                paper_type: XuanPaperKind::SilkWeave,
                fiber_anisotropy: 0.64,
                roughness_amp: 0.34,
                absorb_rate: 0.075,
                capillary_thresh: 0.09,
                evap_rate: 0.0095,
            },
            XuanPaperKind::GoldFleckXuan => Self {
                paper_type: XuanPaperKind::GoldFleckXuan,
                fiber_anisotropy: 0.54,
                roughness_amp: 0.76,
                absorb_rate: 0.17,
                capillary_thresh: 0.014,
                evap_rate: 0.0082,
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

/// 低频域扭曲（32px 尺度非周期有机弯曲），彻底消除固定 23°/71° 斜向编织网格感。
#[inline]
fn aperiodic_warp(x: i32, y: i32, seed: u64) -> (i32, i32) {
    let wx = ((fast_grid_noise(x, y, 5, 5, seed ^ 0x3C6E_F372) - 0.5) * 22.0) as i32;
    let wy = ((fast_grid_noise(x + 29, y - 47, 5, 5, seed ^ 0xBB67_AE85) - 0.5) * 22.0) as i32;
    (x + wx, y + wy)
}

/// 确定性采样无网格各向同性宣纸 3D 微地形高度 `h(x, y) ∈ [0.0, 1.0]`（V4.4 需求 5）。
///
/// 采用 32px 低频域扭曲 + 多频非周期纤维束 + 各向同性纸浆云纹叠加，
/// 彻底消除正交或固定斜角编织网格纹与周期性平铺感。
#[inline]
pub fn sample_paper_height(x: i32, y: i32, spec: &PaperSubstrateSpec, seed: u64) -> f32 {
    let (wx, wy) = aperiodic_warp(x, y, seed);
    let (u1, v1) = rot_23(wx, wy);
    let (u2, v2) = rot_71(wx + 13, wy - 19);
    let (u3, v3) = rot_37(x - 11, y + 23);
    let f1 = fast_grid_noise(u1, v1, 3, 2, seed ^ 0xA1B2_C3D4);
    let f2 = fast_grid_noise(u2, v2, 2, 3, seed ^ 0x5E6F_7081);
    let cloud = fast_grid_noise(wx, wy, 4, 4, seed ^ 0x243F_6A88);
    let grain = fast_grid_noise(u3, v3, 1, 1, seed ^ 0x9988_7766);

    let raw_h = f1 * 0.38 + f2 * 0.34 + cloud * 0.20 + grain * 0.08;
    let amp = spec.roughness_amp.clamp(0.1, 1.0);
    (0.5 + (raw_h - 0.5) * (0.48 + 1.15 * amp)).clamp(0.0, 1.0)
}

/// 极速单次纸纹采样（域扭曲 + 温和各向异性纤维 + 纸浆云纹，与 `sample_paper_height` 峰谷对齐，零斜向编织网格感）。
#[inline]
pub fn sample_paper_height_fast(x: i32, y: i32, spec: &PaperSubstrateSpec, seed: u64) -> f32 {
    let (wx, wy) = aperiodic_warp(x, y, seed);
    let (u1, v1) = rot_23(wx, wy);
    let (u2, v2) = rot_71(wx + 13, wy - 19);
    let f1 = fast_grid_noise(u1, v1, 3, 2, seed ^ 0xA1B2_C3D4);
    let f2 = fast_grid_noise(u2, v2, 2, 3, seed ^ 0x5E6F_7081);
    let cloud = fast_grid_noise(wx, wy, 4, 4, seed ^ 0x243F_6A88);
    let raw_h = f1 * 0.42 + f2 * 0.38 + cloud * 0.20;
    let amp = spec.roughness_amp.clamp(0.1, 1.0);
    (0.5 + (raw_h - 0.5) * (0.48 + 1.15 * amp)).clamp(0.0, 1.0)
}

/// V4.5 像素级高频宣纸微纤维脉络采样 `v(x, y) ∈ [0.0, 1.0]`（域扭曲非正交旋转，零网格感）。
/// 用于笔触边缘有机纤维咬边微扰动与双相毛细微渗丝缕导通率。
#[inline]
pub fn sample_micro_vein_fast(x: i32, y: i32, seed: u64) -> f32 {
    let (wx, wy) = aperiodic_warp(x, y, seed ^ 0x1357_9BDF);
    let (u1, v1) = rot_23(wx + 7, wy - 5);
    let (u2, v2) = rot_71(wx - 11, wy + 13);
    let f1 = fast_grid_noise(u1, v1, 2, 1, seed ^ 0x6B2D_91F3);
    let f2 = fast_grid_noise(u2, v2, 1, 2, seed ^ 0xC419_3E5A);
    let fine = grid_hash_2d(x, y, seed ^ 0x9F11_2C7B);
    (f1 * 0.42 + f2 * 0.38 + fine * 0.20).clamp(0.0, 1.0)
}

/// 融合单遍采样宣纸高度与高频微纤维脉络（复用域扭曲旋转坐标，消除大面积低饱和湿染斜向网格）。
#[inline]
pub fn sample_paper_height_and_vein_fast(
    x: i32,
    y: i32,
    spec: &PaperSubstrateSpec,
    seed: u64,
) -> (f32, f32) {
    let (wx, wy) = aperiodic_warp(x, y, seed);
    let (u1, v1) = rot_23(wx, wy);
    let (u2, v2) = rot_71(wx + 13, wy - 19);
    let f1 = fast_grid_noise(u1, v1, 3, 2, seed ^ 0xA1B2_C3D4);
    let f2 = fast_grid_noise(u2, v2, 2, 3, seed ^ 0x5E6F_7081);
    let cloud = fast_grid_noise(wx, wy, 4, 4, seed ^ 0x243F_6A88);
    let raw_h = f1 * 0.38 + f2 * 0.34 + cloud * 0.28;
    let amp = spec.roughness_amp.clamp(0.1, 1.0);
    let paper_h = (0.5 + (raw_h - 0.5) * (0.45 + 1.10 * amp)).clamp(0.0, 1.0);
    let fine1 = grid_hash_2d(u1 >> 1, v1, seed ^ 0x6B2D_91F3);
    let fine2 = grid_hash_2d(u2, v2 >> 1, seed ^ 0xC419_3E5A);
    let vein = (fine1 * 0.52 + fine2 * 0.48).clamp(0.0, 1.0);
    (paper_h, vein)
}

/// 枯笔飞白真物理挂墨掩码（结合含水、压力、行笔速度与 3D 纸面微地形高度 `h`）。
/// 疾笔高速扫过（`speed_split > 0`）会降低纸谷吃墨时间，自然透出苍劲「疾笔飞白」；缓行滞笔则保持饱满。
#[inline]
pub fn dry_brush_grazing_mask_with_speed(
    water: f32,
    pressure: f32,
    speed_split: f32,
    paper_h: f32,
    roughness_amp: f32,
) -> f32 {
    let speed_penalty = speed_split.clamp(0.0, 1.0) * 0.16;
    let wetness_supply = (water * 0.72 + pressure * 0.48 - speed_penalty).clamp(0.0, 1.2);
    if wetness_supply >= 0.78 {
        return 1.0;
    }
    let dryness = ((0.78 - wetness_supply) / 0.78).clamp(0.0, 1.0);
    let cutoff = (0.18 + dryness * (0.48 + 0.24 * roughness_amp)).clamp(0.05, 0.86);
    smoothstep(cutoff - 0.12, cutoff + 0.12, paper_h)
}

/// 枯笔飞白真物理挂墨掩码（静态/默认速度入口）。
#[inline]
pub fn dry_brush_grazing_mask(water: f32, pressure: f32, paper_h: f32, roughness_amp: f32) -> f32 {
    dry_brush_grazing_mask_with_speed(water, pressure, 0.0, paper_h, roughness_amp)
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
    pub fn color_and_opaque(&self, idx: usize) -> (f32, f32, f32, f32) {
        (
            self.pigment_r_f32(idx),
            self.pigment_g_f32(idx),
            self.pigment_b_f32(idx),
            self.opaque_f32(idx),
        )
    }

    #[inline]
    pub fn scale_mass(&mut self, idx: usize, factor: f32) {
        let f = factor.clamp(0.0, 1.0);
        let cur = self.mass_q[idx] as f32;
        self.mass_q[idx] = (cur * f + 0.5).clamp(0.0, 65535.0) as u16;
    }

    #[inline]
    pub fn deposit_fixed(&mut self, idx: usize, dm: f32, r: f32, g: f32, b: f32, is_opaque: f32) {
        if dm <= 1e-5 {
            return;
        }
        let old_q = self.mass_q[idx];
        let (nr, ng, nb, no, new_m) = if old_q == 0 {
            (r, g, b, is_opaque, dm.min(FIX_MASS_MAX))
        } else {
            let old_m = old_q as f32 * (1.0 / FIX_MASS_TO_U16);
            let new_m = (old_m + dm).min(FIX_MASS_MAX);
            let old_r = self.pigment_r_f32(idx);
            let old_g = self.pigment_g_f32(idx);
            let old_b = self.pigment_b_f32(idx);
            let old_luma = 0.299 * old_r + 0.587 * old_g + 0.114 * old_b;
            let new_luma = 0.299 * r + 0.587 * g + 0.114 * b;
            // 重碳黑（低明度）固着在较浅矿物/赭石底色上时，光学吸收着色力显著占优
            let dark_dom = if new_luma < 0.24 && old_luma > new_luma + 0.12 {
                ((old_luma - new_luma - 0.12) / 0.22).clamp(0.0, 1.0)
                    * ((0.24 - new_luma) / 0.16).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let opaque_dom = ((is_opaque - 0.50) / 0.30).clamp(0.0, 1.0);
            let col_dom = dark_dom.max(opaque_dom);
            let w_new = dm * (1.0 + 3.0 * col_dom);
            let col_inv = 1.0 / (old_m + w_new).max(1e-6);
            (
                (old_r * old_m + r * w_new) * col_inv,
                (old_g * old_m + g * w_new) * col_inv,
                (old_b * old_m + b * w_new) * col_inv,
                (self.opaque_f32(idx) * old_m + is_opaque * w_new) * col_inv,
                new_m,
            )
        };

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
    /// 画布级柔和炭黑呼吸底限（0.0=关闭，>0 如 0.11≈RGB 28 时多层叠墨保留丝绒炭黑与宣纸微粒，不塌陷为死黑）。
    pub ink_floor_luma: f32,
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
            ink_floor_luma: 0.0,
        }
    }

    /// 清空全部墨迹瓦片但保留已预计算的宣纸纤维微地形缓存（供逆向拟合高频重渲复用）。
    pub fn clear_ink_keep_fibers(&mut self) {
        self.fluid_tiles.clear();
        self.fixture_tiles.clear();
        self.alum_tiles.clear();
        self.ink_floor_luma = 0.0;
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
        // V5.2 性能优化：空图层（首笔或未落墨）直接返回空快照，避免分配 4 份零缓冲
        if r.is_empty() || (self.fixture_tiles.is_empty() && self.fluid_tiles.is_empty()) {
            return LayerPreStrokeSnapshot {
                rect: PixelRect::empty(),
                total_m: Vec::new(),
                premul_r: Vec::new(),
                premul_g: Vec::new(),
                premul_b: Vec::new(),
            };
        }
        let tx0 = r.x0.div_euclid(TILE_SIZE as i32);
        let tx1 = (r.x1 - 1).div_euclid(TILE_SIZE as i32);
        let ty0 = r.y0.div_euclid(TILE_SIZE as i32);
        let ty1 = (r.y1 - 1).div_euclid(TILE_SIZE as i32);

        // V5.4 性能优化：若目标矩形内无任何已有墨迹瓦片，直接零分配返回空快照，同时让后续 delta 渲染走极速无快照分支
        let mut any_tile = false;
        'probe: for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let coord = TileCoord::new(tx, ty);
                if self.fixture_tiles.get(coord).is_some() || self.fluid_tiles.get(coord).is_some()
                {
                    any_tile = true;
                    break 'probe;
                }
            }
        }
        if !any_tile {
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

        let process_snap_band = |ty: i32,
                                 band_gy0: i32,
                                 bm: &mut [f32],
                                 br: &mut [f32],
                                 bg: &mut [f32],
                                 bb: &mut [f32]| {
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

                match (fix, flu) {
                    (Some(ft), Some(fl)) => {
                        for ly in ly0..ly1 {
                            let py = (oy + ly as i32 - band_gy0) as usize;
                            let row_tile = ly * TILE_SIZE;
                            let row_out = py * w;
                            for lx in lx0..lx1 {
                                let tidx = row_tile + lx;
                                let mut m_sum = 0.0f32;
                                let (mut sr, mut sg, mut sb) = (0.0f32, 0.0f32, 0.0f32);
                                if ft.mass_q[tidx] > 0 {
                                    let m = ft.mass(tidx);
                                    m_sum += m;
                                    sr += ft.pigment_r_f32(tidx) * m;
                                    sg += ft.pigment_g_f32(tidx) * m;
                                    sb += ft.pigment_b_f32(tidx) * m;
                                }
                                let fm = fl.pigment_mass[tidx];
                                if fm > 1e-4 {
                                    m_sum += fm;
                                    sr += fl.pigment_r[tidx] * fm;
                                    sg += fl.pigment_g[tidx] * fm;
                                    sb += fl.pigment_b[tidx] * fm;
                                }
                                if m_sum > 1e-4 {
                                    let oidx = row_out + (ox + lx as i32 - r.x0) as usize;
                                    bm[oidx] = m_sum;
                                    br[oidx] = sr;
                                    bg[oidx] = sg;
                                    bb[oidx] = sb;
                                }
                            }
                        }
                    }
                    (Some(ft), None) => {
                        for ly in ly0..ly1 {
                            let py = (oy + ly as i32 - band_gy0) as usize;
                            let row_tile = ly * TILE_SIZE;
                            let row_out = py * w;
                            for lx in lx0..lx1 {
                                let tidx = row_tile + lx;
                                if ft.mass_q[tidx] == 0 {
                                    continue;
                                }
                                let m = ft.mass(tidx);
                                if m > 1e-4 {
                                    let oidx = row_out + (ox + lx as i32 - r.x0) as usize;
                                    bm[oidx] = m;
                                    br[oidx] = ft.pigment_r_f32(tidx) * m;
                                    bg[oidx] = ft.pigment_g_f32(tidx) * m;
                                    bb[oidx] = ft.pigment_b_f32(tidx) * m;
                                }
                            }
                        }
                    }
                    (None, Some(fl)) => {
                        for ly in ly0..ly1 {
                            let py = (oy + ly as i32 - band_gy0) as usize;
                            let row_tile = ly * TILE_SIZE;
                            let row_out = py * w;
                            for lx in lx0..lx1 {
                                let tidx = row_tile + lx;
                                let m = fl.pigment_mass[tidx];
                                if m > 1e-4 {
                                    let oidx = row_out + (ox + lx as i32 - r.x0) as usize;
                                    bm[oidx] = m;
                                    br[oidx] = fl.pigment_r[tidx] * m;
                                    bg[oidx] = fl.pigment_g[tidx] * m;
                                    bb[oidx] = fl.pigment_b[tidx] * m;
                                }
                            }
                        }
                    }
                    (None, None) => {}
                }
            }
        };

        #[cfg(feature = "parallel")]
        let use_par = len >= 16_384 && ty1 > ty0;
        #[cfg(not(feature = "parallel"))]
        let use_par = false;

        if use_par {
            #[cfg(feature = "parallel")]
            {
                use rayon::prelude::*;
                let mut bands = Vec::with_capacity((ty1 - ty0 + 1) as usize);
                let mut rem_m = total_m.as_mut_slice();
                let mut rem_r = premul_r.as_mut_slice();
                let mut rem_g = premul_g.as_mut_slice();
                let mut rem_b = premul_b.as_mut_slice();
                for ty in ty0..=ty1 {
                    let band_gy0 = (ty * TILE_SIZE as i32).max(r.y0);
                    let band_gy1 = ((ty + 1) * TILE_SIZE as i32).min(r.y1);
                    let band_len = (band_gy1 - band_gy0).max(0) as usize * w;
                    let (bm, nm) = rem_m.split_at_mut(band_len);
                    let (br, nr) = rem_r.split_at_mut(band_len);
                    let (bg, ng) = rem_g.split_at_mut(band_len);
                    let (bb, nb) = rem_b.split_at_mut(band_len);
                    rem_m = nm;
                    rem_r = nr;
                    rem_g = ng;
                    rem_b = nb;
                    bands.push((ty, band_gy0, bm, br, bg, bb));
                }
                bands
                    .into_par_iter()
                    .for_each(|(ty, band_gy0, bm, br, bg, bb)| {
                        process_snap_band(ty, band_gy0, bm, br, bg, bb);
                    });
            }
        } else {
            for ty in ty0..=ty1 {
                process_snap_band(
                    ty,
                    r.y0,
                    &mut total_m,
                    &mut premul_r,
                    &mut premul_g,
                    &mut premul_b,
                );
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

    /// 图层级渐近软膝墨底限幅（asymptotic `ink_floor_luma`）：
    /// 对低色度墨色（`chroma < 0.08`）施加带宣纸微粒的软膝抬升，使单遍与多遍叠墨均稳定在
    /// `ink_floor_luma ± 0.02` 内而绝不塌陷为死黑，同时完全保留彩色颜料色相。
    #[inline(always)]
    pub(crate) fn apply_ink_floor_luma_rgb(
        dr: f32,
        dg: f32,
        db: f32,
        gx: i32,
        gy: i32,
        ink_floor_luma: f32,
        seed: u64,
    ) -> (f32, f32, f32) {
        if ink_floor_luma <= 1e-4 {
            return (dr, dg, db);
        }
        let lum = 0.299 * dr + 0.587 * dg + 0.114 * db;
        let chroma = dr.max(dg).max(db) - dr.min(dg).min(db);
        let floor_base = ink_floor_luma.clamp(0.0, 0.45);
        let knee = (floor_base + 0.16).min(0.95);
        if chroma < 0.08 && lum < knee {
            let grain = fast_grid_noise(gx, gy, 2, 2, seed ^ 0x51A7_9C3B);
            let floor_eff = (floor_base + (grain - 0.5) * 0.018).clamp(0.0, 0.92);
            let span = (knee - floor_eff).max(1e-4);
            let lifted = if lum <= floor_eff {
                let depth = ((floor_eff - lum) / span).clamp(0.0, 6.0);
                let residual = span * 0.12 * libm::expf(-depth * 2.2);
                (floor_eff + residual).min(knee)
            } else {
                let u = ((knee - lum) / span).clamp(0.0, 1.0);
                let soft = 1.0 - libm::expf(-u * 1.85);
                let norm = 1.0 - libm::expf(-1.85);
                knee - span * (soft / norm) * 0.88
            };
            let lift = (lifted - lum).max(0.0);
            // 丝绒温润炭光：微暖宣纸炭韵（R > G > B）避免暗部发灰发闷
            (
                (dr + lift * 1.02).min(1.0),
                (dg + lift * 0.98).min(1.0),
                (db + lift * 0.92).min(1.0),
            )
        } else {
            (dr, dg, db)
        }
    }

    /// 重墨叠压“黑中有透、重而不浊”微光与宣纸纤维透亮调制：
    /// 仅对低色度浓焦墨（`chroma < 0.08 && lum < 0.26 && total_mass > 0.65`）生效，
    /// 1) 宣纸表层高纤维微脊透出极微弱暖纸底光（黑中有透）；
    /// 2) 重墨厚叠（`total_mass > 1.15`）呈现松烟/油烟墨胶温润微暖炭光，破除暗部死闷平板感。
    #[inline(always)]
    pub(crate) fn apply_ink_luster_and_translucency_rgb(
        dr: f32,
        dg: f32,
        db: f32,
        gx: i32,
        gy: i32,
        total_mass: f32,
        seed: u64,
    ) -> (f32, f32, f32) {
        if total_mass <= 0.65 {
            return (dr, dg, db);
        }
        let lum = 0.299 * dr + 0.587 * dg + 0.114 * db;
        let chroma = dr.max(dg).max(db) - dr.min(dg).min(db);
        if chroma >= 0.08 || lum >= 0.26 {
            return (dr, dg, db);
        }
        let dark_w = ((0.26 - lum) * (1.0 / 0.20)).clamp(0.0, 1.0);
        let over_t = ((total_mass - 1.65) * (1.0 / 1.35)).clamp(0.0, 1.0);
        let over_s = over_t * over_t * (3.0 - 2.0 * over_t);
        // 1. 宣纸微纤维高脊透光与松烟细颗粒起伏（黑中有透、焦而不死）
        let f_fine = fast_grid_noise(gx, gy, 2, 2, seed ^ 0x61C8_8647);
        let f_mid = fast_grid_noise(gx, gy, 5, 5, seed ^ 0x9E37_79B9);
        let crest_raw = ((f_fine * 0.56 + f_mid * 0.44 - 0.54) * (1.0 / 0.46)).clamp(0.0, 1.0);
        let gleam = crest_raw * crest_raw * (0.030 + 0.026 * over_s) * dark_w;
        let soot_grain = ((f_fine - 0.48) * (0.012 + 0.010 * over_s)
            + (f_mid - 0.50) * (0.008 + 0.008 * over_s))
            * dark_w;
        // 2. 重墨叠压（total_mass > 1.65）松烟/油烟胶质温润暖黑光泽，单笔纵向渐变保持严格单调
        let sheen = if total_mass > 1.65 {
            let macro_n = fast_grid_noise(gx, gy, 15, 15, seed ^ 0xC2B2_AE35);
            over_s * (0.016 + 0.026 * macro_n + 0.010 * f_mid) * dark_w
        } else {
            0.0
        };
        let add_r = (gleam * 1.08 + sheen * 1.22 + soot_grain * 1.05).max(-0.008);
        let add_g = (gleam * 0.98 + sheen * 0.98 + soot_grain * 0.96).max(-0.008);
        let add_b = (gleam * 0.84 + sheen * 0.72 + soot_grain * 0.84).max(-0.008);
        (
            (dr + add_r).clamp(0.0, 1.0),
            (dg + add_g).clamp(0.0, 1.0),
            (db + add_b).clamp(0.0, 1.0),
        )
    }

    /// 针对 `ink_multiply` 与 `src-over` 共享的渐近 Alpha 软膝封顶：
    /// 对低色度墨色（`chroma < 0.08`）根据宣纸基准亮度与墨粉亮度计算最大允许不透明度 `a_cap`，
    /// 将累计不透明度平滑封顶于 `a_cap` 以下，避免多笔 `ink_multiply` 叠乘绕过 `ink_floor_luma` 塌陷为死黑。
    #[inline(always)]
    fn soft_knee_2_6_lut() -> &'static [f32; 1025] {
        static LUT: OnceLock<[f32; 1025]> = OnceLock::new();
        LUT.get_or_init(|| {
            let mut tbl = [0.0f32; 1025];
            let inv_norm = 1.0 / (1.0 - libm::expf(-2.6));
            for (i, slot) in tbl.iter_mut().enumerate() {
                let u = i as f32 * (1.0 / 1024.0);
                *slot = (1.0 - libm::expf(-u * 2.6)) * inv_norm;
            }
            tbl
        })
    }

    #[inline(always)]
    fn soft_knee_2_6(u: f32) -> f32 {
        let lut = Self::soft_knee_2_6_lut();
        let x = u.clamp(0.0, 1.0) * 1024.0;
        let idx = (x as usize).min(1023);
        let frac = x - idx as f32;
        lut[idx] + (lut[idx + 1] - lut[idx]) * frac
    }

    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn soft_cap_ink_alpha(
        a: f32,
        pr: f32,
        pg: f32,
        pb: f32,
        gx: i32,
        gy: i32,
        ink_floor_luma: f32,
        seed: u64,
    ) -> (f32, f32) {
        let chroma = pr.max(pg).max(pb) - pr.min(pg).min(pb);
        let l_p = (0.299 * pr + 0.587 * pg + 0.114 * pb).clamp(0.0, 1.0);
        let f = (1.0 - l_p).max(1e-3);
        if ink_floor_luma <= 1e-4 || chroma >= 0.08 {
            return (a.clamp(0.0, 1.0), f);
        }
        let grain = fast_grid_noise(gx, gy, 2, 2, seed ^ 0x51A7_9C3B);
        let floor_base = ink_floor_luma.clamp(0.0, 0.45);
        let floor_eff = (floor_base + (grain - 0.5) * 0.018).clamp(0.0, 0.90);
        // 采用保守熟/生宣纸基准亮度 0.90，确保偏暖旧宣纸上多遍叠墨也不跌破 floor_eff
        let a_cap = ((1.0 - floor_eff * (1.0 / 0.90f32)) / f).clamp(0.0, 1.0);
        if a_cap >= 0.999 {
            return (a.clamp(0.0, 1.0), f);
        }
        let a_clamped = a.clamp(0.0, 1.0);
        let knee_start = a_cap * 0.65;
        let a_eff = if a_clamped <= knee_start {
            a_clamped
        } else {
            let u = ((a_clamped - knee_start) / (1.0 - knee_start).max(1e-4)).clamp(0.0, 1.0);
            let span = (a_cap - knee_start).max(0.0);
            knee_start + span * Self::soft_knee_2_6(u)
        };
        (a_eff.min(a_cap), f)
    }

    /// 对同一像素的 `(a_new, a_old)` 一次性计算共享的 `chroma / l_p / fast_grid_noise / a_cap`，
    /// 避免增量 Delta 导出在重叠像素上重复求值噪声与软膝参数。
    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn soft_cap_ink_alpha_pair(
        a_new: f32,
        a_old: f32,
        pr: f32,
        pg: f32,
        pb: f32,
        gx: i32,
        gy: i32,
        ink_floor_luma: f32,
        seed: u64,
    ) -> (f32, f32, f32) {
        let chroma = pr.max(pg).max(pb) - pr.min(pg).min(pb);
        let l_p = (0.299 * pr + 0.587 * pg + 0.114 * pb).clamp(0.0, 1.0);
        let f = (1.0 - l_p).max(1e-3);
        if ink_floor_luma <= 1e-4 || chroma >= 0.08 {
            return (a_new.clamp(0.0, 1.0), a_old.clamp(0.0, 1.0), f);
        }
        let grain = fast_grid_noise(gx, gy, 2, 2, seed ^ 0x51A7_9C3B);
        let floor_base = ink_floor_luma.clamp(0.0, 0.45);
        let floor_eff = (floor_base + (grain - 0.5) * 0.018).clamp(0.0, 0.90);
        let a_cap = ((1.0 - floor_eff * (1.0 / 0.90f32)) / f).clamp(0.0, 1.0);
        if a_cap >= 0.999 {
            return (a_new.clamp(0.0, 1.0), a_old.clamp(0.0, 1.0), f);
        }
        let knee_start = a_cap * 0.65;
        let inv_denom = 1.0 / (1.0 - knee_start).max(1e-4);
        let span = (a_cap - knee_start).max(0.0);
        let apply = |a: f32| -> f32 {
            let ac = a.clamp(0.0, 1.0);
            let eff = if ac <= knee_start {
                ac
            } else {
                let u = ((ac - knee_start) * inv_denom).clamp(0.0, 1.0);
                knee_start + span * Self::soft_knee_2_6(u)
            };
            eff.min(a_cap)
        };
        (apply(a_new), apply(a_old), f)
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
        let has_snap = !sr.is_empty();
        let sw = sr.width();

        let ink_floor_luma = self.ink_floor_luma;
        let floor_seed = self.seed;

        #[inline(always)]
        #[allow(clippy::too_many_arguments)]
        fn write_delta_px(
            rgba: &mut [u8],
            off: usize,
            gx: i32,
            gy: i32,
            ink_floor_luma: f32,
            floor_seed: u64,
            new_m: f32,
            nr: f32,
            ng: f32,
            nb: f32,
            old_m: f32,
            old_r: f32,
            old_g: f32,
            old_b: f32,
        ) {
            let dm = new_m - old_m;
            if dm <= 1e-4 {
                return;
            }
            let inv_dm = 1.0 / dm;
            let raw_r = ((nr - old_r).max(0.0) * inv_dm).clamp(0.0, 1.0);
            let raw_g = ((ng - old_g).max(0.0) * inv_dm).clamp(0.0, 1.0);
            let raw_b = ((nb - old_b).max(0.0) * inv_dm).clamp(0.0, 1.0);
            let inv_nm = 1.0 / new_m.max(1e-5);
            let tot_r = (nr * inv_nm).clamp(0.0, 1.0);
            let tot_g = (ng * inv_nm).clamp(0.0, 1.0);
            let tot_b = (nb * inv_nm).clamp(0.0, 1.0);

            // 对无彩色墨直接施加累计 Alpha 渐近软膝封顶，再按 ink_multiply 精确反解 a_delta：
            // (1 - a_old_eff * f) * (1 - a_delta * f) = (1 - a_new_eff * f)
            // 当累计墨量已触底时 a_delta 自动归零，无论多笔叠加多少次都不再塌陷为死黑。
            let a_new_raw = ink_mass_to_alpha(new_m);
            let a_delta = if old_m <= 1e-5 {
                let (a_new_eff, _) = LayerXuanState::soft_cap_ink_alpha(
                    a_new_raw,
                    tot_r,
                    tot_g,
                    tot_b,
                    gx,
                    gy,
                    ink_floor_luma,
                    floor_seed,
                );
                a_new_eff
            } else {
                let a_old_raw = ink_mass_to_alpha(old_m);
                let (a_new_eff, a_old_eff, f) = LayerXuanState::soft_cap_ink_alpha_pair(
                    a_new_raw,
                    a_old_raw,
                    tot_r,
                    tot_g,
                    tot_b,
                    gx,
                    gy,
                    ink_floor_luma,
                    floor_seed,
                );
                if a_old_eff < 1e-5 {
                    a_new_eff
                } else if a_new_eff <= a_old_eff + 1e-5 || a_old_eff * f >= 0.999 {
                    0.0
                } else {
                    ((a_new_eff - a_old_eff) / (1.0 - a_old_eff * f)).clamp(0.0, 1.0)
                }
            };
            if a_delta <= 1e-4 {
                return;
            }
            let (out_r, out_g, out_b) = LayerXuanState::apply_ink_luster_and_translucency_rgb(
                raw_r, raw_g, raw_b, gx, gy, new_m, floor_seed,
            );
            rgba[off] = (out_r * 255.0 + 0.5) as u8;
            rgba[off + 1] = (out_g * 255.0 + 0.5) as u8;
            rgba[off + 2] = (out_b * 255.0 + 0.5) as u8;
            rgba[off + 3] = (a_delta * 255.0 + 0.5) as u8;
        }

        let tx0 = r.x0.div_euclid(TILE_SIZE as i32);
        let tx1 = (r.x1 - 1).div_euclid(TILE_SIZE as i32);
        let ty0 = r.y0.div_euclid(TILE_SIZE as i32);
        let ty1 = (r.y1 - 1).div_euclid(TILE_SIZE as i32);

        let process_delta_band = |ty: i32, band_gy0: i32, band_rgba: &mut [u8]| {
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
                let tile_hits_snap = has_snap
                    && ox + (lx1 as i32) > sr.x0
                    && ox + (lx0 as i32) < sr.x1
                    && oy + (ly1 as i32) > sr.y0
                    && oy + (ly0 as i32) < sr.y1;

                // 按 (fix, flu) 组合与是否命中快照外提分支，消除热循环内每像素判空
                for ly in ly0..ly1 {
                    let gy = oy + ly as i32;
                    let py = (gy - band_gy0) as usize;
                    let row_tile = ly * TILE_SIZE;
                    let row_out = py * w;
                    let in_snap_y = tile_hits_snap && gy >= sr.y0 && gy < sr.y1;
                    let snap_row = if in_snap_y {
                        (gy - sr.y0) as usize * sw
                    } else {
                        0
                    };

                    match (fix, flu) {
                        (Some(ft), Some(fl)) => {
                            for lx in lx0..lx1 {
                                let tidx = row_tile + lx;
                                let mut new_m = 0.0f32;
                                let (mut nr, mut ng, mut nb) = (0.0f32, 0.0f32, 0.0f32);
                                if ft.mass_q[tidx] > 0 {
                                    let m = ft.mass(tidx);
                                    new_m += m;
                                    nr += ft.pigment_r_f32(tidx) * m;
                                    ng += ft.pigment_g_f32(tidx) * m;
                                    nb += ft.pigment_b_f32(tidx) * m;
                                }
                                let fm = fl.pigment_mass[tidx];
                                if fm > 1e-4 {
                                    new_m += fm;
                                    nr += fl.pigment_r[tidx] * fm;
                                    ng += fl.pigment_g[tidx] * fm;
                                    nb += fl.pigment_b[tidx] * fm;
                                }
                                if new_m <= 1e-4 {
                                    continue;
                                }
                                let gx = ox + lx as i32;
                                let off = (row_out + (gx - r.x0) as usize) * 4;
                                if in_snap_y && gx >= sr.x0 && gx < sr.x1 {
                                    let sidx = snap_row + (gx - sr.x0) as usize;
                                    write_delta_px(
                                        band_rgba,
                                        off,
                                        gx,
                                        gy,
                                        ink_floor_luma,
                                        floor_seed,
                                        new_m,
                                        nr,
                                        ng,
                                        nb,
                                        snap.total_m[sidx],
                                        snap.premul_r[sidx],
                                        snap.premul_g[sidx],
                                        snap.premul_b[sidx],
                                    );
                                } else {
                                    write_delta_px(
                                        band_rgba,
                                        off,
                                        gx,
                                        gy,
                                        ink_floor_luma,
                                        floor_seed,
                                        new_m,
                                        nr,
                                        ng,
                                        nb,
                                        0.0,
                                        0.0,
                                        0.0,
                                        0.0,
                                    );
                                }
                            }
                        }
                        (Some(ft), None) => {
                            for lx in lx0..lx1 {
                                let tidx = row_tile + lx;
                                if ft.mass_q[tidx] == 0 {
                                    continue;
                                }
                                let new_m = ft.mass(tidx);
                                if new_m <= 1e-4 {
                                    continue;
                                }
                                let nr = ft.pigment_r_f32(tidx) * new_m;
                                let ng = ft.pigment_g_f32(tidx) * new_m;
                                let nb = ft.pigment_b_f32(tidx) * new_m;
                                let gx = ox + lx as i32;
                                let off = (row_out + (gx - r.x0) as usize) * 4;
                                if in_snap_y && gx >= sr.x0 && gx < sr.x1 {
                                    let sidx = snap_row + (gx - sr.x0) as usize;
                                    write_delta_px(
                                        band_rgba,
                                        off,
                                        gx,
                                        gy,
                                        ink_floor_luma,
                                        floor_seed,
                                        new_m,
                                        nr,
                                        ng,
                                        nb,
                                        snap.total_m[sidx],
                                        snap.premul_r[sidx],
                                        snap.premul_g[sidx],
                                        snap.premul_b[sidx],
                                    );
                                } else {
                                    write_delta_px(
                                        band_rgba,
                                        off,
                                        gx,
                                        gy,
                                        ink_floor_luma,
                                        floor_seed,
                                        new_m,
                                        nr,
                                        ng,
                                        nb,
                                        0.0,
                                        0.0,
                                        0.0,
                                        0.0,
                                    );
                                }
                            }
                        }
                        (None, Some(fl)) => {
                            for lx in lx0..lx1 {
                                let tidx = row_tile + lx;
                                let new_m = fl.pigment_mass[tidx];
                                if new_m <= 1e-4 {
                                    continue;
                                }
                                let nr = fl.pigment_r[tidx] * new_m;
                                let ng = fl.pigment_g[tidx] * new_m;
                                let nb = fl.pigment_b[tidx] * new_m;
                                let gx = ox + lx as i32;
                                let off = (row_out + (gx - r.x0) as usize) * 4;
                                if in_snap_y && gx >= sr.x0 && gx < sr.x1 {
                                    let sidx = snap_row + (gx - sr.x0) as usize;
                                    write_delta_px(
                                        band_rgba,
                                        off,
                                        gx,
                                        gy,
                                        ink_floor_luma,
                                        floor_seed,
                                        new_m,
                                        nr,
                                        ng,
                                        nb,
                                        snap.total_m[sidx],
                                        snap.premul_r[sidx],
                                        snap.premul_g[sidx],
                                        snap.premul_b[sidx],
                                    );
                                } else {
                                    write_delta_px(
                                        band_rgba,
                                        off,
                                        gx,
                                        gy,
                                        ink_floor_luma,
                                        floor_seed,
                                        new_m,
                                        nr,
                                        ng,
                                        nb,
                                        0.0,
                                        0.0,
                                        0.0,
                                        0.0,
                                    );
                                }
                            }
                        }
                        (None, None) => {}
                    }
                }
            }
        };

        #[cfg(feature = "parallel")]
        let use_par = w * h >= 16_384 && ty1 > ty0;
        #[cfg(not(feature = "parallel"))]
        let use_par = false;

        if use_par {
            #[cfg(feature = "parallel")]
            {
                use rayon::prelude::*;
                let mut bands = Vec::with_capacity((ty1 - ty0 + 1) as usize);
                let mut rem = rgba.as_mut_slice();
                for ty in ty0..=ty1 {
                    let band_gy0 = (ty * TILE_SIZE as i32).max(r.y0);
                    let band_gy1 = ((ty + 1) * TILE_SIZE as i32).min(r.y1);
                    let band_bytes = (band_gy1 - band_gy0).max(0) as usize * w * 4;
                    let (band_rgba, rest) = rem.split_at_mut(band_bytes);
                    rem = rest;
                    bands.push((ty, band_gy0, band_rgba));
                }
                bands.into_par_iter().for_each(|(ty, band_gy0, band_rgba)| {
                    process_delta_band(ty, band_gy0, band_rgba);
                });
            }
        } else {
            for ty in ty0..=ty1 {
                process_delta_band(ty, r.y0, &mut rgba);
            }
        }
        rgba
    }

    /// V4.6：查询指定区域内的实时干湿度分布与“七八分干”破墨/撞水/撞粉窗口诊断。
    pub fn query_wetness_window(
        &self,
        rect: PixelRect,
        canvas_w: u32,
        canvas_h: u32,
    ) -> LayerWetnessReport {
        let r = rect.clamp_to_canvas(canvas_w, canvas_h);
        if r.is_empty() {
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
        let tx0 = r.x0.div_euclid(TILE_SIZE as i32);
        let tx1 = (r.x1 - 1).div_euclid(TILE_SIZE as i32);
        let ty0 = r.y0.div_euclid(TILE_SIZE as i32);
        let ty1 = (r.y1 - 1).div_euclid(TILE_SIZE as i32);

        let mut sum_w = 0.0f64;
        let mut max_w = 0.0f32;
        let mut wet_px = 0u32;
        let mut semi_dry_px = 0u32;
        let mut dry_px = 0u32;
        let mut inked_px = 0u32;

        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let coord = TileCoord::new(tx, ty);
                let flu = self.fluid_tiles.get(coord);
                let fix = self.fixture_tiles.get(coord);
                if flu.is_none() && fix.is_none() {
                    continue;
                }
                let (ox, oy) = coord.origin_px();
                let lx0 = (r.x0 - ox).max(0) as usize;
                let ly0 = (r.y0 - oy).max(0) as usize;
                let lx1 = (r.x1 - ox).min(TILE_SIZE as i32) as usize;
                let ly1 = (r.y1 - oy).min(TILE_SIZE as i32) as usize;
                for ly in ly0..ly1 {
                    let row = ly * TILE_SIZE;
                    for lx in lx0..lx1 {
                        let idx = row + lx;
                        let w = flu.map_or(0.0, |f| f.water[idx]);
                        let has_ink = fix.is_some_and(|ft| ft.mass_q[idx] > 0)
                            || flu.is_some_and(|f| f.pigment_mass[idx] > 1e-4);
                        if w > 0.01 {
                            sum_w += f64::from(w);
                            max_w = max_w.max(w);
                            inked_px += 1;
                            if w >= 0.48 {
                                wet_px += 1;
                            } else if w >= 0.14 {
                                semi_dry_px += 1;
                            } else {
                                dry_px += 1;
                            }
                        } else if has_ink {
                            dry_px += 1;
                        }
                    }
                }
            }
        }
        let mean_w = if inked_px > 0 {
            (sum_w / f64::from(inked_px)) as f32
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
        let eta_secs = if phase == "saturated" || phase == "wet" {
            estimate_semi_dry_seconds(mean_w, self.spec.evap_rate)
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
        let row_bytes = cw * 4;

        let render_tile_band = |ty: i32, band_y0: usize, band_out: &mut [u8]| {
            let oy = ty * TILE_SIZE as i32;
            let ly0 = (r.y0 - oy).max(0) as usize;
            let ly1 = (r.y1 - oy).min(TILE_SIZE as i32) as usize;
            for tx in tx0..=tx1 {
                let coord = TileCoord::new(tx, ty);
                let fix = self.fixture_tiles.get(coord);
                let flu = self.fluid_tiles.get(coord);
                if fix.is_none() && flu.is_none() {
                    continue;
                }
                let ox = tx * TILE_SIZE as i32;
                let lx0 = (r.x0 - ox).max(0) as usize;
                let lx1 = (r.x1 - ox).min(TILE_SIZE as i32) as usize;

                if let (Some(ft), None) = (fix, flu) {
                    let span_bytes = (lx1 - lx0) * 4;
                    let px0 = (ox + lx0 as i32) as usize;
                    let mass_q = &ft.mass_q;
                    for ly in ly0..ly1 {
                        let py = (oy + ly as i32) as usize;
                        let row_tile = ly * TILE_SIZE;
                        let base_start = py * row_bytes + px0 * 4;
                        let out_start = (py - band_y0) * row_bytes + px0 * 4;
                        band_out[out_start..out_start + span_bytes]
                            .copy_from_slice(&base_rgba[base_start..base_start + span_bytes]);
                        let row_mass = &mass_q[row_tile + lx0..row_tile + lx1];
                        for (rel_x, &mq) in row_mass.iter().enumerate() {
                            if mq == 0 {
                                continue;
                            }
                            let idx = row_tile + lx0 + rel_x;
                            let ooff = out_start + rel_x * 4;
                            let dr = f32::from(band_out[ooff]) * (1.0 / 255.0);
                            let dg = f32::from(band_out[ooff + 1]) * (1.0 / 255.0);
                            let db = f32::from(band_out[ooff + 2]) * (1.0 / 255.0);
                            let m = ft.mass(idx);
                            let a = ink_mass_to_alpha(m);
                            let (nr, ng, nb) = blend_ink_optical(
                                dr,
                                dg,
                                db,
                                ft.pigment_r_f32(idx),
                                ft.pigment_g_f32(idx),
                                ft.pigment_b_f32(idx),
                                a,
                                ft.opaque_f32(idx),
                            );
                            let gx = (px0 + rel_x) as i32;
                            let gy = py as i32;
                            let (nr, ng, nb) = Self::apply_ink_luster_and_translucency_rgb(
                                nr, ng, nb, gx, gy, m, self.seed,
                            );
                            let (nr, ng, nb) = Self::apply_ink_floor_luma_rgb(
                                nr,
                                ng,
                                nb,
                                gx,
                                gy,
                                self.ink_floor_luma,
                                self.seed,
                            );
                            band_out[ooff] = (nr.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                            band_out[ooff + 1] = (ng.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                            band_out[ooff + 2] = (nb.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        }
                    }
                    continue;
                }

                for ly in ly0..ly1 {
                    let py = (oy + ly as i32) as usize;
                    let row_tile = ly * TILE_SIZE;
                    let base_row = py * row_bytes;
                    let out_row = (py - band_y0) * row_bytes;
                    for lx in lx0..lx1 {
                        let idx = row_tile + lx;
                        let px = (ox + lx as i32) as usize;
                        let boff = base_row + px * 4;
                        let ooff = out_row + px * 4;

                        let has_fix = fix.is_some_and(|ft| ft.mass_q[idx] > 0);
                        let has_flu = flu
                            .is_some_and(|fl| fl.pigment_mass[idx] > 1e-4 || fl.water[idx] > 0.02);
                        if !has_fix && !has_flu {
                            band_out[ooff..ooff + 4].copy_from_slice(&base_rgba[boff..boff + 4]);
                            continue;
                        }

                        let mut dr = f32::from(base_rgba[boff]) * (1.0 / 255.0);
                        let mut dg = f32::from(base_rgba[boff + 1]) * (1.0 / 255.0);
                        let mut db = f32::from(base_rgba[boff + 2]) * (1.0 / 255.0);
                        let da = f32::from(base_rgba[boff + 3]) * (1.0 / 255.0);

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
                                // V4.6 干湿光学色差：湿墨表面水膜使折射率接近纸纤维，显色略沉 4~5%；干后自然返哑
                                let wet_sheen = if w > 0.08 {
                                    1.0 + (w * 0.06).min(0.05)
                                } else {
                                    1.0
                                };
                                let a = ink_mass_to_alpha(m * wet_sheen);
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

                        let tot_ink_m = fix.map_or(0.0, |ft| ft.mass(idx))
                            + flu.map_or(0.0, |fl| fl.pigment_mass[idx]);
                        (dr, dg, db) = Self::apply_ink_luster_and_translucency_rgb(
                            dr,
                            dg,
                            db,
                            px as i32,
                            py as i32,
                            tot_ink_m,
                            self.seed,
                        );
                        (dr, dg, db) = Self::apply_ink_floor_luma_rgb(
                            dr,
                            dg,
                            db,
                            px as i32,
                            py as i32,
                            self.ink_floor_luma,
                            self.seed,
                        );
                        band_out[ooff] = (dr.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        band_out[ooff + 1] = (dg.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        band_out[ooff + 2] = (db.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        band_out[ooff + 3] = (da.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    }
                }
            }
        };

        #[cfg(feature = "parallel")]
        {
            use rayon::prelude::*;
            let band_rows = TILE_SIZE;
            let band_bytes = band_rows * row_bytes;
            if ty1 > ty0 && r.height() >= 128 && band_bytes > 0 {
                let start_row = (ty0 as usize) * band_rows;
                let end_row = (((ty1 + 1) as usize) * band_rows).min(canvas_h as usize);
                let slice = &mut out_rgba[start_row * row_bytes..end_row * row_bytes];
                slice
                    .par_chunks_mut(band_bytes)
                    .enumerate()
                    .for_each(|(bi, band)| {
                        let ty = ty0 + bi as i32;
                        let band_y0 = start_row + bi * band_rows;
                        render_tile_band(ty, band_y0, band);
                    });
                return;
            }
        }
        for ty in ty0..=ty1 {
            render_tile_band(ty, 0, out_rgba);
        }
    }

    /// 导出局部区域为独立透明前景 RGBA8（用于作为 `ImportImage` / `InkMultiply` 图元提交到渲染管线）。
    /// 零整图拷贝的局部脏矩形合成：仅将 `rect` 区域合入紧凑的 `dw × dh × 4` 子缓冲（`out_sub_rgba`）。
    /// 与 `composite_rect_over_base` 逐像素完全一致，但避免在沙盒评估中复制整张画布。
    pub fn composite_rect_into_subrect(
        &self,
        rect: PixelRect,
        canvas_w: u32,
        canvas_h: u32,
        base_rgba: &[u8],
        out_sub_rgba: &mut [u8],
    ) {
        let r = rect.clamp_to_canvas(canvas_w, canvas_h);
        if r.is_empty() {
            return;
        }
        let cw = canvas_w as usize;
        let dw = r.width();
        let dh = r.height();
        let sub_row_bytes = dw * 4;
        let base_row_bytes = cw * 4;
        // 先将底图子区域拷贝到紧凑子缓冲
        for dy in 0..dh {
            let py = r.y0 as usize + dy;
            let src_off = py * base_row_bytes + r.x0 as usize * 4;
            let dst_off = dy * sub_row_bytes;
            out_sub_rgba[dst_off..dst_off + sub_row_bytes]
                .copy_from_slice(&base_rgba[src_off..src_off + sub_row_bytes]);
        }
        let tx0 = r.x0.div_euclid(TILE_SIZE as i32);
        let tx1 = (r.x1 - 1).div_euclid(TILE_SIZE as i32);
        let ty0 = r.y0.div_euclid(TILE_SIZE as i32);
        let ty1 = (r.y1 - 1).div_euclid(TILE_SIZE as i32);

        let render_sub_band = |ty: i32, band_dy0: usize, band_out: &mut [u8]| {
            let oy = ty * TILE_SIZE as i32;
            let ly0 = (r.y0 - oy).max(0) as usize;
            let ly1 = (r.y1 - oy).min(TILE_SIZE as i32) as usize;
            for tx in tx0..=tx1 {
                let coord = TileCoord::new(tx, ty);
                let fix = self.fixture_tiles.get(coord);
                let flu = self.fluid_tiles.get(coord);
                if fix.is_none() && flu.is_none() {
                    continue;
                }
                let ox = tx * TILE_SIZE as i32;
                let lx0 = (r.x0 - ox).max(0) as usize;
                let lx1 = (r.x1 - ox).min(TILE_SIZE as i32) as usize;

                if let (Some(ft), None) = (fix, flu) {
                    let mass_q = &ft.mass_q;
                    for ly in ly0..ly1 {
                        let dy = (oy + ly as i32 - r.y0) as usize - band_dy0;
                        let row_tile = ly * TILE_SIZE;
                        let sub_row = dy * sub_row_bytes;
                        let dx0 = (ox + lx0 as i32 - r.x0) as usize;
                        let row_mass = &mass_q[row_tile + lx0..row_tile + lx1];
                        for (rel_x, &mq) in row_mass.iter().enumerate() {
                            if mq == 0 {
                                continue;
                            }
                            let idx = row_tile + lx0 + rel_x;
                            let ooff = sub_row + (dx0 + rel_x) * 4;
                            let dr = f32::from(band_out[ooff]) * (1.0 / 255.0);
                            let dg = f32::from(band_out[ooff + 1]) * (1.0 / 255.0);
                            let db = f32::from(band_out[ooff + 2]) * (1.0 / 255.0);
                            let m = ft.mass(idx);
                            let a = ink_mass_to_alpha(m);
                            let (nr, ng, nb) = blend_ink_optical(
                                dr,
                                dg,
                                db,
                                ft.pigment_r_f32(idx),
                                ft.pigment_g_f32(idx),
                                ft.pigment_b_f32(idx),
                                a,
                                ft.opaque_f32(idx),
                            );
                            let gx = ox + (lx0 + rel_x) as i32;
                            let gy = oy + ly as i32;
                            let (nr, ng, nb) = Self::apply_ink_luster_and_translucency_rgb(
                                nr, ng, nb, gx, gy, m, self.seed,
                            );
                            let (nr, ng, nb) = Self::apply_ink_floor_luma_rgb(
                                nr,
                                ng,
                                nb,
                                gx,
                                gy,
                                self.ink_floor_luma,
                                self.seed,
                            );
                            band_out[ooff] = (nr.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                            band_out[ooff + 1] = (ng.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                            band_out[ooff + 2] = (nb.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        }
                    }
                    continue;
                }

                for ly in ly0..ly1 {
                    let dy = (oy + ly as i32 - r.y0) as usize - band_dy0;
                    let row_tile = ly * TILE_SIZE;
                    let sub_row = dy * sub_row_bytes;
                    for lx in lx0..lx1 {
                        let idx = row_tile + lx;
                        let has_fix = fix.is_some_and(|ft| ft.mass_q[idx] > 0);
                        let has_flu = flu
                            .is_some_and(|fl| fl.pigment_mass[idx] > 1e-4 || fl.water[idx] > 0.02);
                        if !has_fix && !has_flu {
                            continue;
                        }
                        let dx = (ox + lx as i32 - r.x0) as usize;
                        let ooff = sub_row + dx * 4;
                        let mut dr = f32::from(band_out[ooff]) * (1.0 / 255.0);
                        let mut dg = f32::from(band_out[ooff + 1]) * (1.0 / 255.0);
                        let mut db = f32::from(band_out[ooff + 2]) * (1.0 / 255.0);
                        let da = f32::from(band_out[ooff + 3]) * (1.0 / 255.0);

                        if let Some(ft) = fix {
                            if ft.mass_q[idx] > 0 {
                                let a = ink_mass_to_alpha(ft.mass(idx));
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
                                let wet_sheen = if w > 0.08 {
                                    1.0 + (w * 0.06).min(0.05)
                                } else {
                                    1.0
                                };
                                let a = ink_mass_to_alpha(m * wet_sheen);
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

                        let tot_ink_m = fix.map_or(0.0, |ft| ft.mass(idx))
                            + flu.map_or(0.0, |fl| fl.pigment_mass[idx]);
                        (dr, dg, db) = Self::apply_ink_luster_and_translucency_rgb(
                            dr,
                            dg,
                            db,
                            ox + lx as i32,
                            oy + ly as i32,
                            tot_ink_m,
                            self.seed,
                        );
                        (dr, dg, db) = Self::apply_ink_floor_luma_rgb(
                            dr,
                            dg,
                            db,
                            ox + lx as i32,
                            oy + ly as i32,
                            self.ink_floor_luma,
                            self.seed,
                        );
                        band_out[ooff] = (dr.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        band_out[ooff + 1] = (dg.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        band_out[ooff + 2] = (db.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        band_out[ooff + 3] = (da.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    }
                }
            }
        };

        #[cfg(feature = "parallel")]
        {
            if ty1 > ty0 && dh >= 128 && sub_row_bytes > 0 {
                use rayon::prelude::*;
                let mut bands: Vec<(i32, usize, &mut [u8])> =
                    Vec::with_capacity((ty1 - ty0 + 1) as usize);
                let mut rest = &mut out_sub_rgba[..dh * sub_row_bytes];
                let mut cur_dy = 0usize;
                for ty in ty0..=ty1 {
                    let oy = ty * TILE_SIZE as i32;
                    let ly0 = (r.y0 - oy).max(0) as usize;
                    let ly1 = (r.y1 - oy).min(TILE_SIZE as i32) as usize;
                    let rows = ly1.saturating_sub(ly0);
                    let bytes = rows * sub_row_bytes;
                    let (head, tail) = rest.split_at_mut(bytes);
                    bands.push((ty, cur_dy, head));
                    cur_dy += rows;
                    rest = tail;
                }
                bands
                    .into_par_iter()
                    .for_each(|(ty, band_dy0, band_out)| render_sub_band(ty, band_dy0, band_out));
                return;
            }
        }
        for ty in ty0..=ty1 {
            render_sub_band(ty, 0, out_sub_rgba);
        }
    }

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

        let render_row = |py_rel: usize, row_rgba: &mut [u8]| {
            let gy = r.y0 + py_rel as i32;
            let ty = gy.div_euclid(TILE_SIZE as i32);
            let ly = gy.rem_euclid(TILE_SIZE as i32) as usize;
            let row_tile = ly * TILE_SIZE;
            for tx in tx0..=tx1 {
                let coord = TileCoord::new(tx, ty);
                let fix = self.fixture_tiles.get(coord);
                let flu = self.fluid_tiles.get(coord);
                if fix.is_none() && flu.is_none() {
                    continue;
                }
                let (ox, _oy) = coord.origin_px();
                let lx0 = (r.x0 - ox).max(0) as usize;
                let lx1 = (r.x1 - ox).min(TILE_SIZE as i32) as usize;
                for lx in lx0..lx1 {
                    let idx = row_tile + lx;
                    let has_fix = fix.is_some_and(|ft| ft.mass_q[idx] > 0);
                    let has_flu = flu.is_some_and(|fl| fl.pigment_mass[idx] > 1e-4);
                    if !has_fix && !has_flu {
                        continue;
                    }
                    let mut total_m = 0.0f32;
                    let (mut sr, mut sg, mut sb) = (0.0f32, 0.0f32, 0.0f32);
                    let mut water_val = 0.0f32;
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
                        water_val = fl.water[idx];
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
                        let pr = (sr * inv).clamp(0.0, 1.0);
                        let pg = (sg * inv).clamp(0.0, 1.0);
                        let pb = (sb * inv).clamp(0.0, 1.0);
                        let a_raw = ink_mass_to_alpha(total_m);
                        let gx = ox + lx as i32;
                        let (a, _) = Self::soft_cap_ink_alpha(
                            a_raw,
                            pr,
                            pg,
                            pb,
                            gx,
                            gy,
                            self.ink_floor_luma,
                            self.seed,
                        );
                        // 与主合成路径对齐：补全透明图层的墨韵微光泽与湿润微暗光学一致性
                        let (mut out_r, mut out_g, mut out_b) =
                            Self::apply_ink_luster_and_translucency_rgb(
                                pr,
                                pg,
                                pb,
                                gx,
                                gy,
                                total_m,
                                self.seed,
                            );
                        if water_val > 0.04 {
                            let wet_sheen = (water_val * 0.045).min(0.04);
                            let dim = 1.0 - wet_sheen;
                            out_r *= dim;
                            out_g *= dim;
                            out_b *= dim;
                        }
                        let px_rel = (gx - r.x0) as usize;
                        let off = px_rel * 4;
                        row_rgba[off] = (out_r * 255.0 + 0.5) as u8;
                        row_rgba[off + 1] = (out_g * 255.0 + 0.5) as u8;
                        row_rgba[off + 2] = (out_b * 255.0 + 0.5) as u8;
                        row_rgba[off + 3] = (a * 255.0 + 0.5) as u8;
                    }
                }
            }
        };

        #[cfg(feature = "parallel")]
        {
            if w * h >= 65_536 {
                use rayon::prelude::*;
                rgba.par_chunks_exact_mut(w * 4)
                    .enumerate()
                    .for_each(|(py_rel, row_rgba)| render_row(py_rel, row_rgba));
            } else {
                for (py_rel, row_rgba) in rgba.chunks_exact_mut(w * 4).enumerate() {
                    render_row(py_rel, row_rgba);
                }
            }
        }
        #[cfg(not(feature = "parallel"))]
        {
            for (py_rel, row_rgba) in rgba.chunks_exact_mut(w * 4).enumerate() {
                render_row(py_rel, row_rgba);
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
        XuanPaperKind::SilkWeave => [236, 224, 198],
        XuanPaperKind::GoldFleckXuan => [244, 236, 218],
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
            let fiber_a = fast_grid_noise(u1, v1, 3, 2, seed ^ 0xA1B2_C3D4);
            let fiber_b = fast_grid_noise(u2, v2, 2, 3, seed ^ 0x5E6F_7081);
            let grain = fast_grid_noise(u3, v3, 2, 2, seed ^ 0x9988_7766);
            let cloud = fast_grid_noise(u1 >> 1, v1 >> 1, 6, 5, seed ^ 0x1357_9BDF);
            let strand =
                ((fiber_a * 0.28 + fiber_b * 0.24 + grain * 0.48) - 0.5) * (fiber_amp * 0.82);
            let warm_patch = (cloud - 0.5) * (8.5 * aged_boost);
            let crease = if do_crease {
                let c_noise = fast_grid_noise(u2, v2, 7, 3, seed ^ 0x2468_ACE0);
                ((c_noise - 0.5) * 4.0 * patina).clamp(-2.8, 2.8)
            } else {
                0.0
            };
            let off = x * 4;
            if kind == XuanPaperKind::SilkWeave {
                // 绢本：细密经纬丝织纹理（3px/4px 周期微幅交织 + 丝光自然起伏，保持零均值底色保真）
                const SIN_Q: [f32; 4] = [0.0, 1.0, 0.0, -1.0];
                let warp = SIN_Q[(xi & 3) as usize] * 1.65;
                let weft = SIN_Q[(yi & 3) as usize] * 1.45;
                let weave = ((warp + weft) * 0.55 + (grain - 0.5) * 2.2) + warm_patch * 0.5;
                row_slice[off] = (base_r + weave).clamp(0.0, 255.0) as u8;
                row_slice[off + 1] = (base_g + weave * 0.97 - g_bias * 0.4).clamp(0.0, 255.0) as u8;
                row_slice[off + 2] = (base_b + weave * 0.90 - b_bias * 0.4).clamp(0.0, 255.0) as u8;
                row_slice[off + 3] = 255;
            } else {
                let delta = strand + warm_patch + crease;
                let mut pr = (base_r + delta).clamp(0.0, 255.0);
                let mut pg = (base_g + delta * 0.96 - g_bias).clamp(0.0, 255.0);
                let mut pb = (base_b + delta * 0.86 - b_bias).clamp(0.0, 255.0);
                if kind == XuanPaperKind::GoldFleckXuan {
                    let gf = sample_gold_fleck_repel(xi, yi, seed);
                    if gf > 0.05 {
                        // 冷暖自然金箔光泽（约 RGB 218, 184, 96）
                        let shimmer = (grain - 0.5) * 18.0;
                        let gr = (218.0 + shimmer).clamp(0.0, 255.0);
                        let gg = (184.0 + shimmer * 0.85).clamp(0.0, 255.0);
                        let gb = (96.0 + shimmer * 0.55).clamp(0.0, 255.0);
                        pr = pr * (1.0 - gf) + gr * gf;
                        pg = pg * (1.0 - gf) + gg * gf;
                        pb = pb * (1.0 - gf) + gb * gf;
                    }
                }
                row_slice[off] = pr as u8;
                row_slice[off + 1] = pg as u8;
                row_slice[off + 2] = pb as u8;
                row_slice[off + 3] = 255;
            }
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

/// V4.8 P2-1 工笔「三矾九染」光学罩染混合：
/// - 透明植物色（`opaque_weight == 0` 且高彩度，如花青/藤黄/胭脂）：采用 Beer-Lambert 分通道光学透射
///   `T_c = pow(s_c, a)`，多层薄染保持高彩度通透不泛黑灰；中性墨色保持标准线性 Multiply 吸收；
/// - 矿物石色（`opaque_weight > 0`，如石青/石绿/朱砂/蛤粉）：采用 Kubelka-Munk 散射/遮盖模型，
///   低浓度透底、高浓度半遮盖/全遮盖墨线并保留矿物亮度。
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
    let max_c = sr.max(sg).max(sb);
    let min_c = sr.min(sg).min(sb);
    let chroma = max_c - min_c;
    let (mr, mg, mb) = if opaque_weight <= 1e-4 && chroma > 0.08 {
        let bl_mix = ((chroma - 0.08) / 0.16).clamp(0.0, 1.0);
        let lin_r = dr * (1.0 - a + a * sr);
        let lin_g = dg * (1.0 - a + a * sg);
        let lin_b = db * (1.0 - a + a * sb);
        let bl_r = dr * libm::powf(sr.max(0.04), a * 0.92);
        let bl_g = dg * libm::powf(sg.max(0.04), a * 0.92);
        let bl_b = db * libm::powf(sb.max(0.04), a * 0.92);
        (
            lin_r + (bl_r - lin_r) * bl_mix,
            lin_g + (bl_g - lin_g) * bl_mix,
            lin_b + (bl_b - lin_b) * bl_mix,
        )
    } else {
        (
            dr * (1.0 - a + a * sr),
            dg * (1.0 - a + a * sg),
            db * (1.0 - a + a * sb),
        )
    };
    if opaque_weight <= 1e-4 {
        return (mr, mg, mb);
    }
    let opq = opaque_weight.clamp(0.0, 1.0);
    let km_hide = (1.0 - libm::expf(-a * (1.15 + 2.45 * opq))).clamp(0.0, 0.94);
    // 重矿物厚涂微粉质漫反射抬亮（模拟石青/石绿/蛤粉晶体微粒在宣纸表面的哑光散射）
    let chalk_lift = if a > 0.55 && opq > 0.35 {
        ((a - 0.55) * (1.0 / 0.45) * (opq - 0.35) * (1.0 / 0.65) * 0.032).clamp(0.0, 0.032)
    } else {
        0.0
    };
    let s_r = (sr + (1.0 - sr) * chalk_lift).clamp(0.0, 1.0);
    let s_g = (sg + (1.0 - sg) * chalk_lift).clamp(0.0, 1.0);
    let s_b = (sb + (1.0 - sb) * chalk_lift).clamp(0.0, 1.0);
    let kr = dr * (1.0 - km_hide) * (0.35 + 0.65 * s_r) + s_r * km_hide;
    let kg = dg * (1.0 - km_hide) * (0.35 + 0.65 * s_g) + s_g * km_hide;
    let kb = db * (1.0 - km_hide) * (0.35 + 0.65 * s_b) + s_b * km_hide;
    let t = (0.25 + 0.75 * opq).clamp(0.0, 0.96);
    (mr + (kr - mr) * t, mg + (kg - mg) * t, mb + (kb - mb) * t)
}

#[cfg(test)]
mod soft_knee_and_delta_tests {
    use super::*;

    #[test]
    fn soft_knee_lut_and_pair_match_exact_formula() {
        let inv_norm = 1.0 / (1.0 - libm::expf(-2.6));
        let mut max_err = 0.0f32;
        for i in 0..=2000 {
            let u = i as f32 / 2000.0;
            let exact = (1.0 - libm::expf(-u * 2.6)) * inv_norm;
            let approx = LayerXuanState::soft_knee_2_6(u);
            max_err = max_err.max((exact - approx).abs());
        }
        assert!(
            max_err < 1e-5,
            "soft_knee_2_6 1025-entry LUT max_err={max_err} exceeded 1e-5"
        );

        // 验证 pair 路径与单值 soft_cap_ink_alpha 完全一致
        for &(floor_luma, rgb) in &[
            (0.0f32, [0.08f32, 0.08, 0.08]),
            (0.105, [0.08, 0.08, 0.09]),
            (0.18, [0.12, 0.11, 0.10]),
            (0.105, [0.80, 0.12, 0.10]), // 高色度颜料跳过墨底限幅
        ] {
            for i in 0..=20 {
                let a_old = i as f32 * 0.04;
                let a_new = (a_old + 0.18).min(1.0);
                let (e_new, f_new) = LayerXuanState::soft_cap_ink_alpha(
                    a_new,
                    rgb[0],
                    rgb[1],
                    rgb[2],
                    37,
                    53,
                    floor_luma,
                    0x1234_5678,
                );
                let (e_old, _) = LayerXuanState::soft_cap_ink_alpha(
                    a_old,
                    rgb[0],
                    rgb[1],
                    rgb[2],
                    37,
                    53,
                    floor_luma,
                    0x1234_5678,
                );
                let (p_new, p_old, p_f) = LayerXuanState::soft_cap_ink_alpha_pair(
                    a_new,
                    a_old,
                    rgb[0],
                    rgb[1],
                    rgb[2],
                    37,
                    53,
                    floor_luma,
                    0x1234_5678,
                );
                assert!((e_new - p_new).abs() <= 1e-6);
                assert!((e_old - p_old).abs() <= 1e-6);
                assert_eq!(f_new, p_f);
            }
        }
    }
}
