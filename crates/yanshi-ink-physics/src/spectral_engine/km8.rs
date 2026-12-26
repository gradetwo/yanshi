//! 8 波段有理化 Kubelka-Munk (K-M) 光学混色管线、DPI 物理标定与 68 KB `SpectralFixtureTile`。
//!
//! 严格使用 `libm` 保证 native 与 `wasm32` 逐位一致；单像素 8 波段 `[f32; 8]`
//! 恰好填满 1 个 AVX2 `__m256`（或 2 个 NEON `float32x4_t`）寄存器，零分支自动向量化。

use crate::spectral_engine::fiber_tensor::{exp_neg_fast_lut, exp_neg_lut};
use crate::xuan_substrate::XuanPaperKind;

/// 8 波段等距可见光谱通道数（405..685 nm，Δλ = 40 nm）。
pub const KM_BANDS: usize = 8;

/// 8 波段中心波长 [nm]。
pub const KM_WAVELENGTHS_NM: [f32; KM_BANDS] =
    [405.0, 445.0, 485.0, 525.0, 565.0, 605.0, 645.0, 685.0];

pub const TILE_SIZE: usize = 64;
pub const TILE_PIXELS: usize = TILE_SIZE * TILE_SIZE; // 4096

/// 仿真模式：交互精确模式 vs `yanshi-fit` 逆向求解器 $C^2$ 平滑可微代理模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SimMode {
    #[default]
    InteractiveExact,
    FitSmoothOracle,
}

/// 全管线统一物理量纲标定（毫米-秒制，DPI 分辨率无关）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanvasPhysicalSpec {
    pub width_mm: f32,
    pub height_mm: f32,
    pub px_per_mm: f32,
}

impl CanvasPhysicalSpec {
    /// 按画布像素宽高与物理宽度（毫米）构造 DPI 无关标定。
    pub fn from_pixels_and_width_mm(width_px: u32, height_px: u32, width_mm: f32) -> Self {
        let w_mm = width_mm.max(1.0);
        let px_per_mm = (width_px.max(1) as f32) / w_mm;
        let height_mm = (height_px.max(1) as f32) / px_per_mm;
        Self {
            width_mm: w_mm,
            height_mm,
            px_per_mm,
        }
    }

    /// 网格物理步长 Δx [mm/px]。
    #[inline(always)]
    pub fn dx_mm(&self) -> f32 {
        1.0 / self.px_per_mm.max(1e-4)
    }

    #[inline(always)]
    pub fn mm_to_px(&self, mm: f32) -> f32 {
        mm * self.px_per_mm
    }

    #[inline(always)]
    pub fn px_to_mm(&self, px: f32) -> f32 {
        px * self.dx_mm()
    }

    /// 像素中心物理坐标 [mm]。
    #[inline(always)]
    pub fn pixel_center_mm(&self, px: i32, py: i32) -> (f32, f32) {
        let dx = self.dx_mm();
        ((px as f32 + 0.5) * dx, (py as f32 + 0.5) * dx)
    }

    /// 退化 PME 接触线粗网格数值粘性补偿：
    /// $D_{\text{eff}}(\Delta x) = D_0 \big(1 + c_{\text{num}} \Delta x / \ell_{\text{front}}\big)^{-1}$。
    #[inline(always)]
    pub fn pme_numerical_viscosity_comp(&self, d0_mm2_s: f32) -> f32 {
        const C_NUM: f32 = 0.18;
        const L_FRONT_MM: f32 = 0.65;
        d0_mm2_s / (1.0 + C_NUM * (self.dx_mm() / L_FRONT_MM))
    }
}

impl Default for CanvasPhysicalSpec {
    fn default() -> Self {
        // 默认四尺斗方约 340 mm 宽 @ 1024 px
        Self::from_pixels_and_width_mm(1024, 1024, 340.0)
    }
}

/// 7 种传统纸绢基底的毫米-秒制物理参数标定表（见蓝图 §3.1）。
#[derive(Clone, Copy, Debug)]
pub struct PaperPhysicalSpec {
    /// 孔隙最大蓄水深 $H_c$ [mm]。
    pub h_cap_max_mm: f32,
    /// 毛细基扩散率 $D_0$ [mm²/s]。
    pub d0_cap_mm2_s: f32,
    /// PME 非线性退化锋面指数 $m$。
    pub pme_exponent_m: f32,
    /// 垂向毛细下渗速率 $k_{\text{vert}}$ [mm/s]。
    pub k_vert_mm_s: f32,
    /// 初始闭孔率 $c_{\text{clog},0} \in [0, 1]$。
    pub initial_clog: f32,
    /// 纤维特征长度 $L_f$ [mm]。
    pub fiber_len_mm: f32,
    /// 纤维特征半宽 $w_f$ [mm]。
    pub fiber_half_width_mm: f32,
    /// 张量各向异性比 $\chi_f / d_{\text{iso}}$。
    pub anisotropy_ratio: f32,
    /// 竹帘纹周期 $\Lambda_{\text{lian}}$ [mm]（绢本表示经纬间距）。
    pub screen_pitch_mm: f32,
    /// 纸基 8 波段漫反射率光谱 $R_{\text{paper}}(\lambda)$。
    pub base_spectrum: [f32; KM_BANDS],
    /// 是否为绢本正交经纬编织。
    pub is_silk_weave: bool,
    /// 是否为洒金宣。
    pub has_gold_flecks: bool,
}

impl PaperPhysicalSpec {
    pub fn for_kind(kind: XuanPaperKind) -> Self {
        match kind {
            XuanPaperKind::XuanRaw => Self {
                h_cap_max_mm: 0.078,
                d0_cap_mm2_s: 11.5,
                pme_exponent_m: 3.2,
                k_vert_mm_s: 1.85,
                initial_clog: 0.02,
                fiber_len_mm: 8.5,
                fiber_half_width_mm: 0.028,
                anisotropy_ratio: 3.4,
                screen_pitch_mm: 1.25,
                base_spectrum: [0.860, 0.866, 0.873, 0.880, 0.886, 0.892, 0.896, 0.900],
                is_silk_weave: false,
                has_gold_flecks: false,
            },
            XuanPaperKind::XuanSemi => Self {
                h_cap_max_mm: 0.064,
                d0_cap_mm2_s: 2.40,
                pme_exponent_m: 3.6,
                k_vert_mm_s: 0.55,
                initial_clog: 0.45,
                fiber_len_mm: 7.5,
                fiber_half_width_mm: 0.026,
                anisotropy_ratio: 2.2,
                screen_pitch_mm: 1.20,
                base_spectrum: [0.850, 0.856, 0.863, 0.870, 0.876, 0.882, 0.886, 0.890],
                is_silk_weave: false,
                has_gold_flecks: false,
            },
            XuanPaperKind::XuanSized => Self {
                h_cap_max_mm: 0.022,
                d0_cap_mm2_s: 0.03,
                pme_exponent_m: 4.2,
                k_vert_mm_s: 0.015,
                initial_clog: 0.96,
                fiber_len_mm: 6.5,
                fiber_half_width_mm: 0.025,
                anisotropy_ratio: 1.2,
                screen_pitch_mm: 1.15,
                base_spectrum: [0.830, 0.838, 0.846, 0.854, 0.862, 0.870, 0.876, 0.880],
                is_silk_weave: false,
                has_gold_flecks: false,
            },
            XuanPaperKind::PiPaper => Self {
                h_cap_max_mm: 0.088,
                d0_cap_mm2_s: 5.80,
                pme_exponent_m: 2.8,
                k_vert_mm_s: 0.95,
                initial_clog: 0.15,
                fiber_len_mm: 12.5,
                fiber_half_width_mm: 0.038,
                anisotropy_ratio: 4.6,
                screen_pitch_mm: 1.40,
                base_spectrum: [0.760, 0.774, 0.788, 0.802, 0.816, 0.830, 0.842, 0.850],
                is_silk_weave: false,
                has_gold_flecks: false,
            },
            XuanPaperKind::XuanAged => Self {
                h_cap_max_mm: 0.068,
                d0_cap_mm2_s: 4.20,
                pme_exponent_m: 3.5,
                k_vert_mm_s: 0.80,
                initial_clog: 0.28,
                fiber_len_mm: 8.0,
                fiber_half_width_mm: 0.027,
                anisotropy_ratio: 2.6,
                screen_pitch_mm: 1.25,
                base_spectrum: [0.640, 0.665, 0.692, 0.720, 0.748, 0.774, 0.795, 0.810],
                is_silk_weave: false,
                has_gold_flecks: false,
            },
            XuanPaperKind::SilkWeave => Self {
                h_cap_max_mm: 0.030,
                d0_cap_mm2_s: 0.18,
                pme_exponent_m: 4.0,
                k_vert_mm_s: 0.08,
                initial_clog: 0.82,
                fiber_len_mm: 0.23,
                fiber_half_width_mm: 0.045,
                anisotropy_ratio: 2.8,
                screen_pitch_mm: 0.23,
                base_spectrum: [0.680, 0.696, 0.712, 0.728, 0.744, 0.760, 0.776, 0.790],
                is_silk_weave: true,
                has_gold_flecks: false,
            },
            XuanPaperKind::GoldFleckXuan => Self {
                h_cap_max_mm: 0.055,
                d0_cap_mm2_s: 1.60,
                pme_exponent_m: 3.6,
                k_vert_mm_s: 0.40,
                initial_clog: 0.55,
                fiber_len_mm: 7.0,
                fiber_half_width_mm: 0.026,
                anisotropy_ratio: 2.0,
                screen_pitch_mm: 1.20,
                base_spectrum: [0.835, 0.844, 0.854, 0.863, 0.872, 0.880, 0.886, 0.892],
                is_silk_weave: false,
                has_gold_flecks: true,
            },
        }
    }

    /// 金箔区 8 波段金属反射光谱（蓝紫强吸收，黄红高反射）。
    #[inline(always)]
    pub const fn gold_fleck_spectrum() -> [f32; KM_BANDS] {
        [0.24, 0.28, 0.36, 0.54, 0.76, 0.84, 0.87, 0.89]
    }
}

/// 瓦片级单颜料槽位描述符（`#[repr(C, align(32))]`，单槽仅 100 Bytes，4 槽共 400 Bytes）。
#[repr(C, align(32))]
#[derive(Clone, Copy, Debug)]
pub struct TileSlotSpec {
    /// 8 波段单位面密度吸收系数 $k(\lambda)$。
    pub k_spec: [f32; KM_BANDS],
    /// 8 波段单位面密度散射系数 $s(\lambda)$。
    pub s_spec: [f32; KM_BANDS],
    /// 纤维孔喉通过率 $\alpha_{\text{pore}} \in [0, 1]$（决定色谱分离）。
    pub pore_pass_alpha: f32,
    /// 表层水随流系数 $\beta_{\text{surf}}$。
    pub surf_mobility: f32,
    /// 分子/胶体扩散率 [mm²/s]。
    pub diffusivity_mm2_s: f32,
    /// 沉降速率 $\sigma_k$ [1/s]。
    pub settling_rate_s: f32,
    /// 纸谷析粒亲和度 $\gamma_{\text{valley}}$。
    pub valley_affinity: f32,
    /// 纤维染色牢度 $\eta_{\text{stain}} \in [0, 1]$。
    pub staining_affinity: f32,
    /// 冲墨再悬浮临界剪切应力 $\tau_{\text{crit}}$ [Pa]。
    pub tau_crit_pa: f32,
    /// 干燥后贡献的动物胶封孔率。
    pub glue_fraction: f32,
    /// 全局颜料 ID（`0xFFFF` 表示空槽；`0xFFFE` 表示合并混合槽）。
    pub pigment_id: u16,
    pub active: u8,
    pub _pad: u8,
}

pub const EMPTY_PIGMENT_ID: u16 = 0xFFFF;
pub const MERGED_PIGMENT_ID: u16 = 0xFFFE;

impl Default for TileSlotSpec {
    fn default() -> Self {
        Self::empty()
    }
}

impl TileSlotSpec {
    pub const fn empty() -> Self {
        Self {
            k_spec: [0.0; KM_BANDS],
            s_spec: [0.0; KM_BANDS],
            pore_pass_alpha: 0.0,
            surf_mobility: 1.0,
            diffusivity_mm2_s: 0.0,
            settling_rate_s: 0.0,
            valley_affinity: 0.0,
            staining_affinity: 0.0,
            tau_crit_pa: 0.25,
            glue_fraction: 0.0,
            pigment_id: EMPTY_PIGMENT_ID,
            active: 0,
            _pad: 0,
        }
    }

    #[inline(always)]
    pub fn is_active(&self) -> bool {
        self.active != 0 && self.pigment_id != EMPTY_PIGMENT_ID
    }

    /// 11 种传统国画墨与颜料的物理及 8 波段 K-M 光谱标定表（未知名称回退为松烟墨）。
    pub fn from_pigment_name(name: &str) -> Self {
        Self::try_from_pigment_name(name)
            .unwrap_or_else(|| Self::try_from_pigment_name("pine_soot").unwrap_or_else(Self::empty))
    }

    /// 严格解析传统国画墨与颜料名，未知名称返回 `None`（供参数边界校验使用）。
    pub fn try_from_pigment_name(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "oil_soot" | "you_yan" | "youyan" | "ziyuguang" | "ink" | "black" => Self {
                k_spec: [4.6, 4.7, 4.8, 4.8, 4.7, 4.5, 4.3, 4.1],
                s_spec: [0.06; KM_BANDS],
                pore_pass_alpha: 0.82,
                surf_mobility: 0.95,
                diffusivity_mm2_s: 0.45,
                settling_rate_s: 0.18,
                valley_affinity: 0.25,
                staining_affinity: 0.72,
                tau_crit_pa: 0.35,
                glue_fraction: 0.28,
                pigment_id: 1,
                active: 1,
                _pad: 0,
            },
            "pine_soot" | "song_yan" | "songyan" => Self {
                k_spec: [3.8, 3.9, 4.0, 4.1, 4.2, 4.4, 4.5, 4.6],
                s_spec: [0.065, 0.065, 0.060, 0.060, 0.055, 0.055, 0.055, 0.055],
                pore_pass_alpha: 0.35,
                surf_mobility: 0.86,
                diffusivity_mm2_s: 0.17,
                settling_rate_s: 0.65,
                valley_affinity: 0.72,
                staining_affinity: 0.55,
                tau_crit_pa: 0.22,
                glue_fraction: 0.24,
                pigment_id: 2,
                active: 1,
                _pad: 0,
            },
            "su_mo" | "sumo" => Self {
                k_spec: [4.2, 4.3, 4.4, 4.4, 4.4, 4.3, 4.2, 4.2],
                s_spec: [0.18, 0.18, 0.17, 0.17, 0.16, 0.16, 0.15, 0.15],
                pore_pass_alpha: 0.08,
                surf_mobility: 0.55,
                diffusivity_mm2_s: 0.06,
                settling_rate_s: 1.80,
                valley_affinity: 2.10,
                staining_affinity: 0.85,
                tau_crit_pa: 0.65,
                glue_fraction: 0.52,
                pigment_id: 3,
                active: 1,
                _pad: 0,
            },
            "su_mo_halo" => Self {
                // 宿墨析出淡灰胶体水晕子槽
                k_spec: [1.3, 1.35, 1.4, 1.4, 1.4, 1.35, 1.3, 1.25],
                s_spec: [0.03; KM_BANDS],
                pore_pass_alpha: 0.75,
                surf_mobility: 0.95,
                diffusivity_mm2_s: 0.55,
                settling_rate_s: 0.12,
                valley_affinity: 0.20,
                staining_affinity: 0.65,
                tau_crit_pa: 0.30,
                glue_fraction: 0.10,
                pigment_id: 12,
                active: 1,
                _pad: 0,
            },
            "hua_qing" | "huaqing" | "indigo" => Self {
                k_spec: [0.75, 0.32, 0.22, 0.45, 1.35, 2.80, 3.40, 2.90],
                s_spec: [0.01; KM_BANDS],
                pore_pass_alpha: 0.92,
                surf_mobility: 1.00,
                diffusivity_mm2_s: 0.85,
                settling_rate_s: 0.05,
                valley_affinity: 0.05,
                staining_affinity: 0.88,
                tau_crit_pa: 0.55,
                glue_fraction: 0.08,
                pigment_id: 4,
                active: 1,
                _pad: 0,
            },
            "teng_huang" | "tenghuang" | "gamboge" => Self {
                k_spec: [4.20, 3.85, 2.10, 0.18, 0.04, 0.02, 0.01, 0.01],
                s_spec: [0.02, 0.02, 0.02, 0.02, 0.01, 0.01, 0.01, 0.01],
                pore_pass_alpha: 0.90,
                surf_mobility: 1.00,
                diffusivity_mm2_s: 0.80,
                settling_rate_s: 0.06,
                valley_affinity: 0.05,
                staining_affinity: 0.78,
                tau_crit_pa: 0.45,
                glue_fraction: 0.12,
                pigment_id: 5,
                active: 1,
                _pad: 0,
            },
            "yan_zhi" | "yanzhi" | "carmine" | "shu_hong" | "shuhong" => Self {
                k_spec: [1.60, 2.50, 3.40, 3.60, 2.20, 0.35, 0.08, 0.05],
                s_spec: [0.015; KM_BANDS],
                pore_pass_alpha: 0.88,
                surf_mobility: 1.00,
                diffusivity_mm2_s: 0.78,
                settling_rate_s: 0.07,
                valley_affinity: 0.08,
                staining_affinity: 0.90,
                tau_crit_pa: 0.58,
                glue_fraction: 0.10,
                pigment_id: 6,
                active: 1,
                _pad: 0,
            },
            "zhe_shi" | "zheshi" | "ochre" => Self {
                k_spec: [2.80, 2.50, 2.10, 1.65, 1.05, 0.48, 0.32, 0.26],
                s_spec: [0.35, 0.38, 0.42, 0.48, 0.58, 0.72, 0.78, 0.80],
                pore_pass_alpha: 0.22,
                surf_mobility: 0.75,
                diffusivity_mm2_s: 0.12,
                settling_rate_s: 1.10,
                valley_affinity: 1.40,
                staining_affinity: 0.48,
                tau_crit_pa: 0.25,
                glue_fraction: 0.18,
                pigment_id: 7,
                active: 1,
                _pad: 0,
            },
            "shi_qing" | "shiqing" | "tou_qing" | "touqing" | "azurite" => Self {
                // 头青/石青：粗颗粒高吸收深宝石蓝，避免高散射发粉
                k_spec: [0.28, 0.20, 0.42, 1.35, 2.75, 4.10, 4.45, 4.20],
                s_spec: [0.46, 0.62, 0.50, 0.36, 0.26, 0.20, 0.18, 0.18],
                pore_pass_alpha: 0.02,
                surf_mobility: 0.45,
                diffusivity_mm2_s: 0.02,
                settling_rate_s: 3.40,
                valley_affinity: 2.70,
                staining_affinity: 0.15,
                tau_crit_pa: 0.14,
                glue_fraction: 0.32,
                pigment_id: 8,
                active: 1,
                _pad: 0,
            },
            "er_qing" | "erqing" => Self {
                // 二青：中颗粒明艳钴蓝石青
                k_spec: [0.22, 0.16, 0.32, 1.05, 2.25, 3.45, 3.85, 3.60],
                s_spec: [0.92, 1.12, 0.96, 0.72, 0.54, 0.42, 0.38, 0.38],
                pore_pass_alpha: 0.02,
                surf_mobility: 0.46,
                diffusivity_mm2_s: 0.022,
                settling_rate_s: 3.10,
                valley_affinity: 2.50,
                staining_affinity: 0.15,
                tau_crit_pa: 0.14,
                glue_fraction: 0.32,
                pigment_id: 14,
                active: 1,
                _pad: 0,
            },
            "san_qing" | "sanqing" => Self {
                // 三青：细研粉质天蓝石青
                k_spec: [0.18, 0.12, 0.25, 0.85, 1.95, 3.10, 3.50, 3.30],
                s_spec: [1.45, 1.65, 1.50, 1.15, 0.85, 0.65, 0.60, 0.60],
                pore_pass_alpha: 0.02,
                surf_mobility: 0.48,
                diffusivity_mm2_s: 0.025,
                settling_rate_s: 2.80,
                valley_affinity: 2.30,
                staining_affinity: 0.16,
                tau_crit_pa: 0.14,
                glue_fraction: 0.32,
                pigment_id: 15,
                active: 1,
                _pad: 0,
            },
            "shi_lv" | "shilv" | "tou_lv" | "toulv" | "malachite" => Self {
                // 头绿/石绿：粗颗粒深翡翠孔雀石绿
                k_spec: [2.25, 1.45, 0.42, 0.26, 0.82, 2.50, 3.55, 3.75],
                s_spec: [0.36, 0.50, 0.68, 0.70, 0.52, 0.34, 0.28, 0.26],
                pore_pass_alpha: 0.03,
                surf_mobility: 0.48,
                diffusivity_mm2_s: 0.025,
                settling_rate_s: 3.10,
                valley_affinity: 2.50,
                staining_affinity: 0.18,
                tau_crit_pa: 0.15,
                glue_fraction: 0.30,
                pigment_id: 9,
                active: 1,
                _pad: 0,
            },
            "er_lv" | "erlv" => Self {
                // 二绿：中颗粒明润石绿
                k_spec: [1.75, 1.15, 0.36, 0.22, 0.66, 2.00, 2.90, 3.10],
                s_spec: [0.68, 0.90, 1.16, 1.20, 0.92, 0.64, 0.52, 0.48],
                pore_pass_alpha: 0.03,
                surf_mobility: 0.48,
                diffusivity_mm2_s: 0.025,
                settling_rate_s: 2.90,
                valley_affinity: 2.35,
                staining_affinity: 0.18,
                tau_crit_pa: 0.15,
                glue_fraction: 0.30,
                pigment_id: 16,
                active: 1,
                _pad: 0,
            },
            "san_lv" | "sanlv" => Self {
                // 三绿：细研粉质浅翠石绿
                k_spec: [1.40, 0.95, 0.32, 0.20, 0.55, 1.65, 2.45, 2.60],
                s_spec: [0.95, 1.25, 1.60, 1.65, 1.30, 0.90, 0.75, 0.70],
                pore_pass_alpha: 0.03,
                surf_mobility: 0.50,
                diffusivity_mm2_s: 0.028,
                settling_rate_s: 2.65,
                valley_affinity: 2.20,
                staining_affinity: 0.18,
                tau_crit_pa: 0.15,
                glue_fraction: 0.30,
                pigment_id: 17,
                active: 1,
                _pad: 0,
            },
            "zhu_sha" | "zhusha" | "cinnabar" | "vermilion" => Self {
                k_spec: [3.60, 3.50, 3.30, 2.90, 1.80, 0.22, 0.06, 0.04],
                s_spec: [0.65, 0.70, 0.80, 0.95, 1.45, 2.35, 2.60, 2.65],
                pore_pass_alpha: 0.01,
                surf_mobility: 0.38,
                diffusivity_mm2_s: 0.015,
                settling_rate_s: 4.50,
                valley_affinity: 3.10,
                staining_affinity: 0.20,
                tau_crit_pa: 0.12,
                glue_fraction: 0.34,
                pigment_id: 10,
                active: 1,
                _pad: 0,
            },
            "hu_fen" | "hufen" | "ge_fen" | "gefen" | "white" | "titanium_white" => Self {
                k_spec: [0.045, 0.035, 0.028, 0.025, 0.024, 0.023, 0.022, 0.022],
                s_spec: [2.85, 2.90, 2.95, 2.95, 2.92, 2.90, 2.88, 2.85],
                pore_pass_alpha: 0.04,
                surf_mobility: 0.50,
                diffusivity_mm2_s: 0.03,
                settling_rate_s: 2.40,
                valley_affinity: 1.75,
                staining_affinity: 0.12,
                tau_crit_pa: 0.16,
                glue_fraction: 0.36,
                pigment_id: 11,
                active: 1,
                _pad: 0,
            },
            _ => return None,
        })
    }

    /// 任意自定义 sRGB 颜色平滑投影为 8 波段 K-M 吸收/散射系数。
    pub fn from_custom_rgb(rgb: [u8; 3], is_opaque_mineral: bool, pigment_id: u16) -> Self {
        let r = srgb_u8_to_linear(rgb[0]).clamp(0.015, 0.98);
        let g = srgb_u8_to_linear(rgb[1]).clamp(0.015, 0.98);
        let b = srgb_u8_to_linear(rgb[2]).clamp(0.015, 0.98);
        // 用光滑高斯波段基把 RGB 映射到 8 波段目标反射率
        let target = [
            b,
            0.85 * b + 0.15 * g,
            0.40 * b + 0.60 * g,
            g,
            0.55 * g + 0.45 * r,
            0.18 * g + 0.82 * r,
            r,
            r,
        ];
        let mut k_spec = [0.0f32; KM_BANDS];
        let mut s_spec = [0.0f32; KM_BANDS];
        for i in 0..KM_BANDS {
            let refl = target[i].clamp(0.015, 0.975);
            if is_opaque_mineral {
                // Kubelka-Munk 反解：K/S = (1 - R)^2 / (2 R)
                let ks = (1.0 - refl) * (1.0 - refl) / (2.0 * refl);
                let s = 1.6;
                s_spec[i] = s;
                k_spec[i] = (ks * s).clamp(0.02, 5.0);
            } else {
                // 透明染料：双程 Beer-Lambert 反解 R = exp(-2 K)
                k_spec[i] = (-0.5 * libm::logf(refl)).clamp(0.01, 5.0);
                s_spec[i] = 0.02;
            }
        }
        Self {
            k_spec,
            s_spec,
            pore_pass_alpha: if is_opaque_mineral { 0.04 } else { 0.85 },
            surf_mobility: if is_opaque_mineral { 0.50 } else { 0.95 },
            diffusivity_mm2_s: if is_opaque_mineral { 0.03 } else { 0.65 },
            settling_rate_s: if is_opaque_mineral { 2.50 } else { 0.10 },
            valley_affinity: if is_opaque_mineral { 2.0 } else { 0.15 },
            staining_affinity: if is_opaque_mineral { 0.18 } else { 0.80 },
            tau_crit_pa: if is_opaque_mineral { 0.16 } else { 0.45 },
            glue_fraction: if is_opaque_mineral { 0.30 } else { 0.12 },
            pigment_id,
            active: 1,
            _pad: 0,
        }
    }

    /// 计算与另一颜料之间的传输动力学距离（用于 4 槽溢出最小误差匹配）。
    #[inline]
    pub fn transport_distance(&self, other: &Self) -> f32 {
        let da = self.pore_pass_alpha - other.pore_pass_alpha;
        let ds = libm::logf(self.settling_rate_s.max(1e-3))
            - libm::logf(other.settling_rate_s.max(1e-3));
        let dd = self.diffusivity_mm2_s - other.diffusivity_mm2_s;
        2.5 * da * da + 0.65 * ds * ds + 0.85 * dd * dd
    }

    /// K-M 线性光谱无损加权合并（用于同迁移率层级颜料槽合并）。
    #[inline]
    pub fn merge_linear_km(&mut self, incoming: &Self, w_incoming: f32) {
        let w = w_incoming.clamp(0.0, 1.0);
        let w0 = 1.0 - w;
        for b in 0..KM_BANDS {
            self.k_spec[b] = w0 * self.k_spec[b] + w * incoming.k_spec[b];
            self.s_spec[b] = w0 * self.s_spec[b] + w * incoming.s_spec[b];
        }
        self.pore_pass_alpha = w0 * self.pore_pass_alpha + w * incoming.pore_pass_alpha;
        self.surf_mobility = w0 * self.surf_mobility + w * incoming.surf_mobility;
        self.diffusivity_mm2_s = w0 * self.diffusivity_mm2_s + w * incoming.diffusivity_mm2_s;
        self.settling_rate_s = w0 * self.settling_rate_s + w * incoming.settling_rate_s;
        self.valley_affinity = w0 * self.valley_affinity + w * incoming.valley_affinity;
        self.staining_affinity = w0 * self.staining_affinity + w * incoming.staining_affinity;
        self.tau_crit_pa = w0 * self.tau_crit_pa + w * incoming.tau_crit_pa;
        self.glue_fraction = w0 * self.glue_fraction + w * incoming.glue_fraction;
        self.pigment_id = MERGED_PIGMENT_ID;
        self.active = 1;
    }
}

/// 8 波段恒正有理化 Kubelka-Munk 层叠算子（零分支、统一透明染料与重矿物遮盖）。
#[inline(always)]
pub fn km_layer_over_8band(
    r_bg: [f32; KM_BANDS],
    k_raw: [f32; KM_BANDS],
    s_raw: [f32; KM_BANDS],
) -> [f32; KM_BANDS] {
    let mut r_out = [0.0f32; KM_BANDS];
    for b in 0..KM_BANDS {
        let s_pos = s_raw[b].max(0.0);
        let rb = r_bg[b].clamp(0.0, 1.0);
        if s_pos <= 1e-6 {
            // 纯吸收极限（松烟/油烟墨、藤黄/花青/胭脂等零散射颜料）：精确退化为 Beer-Lambert
            let k_pos = k_raw[b].max(0.0);
            r_out[b] = if k_pos <= 1e-7 {
                rb
            } else {
                (rb * libm::expf(-2.0 * k_pos)).clamp(0.0, 1.0)
            };
            continue;
        }
        let k_pos = k_raw[b].max(1e-4 * s_pos);
        let u = (k_pos * (k_pos + 2.0 * s_pos)).sqrt();
        let e = libm::expf(-2.0 * u);
        let r_inf = (s_pos / (s_pos + k_pos + u + 1e-12)).min(0.985);

        let one_minus_rb_ri = 1.0 - rb * r_inf;
        let rb_minus_ri_e = (rb - r_inf) * e;
        let num = r_inf * one_minus_rb_ri + rb_minus_ri_e;
        let den = one_minus_rb_ri + r_inf * rb_minus_ri_e;
        r_out[b] = (num / den.max(1e-7)).clamp(0.0, 1.0);
    }
    r_out
}

#[inline(always)]
fn km_smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 增强版 8 波段 K-M 层叠算子：
/// 1) 平滑同色浓墨底噪抑制：高吸收低散射黑墨（松烟/油烟/宿墨）在重墨或暗底叠墨时，
///    平滑过渡至纯 Beer-Lambert 吸光，避免散射下限将浓/焦墨压灰，且无硬阈值色阶断层；
/// 2) 高遮盖亮色矿物颜料分流：高散射高反照率颜料（如胡粉/钛白）覆盖在暗墨或深色纸上时，
///    平滑融入光谱空间 Porter-Duff `source-over` 遮盖项，保持提亮锐度。
#[inline(always)]
pub fn km_layer_over_8band_tuned(
    r_bg: [f32; KM_BANDS],
    k_raw: [f32; KM_BANDS],
    s_raw: [f32; KM_BANDS],
    enable_bypass_and_opaque_split: bool,
) -> [f32; KM_BANDS] {
    if !enable_bypass_and_opaque_split {
        return km_layer_over_8band(r_bg, k_raw, s_raw);
    }

    // 极轻量前置标量汇总（8 次加法，零 sqrt/exp）：快速判定是否触发分支 A 或分支 B
    let mut k_sum = 0.0f32;
    let mut s_sum = 0.0f32;
    let mut rb_sum = 0.0f32;
    for b in 0..KM_BANDS {
        k_sum += k_raw[b].max(0.0);
        s_sum += s_raw[b].max(0.0);
        rb_sum += r_bg[b].clamp(0.0, 1.0);
    }
    let total_ks_sum = k_sum + s_sum;
    if total_ks_sum <= 1e-5 {
        return r_bg;
    }
    const INV_B: f32 = 1.0 / (KM_BANDS as f32);
    let k_mean = k_sum * INV_B;
    let s_mean = s_sum * INV_B;
    let rb_mean = rb_sum * INV_B;
    let scatter_ratio = s_mean / (k_mean + s_mean);

    // 分支 A：平滑同色浓墨底噪抑制
    let bypass_w = if scatter_ratio < 0.085 {
        let dark_ink_w = 1.0 - km_smoothstep(0.015, 0.085, scatter_ratio);
        let heavy_w = km_smoothstep(1.1, 3.0, k_mean);
        let dark_stack_w =
            (1.0 - km_smoothstep(0.06, 0.28, rb_mean)) * km_smoothstep(0.35, 1.1, k_mean);
        (dark_ink_w * heavy_w.max(dark_stack_w)).clamp(0.0, 0.92)
    } else {
        0.0
    };

    // 非暗墨重叠且非高散射矿物色：直接走原零开销 8 波段 KM
    let maybe_opaque = scatter_ratio > 0.72;
    if bypass_w <= 1e-4 && !maybe_opaque {
        return km_layer_over_8band(r_bg, k_raw, s_raw);
    }

    // 单遍融合计算 KM + r_inf（彻底消除二次 sqrt 与重复循环）
    let exp_lut = exp_neg_lut();
    let mut r_km = [0.0f32; KM_BANDS];
    let mut r_inf_arr = [0.0f32; KM_BANDS];
    let mut r_inf_sum = 0.0f32;
    for b in 0..KM_BANDS {
        let s_pos = s_raw[b].max(0.0);
        let rb = r_bg[b].clamp(0.0, 1.0);
        if s_pos <= 1e-6 {
            let k_pos = k_raw[b].max(0.0);
            r_km[b] = if k_pos <= 1e-7 {
                rb
            } else {
                (rb * exp_neg_fast_lut(exp_lut, 2.0 * k_pos)).clamp(0.0, 1.0)
            };
            continue;
        }
        let k_pos = k_raw[b].max(1e-4 * s_pos);
        let u = (k_pos * (k_pos + 2.0 * s_pos)).sqrt();
        let e = exp_neg_fast_lut(exp_lut, 2.0 * u);
        let r_inf = (s_pos / (s_pos + k_pos + u + 1e-12)).min(0.985);
        r_inf_arr[b] = r_inf;
        r_inf_sum += r_inf;

        let one_minus_rb_ri = 1.0 - rb * r_inf;
        let rb_minus_ri_e = (rb - r_inf) * e;
        let num = r_inf * one_minus_rb_ri + rb_minus_ri_e;
        let den = one_minus_rb_ri + r_inf * rb_minus_ri_e;
        r_km[b] = (num / den.max(1e-7)).clamp(0.0, 1.0);
    }

    if bypass_w > 1e-4 {
        for b in 0..KM_BANDS {
            let rb = r_bg[b].clamp(0.0, 1.0);
            let r_beer = (rb * exp_neg_fast_lut(exp_lut, 2.0 * k_raw[b].max(0.0))).clamp(0.0, 1.0);
            r_km[b] = (r_km[b] + (r_beer - r_km[b]) * bypass_w).clamp(0.0, 1.0);
        }
        return r_km;
    }

    // 分支 B：高遮盖亮色矿物颜料（如胡粉）在暗墨/深纸上的 Porter-Duff SourceOver 分流
    let r_inf_mean = r_inf_sum * INV_B;
    let opaque_w = km_smoothstep(0.72, 0.92, scatter_ratio)
        * km_smoothstep(0.55, 0.80, r_inf_mean)
        * km_smoothstep(0.08, 0.35, r_inf_mean - rb_mean);
    if opaque_w > 1e-4 {
        let cov_op = (1.0 - exp_neg_fast_lut(exp_lut, s_mean * 1.45)).clamp(0.0, 1.0);
        for b in 0..KM_BANDS {
            let rb = r_bg[b].clamp(0.0, 1.0);
            let r_so = rb * (1.0 - cov_op) + r_inf_arr[b] * cov_op;
            r_km[b] = (r_km[b] + (r_so - r_km[b]) * opaque_w).clamp(0.0, 1.0);
        }
    }
    r_km
}

/// 亚像素面积覆盖率光学均质化（消除 1K 与 4K 下干笔飞白与积墨微孔的非线性亮度漂移）。
#[inline(always)]
pub fn km_layer_over_8band_subpixel(
    r_bg: [f32; KM_BANDS],
    k_raw: [f32; KM_BANDS],
    s_raw: [f32; KM_BANDS],
    cov: f32,
) -> [f32; KM_BANDS] {
    let f = cov.clamp(0.0, 1.0);
    if f <= 1e-5 {
        return r_bg;
    }
    if f >= 0.9999 {
        return km_layer_over_8band(r_bg, k_raw, s_raw);
    }
    let inv_f = 1.0 / f;
    let mut k_local = [0.0f32; KM_BANDS];
    let mut s_local = [0.0f32; KM_BANDS];
    for b in 0..KM_BANDS {
        k_local[b] = k_raw[b] * inv_f;
        s_local[b] = s_raw[b] * inv_f;
    }
    let r_cov = km_layer_over_8band(r_bg, k_local, s_local);
    let mut r_out = [0.0f32; KM_BANDS];
    let one_m_f = 1.0 - f;
    for b in 0..KM_BANDS {
        r_out[b] = one_m_f * r_bg[b] + f * r_cov[b];
    }
    r_out
}

/// Saunderson 空气-水/胶膜折射界面修正（自然涌现“湿深干淡”与积墨微光泽）。
#[inline(always)]
pub fn saunderson_observe_8band(
    r_int: [f32; KM_BANDS],
    h_surf_mm: f32,
    theta_cap: f32,
    glue_seal: f32,
) -> [f32; KM_BANDS] {
    let wet_surf = (h_surf_mm / (h_surf_mm + 0.015)).clamp(0.0, 1.0);
    let wet_pore = theta_cap.clamp(0.0, 1.0);
    // 表面微漫反射 k1（干胶微光 + 纸面绒感），内反射 k2（干纸 0.42 -> 湿膜 0.58）
    let k1_diff = 0.0035 + 0.0045 * glue_seal.clamp(0.0, 1.0) + 0.0040 * wet_surf;
    let k1 = 0.032 + 0.012 * wet_surf;
    let k2 = 0.42 + 0.16 * wet_surf;
    // 纤维孔隙浸水折射率匹配使纸基有效内部反射率暂时下降约 12%
    let wet_darken = 1.0 - 0.12 * wet_pore;
    let scale = (1.0 - k1) * (1.0 - k2);

    let mut r_obs = [0.0f32; KM_BANDS];
    for b in 0..KM_BANDS {
        let ri = (r_int[b] * wet_darken).clamp(0.0, 0.995);
        r_obs[b] = (k1_diff + (scale * ri) / (1.0 - k2 * ri)).clamp(0.0, 1.0);
    }
    r_obs
}

/// 增强版 Saunderson 观察修正：在极暗重墨区平滑抑制表面漫反射灰底 `k1_diff`，
/// 让浓/焦墨在 sRGB 空间真正沉到深黑（Luma < 18），同时浅墨与空白纸面保持零漂移。
#[inline(always)]
pub fn saunderson_observe_8band_tuned(
    r_int: [f32; KM_BANDS],
    h_surf_mm: f32,
    theta_cap: f32,
    glue_seal: f32,
    damp_dark_glare: bool,
) -> [f32; KM_BANDS] {
    if !damp_dark_glare {
        return saunderson_observe_8band(r_int, h_surf_mm, theta_cap, glue_seal);
    }
    let wet_surf = (h_surf_mm / (h_surf_mm + 0.015)).clamp(0.0, 1.0);
    let wet_pore = theta_cap.clamp(0.0, 1.0);
    let mut r_mean = 0.0f32;
    for &v in &r_int {
        r_mean += v.clamp(0.0, 1.0);
    }
    r_mean *= 1.0 / (KM_BANDS as f32);
    let glare_scale = if r_mean >= 0.12 {
        1.0
    } else {
        0.16 + 0.84 * km_smoothstep(0.004, 0.12, r_mean)
    };
    let k1_diff = (0.0035 + 0.0045 * glue_seal.clamp(0.0, 1.0) + 0.0040 * wet_surf) * glare_scale;
    let k1 = 0.032 + 0.012 * wet_surf;
    let k2 = 0.42 + 0.16 * wet_surf;
    let wet_darken = 1.0 - 0.12 * wet_pore;
    let scale = (1.0 - k1) * (1.0 - k2);

    let mut r_obs = [0.0f32; KM_BANDS];
    for b in 0..KM_BANDS {
        let ri = (r_int[b] * wet_darken).clamp(0.0, 0.995);
        r_obs[b] = (k1_diff + (scale * ri) / (1.0 - k2 * ri)).clamp(0.0, 1.0);
    }
    r_obs
}

/// 校准后的 8 波段光谱（405..685 nm, D65 白点归一化）→ 线性 sRGB 矩阵。
/// 每行之和严格为 1.0，确保平坦白谱 `[1.0; 8]` 精确映射到线性 sRGB `[1.0, 1.0, 1.0]`。
const SPEC8_TO_LIN_SRGB: [[f32; KM_BANDS]; 3] = [
    // R 通道（主峰 605-645 nm，少量 405-445 nm 紫红端）
    [0.012, -0.028, -0.064, -0.025, 0.365, 0.465, 0.220, 0.055],
    // G 通道（主峰 525-565 nm）
    [-0.006, 0.024, 0.165, 0.485, 0.335, 0.025, -0.022, -0.006],
    // B 通道（主峰 445-485 nm）
    [0.145, 0.625, 0.275, -0.028, -0.014, -0.003, 0.000, 0.000],
];

/// 8 波段漫反射光谱 → 线性 sRGB（带保色相色域软压缩，防止极高饱和纯光谱色溢出）。
/// 计算空白宣纸底面经 Saunderson 观察后的线性 sRGB 反射率（用于增量透明合成去纸底）。
#[inline]
pub fn paper_observed_linear_srgb(paper: &PaperPhysicalSpec) -> [f32; 3] {
    let r_obs = saunderson_observe_8band(paper.base_spectrum, 0.0, 0.0, 0.0);
    spectrum_to_linear_srgb(r_obs)
}

#[inline(always)]
pub fn spectrum_to_linear_srgb(spec: [f32; KM_BANDS]) -> [f32; 3] {
    let mut rgb = [0.0f32; 3];
    for c in 0..3 {
        let row = &SPEC8_TO_LIN_SRGB[c];
        let mut acc = 0.0f32;
        for b in 0..KM_BANDS {
            acc += row[b] * spec[b];
        }
        rgb[c] = acc;
    }
    // 若出现负分量（极窄带纯光谱），沿亮度轴向灰点柔和压缩，保持色调角与明度不变
    let luma = (0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]).clamp(0.0, 1.0);
    let min_c = rgb[0].min(rgb[1]).min(rgb[2]);
    if min_c < 0.0 && luma > 1e-6 {
        let t = luma / (luma - min_c);
        rgb[0] = luma + t * (rgb[0] - luma);
        rgb[1] = luma + t * (rgb[1] - luma);
        rgb[2] = luma + t * (rgb[2] - luma);
    }
    [
        rgb[0].clamp(0.0, 1.0),
        rgb[1].clamp(0.0, 1.0),
        rgb[2].clamp(0.0, 1.0),
    ]
}

#[inline(always)]
pub fn linear_to_srgb_u8(lin: f32) -> u8 {
    static LUT: std::sync::OnceLock<[u8; 4097]> = std::sync::OnceLock::new();
    let c = lin.clamp(0.0, 1.0);
    if c <= 0.0031308 {
        return (12.92 * c * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
    }
    let lut = LUT.get_or_init(|| {
        let mut t = [0u8; 4097];
        for (i, slot) in t.iter_mut().enumerate() {
            let x = (i as f32) * (1.0 / 4096.0);
            let s = if x <= 0.0031308 {
                12.92 * x
            } else {
                1.055 * libm::powf(x, 1.0 / 2.4) - 0.055
            };
            *slot = (s * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
        t
    });
    let idx = (c * 4096.0 + 0.5) as usize;
    lut[idx.min(4096)]
}

#[inline(always)]
pub fn srgb_u8_to_linear(v: u8) -> f32 {
    static LUT: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    let lut = LUT.get_or_init(|| {
        let mut t = [0.0f32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let s = (i as f32) / 255.0;
            *slot = if s <= 0.04045 {
                s / 12.92
            } else {
                libm::powf((s + 0.055) / 1.055, 2.4)
            };
        }
        t
    });
    lut[v as usize]
}

/// 线性 sRGB → CIELAB (D65)，供验收套件测量色度 $C^*_{ab}$、色调角 $h_{ab}$ 与 $\Delta E$。
pub fn linear_srgb_to_cielab(rgb: [f32; 3]) -> [f32; 3] {
    let r = rgb[0].clamp(0.0, 1.0);
    let g = rgb[1].clamp(0.0, 1.0);
    let b = rgb[2].clamp(0.0, 1.0);
    // Linear sRGB -> CIE XYZ (D65)
    let x = 0.4124564 * r + 0.3575761 * g + 0.1804375 * b;
    let y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b;
    let z = 0.0193339 * r + 0.119_192 * g + 0.9503041 * b;

    let f = |t: f32| -> f32 {
        if t > 0.008856452 {
            libm::cbrtf(t)
        } else {
            7.787037 * t + 16.0 / 116.0
        }
    };
    let fx = f(x / 0.95047);
    let fy = f(y / 1.00000);
    let fz = f(z / 1.08883);
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// WGPU / WebGL2 双源混合（Dual-Source Blending）无色偏单像素导出：
/// `C_out = src0_scatter_rgb + dst * src1_transmittance_rgb`。
#[derive(Clone, Copy, Debug)]
pub struct DualSourceBlendSample {
    pub src0_scatter_rgb: [f32; 3],
    pub src1_transmittance_rgb: [f32; 3],
}

impl DualSourceBlendSample {
    /// 从层吸收/散射光学厚度计算精确三通道透射率与矿物散射发光项。
    pub fn from_km_layer(
        paper_spec: [f32; KM_BANDS],
        k_layer: [f32; KM_BANDS],
        s_layer: [f32; KM_BANDS],
    ) -> Self {
        let r_over_black = km_layer_over_8band([0.0; KM_BANDS], k_layer, s_layer);
        let r_over_paper = km_layer_over_8band(paper_spec, k_layer, s_layer);
        let mut src0 = spectrum_to_linear_srgb(r_over_black);
        let c_over_paper = spectrum_to_linear_srgb(r_over_paper);
        let c_paper = spectrum_to_linear_srgb(paper_spec);
        let mut src1 = [0.0f32; 3];
        for c in 0..3 {
            src0[c] = src0[c].min(c_over_paper[c]);
            src1[c] = ((c_over_paper[c] - src0[c]) / c_paper[c].max(1e-4)).clamp(0.0, 1.0);
        }
        Self {
            src0_scatter_rgb: src0,
            src1_transmittance_rgb: src1,
        }
    }

    /// 纯 Canvas2D 单 RGBA8 线性空间降级兼容导出（无 gamma 反解暗边）。
    pub fn to_linear_premul_rgba8(&self, paper_lin_rgb: [f32; 3]) -> [u8; 4] {
        let t_luma = 0.2126 * self.src1_transmittance_rgb[0]
            + 0.7152 * self.src1_transmittance_rgb[1]
            + 0.0722 * self.src1_transmittance_rgb[2];
        let alpha = (1.0 - t_luma).clamp(0.0, 1.0);
        if alpha <= 1e-4 {
            return [0, 0, 0, 0];
        }
        let inv_a = 1.0 / alpha;
        let mut out = [0u8; 4];
        for c in 0..3 {
            let c_over_paper =
                self.src0_scatter_rgb[c] + paper_lin_rgb[c] * self.src1_transmittance_rgb[c];
            let premul = (c_over_paper - (1.0 - alpha) * paper_lin_rgb[c]).max(0.0);
            out[c] = linear_to_srgb_u8((premul * inv_a).clamp(0.0, 1.0));
        }
        out[3] = (alpha * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        out
    }
}

/// 干墨与已固化矿物堆栈的 8 波段马尔可夫漫反射率瓦片（精确 68 KB / Tile）。
#[repr(C, align(64))]
#[derive(Clone)]
pub struct SpectralFixtureTile {
    /// 8 * 2B * 4096 = 64 KB：可无损叠加任意 1..1000 遍干积墨与重彩，内存恒定。
    pub r_spectrum_u16: [[u16; TILE_PIXELS]; KM_BANDS],
    /// 4 KB：累积干动物胶封孔度 ∈ [0, 1]，驱动积墨层间清晰边界。
    pub glue_seal_u8: [u8; TILE_PIXELS],
}

const _: () = assert!(core::mem::size_of::<SpectralFixtureTile>() == 68 * 1024);

impl SpectralFixtureTile {
    /// 以指定纸绢基底漫反射率光谱初始化一张干净的干底瓦片。
    pub fn new_from_paper(paper_spec: [f32; KM_BANDS]) -> Box<Self> {
        let mut tile = Box::new(Self {
            r_spectrum_u16: [[0u16; TILE_PIXELS]; KM_BANDS],
            glue_seal_u8: [0u8; TILE_PIXELS],
        });
        for b in 0..KM_BANDS {
            let v = (paper_spec[b].clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
            tile.r_spectrum_u16[b].fill(v);
        }
        tile
    }

    #[inline(always)]
    pub fn read_pixel_spectrum(&self, idx: usize) -> [f32; KM_BANDS] {
        let mut r = [0.0f32; KM_BANDS];
        const INV_65535: f32 = 1.0 / 65535.0;
        for b in 0..KM_BANDS {
            r[b] = (self.r_spectrum_u16[b][idx] as f32) * INV_65535;
        }
        r
    }

    #[inline(always)]
    pub fn write_pixel_spectrum(&mut self, idx: usize, spec: [f32; KM_BANDS]) {
        for b in 0..KM_BANDS {
            self.r_spectrum_u16[b][idx] =
                (spec[b].clamp(0.0, 1.0) * 65535.0 + 0.5).clamp(0.0, 65535.0) as u16;
        }
    }

    #[inline(always)]
    pub fn glue_seal(&self, idx: usize) -> f32 {
        (self.glue_seal_u8[idx] as f32) * (1.0 / 255.0)
    }

    /// 将一层干固颜料（支持微孔覆盖率 `cov` 与动物胶封孔累积）烘焙进马尔可夫底基光谱。
    #[inline]
    pub fn bake_pixel_layer(
        &mut self,
        idx: usize,
        k_layer: [f32; KM_BANDS],
        s_layer: [f32; KM_BANDS],
        cov: f32,
        glue_add: f32,
    ) {
        let r_bg = self.read_pixel_spectrum(idx);
        let r_new = km_layer_over_8band_subpixel(r_bg, k_layer, s_layer, cov);
        self.write_pixel_spectrum(idx, r_new);
        if glue_add > 0.0 {
            let old = self.glue_seal(idx);
            let next = 1.0 - (1.0 - old) * (1.0 - glue_add.clamp(0.0, 0.95));
            self.glue_seal_u8[idx] = (next * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
    }
}
