#![allow(clippy::needless_range_loop)]
//! `spectral_engine`：第一性原理水墨物理引擎核心（8 波段 K-M 光学 + 长纤维张量 +
//! 4 槽双相浅水/退化 PME 求解器 + 9×6 XPBD 多簇笔毫 + 2D 双向蓄墨池 + 4 色确定性并行）。

pub mod fiber_tensor;
pub mod gpu_backend;
pub mod grid_reservoir;
pub mod ink_idioms;
pub mod input_dynamics;
pub mod km8;
pub mod leash_stamp;
pub mod pme_fluid;
pub mod recording_replay;
pub mod replay_probe;
pub mod smooth_oracle;
pub mod xpbd_bristle;

use std::collections::BTreeMap;

pub use fiber_tensor::{
    analytic_fiber_kernel, bake_substrate_tile, bake_substrate_tile_with_options,
    gold_fleck_mask_mm, SubstrateTile,
};
use fiber_tensor::{exp_neg_fast_lut, exp_neg_lut};
pub use gpu_backend::{
    ActiveComputeBackend, ComputeBackendPreference, GpuFallbackReason, SpectralComputeStatus,
};
use grid_reservoir::{pow_one_minus_1p3_lut, pow_one_minus_1p4_lut};
pub use grid_reservoir::{GridReservoirState, MAX_BRUSH_PIGMENTS};
pub use ink_idioms::{synthesize_ink_idiom, InkIdiomReport, InkIdiomSpec, InkIdiomStroke};
pub use input_dynamics::{
    adaptive_entry_bluntness, synthesize_pseudo_pressure_for_leash, InkLoadEvent, InkLoadPhase,
    InkLoadStateMachine, InkLoadTransition, PseudoPressureMode, PseudoPressureStateMachine,
    TiltZeroCalibrator, TipBellyInkState, INK_DRY_START_THRESHOLD, INK_EMPTY_THRESHOLD,
    INK_LOW_THRESHOLD, INK_STOP_DRAW_THRESHOLD, INK_WIPE_DEFAULT_FLOOR,
};
pub use km8::{
    km_layer_over_8band, km_layer_over_8band_subpixel, km_layer_over_8band_tuned,
    linear_srgb_to_cielab, linear_to_srgb_u8, paper_observed_linear_srgb, saunderson_observe_8band,
    saunderson_observe_8band_tuned, spectrum_to_linear_srgb, srgb_u8_to_linear, CanvasPhysicalSpec,
    DualSourceBlendSample, PaperPhysicalSpec, SimMode, SpectralFixtureTile, TileSlotSpec,
    EMPTY_PIGMENT_ID, KM_BANDS, KM_WAVELENGTHS_NM, MERGED_PIGMENT_ID, TILE_PIXELS, TILE_SIZE,
};
pub use leash_stamp::{
    generate_leash_teardrop_stamps, generate_leash_teardrop_stamps_reported, teardrop_sdf,
    LeashBrushConfig, LeashStrokeReport, LeashStrokeSample, TeardropStamp,
};
pub use pme_fluid::{
    clear_water_front_mobility, morton_code_u32, step_spectral_fluid_world,
    step_spectral_fluid_world_with_fixtures, tile_color_id, FluidStepUniforms, SpectralFluidTile,
    TileSimdScratch, MAX_TILE_SLOTS,
};
pub use recording_replay::{
    decode_stroke_recording, encode_stroke_recording, extract_bare_transparent_ink_rgba8,
    scale_stroke_recording, DecodedStrokeRecording, RecordedStrokeEntry, RecordingCanvas,
    RecordingReplayReport, StrokeRecordingDoc, RECORDING_VERSION, STROKE_STRIDE,
};
pub use replay_probe::{
    composite_transparent_delta_over_srgb, ProbeChangeStats, ProbeJitterMode, ReplayProbe,
    ReplayProbeConfig, ReplayProbeFrameReport, ReplayProbeSummary,
};
pub use smooth_oracle::{
    barenblatt_seepage_radius_mm, eval_surrogate_pixel_with_jacobian, SurrogatePixelGrad,
    SurrogateStrokeParams,
};
pub use xpbd_bristle::{
    rasterize_swept_ribbons, rasterize_swept_ribbons_dedup, BrushHandlePoseMm,
    MultiTuftBristleState, RibbonPixelSample, RibbonRasterScratch, DEFAULT_BRIDGE_PAIRS,
    NODES_PER_TUFT, NUM_BRIDGES, NUM_TUFTS,
};

use crate::tile_field::TileCoord;
use crate::xuan_substrate::XuanPaperKind;

/// 线程安全且可 Clone 的最近一次执行后端追踪器（支持 `&self` 渲染方法无锁记录）。
#[derive(Debug)]
struct BackendTracker(std::sync::atomic::AtomicU8);

impl Clone for BackendTracker {
    fn clone(&self) -> Self {
        Self(std::sync::atomic::AtomicU8::new(
            self.0.load(std::sync::atomic::Ordering::Relaxed),
        ))
    }
}

impl BackendTracker {
    fn new(v: ActiveComputeBackend) -> Self {
        Self(std::sync::atomic::AtomicU8::new(Self::encode(v)))
    }
    fn encode(v: ActiveComputeBackend) -> u8 {
        match v {
            ActiveComputeBackend::Cpu => 0,
            ActiveComputeBackend::GpuHardware => 1,
            ActiveComputeBackend::GpuSoftware => 2,
        }
    }
    fn set(&self, v: ActiveComputeBackend) {
        self.0
            .store(Self::encode(v), std::sync::atomic::Ordering::Relaxed);
    }
    fn get(&self) -> ActiveComputeBackend {
        match self.0.load(std::sync::atomic::Ordering::Relaxed) {
            1 => ActiveComputeBackend::GpuHardware,
            2 => ActiveComputeBackend::GpuSoftware,
            _ => ActiveComputeBackend::Cpu,
        }
    }
}

#[inline]
fn feibai_hash21(ix: i32, iy: i32) -> f32 {
    let mut h = (ix as u32).wrapping_mul(374_761_393u32) ^ (iy as u32).wrapping_mul(668_265_263u32);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177u32);
    ((h ^ (h >> 16)) as f32) * (1.0 / 4_294_967_295.0)
}

#[inline]
fn feibai_vnoise(x: f32, y: f32) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - (ix as f32);
    let fy = y - (iy as f32);
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let a = feibai_hash21(ix, iy);
    let b = feibai_hash21(ix + 1, iy);
    let c = feibai_hash21(ix, iy + 1);
    let d = feibai_hash21(ix + 1, iy + 1);
    let ab = a + (b - a) * ux;
    let cd = c + (d - c) * ux;
    ab + (cd - ab) * uy
}

#[inline(always)]
fn feibai_vnoise1(x: f32, salt: i32) -> f32 {
    let ix = x.floor() as i32;
    let fx = x - (ix as f32);
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let a = feibai_hash21(ix, salt);
    let b = feibai_hash21(ix + 1, salt);
    a + (b - a) * ux
}

/// 无超越函数调用的确定性周期正弦近似（输入周期 `t`，输出 `[-1, 1]`，跨 native/wasm32 逐位一致）。
#[inline(always)]
fn fast_sin_turns(t: f32) -> f32 {
    let f = t - t.floor();
    let x = f * 2.0 - 1.0; // [-1, 1]
    4.0 * x * (1.0 - x.abs())
}

/// 像素级弧长连续飞白遮罩 + 低干度早退零针孔保证（借鉴 Hanmo `stampContact`）：
/// - `along_mm = stroke_arc_mm + dot(p - root, axis)` 保证相邻子步对同一根笔毛采样完全连续，无串珠感；
/// - `dryness <= 0.02` 或 `t + soft < 0` 时直接返回 `1.0`，确保浓墨/熟宣零针孔白点；
/// - 干笔时以双频笔毛噪声（`0.6 * bn + 0.4 * bfine`）与纸纹高度按干度动态加权。
///
/// 可选物理与光学增强配置（支持逐项独立开关，便于 A/B 对比验证且保持默认基线 100% 兼容）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InkPhysicsTuning {
    /// 1. 平滑同色浓墨底噪抑制 + 高遮盖亮色矿物颜料（胡粉/钛白）Porter-Duff 分流
    pub km_dark_bypass_and_opaque_split: bool,
    /// 2. 沉积掩码级负空间弧形飞白切缝 + 高枯度外毛脱落（不擦除画布已有墨层）
    pub curved_feibai_slits: bool,
    /// 3. 速度/驻留驱动注水 + 干湿带沉积钉扎（水线） + 加强竹帘纹各向异性毛细扩散
    pub dwell_pinning_and_laid_anisotropy: bool,
}

impl InkPhysicsTuning {
    pub const fn baseline() -> Self {
        Self {
            km_dark_bypass_and_opaque_split: false,
            curved_feibai_slits: false,
            dwell_pinning_and_laid_anisotropy: false,
        }
    }

    pub const fn enhanced() -> Self {
        Self {
            km_dark_bypass_and_opaque_split: true,
            curved_feibai_slits: true,
            dwell_pinning_and_laid_anisotropy: true,
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
pub fn continuous_feibai_mask(
    px_mm: f32,
    py_mm: f32,
    root_x_mm: f32,
    root_y_mm: f32,
    axis_x: f32,
    axis_y: f32,
    radius_mm: f32,
    stroke_arc_mm: f32,
    dryness: f32,
    paper_grain: f32,
    seed: f32,
) -> f32 {
    continuous_feibai_mask_ex(
        px_mm,
        py_mm,
        root_x_mm,
        root_y_mm,
        axis_x,
        axis_y,
        radius_mm,
        stroke_arc_mm,
        dryness,
        paper_grain,
        seed,
        false,
    )
}

/// 扩展版弧长连续飞白遮罩：当 `curved_slits = true` 且 `dryness > 0.18` 时，
/// 在**当前笔划沉积掩码内部**叠加弧形横向扭曲、7–13 道间歇开合的负空间飞白切缝以及高枯度外毛脱落，
/// 彻底打破机械平行条纹，同时绝不擦除画布上已有底墨。
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn continuous_feibai_mask_ex(
    px_mm: f32,
    py_mm: f32,
    root_x_mm: f32,
    root_y_mm: f32,
    axis_x: f32,
    axis_y: f32,
    radius_mm: f32,
    stroke_arc_mm: f32,
    dryness: f32,
    paper_grain: f32,
    seed: f32,
    curved_slits: bool,
) -> f32 {
    let dry = dryness.clamp(0.0, 1.35);
    let smooth_dry = {
        let u = (dry / 0.12).clamp(0.0, 1.0);
        u * u * (3.0 - 2.0 * u)
    };
    let t = 0.24 + 0.40 * dry - 0.55 * (1.0 - smooth_dry);
    // 软带放宽 + 细频降频：避免干笔噪声与像素网格干涉成斜纹半调摩尔纹
    let soft = 0.06 + 0.05 * dry.min(1.0);
    // 低干度 / 饱墨早退：保证浓墨与熟宣内部零针孔白点
    if dry <= 0.02 || t + soft < -1e-4 {
        return 1.0;
    }
    let rx = px_mm - root_x_mm;
    let ry = py_mm - root_y_mm;
    let lat = (rx * (-axis_y) + ry * axis_x) / radius_mm.max(0.25);
    let hairs = 7.0 + radius_mm * 1.4;
    let along = stroke_arc_mm + rx * axis_x + ry * axis_y;
    let use_slits = curved_slits && dry > 0.18;
    let seed_i = (seed * 997.0) as i32;
    let lat_eff = if use_slits {
        // 1D 沿弧长弯曲（2 次哈希替代 2D 4 次哈希）
        let bend = (feibai_vnoise1(along * 0.065 + seed * 17.0, 23) - 0.5) * 0.34;
        lat + bend
    } else {
        lat
    };

    let bn = feibai_vnoise(lat_eff * hairs + seed * 31.0, along * 0.16);
    let bfine = feibai_vnoise(lat_eff * hairs * 1.9 + seed * 11.0, along * 0.34);
    let carry = 0.72 * bn + 0.28 * bfine;
    let hair_share = 0.62 + 0.20 * dry.min(1.0);
    let val = hair_share * carry + (1.0 - hair_share) * paper_grain.clamp(0.0, 1.0);
    let u = ((val - (t - soft)) / (2.0 * soft)).clamp(0.0, 1.0);
    let mut mask = u * u * (3.0 - 2.0 * u);

    // 基础飞白已全透明时早退，跳过后续切缝计算
    if use_slits && mask > 1e-4 {
        // O(1) 弧长锁定负空间弧形飞白切缝（零超越函数、全 1D 哈希）：
        let slit_ramp = {
            let s = ((dry - 0.16) / 0.34).clamp(0.0, 1.0);
            s * s * (3.0 - 2.0 * s)
        };
        let slit_freq = 3.6 + 2.4 * slit_ramp;
        let meander = 0.30 * fast_sin_turns(along * 0.021 + seed * 3.07)
            + 0.14 * fast_sin_turns(along * 0.037 + lat * 0.35 + seed * 1.13);
        let phase = (lat_eff + 1.0) * slit_freq + meander;
        let cell_id = phase.floor() as i32;
        let frac = phase - (cell_id as f32);
        let j_center = 0.28 + 0.44 * feibai_hash21(cell_id.wrapping_mul(17) + 5, seed_i);
        let half_w = 0.18 + 0.22 * slit_ramp;
        let dist = (frac - j_center).abs() / half_w;
        if dist < 1.38 {
            // 仅当像素落入切缝作用宽度内时才采样 1D 间歇开合噪声
            let open_n = feibai_vnoise1(
                along * 0.085 + seed * 5.0,
                cell_id.wrapping_mul(37) ^ seed_i,
            );
            let open_w = {
                let ow = ((open_n - (0.50 - 0.32 * slit_ramp)) / 0.20).clamp(0.0, 1.0);
                ow * ow * (3.0 - 2.0 * ow)
            };
            if open_w > 1e-3 {
                let p = (1.0 - dist * 0.72).clamp(0.0, 1.0);
                let slit_profile = p * p * (3.0 - 2.0 * p);
                let slit_depth = (0.88 + 0.12 * slit_ramp) * open_w * (0.35 + 0.65 * slit_ramp);
                mask *= (1.0 - slit_depth * slit_profile).clamp(0.0, 1.0);
            }
        }

        if lat.abs() > 0.42 && dry > 0.42 {
            let edge_r = ((lat.abs() - 0.42) / 0.55).clamp(0.0, 1.0);
            let edge_s = edge_r * edge_r * (3.0 - 2.0 * edge_r);
            let dry_hi = ((dry - 0.42) / 0.55).clamp(0.0, 1.0);
            let outer_keep =
                1.0 - 0.62 * edge_s * dry_hi * (1.0 - 0.40 * paper_grain.clamp(0.0, 1.0));
            mask = (mask * outer_keep).clamp(0.0, 1.0);
        }
    }

    mask
}

/// 单笔 `MAX` 增量提交追踪器（稀疏瓦片存储每像素已提交的峰值覆盖/水墨增量）。
pub(crate) struct StrokeMaxLayer {
    tiles: BTreeMap<TileCoord, Box<[f32; TILE_PIXELS]>>,
}

impl StrokeMaxLayer {
    pub(crate) fn new() -> Self {
        Self {
            tiles: BTreeMap::new(),
        }
    }

    /// 只读查询像素 `(coord, ti)` 当前已提交的峰值覆盖（用于飞白等重计算前置剪枝，严格无损）。
    #[inline]
    pub(crate) fn peek(&self, coord: TileCoord, ti: usize) -> f32 {
        self.tiles.get(&coord).map_or(0.0, |buf| buf[ti])
    }

    /// 传入本子步对像素 `(coord, ti)` 的目标覆盖 `cov`，返回单笔 `MAX` 增量 `max(cov - prev_peak, 0)`。
    #[inline]
    pub(crate) fn take_delta(&mut self, coord: TileCoord, ti: usize, cov: f32) -> f32 {
        let buf = self
            .tiles
            .entry(coord)
            .or_insert_with(|| Box::new([0.0f32; TILE_PIXELS]));
        let prev = buf[ti];
        if cov <= prev {
            0.0
        } else {
            buf[ti] = cov;
            cov - prev
        }
    }
}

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
    pub backend_preference: ComputeBackendPreference,
    /// 双层精墨固着比例（借鉴 Hanmo `fixedShare = 0.72`）：
    /// 落笔时直接固着进 `c_pinned` 以保住笔锋锐度与毫毛细节的比例，剩余 `1 - fixed_deposition_share`
    /// 进入 `c_mobile` 参与毛细渗化。默认 `0.0` 保持传统全湿沉积行为。
    pub fixed_deposition_share: f32,
    /// 单笔 `MAX` 增量提交开关（借鉴 Hanmo `layer - layerDone`）：
    /// 开启后单笔内密集子步/顿笔不会在同像素无限自叠成死黑结节，跨笔画仍严格叠加。
    pub single_stroke_max_blend: bool,
    /// 可选光学/飞白/流体物理增强配置（默认全关，保持基线 100% 兼容）。
    pub physics_tuning: InkPhysicsTuning,
    last_backend: BackendTracker,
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
            backend_preference: ComputeBackendPreference::Auto,
            fixed_deposition_share: 0.0,
            single_stroke_max_blend: false,
            physics_tuning: InkPhysicsTuning::enhanced(),
            last_backend: BackendTracker::new(ActiveComputeBackend::Cpu),
        }
    }

    #[inline]
    pub fn max_tx(&self) -> i32 {
        (self.width_px as usize).div_ceil(TILE_SIZE) as i32
    }

    #[inline]
    pub fn max_ty(&self) -> i32 {
        (self.height_px as usize).div_ceil(TILE_SIZE) as i32
    }

    /// 设置计算后端偏好（默认 `Auto`：有硬件 GPU 自动加速，无 GPU 自动回退 CPU）。
    pub fn set_backend_preference(&mut self, pref: ComputeBackendPreference) {
        self.backend_preference = pref;
    }

    /// 配置双层精墨固着比例（`0.0..=0.95`，Hanmo 推荐 `0.72`）。
    pub fn set_dual_layer_fixed_share(&mut self, share: f32) {
        self.fixed_deposition_share = share.clamp(0.0, 0.95);
    }

    /// 配置单笔 `MAX` 增量提交模式（开启后消除单笔密集子步自叠结节，跨笔画正常叠暗）。
    pub fn set_single_stroke_max_blend(&mut self, enabled: bool) {
        self.single_stroke_max_blend = enabled;
    }

    /// 一键启用 Hanmo 风格清晰笔锋模式：`fixed_deposition_share = 0.72` + 单笔 `MAX` 增量提交。
    pub fn enable_crisp_dual_layer_deposition(&mut self) {
        self.fixed_deposition_share = 0.72;
        self.single_stroke_max_blend = true;
    }

    /// 配置光学/飞白/流体物理增强开关（若切换帘纹各向异性，自动清空已缓存基底瓦片以便重新烘焙）。
    pub fn set_physics_tuning(&mut self, tuning: InkPhysicsTuning) {
        if self.physics_tuning.dwell_pinning_and_laid_anisotropy
            != tuning.dwell_pinning_and_laid_anisotropy
        {
            self.substrates.clear();
        }
        self.physics_tuning = tuning;
    }

    /// 查询当前计算后端状态（含是否编译 GPU、硬件 GPU 可用性、适配器信息与最近执行后端）。
    pub fn compute_status(&self) -> SpectralComputeStatus {
        gpu_backend::query_status(self.backend_preference, self.last_backend.get())
    }

    /// 批量烘焙缺失的 16 KB 基底纤维张量瓦片（GPU 优先，失败或无 GPU 自动回退 Rayon CPU）。
    pub fn bake_missing_substrates(&mut self, coords: &[TileCoord]) {
        if coords.is_empty() {
            return;
        }
        let mut missing: Vec<TileCoord> = coords
            .iter()
            .copied()
            .filter(|c| !self.substrates.contains_key(c))
            .collect();
        if missing.is_empty() {
            return;
        }
        missing.sort_unstable_by_key(|c| (c.ty, c.tx));
        missing.dedup();

        let laid_boost = self.physics_tuning.dwell_pinning_and_laid_anisotropy;
        if !laid_boost {
            if let Some((baked, backend)) = gpu_backend::try_bake_substrates_gpu(
                self.backend_preference,
                self.doc_seed,
                &missing,
                self.canvas,
                self.paper_spec,
            ) {
                self.last_backend.set(backend);
                for (c, tile) in baked {
                    self.substrates.insert(c, tile);
                }
                return;
            }
        }

        self.last_backend.set(ActiveComputeBackend::Cpu);
        let seed = self.doc_seed;
        let canvas = self.canvas;
        let paper_spec = self.paper_spec;
        #[cfg(feature = "parallel")]
        let baked: Vec<(TileCoord, Box<SubstrateTile>)> = {
            use rayon::prelude::*;
            missing
                .par_iter()
                .map(|&c| {
                    (
                        c,
                        bake_substrate_tile_with_options(
                            seed, c.tx, c.ty, canvas, paper_spec, laid_boost,
                        ),
                    )
                })
                .collect()
        };
        #[cfg(not(feature = "parallel"))]
        let baked: Vec<(TileCoord, Box<SubstrateTile>)> = missing
            .iter()
            .map(|&c| {
                (
                    c,
                    bake_substrate_tile_with_options(
                        seed, c.tx, c.ty, canvas, paper_spec, laid_boost,
                    ),
                )
            })
            .collect();
        for (c, tile) in baked {
            self.substrates.insert(c, tile);
        }
    }

    /// 预烘焙指定矩形区域内的全部 16 KB 基底瓦片（批量 GPU / Rayon 并行）。
    pub fn prebake_substrates_for_rect(&mut self, x0: u32, y0: u32, x1: u32, y1: u32) {
        let x1 = x1.min(self.width_px);
        let y1 = y1.min(self.height_px);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let tx0 = (x0 as i32).div_euclid(TILE_SIZE as i32);
        let tx1 = ((x1 - 1) as i32).div_euclid(TILE_SIZE as i32);
        let ty0 = (y0 as i32).div_euclid(TILE_SIZE as i32);
        let ty1 = ((y1 - 1) as i32).div_euclid(TILE_SIZE as i32);
        let mut coords = Vec::with_capacity(((tx1 - tx0 + 1) * (ty1 - ty0 + 1)) as usize);
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                coords.push(TileCoord { tx, ty });
            }
        }
        self.bake_missing_substrates(&coords);
    }

    /// 懒加载 16 KB 宣纸长纤维导水张量瓦片。
    pub fn ensure_substrate_tile(&mut self, coord: TileCoord) -> &SubstrateTile {
        let seed = self.doc_seed;
        let canvas = self.canvas;
        let paper = self.paper_spec;
        let laid_boost = self.physics_tuning.dwell_pinning_and_laid_anisotropy;
        self.substrates.entry(coord).or_insert_with(|| {
            bake_substrate_tile_with_options(seed, coord.tx, coord.ty, canvas, paper, laid_boost)
        })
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

    /// 在指定瓦片中为颜料分配槽位：4 槽满时按需懒加载 68 KB `SpectralFixtureTile` 无损烘焙旧槽，
    /// 彻底杜绝跨瓦片边界第 5 色溢出引发的色差突变。
    #[inline]
    pub fn ensure_pigment_slot_in_tile(
        &mut self,
        coord: TileCoord,
        spec: TileSlotSpec,
        mass_hint: f32,
    ) -> usize {
        self.ensure_pigment_slot_in_tile_protected(coord, spec, mass_hint, 0)
    }

    #[inline]
    pub fn ensure_pigment_slot_in_tile_protected(
        &mut self,
        coord: TileCoord,
        spec: TileSlotSpec,
        mass_hint: f32,
        protected_mask: u8,
    ) -> usize {
        let needs_evict = self
            .ensure_fluid_tile(coord)
            .needs_slot_eviction(spec.pigment_id);
        if needs_evict {
            let _ = self.ensure_fixture_tile(coord);
            let tile = self.fluids.get_mut(&coord).unwrap().as_mut();
            let fix = self.fixtures.get_mut(&coord).unwrap().as_mut();
            tile.ensure_pigment_slot_protected(spec, mass_hint, Some(fix), protected_mask)
        } else {
            let tile = self.fluids.get_mut(&coord).unwrap().as_mut();
            tile.ensure_pigment_slot_protected(spec, mass_hint, None, protected_mask)
        }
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
        if self.width_px == 0
            || self.height_px == 0
            || !cx_mm.is_finite()
            || !cy_mm.is_finite()
            || !radius_mm.is_finite()
            || radius_mm <= 0.0
        {
            return;
        }
        let max_px_x = (self.width_px.min(i32::MAX as u32) as i32).saturating_sub(1);
        let max_px_y = (self.height_px.min(i32::MAX as u32) as i32).saturating_sub(1);
        let dx = self.canvas.dx_mm();
        let min_x = (((cx_mm - radius_mm) / dx).floor() as i32).clamp(0, max_px_x);
        let max_x = (((cx_mm + radius_mm) / dx).ceil() as i32).clamp(0, max_px_x);
        let min_y = (((cy_mm - radius_mm) / dx).floor() as i32).clamp(0, max_px_y);
        let max_y = (((cy_mm + radius_mm) / dx).ceil() as i32).clamp(0, max_px_y);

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

                {
                    let tile = self.ensure_fluid_tile(coord);
                    tile.sleeping = false;
                    tile.h_surf[ti] += h_surf_mm * w_prof;
                    tile.active_mask[ti] = 1;
                }
                let mut protected_mask: u8 = 0;
                for &(spec, mass) in pigments {
                    if mass > 0.0 {
                        let slot = self.ensure_pigment_slot_in_tile_protected(
                            coord,
                            spec,
                            mass * w_prof,
                            protected_mask,
                        );
                        if slot < MAX_TILE_SLOTS {
                            protected_mask |= 1u8 << slot;
                        }
                        if let Some(tile) = self.fluids.get_mut(&coord) {
                            tile.c_mobile[slot][ti] += mass * w_prof;
                        }
                    }
                }
            }
        }
    }

    /// 完整执行一笔 9×6 XPBD 多簇笔毫 + 解析扫描带 + 2D 双向蓄墨池传输 + PME 渗流。
    /// 内置落笔起锋驻停、稀疏控制点自动物理子步加密与单次瓦片查表优化。
    pub fn apply_xpbd_stroke(
        &mut self,
        bristle: &mut MultiTuftBristleState,
        reservoir: &mut GridReservoirState,
        poses: &[BrushHandlePoseMm],
        evolve_steps: usize,
        fluid_dt_s: f32,
        evaporation_enabled: bool,
    ) {
        self.apply_xpbd_stroke_with_widths(
            bristle,
            reservoir,
            poses,
            None,
            evolve_steps,
            fluid_dt_s,
            evaporation_enabled,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply_xpbd_stroke_with_widths(
        &mut self,
        bristle: &mut MultiTuftBristleState,
        reservoir: &mut GridReservoirState,
        poses: &[BrushHandlePoseMm],
        target_widths_mm: Option<&[f32]>,
        evolve_steps: usize,
        fluid_dt_s: f32,
        evaporation_enabled: bool,
    ) {
        if poses.is_empty() {
            return;
        }
        let natural_diam_mm =
            (2.0 * (bristle.base_radius_mm[0] * 1.22 + bristle.base_radius_mm[1] * 0.52)).max(0.2);
        let dx = self.canvas.dx_mm();
        let px_area_mm2 = dx * dx;
        let inv_px_area = 1.0 / px_area_mm2.max(1e-9);
        let mut samples: Vec<RibbonPixelSample> = Vec::with_capacity(1024);
        let mut raster_scratch = RibbonRasterScratch::default();
        let mut stroke_max_layer = if self.single_stroke_max_blend {
            Some(StrokeMaxLayer::new())
        } else {
            None
        };
        let stroke_seed =
            ((self.doc_seed ^ (poses.len() as u64).wrapping_mul(0x9E37_79B9)) % 997) as f32 * 0.013;
        let mut stroke_arc_mm = 0.0f32;
        let mut stroke_axis = (1.0f32, 0.0f32);
        let fixed_share = self.fixed_deposition_share.clamp(0.0, 0.95);
        let lut13 = pow_one_minus_1p3_lut();
        let lut14 = pow_one_minus_1p4_lut();

        // 单步最大允许物理位移：保证即使直接传入 2 点稀疏长线段也不会发生超音速跳变
        let max_step_mm = (bristle.base_radius_mm[0] * 0.75).clamp(0.30, 1.40);

        // 压感驱动笔宽缩放曲线：pressure 0.25..0.35 收出尖瓣/尖梢，0.92 饱满铺腹（无显式 width 时生效）
        let pressure_to_width_scale = |p: f32| -> f32 {
            (0.12 + 1.02 * libm::powf(p.clamp(0.05, 1.0), 1.35)).clamp(0.12, 1.18)
        };

        // 1. 起笔落锋驻停：让笔尖在 poses[0] 真实触纸建立法向接触力（修复单点漏画与三色调墨起笔笔尖色丢失）
        let deposit_step = |world: &mut Self,
                            bristle: &mut MultiTuftBristleState,
                            reservoir: &mut GridReservoirState,
                            target_pose: BrushHandlePoseMm,
                            target_w_mm: f32,
                            arc_mm: f32,
                            axis: (f32, f32),
                            stroke_max_layer: &mut Option<StrokeMaxLayer>,
                            raster_scratch: &mut RibbonRasterScratch,
                            samples: &mut Vec<RibbonPixelSample>| {
            if target_w_mm > 0.0 {
                bristle.active_width_scale = (target_w_mm / natural_diam_mm).clamp(0.10, 2.5);
            } else {
                bristle.active_width_scale = pressure_to_width_scale(target_pose.pressure);
            }
            let prev = bristle.clone();
            let sat = reservoir.saturation_grid();
            bristle.step_xpbd(target_pose, &sat, world.sim_mode);
            reservoir.step_internal_capillary(bristle, target_pose.dt_s);

            rasterize_swept_ribbons_dedup(
                &prev,
                bristle,
                world.canvas,
                world.width_px as i32,
                world.height_px as i32,
                raster_scratch,
                samples,
            );

            let step_dt = target_pose.dt_s.max(1e-3);
            // 预计算 9x6 节点滑移速率（避免在万级采样像素内重复 sqrt）
            let mut slip_v_grid = [[0.0f32; xpbd_bristle::NODES_PER_TUFT]; xpbd_bristle::NUM_TUFTS];
            for kk in 0..xpbd_bristle::NUM_TUFTS {
                for jj in 0..xpbd_bristle::NODES_PER_TUFT {
                    let vx = bristle.vel_x[kk][jj];
                    let vy = bristle.vel_y[kk][jj];
                    slip_v_grid[kk][jj] = (vx * vx + vy * vy).sqrt();
                }
            }
            // 按连续同瓦片区段批量借用 FluidTile + SubstrateTile，彻底消除逐像素 BTreeMap 查找开销
            let sized_surface = matches!(
                world.paper_kind,
                XuanPaperKind::XuanSized | XuanPaperKind::SilkWeave | XuanPaperKind::GoldFleckXuan
            );
            let low_cohesion = bristle.wet_cohesion_boost < 0.90;
            let dry_sat_thresh = if low_cohesion { 0.50 } else { 0.32 };
            let mut any_dry_node = false;
            if !sized_surface && bristle.dry_fiber_bite > 0.02 {
                'chk_dry: for kk in 0..xpbd_bristle::NUM_TUFTS {
                    for jj in 2..xpbd_bristle::NODES_PER_TUFT {
                        if sat[kk][jj] < dry_sat_thresh {
                            any_dry_node = true;
                            break 'chk_dry;
                        }
                    }
                }
            }
            let dry_bite_active = any_dry_node;
            let bite_scale = bristle.dry_fiber_bite.clamp(0.0, 1.35);

            let mut active_bps = [0usize; MAX_BRUSH_PIGMENTS];
            let mut active_bp_len = 0usize;
            for bp in 0..MAX_BRUSH_PIGMENTS {
                if reservoir.brush_pigments[bp].is_active() {
                    active_bps[active_bp_len] = bp;
                    active_bp_len += 1;
                }
            }

            let n_samples = samples.len();
            let mut idx = 0usize;
            let mut slot_cache_coord: Option<TileCoord> = None;
            let mut tile_slot_map = [usize::MAX; MAX_BRUSH_PIGMENTS];

            while idx < n_samples {
                let s0 = samples[idx];
                let tx = s0.px >> 6;
                let ty = s0.py >> 6;
                let coord = TileCoord { tx, ty };

                if slot_cache_coord != Some(coord) {
                    tile_slot_map = [usize::MAX; MAX_BRUSH_PIGMENTS];
                    let mut protected_mask: u8 = 0;
                    for &bp in &active_bps[..active_bp_len] {
                        let ts = world.ensure_pigment_slot_in_tile_protected(
                            coord,
                            reservoir.brush_pigments[bp],
                            0.05,
                            protected_mask,
                        );
                        tile_slot_map[bp] = ts;
                        if ts < MAX_TILE_SLOTS {
                            protected_mask |= 1u8 << ts;
                        }
                    }
                    slot_cache_coord = Some(coord);
                }

                // 保证基底与流体瓦片均已创建后，以 disjoint borrow 一次借用整段同瓦片采样
                if dry_bite_active {
                    let _ = world.ensure_substrate_tile(coord);
                }
                let _ = world.ensure_fluid_tile(coord);
                let sub_ref = if dry_bite_active {
                    world.substrates.get(&coord).map(Box::as_ref)
                } else {
                    None
                };
                let tile = world.fluids.get_mut(&coord).unwrap().as_mut();
                tile.sleeping = false;

                while idx < n_samples {
                    let s = samples[idx];
                    if (s.px >> 6) != tx || (s.py >> 6) != ty {
                        break;
                    }
                    idx += 1;

                    let lx = (s.px & 63) as usize;
                    let ly = (s.py & 63) as usize;
                    let ti = (ly << 6) | lx;

                    let k = s.tuft_idx as usize;
                    let j = s.node_idx as usize;
                    let slip_v = slip_v_grid[k][j];
                    let fn_mn = bristle.normal_force[k][j];

                    let paper_h = tile.h_surf[ti];
                    let paper_th = tile.theta_cap[ti];

                    // 像素级弧长连续飞白 + 低干度早退零针孔保证（借鉴 Hanmo `stampContact`）：
                    // 熟宣或湿底水膜（破墨/湿画法）直接跳过噪声，确保浓墨与熟宣零针孔白点；
                    // 干笔生宣按像素投影弧长采样连贯双频笔毛噪声，消除串珠感与机械平行条纹。
                    let mut eff_cov = s.coverage;
                    if paper_h < 0.004 && paper_th < 0.25 {
                        if let Some(sub_tile) = sub_ref {
                            let node_sat = sat[k][j];
                            if node_sat < 0.32 || (low_cohesion && node_sat < 0.50) {
                                let paper_h_micro = sub_tile.height(ti);
                                let dry_fac = ((0.46 - node_sat) / 0.34).clamp(0.0, 1.0);
                                let speed_fac = ((slip_v - 35.0) / 220.0).clamp(0.0, 0.22);
                                let dryness =
                                    ((dry_fac * 0.85 + speed_fac) * bite_scale).clamp(0.0, 1.35);
                                let (px_mm, py_mm) = world.canvas.pixel_center_mm(s.px, s.py);
                                let mask = continuous_feibai_mask_ex(
                                    px_mm,
                                    py_mm,
                                    target_pose.root_x_mm,
                                    target_pose.root_y_mm,
                                    axis.0,
                                    axis.1,
                                    (natural_diam_mm * 0.5 * bristle.active_width_scale).max(0.35),
                                    arc_mm,
                                    dryness,
                                    paper_h_micro,
                                    stroke_seed,
                                    world.physics_tuning.curved_feibai_slits,
                                );
                                if mask < 0.03 {
                                    continue;
                                }
                                eff_cov *= mask;
                            }
                        }
                    }

                    // 单笔 `MAX` 增量提交（借鉴 Hanmo `layer - layerDone`）：避免单笔密集子步在同像素自叠结节
                    if let Some(max_layer) = stroke_max_layer.as_mut() {
                        let clamped_cov = eff_cov.min(1.0);
                        let delta_cov = max_layer.take_delta(coord, ti, clamped_cov);
                        if delta_cov <= 1e-4 {
                            continue;
                        }
                        eff_cov = delta_cov;
                    }

                    let mut paper_mob_for_brush = [0.0f32; MAX_BRUSH_PIGMENTS];
                    for &bp in &active_bps[..active_bp_len] {
                        let ts = tile_slot_map[bp];
                        if ts < MAX_TILE_SLOTS {
                            paper_mob_for_brush[bp] = tile.c_mobile[ts][ti] * px_area_mm2;
                        }
                    }

                    let (jw_mm3, dc_by_brush) = reservoir.exchange_with_paper_cell_dedup(
                        k,
                        j,
                        fn_mn,
                        slip_v,
                        px_area_mm2,
                        eff_cov,
                        paper_h,
                        paper_th,
                        &paper_mob_for_brush,
                        &active_bps[..active_bp_len],
                        step_dt,
                        lut13,
                        lut14,
                    );

                    tile.h_surf[ti] = (paper_h + jw_mm3 * inv_px_area).max(0.0);
                    tile.active_mask[ti] = 1;
                    for &bp in &active_bps[..active_bp_len] {
                        let ts = tile_slot_map[bp];
                        if ts < MAX_TILE_SLOTS && dc_by_brush[bp] != 0.0 {
                            let dm = dc_by_brush[bp] * inv_px_area;
                            if fixed_share > 0.0 && dm > 0.0 {
                                // 双层解耦：fixed_share 直接固着在 c_pinned 保住笔锋锐度，其余进入 c_mobile 渗化
                                tile.c_pinned[ts][ti] =
                                    (tile.c_pinned[ts][ti] + dm * fixed_share).max(0.0);
                                tile.c_mobile[ts][ti] =
                                    (tile.c_mobile[ts][ti] + dm * (1.0 - fixed_share)).max(0.0);
                            } else {
                                tile.c_mobile[ts][ti] = (tile.c_mobile[ts][ti] + dm).max(0.0);
                            }
                        }
                    }
                }
            }
        };

        let w0_mm = target_widths_mm
            .and_then(|ws| ws.first().copied())
            .unwrap_or(0.0);
        if w0_mm > 0.0 {
            bristle.active_width_scale = (w0_mm / natural_diam_mm).clamp(0.10, 2.5);
        } else {
            bristle.active_width_scale = pressure_to_width_scale(poses[0].pressure);
        }
        bristle.reset_to_pose(poses[0]);
        let mut settle_pose = poses[0];
        settle_pose.dt_s = settle_pose.dt_s.clamp(0.004, 0.02);
        deposit_step(
            self,
            bristle,
            reservoir,
            settle_pose,
            w0_mm,
            stroke_arc_mm,
            stroke_axis,
            &mut stroke_max_layer,
            &mut raster_scratch,
            &mut samples,
        );

        let mut prev_pose = poses[0];
        let mut prev_w = w0_mm;
        for (pi, &pose) in poses.iter().enumerate().skip(1) {
            let cur_w = target_widths_mm
                .and_then(|ws| ws.get(pi).copied())
                .unwrap_or(0.0);
            let ddx = pose.root_x_mm - prev_pose.root_x_mm;
            let ddy = pose.root_y_mm - prev_pose.root_y_mm;
            let dist = (ddx * ddx + ddy * ddy).sqrt();
            let sub_steps = ((dist / max_step_mm).ceil() as usize).clamp(1, 64);
            let sub_dt = (pose.dt_s.max(1e-3)) / (sub_steps as f32);
            for si in 1..=sub_steps {
                let t = (si as f32) / (sub_steps as f32);
                let interp_w = if prev_w > 0.0 && cur_w > 0.0 {
                    prev_w + (cur_w - prev_w) * t
                } else {
                    cur_w
                };
                let interp = BrushHandlePoseMm {
                    root_x_mm: prev_pose.root_x_mm + ddx * t,
                    root_y_mm: prev_pose.root_y_mm + ddy * t,
                    root_z_mm: prev_pose.root_z_mm + (pose.root_z_mm - prev_pose.root_z_mm) * t,
                    tilt_x_rad: prev_pose.tilt_x_rad + (pose.tilt_x_rad - prev_pose.tilt_x_rad) * t,
                    tilt_y_rad: prev_pose.tilt_y_rad + (pose.tilt_y_rad - prev_pose.tilt_y_rad) * t,
                    roll_rad: prev_pose.roll_rad + (pose.roll_rad - prev_pose.roll_rad) * t,
                    pressure: prev_pose.pressure + (pose.pressure - prev_pose.pressure) * t,
                    dt_s: sub_dt,
                };
                let step_len = dist / (sub_steps as f32);
                if dist > 1e-4 {
                    stroke_axis = (ddx / dist, ddy / dist);
                }
                stroke_arc_mm += step_len;
                deposit_step(
                    self,
                    bristle,
                    reservoir,
                    interp,
                    interp_w,
                    stroke_arc_mm,
                    stroke_axis,
                    &mut stroke_max_layer,
                    &mut raster_scratch,
                    &mut samples,
                );
            }
            prev_pose = pose;
            prev_w = cur_w;
        }

        if evolve_steps > 0 {
            self.step_fluid(evolve_steps, fluid_dt_s, evaporation_enabled);
        }
    }

    /// 推进 `steps` 步 4 色确定性并行双相 PME 渗流（GPU 驻留多步优先，无 GPU 或跨槽位冲突自动回退 Rayon CPU）。
    pub fn step_fluid(&mut self, steps: usize, dt_s: f32, evaporation_enabled: bool) {
        if steps == 0 || self.fluids.is_empty() {
            return;
        }
        let max_tx = self.max_tx();
        let max_ty = self.max_ty();
        let mut uniforms = FluidStepUniforms::from_specs(
            self.canvas,
            self.paper_spec,
            dt_s,
            self.sim_mode,
            evaporation_enabled,
        );
        if self.physics_tuning.dwell_pinning_and_laid_anisotropy {
            uniforms.sim_mode_flags |= FluidStepUniforms::FLAG_DRY_BAND_PINNING;
        }

        let mut remaining = steps;
        let mut needed_subs: Vec<TileCoord> = Vec::new();
        let mut border_spawns: Vec<(TileCoord, [TileSlotSpec; MAX_TILE_SLOTS])> = Vec::new();
        while remaining > 0 {
            // 收集活跃瓦片及 4 邻域所需基底并批量烘焙（GPU 优先 / Rayon CPU 回退）
            needed_subs.clear();
            border_spawns.clear();
            for (&c, t) in self.fluids.iter() {
                if t.sleeping {
                    continue;
                }
                needed_subs.push(c);
                let neighbors = [
                    (
                        c.tx + 1 < max_tx,
                        TileCoord {
                            tx: c.tx + 1,
                            ty: c.ty,
                        },
                    ),
                    (
                        c.tx > 0,
                        TileCoord {
                            tx: c.tx - 1,
                            ty: c.ty,
                        },
                    ),
                    (
                        c.ty + 1 < max_ty,
                        TileCoord {
                            tx: c.tx,
                            ty: c.ty + 1,
                        },
                    ),
                    (
                        c.ty > 0,
                        TileCoord {
                            tx: c.tx,
                            ty: c.ty - 1,
                        },
                    ),
                ];
                for (in_bounds, n) in neighbors {
                    if in_bounds {
                        needed_subs.push(n);
                        if !self.fluids.contains_key(&n) && t.border_is_wet() {
                            border_spawns.push((n, t.slots));
                        }
                    }
                }
            }
            self.bake_missing_substrates(&needed_subs);

            // 若走 GPU 路径且未被干湿带钉扎旁路，先按槽位对齐方式预分配即将渗入的边界邻瓦片，再单次提交多步 GPU 驻留演进
            if !matches!(self.backend_preference, ComputeBackendPreference::ForceCpu)
                && !uniforms.is_dry_band_pinning()
            {
                for &(nc, slots) in &border_spawns {
                    if !self.fluids.contains_key(&nc) {
                        let ft = self.ensure_fluid_tile(nc);
                        ft.slots = slots;
                        ft.sleeping = false;
                    }
                }
                // 若所有活跃湿瓦片的界内 4 邻域均已分配，流体不会跨入未分配瓦片，可拉高单次 GPU 驻留步数上限减少回读往返
                let all_active_neighbors_present = self.fluids.iter().all(|(&c, t)| {
                    if t.sleeping {
                        return true;
                    }
                    let nbs = [
                        (
                            c.tx + 1 < max_tx,
                            TileCoord {
                                tx: c.tx + 1,
                                ty: c.ty,
                            },
                        ),
                        (
                            c.tx > 0,
                            TileCoord {
                                tx: c.tx - 1,
                                ty: c.ty,
                            },
                        ),
                        (
                            c.ty + 1 < max_ty,
                            TileCoord {
                                tx: c.tx,
                                ty: c.ty + 1,
                            },
                        ),
                        (
                            c.ty > 0,
                            TileCoord {
                                tx: c.tx,
                                ty: c.ty - 1,
                            },
                        ),
                    ];
                    nbs.iter()
                        .all(|&(in_b, nc)| !in_b || self.fluids.contains_key(&nc))
                });
                let max_batch = if all_active_neighbors_present { 128 } else { 8 };
                let chunk = remaining.min(max_batch);
                if !uniforms.is_dry_band_pinning() {
                    if let Some(backend) = gpu_backend::try_step_pme_fluid_gpu(
                        self.backend_preference,
                        &mut self.fluids,
                        &self.substrates,
                        uniforms,
                        chunk,
                    ) {
                        self.last_backend.set(backend);
                        remaining -= chunk;
                        continue;
                    }
                }
            }

            // 自动回退到确定性 4 色 Rayon CPU 步进
            self.last_backend.set(ActiveComputeBackend::Cpu);
            step_spectral_fluid_world_with_fixtures(
                &mut self.fluids,
                &self.substrates,
                Some(&mut self.fixtures),
                Some((self.doc_seed, self.canvas)),
                uniforms,
                self.paper_spec,
                max_tx,
                max_ty,
            );
            remaining -= 1;
        }
    }

    /// 干透并烘焙所有活跃湿瓦片到 68 KB `SpectralFixtureTile`，随后回收湿瓦片内存（GPU 批量优先，自动回退 CPU）。
    pub fn dry_all_to_fixture(&mut self, micro_cov_scale: f32) {
        let coords: Vec<TileCoord> = self.fluids.keys().copied().collect();
        if coords.is_empty() {
            return;
        }
        for &coord in &coords {
            let _ = self.ensure_fixture_tile(coord);
        }
        if let Some(backend) = gpu_backend::try_bake_fixtures_gpu(
            self.backend_preference,
            &coords,
            &self.fluids,
            &mut self.fixtures,
            micro_cov_scale,
        ) {
            self.last_backend.set(backend);
            for coord in coords {
                let _ = self.fluids.remove(&coord);
            }
            return;
        }
        self.last_backend.set(ActiveComputeBackend::Cpu);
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
                r_int = km_layer_over_8band_tuned(
                    r_int,
                    k_wet,
                    s_wet,
                    self.physics_tuning.km_dark_bypass_and_opaque_split,
                );
            }
        }
        let r_obs = saunderson_observe_8band_tuned(
            r_int,
            h_s,
            th,
            glue_seal,
            self.physics_tuning.km_dark_bypass_and_opaque_split,
        );
        spectrum_to_linear_srgb(r_obs)
    }

    /// 采样单像素 CIELAB `(L*, a*, b*)`。
    pub fn sample_pixel_cielab(&self, px: u32, py: u32) -> [f32; 3] {
        linear_srgb_to_cielab(self.sample_pixel_linear_srgb(px, py))
    }

    /// 按瓦片分块计算单像素线性 sRGB（内部热路径，零逐像素 BTreeMap 查找）。
    #[inline]
    fn eval_tile_pixel_linear_srgb(
        &self,
        fix: Option<&SpectralFixtureTile>,
        ft: Option<&SpectralFluidTile>,
        ti: usize,
        paper_lin: [f32; 3],
    ) -> ([f32; 3], f32) {
        let has_fix = fix.is_some();
        let has_ft = ft.is_some();
        if !has_fix && !has_ft {
            return (paper_lin, 0.0);
        }

        let (mut r_int, glue_seal) = if let Some(f) = fix {
            (f.read_pixel_spectrum(ti), f.glue_seal(ti))
        } else {
            (self.paper_spec.base_spectrum, 0.0)
        };

        let mut h_s = 0.0f32;
        let mut th = 0.0f32;
        let mut total_wet_mass = 0.0f32;
        if let Some(fluid) = ft {
            h_s = fluid.h_surf[ti];
            th = fluid.theta_cap[ti];
            let mut k_wet = [0.0f32; KM_BANDS];
            let mut s_wet = [0.0f32; KM_BANDS];
            for k in 0..MAX_TILE_SLOTS {
                if !fluid.slots[k].is_active() {
                    continue;
                }
                let m = fluid.c_mobile[k][ti] + fluid.c_pinned[k][ti];
                if m > 1e-7 {
                    total_wet_mass += m;
                    for b in 0..KM_BANDS {
                        k_wet[b] += m * fluid.slots[k].k_spec[b];
                        s_wet[b] += m * fluid.slots[k].s_spec[b];
                    }
                }
            }
            if total_wet_mass > 1e-7 {
                r_int = km_layer_over_8band_tuned(
                    r_int,
                    k_wet,
                    s_wet,
                    self.physics_tuning.km_dark_bypass_and_opaque_split,
                );
            } else if !has_fix && h_s <= 1e-6 && th <= 1e-6 {
                return (paper_lin, 0.0);
            }
        }
        let r_obs = saunderson_observe_8band_tuned(
            r_int,
            h_s,
            th,
            glue_seal,
            self.physics_tuning.km_dark_bypass_and_opaque_split,
        );
        (spectrum_to_linear_srgb(r_obs), total_wet_mass)
    }

    /// 采样矩形区域笔触前的线性 sRGB 反射率快照（按瓦片分块，空白瓦片直接填充纸色，极快）。
    pub fn snapshot_rect_linear_srgb(
        &self,
        x0: u32,
        y0: u32,
        x1: u32,
        y1: u32,
    ) -> SpectralRectSnapshot {
        let x1 = x1.min(self.width_px);
        let y1 = y1.min(self.height_px);
        let w = x1.saturating_sub(x0) as usize;
        let h = y1.saturating_sub(y0) as usize;
        let paper_lin = paper_observed_linear_srgb(&self.paper_spec);
        if w == 0 || h == 0 {
            return SpectralRectSnapshot {
                x0,
                y0,
                w,
                h,
                paper_lin,
                pixels: Vec::new(),
            };
        }
        if !self.physics_tuning.km_dark_bypass_and_opaque_split {
            if let Some((pixels, backend)) = gpu_backend::try_snapshot_km8_gpu(
                self.backend_preference,
                &self.paper_spec,
                &self.fixtures,
                &self.fluids,
                x0,
                y0,
                x1,
                y1,
                paper_lin,
            ) {
                self.last_backend.set(backend);
                return SpectralRectSnapshot {
                    x0,
                    y0,
                    w,
                    h,
                    paper_lin,
                    pixels,
                };
            }
        }
        self.last_backend.set(ActiveComputeBackend::Cpu);
        let mut pixels = vec![paper_lin; w * h];
        let tx0 = (x0 as i32).div_euclid(TILE_SIZE as i32);
        let tx1 = ((x1 - 1) as i32).div_euclid(TILE_SIZE as i32);
        let ty0 = (y0 as i32).div_euclid(TILE_SIZE as i32);
        let ty1 = ((y1 - 1) as i32).div_euclid(TILE_SIZE as i32);

        for ty in ty0..=ty1 {
            let tile_y0 = (ty * TILE_SIZE as i32).max(y0 as i32) as u32;
            let tile_y1 = ((ty + 1) * TILE_SIZE as i32).min(y1 as i32) as u32;
            for tx in tx0..=tx1 {
                let coord = TileCoord { tx, ty };
                let fix = self.fixtures.get(&coord).map(Box::as_ref);
                let ft = self.fluids.get(&coord).map(Box::as_ref);
                if fix.is_none() && ft.is_none() {
                    continue;
                }
                let tile_x0 = (tx * TILE_SIZE as i32).max(x0 as i32) as u32;
                let tile_x1 = ((tx + 1) * TILE_SIZE as i32).min(x1 as i32) as u32;
                for py in tile_y0..tile_y1 {
                    let ly = (py as i32 - ty * TILE_SIZE as i32) as usize;
                    let ry = (py - y0) as usize;
                    let row_off = ry * w;
                    for px in tile_x0..tile_x1 {
                        let lx = (px as i32 - tx * TILE_SIZE as i32) as usize;
                        let ti = ly * TILE_SIZE + lx;
                        let (lin, _) = self.eval_tile_pixel_linear_srgb(fix, ft, ti, paper_lin);
                        pixels[row_off + (px - x0) as usize] = lin;
                    }
                }
            }
        }
        SpectralRectSnapshot {
            x0,
            y0,
            w,
            h,
            paper_lin,
            pixels,
        }
    }

    /// 导出严格透明增量 `RGBA8`（空白纸面与未变化前笔 `alpha = 0`，零灰框、零二次叠暗）：
    /// - 透明水墨/植物色：在线性空间对 `ink_multiply` 做精确代数逆解，保证画布合成结果严格等于 8 波段 K-M 光学反射率；
    /// - 不透明矿物色（如石青/石绿/胡粉/朱砂）：输出 Porter-Duff `SourceOver` 遮盖色彩与 Alpha，支持暗墨上提亮覆盖。
    pub fn render_rect_transparent_delta_rgba8(
        &self,
        x0: u32,
        y0: u32,
        x1: u32,
        y1: u32,
        pre: Option<&SpectralRectSnapshot>,
        opaque_mineral_mode: bool,
    ) -> Vec<u8> {
        let x1 = x1.min(self.width_px);
        let y1 = y1.min(self.height_px);
        let w = x1.saturating_sub(x0) as usize;
        let h = y1.saturating_sub(y0) as usize;
        if w == 0 || h == 0 {
            return Vec::new();
        }
        let paper_lin = pre
            .map(|s| s.paper_lin)
            .unwrap_or_else(|| paper_observed_linear_srgb(&self.paper_spec));
        if !self.physics_tuning.km_dark_bypass_and_opaque_split {
            if let Some((gpu_rgba, backend)) = gpu_backend::try_render_km8_gpu(
                self.backend_preference,
                &self.paper_spec,
                &self.fixtures,
                &self.fluids,
                x0,
                y0,
                x1,
                y1,
                paper_lin,
                pre,
                true,
                opaque_mineral_mode,
            ) {
                self.last_backend.set(backend);
                return gpu_rgba;
            }
        }
        self.last_backend.set(ActiveComputeBackend::Cpu);
        let mut rgba = vec![0u8; w * h * 4];

        let exp_lut = exp_neg_lut();
        let tx0 = (x0 as i32) >> 6;
        let tx1 = ((x1 - 1) as i32) >> 6;
        let ty0 = (y0 as i32) >> 6;
        let ty1 = ((y1 - 1) as i32) >> 6;

        for ty in ty0..=ty1 {
            let tile_y0 = (ty << 6).max(y0 as i32) as u32;
            let tile_y1 = ((ty + 1) << 6).min(y1 as i32) as u32;
            for tx in tx0..=tx1 {
                let coord = TileCoord { tx, ty };
                let fix = self.fixtures.get(&coord).map(Box::as_ref);
                let ft = self.fluids.get(&coord).map(Box::as_ref);
                if fix.is_none() && ft.is_none() {
                    continue;
                }
                let mut active_slots = [0usize; MAX_TILE_SLOTS];
                let mut n_active_slots = 0usize;
                if let Some(fluid) = ft {
                    for k in 0..MAX_TILE_SLOTS {
                        if fluid.slots[k].is_active() {
                            active_slots[n_active_slots] = k;
                            n_active_slots += 1;
                        }
                    }
                }
                let tile_x0 = (tx << 6).max(x0 as i32) as u32;
                let tile_x1 = ((tx + 1) << 6).min(x1 as i32) as u32;
                for py in tile_y0..tile_y1 {
                    let ly = (py as i32 - (ty << 6)) as usize;
                    let ry = (py - y0) as usize;
                    let row_ti = ly << 6;
                    for px in tile_x0..tile_x1 {
                        let lx = (px as i32 - (tx << 6)) as usize;
                        let ti = row_ti | lx;
                        // 空白像素零光学计算快路径（避免在未着墨像素上执行 8 波段 KM + Saunderson）
                        let (new_lin, wet_mass) = if fix.is_none() {
                            if let Some(fluid) = ft {
                                let mut m_sum = 0.0f32;
                                for &k in &active_slots[..n_active_slots] {
                                    m_sum += fluid.c_mobile[k][ti] + fluid.c_pinned[k][ti];
                                }
                                if m_sum <= 1e-7
                                    && fluid.h_surf[ti] <= 1e-6
                                    && fluid.theta_cap[ti] <= 1e-6
                                {
                                    (paper_lin, 0.0)
                                } else {
                                    self.eval_tile_pixel_linear_srgb(fix, ft, ti, paper_lin)
                                }
                            } else {
                                (paper_lin, 0.0)
                            }
                        } else {
                            self.eval_tile_pixel_linear_srgb(fix, ft, ti, paper_lin)
                        };
                        let old_lin = pre.and_then(|s| s.get(px, py)).unwrap_or(paper_lin);

                        let dr = new_lin[0] - old_lin[0];
                        let dg = new_lin[1] - old_lin[1];
                        let db = new_lin[2] - old_lin[2];
                        let max_abs_diff = dr.abs().max(dg.abs()).max(db.abs());
                        if max_abs_diff < 1.5e-3 {
                            continue;
                        }

                        let o = (ry * w + (px - x0) as usize) * 4;
                        let brightening = dr > 0.025 || dg > 0.025 || db > 0.025;
                        if opaque_mineral_mode || brightening {
                            // 不透明矿物色 / 显著提亮覆盖：Porter-Duff SourceOver 反解；
                            // 透明墨笔仅在真实显著提亮（如水破墨冲淡）时以最小提亮 alpha 写回，避免微弱湿光波动产生覆盖斑块
                            let alpha = if opaque_mineral_mode {
                                let mass_alpha = if wet_mass > 1e-6 {
                                    1.0 - exp_neg_fast_lut(exp_lut, wet_mass * 2.2)
                                } else {
                                    0.0
                                };
                                mass_alpha.max(max_abs_diff * 1.45).clamp(0.0, 1.0)
                            } else {
                                let old_min = old_lin[0].min(old_lin[1]).min(old_lin[2]);
                                (max_abs_diff / (1.0 - old_min).max(0.05)).clamp(0.0, 1.0)
                            };
                            if alpha < 0.004 {
                                continue;
                            }
                            let inv_a = 1.0 / alpha;
                            let cr =
                                ((new_lin[0] - (1.0 - alpha) * old_lin[0]) * inv_a).clamp(0.0, 1.0);
                            let cg =
                                ((new_lin[1] - (1.0 - alpha) * old_lin[1]) * inv_a).clamp(0.0, 1.0);
                            let cb =
                                ((new_lin[2] - (1.0 - alpha) * old_lin[2]) * inv_a).clamp(0.0, 1.0);
                            rgba[o] = linear_to_srgb_u8(cr);
                            rgba[o + 1] = linear_to_srgb_u8(cg);
                            rgba[o + 2] = linear_to_srgb_u8(cb);
                            rgba[o + 3] = (alpha * 255.0 + 0.5).clamp(1.0, 255.0) as u8;
                        } else {
                            // 透明水墨/植物色：线性空间 ink_multiply 精确逆解
                            // M_c = T_new / T_old = R_new / R_old in [0, 1]
                            let mr = (new_lin[0] / old_lin[0].max(1e-4)).clamp(0.0, 1.0);
                            let mg = (new_lin[1] / old_lin[1].max(1e-4)).clamp(0.0, 1.0);
                            let mb = (new_lin[2] / old_lin[2].max(1e-4)).clamp(0.0, 1.0);

                            let alpha = (1.0 - mr).max(1.0 - mg).max(1.0 - mb).clamp(0.0, 1.0);
                            if alpha < 0.004 {
                                continue;
                            }
                            let inv_a = 1.0 / alpha;
                            let cr = (1.0 - (1.0 - mr) * inv_a).clamp(0.0, 1.0);
                            let cg = (1.0 - (1.0 - mg) * inv_a).clamp(0.0, 1.0);
                            let cb = (1.0 - (1.0 - mb) * inv_a).clamp(0.0, 1.0);
                            rgba[o] = linear_to_srgb_u8(cr);
                            rgba[o + 1] = linear_to_srgb_u8(cg);
                            rgba[o + 2] = linear_to_srgb_u8(cb);
                            rgba[o + 3] = (alpha * 255.0 + 0.5).clamp(1.0, 255.0) as u8;
                        }
                    }
                }
            }
        }
        rgba
    }

    /// 直接在物理世界内将矩形区域经 8 波段 K-M + Saunderson 输出为无色偏 sRGB `RGBA8`（按瓦片分块加速）。
    pub fn render_rect_srgb_rgba8(&self, x0: u32, y0: u32, x1: u32, y1: u32) -> Vec<u8> {
        let x1 = x1.min(self.width_px);
        let y1 = y1.min(self.height_px);
        let w = x1.saturating_sub(x0) as usize;
        let h = y1.saturating_sub(y0) as usize;
        let paper_lin = paper_observed_linear_srgb(&self.paper_spec);
        if w > 0 && h > 0 {
            if !self.physics_tuning.km_dark_bypass_and_opaque_split {
                if let Some((gpu_rgba, backend)) = gpu_backend::try_render_km8_gpu(
                    self.backend_preference,
                    &self.paper_spec,
                    &self.fixtures,
                    &self.fluids,
                    x0,
                    y0,
                    x1,
                    y1,
                    paper_lin,
                    None,
                    false,
                    false,
                ) {
                    self.last_backend.set(backend);
                    return gpu_rgba;
                }
            }
            self.last_backend.set(ActiveComputeBackend::Cpu);
        }
        let pr = linear_to_srgb_u8(paper_lin[0]);
        let pg = linear_to_srgb_u8(paper_lin[1]);
        let pb = linear_to_srgb_u8(paper_lin[2]);
        let mut rgba = vec![0u8; w * h * 4];
        for px in rgba.chunks_exact_mut(4) {
            px[0] = pr;
            px[1] = pg;
            px[2] = pb;
            px[3] = 255;
        }
        if w == 0 || h == 0 {
            return rgba;
        }

        let tx0 = (x0 as i32).div_euclid(TILE_SIZE as i32);
        let tx1 = ((x1 - 1) as i32).div_euclid(TILE_SIZE as i32);
        let ty0 = (y0 as i32).div_euclid(TILE_SIZE as i32);
        let ty1 = ((y1 - 1) as i32).div_euclid(TILE_SIZE as i32);

        for ty in ty0..=ty1 {
            let tile_y0 = (ty * TILE_SIZE as i32).max(y0 as i32) as u32;
            let tile_y1 = ((ty + 1) * TILE_SIZE as i32).min(y1 as i32) as u32;
            for tx in tx0..=tx1 {
                let coord = TileCoord { tx, ty };
                let fix = self.fixtures.get(&coord).map(Box::as_ref);
                let ft = self.fluids.get(&coord).map(Box::as_ref);
                if fix.is_none() && ft.is_none() {
                    continue;
                }
                let tile_x0 = (tx * TILE_SIZE as i32).max(x0 as i32) as u32;
                let tile_x1 = ((tx + 1) * TILE_SIZE as i32).min(x1 as i32) as u32;
                for py in tile_y0..tile_y1 {
                    let ly = (py as i32 - ty * TILE_SIZE as i32) as usize;
                    let ry = (py - y0) as usize;
                    for px in tile_x0..tile_x1 {
                        let lx = (px as i32 - tx * TILE_SIZE as i32) as usize;
                        let ti = ly * TILE_SIZE + lx;
                        let (lin, _) = self.eval_tile_pixel_linear_srgb(fix, ft, ti, paper_lin);
                        let o = (ry * w + (px - x0) as usize) * 4;
                        rgba[o] = linear_to_srgb_u8(lin[0]);
                        rgba[o + 1] = linear_to_srgb_u8(lin[1]);
                        rgba[o + 2] = linear_to_srgb_u8(lin[2]);
                        rgba[o + 3] = 255;
                    }
                }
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

/// 笔触执行前的矩形区域线性 sRGB 光学反射率快照（用于零灰框透明增量反解）。
#[derive(Clone, Debug)]
pub struct SpectralRectSnapshot {
    pub x0: u32,
    pub y0: u32,
    pub w: usize,
    pub h: usize,
    pub paper_lin: [f32; 3],
    pub pixels: Vec<[f32; 3]>,
}

impl SpectralRectSnapshot {
    #[inline]
    pub fn get(&self, px: u32, py: u32) -> Option<[f32; 3]> {
        let rx = px.checked_sub(self.x0)? as usize;
        let ry = py.checked_sub(self.y0)? as usize;
        if rx < self.w && ry < self.h {
            Some(self.pixels[ry * self.w + rx])
        } else {
            None
        }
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
