//! `spectral_engine` GPU 计算后端调度与自动 CPU 回退层。
//!
//! - 启用 `--features gpu` 时：自动探测硬件 GPU（跳过软件 CPU 适配器，除非显式允许或设置
//!   `YANSHI_GPU_ALLOW_SOFTWARE=1`），将基底纤维烘焙、4 色 PME 流体演进、8 波段 KM 渲染/透明增量导出
//!   与固着层烘焙整体下沉到 WebGPU / `wgpu` Compute Shader。
//! - 未启用 `gpu` feature、无硬件 GPU、工作量低于阈值或运行期出现任何 GPU 错误时：
//!   零报错自动无缝回退到多线程 Rayon CPU 管线。

use std::collections::BTreeMap;

use crate::spectral_engine::fiber_tensor::SubstrateTile;
use crate::spectral_engine::km8::{CanvasPhysicalSpec, PaperPhysicalSpec, SpectralFixtureTile};
use crate::spectral_engine::pme_fluid::{FluidStepUniforms, SpectralFluidTile};
use crate::spectral_engine::SpectralRectSnapshot;
use crate::tile_field::TileCoord;

/// 光谱引擎计算后端偏好策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ComputeBackendPreference {
    /// 自动模式（默认）：检测到硬件 GPU 且工作量超过阈值时走 GPU，否则自动回退 Rayon CPU。
    #[default]
    Auto,
    /// 强制走 CPU（Rayon 并行或单线程确定性路径）。
    ForceCpu,
    /// 强制走 GPU（绕过最小工作量阈值；无 GPU 或未启用 `gpu` feature 时仍安全回退 CPU）。
    ForceGpu {
        /// 是否允许软件渲染器（如 Mesa Lavapipe，供无硬件 GPU 的 CI/VM 验证 WGSL 着色器一致性）。
        allow_software: bool,
    },
}

/// 实际执行所命中的后端类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActiveComputeBackend {
    /// CPU 管线（Rayon 多线程或单线程）。
    #[default]
    Cpu,
    /// 硬件 GPU Compute Shader（独显 / 核显 / 虚拟 GPU）。
    GpuHardware,
    /// 软件 Vulkan/WebGPU Compute Shader（仅在显式允许时启用）。
    GpuSoftware,
}

/// 最近一次 GPU 调度回退到 CPU 的具体原因（用于可观测性与诊断）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum GpuFallbackReason {
    /// 未发生回退（最近一次已命中 GPU，或尚未触发调度）。
    #[default]
    None = 0,
    /// 未启用 `gpu` feature 编译。
    FeatureDisabled = 1,
    /// 策略显式指定 `ComputeBackendPreference::ForceCpu`。
    ForcedCpu = 2,
    /// 无可用硬件/允许的 GPU 适配器或设备初始化失败。
    GpuUnavailable = 3,
    /// 工作量低于 `Auto` 模式 GPU 派发阈值。
    BelowThreshold = 4,
    /// 输入为空或所有瓦片均处于休眠态。
    EmptyOrSleeping = 5,
    /// 命中 `FitSmoothOracle` 精确平滑解析路径，强制走 CPU 参考求解器。
    SmoothOracle = 6,
    /// 相邻流体瓦片的颜料槽位映射不一致，需回退 CPU 执行跨槽位重映射。
    SlotMismatch = 7,
    /// GPU 派发或读回阶段返回运行期错误。
    RuntimeError = 8,
}

static LAST_FALLBACK_REASON: std::sync::atomic::AtomicU8 =
    std::sync::atomic::AtomicU8::new(GpuFallbackReason::None as u8);

#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
fn record_fallback(reason: GpuFallbackReason) {
    LAST_FALLBACK_REASON.store(reason as u8, std::sync::atomic::Ordering::Relaxed);
}

/// 读取最近一次 GPU→CPU 回退原因。
#[must_use]
pub fn last_fallback_reason() -> GpuFallbackReason {
    match LAST_FALLBACK_REASON.load(std::sync::atomic::Ordering::Relaxed) {
        1 => GpuFallbackReason::FeatureDisabled,
        2 => GpuFallbackReason::ForcedCpu,
        3 => GpuFallbackReason::GpuUnavailable,
        4 => GpuFallbackReason::BelowThreshold,
        5 => GpuFallbackReason::EmptyOrSleeping,
        6 => GpuFallbackReason::SmoothOracle,
        7 => GpuFallbackReason::SlotMismatch,
        8 => GpuFallbackReason::RuntimeError,
        _ => GpuFallbackReason::None,
    }
}

/// 运行时 GPU/CPU 后端状态诊断快照。
#[derive(Debug, Clone)]
pub struct SpectralComputeStatus {
    /// 当前二进制是否编译了 `gpu` feature。
    pub compiled_with_gpu: bool,
    /// 当前策略下 GPU 引擎是否可用。
    pub gpu_available: bool,
    /// 当前可用 GPU 是否为硬件加速设备（非软件 CPU 渲染器）。
    pub is_hardware_accelerated: bool,
    /// 适配器描述或自动回退原因。
    pub adapter_note: String,
    /// 最近一次计算实际执行的后端。
    pub last_backend: ActiveComputeBackend,
    /// 最近一次 GPU 调度回退到 CPU 的具体原因。
    pub last_fallback_reason: GpuFallbackReason,
}

#[cfg(feature = "gpu")]
mod gpu_impl {
    use super::*;
    use crate::spectral_engine::fiber_tensor::collect_tile_fibers;
    use crate::spectral_engine::km8::{KM_BANDS, TILE_PIXELS, TILE_SIZE};
    use crate::spectral_engine::pme_fluid::{tile_color_id, MAX_TILE_SLOTS};
    use std::sync::OnceLock;
    use yanshi_gpu::spectral::{
        allow_software_from_env, FiberGpu, FixtureBakeParamsGpu, FluidPingGpu,
        FluidStepUniformsGpu, KmRenderParamsGpu, KmSlotOpticsGpu, PixelOpticalInputGpu,
        PixelStateIoGpu, SlotSpecGpu, SpectralGpuEngine, SubstrateBakeParamsGpu, TileMetaGpu,
        TileOriginGpu, NONE_TILE,
    };

    static HW_ENGINE: OnceLock<Result<SpectralGpuEngine, String>> = OnceLock::new();
    static ANY_ENGINE: OnceLock<Result<SpectralGpuEngine, String>> = OnceLock::new();

    fn engine_for_pref(
        pref: ComputeBackendPreference,
    ) -> Result<(&'static SpectralGpuEngine, ActiveComputeBackend), String> {
        match pref {
            ComputeBackendPreference::ForceCpu => Err("forced_cpu".to_owned()),
            ComputeBackendPreference::Auto => {
                let allow_sw = allow_software_from_env();
                let res = if allow_sw {
                    ANY_ENGINE.get_or_init(|| SpectralGpuEngine::new_with_options(true))
                } else {
                    HW_ENGINE.get_or_init(|| SpectralGpuEngine::new_with_options(false))
                };
                match res {
                    Ok(eng) => {
                        let kind = if eng.is_hardware_accelerated() {
                            ActiveComputeBackend::GpuHardware
                        } else {
                            ActiveComputeBackend::GpuSoftware
                        };
                        Ok((eng, kind))
                    }
                    Err(e) => Err(e.clone()),
                }
            }
            ComputeBackendPreference::ForceGpu { allow_software } => {
                let res = if allow_software {
                    ANY_ENGINE.get_or_init(|| SpectralGpuEngine::new_with_options(true))
                } else {
                    HW_ENGINE.get_or_init(|| SpectralGpuEngine::new_with_options(false))
                };
                match res {
                    Ok(eng) => {
                        let kind = if eng.is_hardware_accelerated() {
                            ActiveComputeBackend::GpuHardware
                        } else {
                            ActiveComputeBackend::GpuSoftware
                        };
                        Ok((eng, kind))
                    }
                    Err(e) => Err(e.clone()),
                }
            }
        }
    }

    /// 异步初始化并缓存光谱 GPU 引擎（供 `wasm32` / 浏览器 WebGPU 及异步 Native 启动路径使用）。
    ///
    /// 初始化成功后，后续 `try_*_gpu` 同步调度路径可直接命中已缓存的 `SpectralGpuEngine`。
    pub async fn init_spectral_gpu_async(allow_software: bool) -> Result<String, String> {
        let slot = if allow_software {
            &ANY_ENGINE
        } else {
            &HW_ENGINE
        };
        if let Some(existing) = slot.get() {
            return match existing {
                Ok(eng) => Ok(eng.adapter_note().to_owned()),
                Err(e) => Err(e.clone()),
            };
        }
        match SpectralGpuEngine::new_async(allow_software).await {
            Ok(eng) => {
                let note = eng.adapter_note().to_owned();
                let is_hw = eng.is_hardware_accelerated();
                let _ = slot.set(Ok(eng));
                if !allow_software && is_hw {
                    // HW_ENGINE 已填充
                }
                Ok(note)
            }
            Err(e) => {
                let _ = slot.set(Err(e.clone()));
                Err(e)
            }
        }
    }

    pub fn query_status(
        pref: ComputeBackendPreference,
        last_backend: ActiveComputeBackend,
    ) -> SpectralComputeStatus {
        match engine_for_pref(pref) {
            Ok((eng, _)) => SpectralComputeStatus {
                compiled_with_gpu: true,
                gpu_available: true,
                is_hardware_accelerated: eng.is_hardware_accelerated(),
                adapter_note: eng.adapter_note().to_owned(),
                last_backend,
                last_fallback_reason: last_fallback_reason(),
            },
            Err(reason) => SpectralComputeStatus {
                compiled_with_gpu: true,
                gpu_available: false,
                is_hardware_accelerated: false,
                adapter_note: reason,
                last_backend,
                last_fallback_reason: last_fallback_reason(),
            },
        }
    }

    /// 1. GPU 批量烘焙基底纤维张量瓦片（失败或低于阈值返回 `None` 自动回退 CPU）。
    #[allow(clippy::type_complexity)]
    pub fn try_bake_substrates_gpu(
        pref: ComputeBackendPreference,
        seed: u64,
        coords: &[TileCoord],
        canvas: CanvasPhysicalSpec,
        paper: PaperPhysicalSpec,
    ) -> Option<(Vec<(TileCoord, Box<SubstrateTile>)>, ActiveComputeBackend)> {
        if coords.is_empty() {
            return None;
        }
        if matches!(pref, ComputeBackendPreference::Auto) && coords.len() < 8 {
            return None;
        }
        let (eng, backend) = engine_for_pref(pref).ok()?;

        let mut origins = Vec::with_capacity(coords.len());
        let mut fibers = Vec::new();
        let mut tmp = Vec::new();

        for &c in coords {
            let start = fibers.len() as u32;
            if !paper.is_silk_weave {
                tmp.clear();
                collect_tile_fibers(seed, c.tx, c.ty, canvas, paper, &mut tmp);
                for f in &tmp {
                    fibers.push(FiberGpu {
                        fx: f.fx,
                        fy: f.fy,
                        tx_f: f.tx_f,
                        ty_f: f.ty_f,
                        inv_half_len: f.inv_half_len,
                        bend: f.bend,
                        cutoff: f.cutoff,
                        inv_var: f.inv_var,
                        w_xx: f.w_xx,
                        w_yy: f.w_yy,
                        w_xy: f.w_xy,
                        norm_str: f.norm_str,
                    });
                }
            }
            origins.push(TileOriginGpu {
                tx: c.tx,
                ty: c.ty,
                fiber_start: start,
                fiber_len: (fibers.len() as u32) - start,
            });
        }

        let params = SubstrateBakeParamsGpu {
            dx_mm: canvas.dx_mm(),
            screen_pitch_mm: paper.screen_pitch_mm,
            anisotropy_ratio: paper.anisotropy_ratio,
            is_silk_weave: u32::from(paper.is_silk_weave),
            tile_count: origins.len() as u32,
            fiber_count: fibers.len() as u32,
        };

        let packed = eng.bake_substrate_tiles(params, &origins, &fibers).ok()?;
        let mut out = Vec::with_capacity(coords.len());
        for (i, &c) in coords.iter().enumerate() {
            let slice = &packed[i * TILE_PIXELS..(i + 1) * TILE_PIXELS];
            out.push((c, SubstrateTile::from_packed_u32_slice(slice)));
        }
        Some((out, backend))
    }

    /// 检查相邻活跃瓦片的 4 槽颜料 ID 是否一致（不一致时自动回退 CPU 执行槽位重映射保护，杜绝瓦片边界方角）。
    fn neighbor_slots_compatible(
        coords: &[TileCoord],
        coord_to_idx: &BTreeMap<TileCoord, usize>,
        fluids: &BTreeMap<TileCoord, Box<SpectralFluidTile>>,
    ) -> bool {
        for &c in coords {
            let a = &fluids[&c];
            for (dx, dy) in [(1, 0), (0, 1)] {
                let nb = TileCoord {
                    tx: c.tx + dx,
                    ty: c.ty + dy,
                };
                if coord_to_idx.contains_key(&nb) {
                    let b = &fluids[&nb];
                    for s in 0..MAX_TILE_SLOTS {
                        let a_act = a.slots[s].is_active();
                        let b_act = b.slots[s].is_active();
                        if a_act && b_act && a.slots[s].pigment_id != b.slots[s].pigment_id {
                            return false;
                        }
                        if a_act != b_act {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }

    /// 2. GPU 4 色确定性多步 PME 流体求解（GPU 驻留单次提交，失败或跨瓦片槽位不一致自动回退 CPU）。
    pub fn try_step_pme_fluid_gpu(
        pref: ComputeBackendPreference,
        fluids: &mut BTreeMap<TileCoord, Box<SpectralFluidTile>>,
        substrates: &BTreeMap<TileCoord, Box<SubstrateTile>>,
        uniforms: FluidStepUniforms,
        steps: usize,
    ) -> Option<ActiveComputeBackend> {
        if uniforms.is_smooth_oracle() {
            record_fallback(GpuFallbackReason::SmoothOracle);
            return None;
        }
        if fluids.is_empty() || steps == 0 {
            record_fallback(GpuFallbackReason::EmptyOrSleeping);
            return None;
        }
        let active_count = fluids.values().filter(|t| !t.sleeping).count();
        if active_count == 0 {
            record_fallback(GpuFallbackReason::EmptyOrSleeping);
            return None;
        }
        if matches!(pref, ComputeBackendPreference::Auto) && active_count * steps < 32 {
            record_fallback(GpuFallbackReason::BelowThreshold);
            return None;
        }
        let (eng, backend) = match engine_for_pref(pref) {
            Ok(v) => v,
            Err(e) => {
                record_fallback(if e == "forced_cpu" {
                    GpuFallbackReason::ForcedCpu
                } else {
                    GpuFallbackReason::GpuUnavailable
                });
                return None;
            }
        };

        // 仅打包活跃瓦片及其 4 邻域边界瓦片，跳过无关休眠瓦片以减少 CPU↔GPU 传输与显存开销
        let mut needed = std::collections::BTreeSet::new();
        for (&c, ft) in fluids.iter() {
            if !ft.sleeping {
                needed.insert(c);
                for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                    let nb = TileCoord {
                        tx: c.tx + dx,
                        ty: c.ty + dy,
                    };
                    if fluids.contains_key(&nb) {
                        needed.insert(nb);
                    }
                }
            }
        }
        let coords: Vec<TileCoord> = needed.into_iter().collect();
        let mut coord_to_idx = BTreeMap::new();
        for (i, &c) in coords.iter().enumerate() {
            coord_to_idx.insert(c, i);
        }

        // 若存在跨瓦片边界的不同颜料槽位，安全回退 CPU 做跨槽位重映射
        if !neighbor_slots_compatible(&coords, &coord_to_idx, fluids) {
            record_fallback(GpuFallbackReason::SlotMismatch);
            return None;
        }

        let tile_count = coords.len();
        let mut metas = Vec::with_capacity(tile_count);
        let mut slot_specs = Vec::with_capacity(tile_count * MAX_TILE_SLOTS);
        let mut sub_packed = Vec::with_capacity(tile_count * TILE_PIXELS);
        let mut fluid_in = Vec::with_capacity(tile_count * TILE_PIXELS);
        let mut state_io = Vec::with_capacity(tile_count * TILE_PIXELS);
        let mut sub_count = 0u32;

        for &c in &coords {
            let ft = &fluids[&c];
            let sub_idx = if let Some(sub) = substrates.get(&c) {
                let id = sub_count;
                sub.write_packed_u32_into(&mut sub_packed);
                sub_count += 1;
                id
            } else {
                NONE_TILE
            };
            let nb = |dx: i32, dy: i32| -> u32 {
                coord_to_idx
                    .get(&TileCoord {
                        tx: c.tx + dx,
                        ty: c.ty + dy,
                    })
                    .map(|&i| i as u32)
                    .unwrap_or(NONE_TILE)
            };
            metas.push(TileMetaGpu {
                color: tile_color_id(c) as u32,
                n_w: nb(-1, 0),
                n_e: nb(1, 0),
                n_n: nb(0, -1),
                n_s: nb(0, 1),
                sub_idx,
                sleeping: u32::from(ft.sleeping),
            });

            for s in 0..MAX_TILE_SLOTS {
                let sp = ft.slots[s];
                slot_specs.push(SlotSpecGpu {
                    active: u32::from(sp.is_active()),
                    mobility_surf: sp.surf_mobility,
                    mobility_pore: sp.pore_pass_alpha,
                    settling_rate_s: sp.settling_rate_s,
                    valley_affinity: sp.valley_affinity,
                    staining_affinity: sp.staining_affinity,
                    tau_crit_pa: sp.tau_crit_pa,
                });
            }

            for i in 0..TILE_PIXELS {
                fluid_in.push(FluidPingGpu {
                    water: [ft.h_surf[i], ft.u_x[i], ft.u_y[i], ft.theta_cap[i]],
                    cmob: [
                        ft.c_mobile[0][i],
                        ft.c_mobile[1][i],
                        ft.c_mobile[2][i],
                        ft.c_mobile[3][i],
                    ],
                });
                state_io.push(PixelStateIoGpu {
                    cpin: [
                        ft.c_pinned[0][i],
                        ft.c_pinned[1][i],
                        ft.c_pinned[2][i],
                        ft.c_pinned[3][i],
                    ],
                    aux: [
                        (ft.theta_max_hist[i] as f32) * (1.0 / 65535.0),
                        (ft.pore_clog[i] as f32) * (1.0 / 65535.0),
                        ft.wet_age_ds[i] as f32,
                        ft.active_mask[i] as f32,
                    ],
                });
            }
        }

        let u_gpu = FluidStepUniformsGpu {
            dt_s: uniforms.dt_s,
            dx_mm: uniforms.dx_mm,
            inv_dx: uniforms.inv_dx,
            inv_dx2: uniforms.inv_dx2,
            g_eff: uniforms.g_eff,
            nu_drag_0: uniforms.nu_drag_0,
            h_cap_max_mm: uniforms.h_cap_max_mm,
            d0_cap_mm2_s: uniforms.d0_cap_mm2_s,
            pme_exponent_m: uniforms.pme_exponent_m,
            evap_base_mm_s: uniforms.evap_base_mm_s,
            evap_rim_boost: uniforms.evap_rim_boost,
            hyst_kappa: uniforms.hyst_kappa,
            active_tile_count: tile_count as u32,
            color_pass_id: 0,
            sim_mode_flags: uniforms.sim_mode_flags,
            k_vert_mm_s: uniforms.k_vert_mm_s,
        };

        let (fluid_out, state_out) = eng
            .step_pme_fluid(
                u_gpu,
                steps,
                &metas,
                &slot_specs,
                &sub_packed,
                &fluid_in,
                &state_io,
            )
            .map_err(|_| record_fallback(GpuFallbackReason::RuntimeError))
            .ok()?;

        // 回写各瓦片并更新休眠标志
        for (ti_idx, &c) in coords.iter().enumerate() {
            let ft = fluids.get_mut(&c)?;
            let base = ti_idx * TILE_PIXELS;
            let mut any_wet = false;
            for i in 0..TILE_PIXELS {
                let fp = fluid_out[base + i];
                let st = state_out[base + i];
                ft.h_surf[i] = fp.water[0];
                ft.u_x[i] = fp.water[1];
                ft.u_y[i] = fp.water[2];
                ft.theta_cap[i] = fp.water[3];
                for s in 0..MAX_TILE_SLOTS {
                    ft.c_mobile[s][i] = fp.cmob[s];
                    ft.c_pinned[s][i] = st.cpin[s];
                }
                ft.theta_max_hist[i] = (st.aux[0].clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
                ft.pore_clog[i] = (st.aux[1].clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
                ft.wet_age_ds[i] = st.aux[2].clamp(0.0, 65535.0) as u16;
                let act = if st.aux[3] > 0.5 { 1u8 } else { 0u8 };
                ft.active_mask[i] = act;
                if act != 0 {
                    any_wet = true;
                }
            }
            ft.sleeping = !any_wet;
        }
        record_fallback(GpuFallbackReason::None);
        Some(backend)
    }

    /// 3. GPU 8 波段 Kubelka-Munk + Saunderson 渲染或透明增量导出。
    #[allow(clippy::too_many_arguments)]
    pub fn try_render_km8_gpu(
        pref: ComputeBackendPreference,
        paper_spec: &PaperPhysicalSpec,
        fixtures: &BTreeMap<TileCoord, Box<SpectralFixtureTile>>,
        fluids: &BTreeMap<TileCoord, Box<SpectralFluidTile>>,
        x0: u32,
        y0: u32,
        x1: u32,
        y1: u32,
        paper_lin: [f32; 3],
        pre: Option<&SpectralRectSnapshot>,
        delta_mode: bool,
        opaque_mineral_mode: bool,
        km_dark_bypass: bool,
    ) -> Option<(Vec<u8>, ActiveComputeBackend)> {
        let w = x1.saturating_sub(x0) as usize;
        let h = y1.saturating_sub(y0) as usize;
        let total_px = w * h;
        if total_px == 0 {
            record_fallback(GpuFallbackReason::EmptyOrSleeping);
            return None;
        }
        if matches!(pref, ComputeBackendPreference::Auto) && total_px < 65_536 {
            record_fallback(GpuFallbackReason::BelowThreshold);
            return None;
        }
        let (eng, backend) = match engine_for_pref(pref) {
            Ok(v) => v,
            Err(e) => {
                record_fallback(if e == "forced_cpu" {
                    GpuFallbackReason::ForcedCpu
                } else {
                    GpuFallbackReason::GpuUnavailable
                });
                return None;
            }
        };

        // 为矩形涉及的所有活跃流体瓦片建立槽位光学系数表（槽 0 预留全 0 空槽）
        let mut slot_optics = vec![KmSlotOpticsGpu::default(); 4];
        let mut tile_slot_base: BTreeMap<TileCoord, u32> = BTreeMap::new();

        let tx0 = (x0 as i32).div_euclid(TILE_SIZE as i32);
        let tx1 = ((x1 - 1) as i32).div_euclid(TILE_SIZE as i32);
        let ty0 = (y0 as i32).div_euclid(TILE_SIZE as i32);
        let ty1 = ((y1 - 1) as i32).div_euclid(TILE_SIZE as i32);

        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let coord = TileCoord { tx, ty };
                if let Some(ft) = fluids.get(&coord) {
                    let base = slot_optics.len() as u32;
                    for s in 0..MAX_TILE_SLOTS {
                        let sp = ft.slots[s];
                        if sp.is_active() {
                            slot_optics.push(KmSlotOpticsGpu {
                                k_lo: [sp.k_spec[0], sp.k_spec[1], sp.k_spec[2], sp.k_spec[3]],
                                k_hi: [sp.k_spec[4], sp.k_spec[5], sp.k_spec[6], sp.k_spec[7]],
                                s_lo: [sp.s_spec[0], sp.s_spec[1], sp.s_spec[2], sp.s_spec[3]],
                                s_hi: [sp.s_spec[4], sp.s_spec[5], sp.s_spec[6], sp.s_spec[7]],
                            });
                        } else {
                            slot_optics.push(KmSlotOpticsGpu::default());
                        }
                    }
                    tile_slot_base.insert(coord, base);
                }
            }
        }

        let base_lo = [
            paper_spec.base_spectrum[0],
            paper_spec.base_spectrum[1],
            paper_spec.base_spectrum[2],
            paper_spec.base_spectrum[3],
        ];
        let base_hi = [
            paper_spec.base_spectrum[4],
            paper_spec.base_spectrum[5],
            paper_spec.base_spectrum[6],
            paper_spec.base_spectrum[7],
        ];

        let mut pixels_in = vec![
            PixelOpticalInputGpu {
                r_bg_lo: base_lo,
                r_bg_hi: base_hi,
                masses: [0.0; 4],
                wet_aux: [0.0, 0.0, 0.0, 0.0],
                old_lin: [paper_lin[0], paper_lin[1], paper_lin[2], 0.0],
            };
            total_px
        ];

        for ty in ty0..=ty1 {
            let tile_y0 = (ty * TILE_SIZE as i32).max(y0 as i32) as u32;
            let tile_y1 = ((ty + 1) * TILE_SIZE as i32).min(y1 as i32) as u32;
            for tx in tx0..=tx1 {
                let coord = TileCoord { tx, ty };
                let fix = fixtures.get(&coord).map(Box::as_ref);
                let ft = fluids.get(&coord).map(Box::as_ref);
                let slot_base = tile_slot_base.get(&coord).copied().unwrap_or(0) as f32;
                let tile_x0 = (tx * TILE_SIZE as i32).max(x0 as i32) as u32;
                let tile_x1 = ((tx + 1) * TILE_SIZE as i32).min(x1 as i32) as u32;

                for py in tile_y0..tile_y1 {
                    let ly = (py as i32 - ty * TILE_SIZE as i32) as usize;
                    let ry = (py - y0) as usize;
                    for px in tile_x0..tile_x1 {
                        let lx = (px as i32 - tx * TILE_SIZE as i32) as usize;
                        let ti = ly * TILE_SIZE + lx;
                        let dst = &mut pixels_in[ry * w + (px - x0) as usize];

                        if let Some(f) = fix {
                            let spec = f.read_pixel_spectrum(ti);
                            dst.r_bg_lo = [spec[0], spec[1], spec[2], spec[3]];
                            dst.r_bg_hi = [spec[4], spec[5], spec[6], spec[7]];
                            dst.wet_aux[2] = f.glue_seal(ti);
                        }
                        if let Some(fluid) = ft {
                            dst.wet_aux[0] = fluid.h_surf[ti];
                            dst.wet_aux[1] = fluid.theta_cap[ti];
                            dst.wet_aux[3] = slot_base;
                            for s in 0..MAX_TILE_SLOTS {
                                if fluid.slots[s].is_active() {
                                    dst.masses[s] = fluid.c_mobile[s][ti] + fluid.c_pinned[s][ti];
                                }
                            }
                        }
                        if delta_mode {
                            if let Some(old) = pre.and_then(|s| s.get(px, py)) {
                                dst.old_lin = [old[0], old[1], old[2], 0.0];
                            }
                        }
                    }
                }
            }
        }

        let params = KmRenderParamsGpu {
            width: w as u32,
            height: h as u32,
            mode: u32::from(delta_mode),
            opaque_mineral_mode: u32::from(opaque_mineral_mode) | (u32::from(km_dark_bypass) << 1),
            paper_lin_r: paper_lin[0],
            paper_lin_g: paper_lin[1],
            paper_lin_b: paper_lin[2],
        };
        let rgba = eng
            .render_km8(params, &slot_optics, &pixels_in)
            .map_err(|_| record_fallback(GpuFallbackReason::RuntimeError))
            .ok()?;
        record_fallback(GpuFallbackReason::None);
        Some((rgba, backend))
    }

    /// 5. GPU 8 波段 Kubelka-Munk + Saunderson 线性 sRGB 快照（`snapshot_rect_linear_srgb`）。
    #[allow(clippy::too_many_arguments)]
    pub fn try_snapshot_km8_gpu(
        pref: ComputeBackendPreference,
        paper_spec: &PaperPhysicalSpec,
        fixtures: &BTreeMap<TileCoord, Box<SpectralFixtureTile>>,
        fluids: &BTreeMap<TileCoord, Box<SpectralFluidTile>>,
        x0: u32,
        y0: u32,
        x1: u32,
        y1: u32,
        paper_lin: [f32; 3],
        km_dark_bypass: bool,
    ) -> Option<(Vec<[f32; 3]>, ActiveComputeBackend)> {
        let w = x1.saturating_sub(x0) as usize;
        let h = y1.saturating_sub(y0) as usize;
        let total_px = w * h;
        if total_px == 0 || (fixtures.is_empty() && fluids.is_empty()) {
            return None;
        }
        if matches!(pref, ComputeBackendPreference::Auto) && total_px < 65_536 {
            return None;
        }
        let (eng, backend) = engine_for_pref(pref).ok()?;

        let mut slot_optics = vec![KmSlotOpticsGpu::default(); 4];
        let mut tile_slot_base: BTreeMap<TileCoord, u32> = BTreeMap::new();
        let tx0 = (x0 as i32).div_euclid(TILE_SIZE as i32);
        let tx1 = ((x1 - 1) as i32).div_euclid(TILE_SIZE as i32);
        let ty0 = (y0 as i32).div_euclid(TILE_SIZE as i32);
        let ty1 = ((y1 - 1) as i32).div_euclid(TILE_SIZE as i32);

        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let coord = TileCoord { tx, ty };
                if let Some(ft) = fluids.get(&coord) {
                    let base = slot_optics.len() as u32;
                    for s in 0..MAX_TILE_SLOTS {
                        let sp = ft.slots[s];
                        if sp.is_active() {
                            slot_optics.push(KmSlotOpticsGpu {
                                k_lo: [sp.k_spec[0], sp.k_spec[1], sp.k_spec[2], sp.k_spec[3]],
                                k_hi: [sp.k_spec[4], sp.k_spec[5], sp.k_spec[6], sp.k_spec[7]],
                                s_lo: [sp.s_spec[0], sp.s_spec[1], sp.s_spec[2], sp.s_spec[3]],
                                s_hi: [sp.s_spec[4], sp.s_spec[5], sp.s_spec[6], sp.s_spec[7]],
                            });
                        } else {
                            slot_optics.push(KmSlotOpticsGpu::default());
                        }
                    }
                    tile_slot_base.insert(coord, base);
                }
            }
        }

        let base_lo = [
            paper_spec.base_spectrum[0],
            paper_spec.base_spectrum[1],
            paper_spec.base_spectrum[2],
            paper_spec.base_spectrum[3],
        ];
        let base_hi = [
            paper_spec.base_spectrum[4],
            paper_spec.base_spectrum[5],
            paper_spec.base_spectrum[6],
            paper_spec.base_spectrum[7],
        ];
        let mut pixels_in = vec![
            PixelOpticalInputGpu {
                r_bg_lo: base_lo,
                r_bg_hi: base_hi,
                masses: [0.0; 4],
                wet_aux: [0.0, 0.0, 0.0, 0.0],
                old_lin: [paper_lin[0], paper_lin[1], paper_lin[2], 0.0],
            };
            total_px
        ];

        for ty in ty0..=ty1 {
            let tile_y0 = (ty * TILE_SIZE as i32).max(y0 as i32) as u32;
            let tile_y1 = ((ty + 1) * TILE_SIZE as i32).min(y1 as i32) as u32;
            for tx in tx0..=tx1 {
                let coord = TileCoord { tx, ty };
                let fix = fixtures.get(&coord).map(Box::as_ref);
                let ft = fluids.get(&coord).map(Box::as_ref);
                if fix.is_none() && ft.is_none() {
                    continue;
                }
                let slot_base = tile_slot_base.get(&coord).copied().unwrap_or(0) as f32;
                let tile_x0 = (tx * TILE_SIZE as i32).max(x0 as i32) as u32;
                let tile_x1 = ((tx + 1) * TILE_SIZE as i32).min(x1 as i32) as u32;
                for py in tile_y0..tile_y1 {
                    let ly = (py as i32 - ty * TILE_SIZE as i32) as usize;
                    let ry = (py - y0) as usize;
                    for px in tile_x0..tile_x1 {
                        let lx = (px as i32 - tx * TILE_SIZE as i32) as usize;
                        let ti = ly * TILE_SIZE + lx;
                        let dst = &mut pixels_in[ry * w + (px - x0) as usize];
                        if let Some(f) = fix {
                            let spec = f.read_pixel_spectrum(ti);
                            dst.r_bg_lo = [spec[0], spec[1], spec[2], spec[3]];
                            dst.r_bg_hi = [spec[4], spec[5], spec[6], spec[7]];
                            dst.wet_aux[2] = f.glue_seal(ti);
                        }
                        if let Some(fluid) = ft {
                            dst.wet_aux[0] = fluid.h_surf[ti];
                            dst.wet_aux[1] = fluid.theta_cap[ti];
                            dst.wet_aux[3] = slot_base;
                            for s in 0..MAX_TILE_SLOTS {
                                if fluid.slots[s].is_active() {
                                    dst.masses[s] = fluid.c_mobile[s][ti] + fluid.c_pinned[s][ti];
                                }
                            }
                        }
                    }
                }
            }
        }

        let params = KmRenderParamsGpu {
            width: w as u32,
            height: h as u32,
            mode: 2,
            opaque_mineral_mode: u32::from(km_dark_bypass) << 1,
            paper_lin_r: paper_lin[0],
            paper_lin_g: paper_lin[1],
            paper_lin_b: paper_lin[2],
        };
        let pixels = eng
            .snapshot_km8_linear_rgb(params, &slot_optics, &pixels_in)
            .ok()?;
        Some((pixels, backend))
    }

    /// 4. GPU 批量干透固着层烘焙（`dry_all_to_fixture`）。
    pub fn try_bake_fixtures_gpu(
        pref: ComputeBackendPreference,
        coords: &[TileCoord],
        fluids: &BTreeMap<TileCoord, Box<SpectralFluidTile>>,
        fixtures: &mut BTreeMap<TileCoord, Box<SpectralFixtureTile>>,
        micro_cov_scale: f32,
    ) -> Option<ActiveComputeBackend> {
        let tile_count = coords.len();
        if tile_count == 0 {
            return None;
        }
        if matches!(pref, ComputeBackendPreference::Auto) && tile_count < 8 {
            return None;
        }
        let (eng, backend) = engine_for_pref(pref).ok()?;

        let total_px = tile_count * TILE_PIXELS;
        let mut slot_optics = Vec::with_capacity(tile_count * MAX_TILE_SLOTS);
        let mut masses_in = Vec::with_capacity(total_px);
        let mut theta_hist_in = Vec::with_capacity(total_px);
        let mut spec_lo = Vec::with_capacity(total_px);
        let mut spec_hi = Vec::with_capacity(total_px);

        for &c in coords {
            let ft = fluids.get(&c)?;
            let fix = fixtures.get(&c)?;
            for s in 0..MAX_TILE_SLOTS {
                let sp = ft.slots[s];
                if sp.is_active() {
                    slot_optics.push(KmSlotOpticsGpu {
                        k_lo: [sp.k_spec[0], sp.k_spec[1], sp.k_spec[2], sp.k_spec[3]],
                        k_hi: [sp.k_spec[4], sp.k_spec[5], sp.k_spec[6], sp.k_spec[7]],
                        s_lo: [sp.s_spec[0], sp.s_spec[1], sp.s_spec[2], sp.s_spec[3]],
                        s_hi: [sp.s_spec[4], sp.s_spec[5], sp.s_spec[6], sp.s_spec[7]],
                    });
                } else {
                    slot_optics.push(KmSlotOpticsGpu::default());
                }
            }
            for i in 0..TILE_PIXELS {
                let mut m = [0.0f32; 4];
                for s in 0..MAX_TILE_SLOTS {
                    if ft.slots[s].is_active() {
                        m[s] = ft.c_mobile[s][i] + ft.c_pinned[s][i];
                    }
                }
                masses_in.push(m);
                theta_hist_in.push(ft.theta_hist_at(i));
                let sp8 = fix.read_pixel_spectrum(i);
                spec_lo.push([sp8[0], sp8[1], sp8[2], sp8[3]]);
                spec_hi.push([sp8[4], sp8[5], sp8[6], sp8[7]]);
            }
        }

        let (out_lo, out_hi) = eng
            .bake_fixtures(
                FixtureBakeParamsGpu {
                    tile_count: tile_count as u32,
                    micro_cov_scale,
                },
                &slot_optics,
                &masses_in,
                &theta_hist_in,
                &spec_lo,
                &spec_hi,
            )
            .ok()?;

        for (ti_idx, &c) in coords.iter().enumerate() {
            let fix = fixtures.get_mut(&c)?;
            let base = ti_idx * TILE_PIXELS;
            for i in 0..TILE_PIXELS {
                let lo = out_lo[base + i];
                let hi = out_hi[base + i];
                let sp8: [f32; KM_BANDS] = [lo[0], lo[1], lo[2], lo[3], hi[0], hi[1], hi[2], hi[3]];
                fix.write_pixel_spectrum(i, sp8);
            }
        }
        Some(backend)
    }
}

#[cfg(not(feature = "gpu"))]
mod gpu_impl {
    use super::*;

    /// 未编译 `gpu` feature 时的异步初始化回退实现。
    pub async fn init_spectral_gpu_async(_allow_software: bool) -> Result<String, String> {
        Err("gpu_feature_disabled（使用 CPU 管线）".to_owned())
    }

    pub fn query_status(
        _pref: ComputeBackendPreference,
        last_backend: ActiveComputeBackend,
    ) -> SpectralComputeStatus {
        SpectralComputeStatus {
            compiled_with_gpu: false,
            gpu_available: false,
            is_hardware_accelerated: false,
            adapter_note: "gpu_feature_disabled（使用 Rayon CPU 管线）".to_owned(),
            last_backend,
            last_fallback_reason: GpuFallbackReason::FeatureDisabled,
        }
    }

    #[allow(clippy::type_complexity)]
    pub fn try_bake_substrates_gpu(
        _pref: ComputeBackendPreference,
        _seed: u64,
        _coords: &[TileCoord],
        _canvas: CanvasPhysicalSpec,
        _paper: PaperPhysicalSpec,
    ) -> Option<(Vec<(TileCoord, Box<SubstrateTile>)>, ActiveComputeBackend)> {
        None
    }

    pub fn try_step_pme_fluid_gpu(
        _pref: ComputeBackendPreference,
        _fluids: &mut BTreeMap<TileCoord, Box<SpectralFluidTile>>,
        _substrates: &BTreeMap<TileCoord, Box<SubstrateTile>>,
        _uniforms: FluidStepUniforms,
        _steps: usize,
    ) -> Option<ActiveComputeBackend> {
        None
    }

    #[allow(clippy::too_many_arguments)]
    pub fn try_render_km8_gpu(
        _pref: ComputeBackendPreference,
        _paper_spec: &PaperPhysicalSpec,
        _fixtures: &BTreeMap<TileCoord, Box<SpectralFixtureTile>>,
        _fluids: &BTreeMap<TileCoord, Box<SpectralFluidTile>>,
        _x0: u32,
        _y0: u32,
        _x1: u32,
        _y1: u32,
        _paper_lin: [f32; 3],
        _pre: Option<&SpectralRectSnapshot>,
        _delta_mode: bool,
        _opaque_mineral_mode: bool,
        _km_dark_bypass: bool,
    ) -> Option<(Vec<u8>, ActiveComputeBackend)> {
        None
    }

    #[allow(clippy::too_many_arguments)]
    pub fn try_snapshot_km8_gpu(
        _pref: ComputeBackendPreference,
        _paper_spec: &PaperPhysicalSpec,
        _fixtures: &BTreeMap<TileCoord, Box<SpectralFixtureTile>>,
        _fluids: &BTreeMap<TileCoord, Box<SpectralFluidTile>>,
        _x0: u32,
        _y0: u32,
        _x1: u32,
        _y1: u32,
        _paper_lin: [f32; 3],
        _km_dark_bypass: bool,
    ) -> Option<(Vec<[f32; 3]>, ActiveComputeBackend)> {
        None
    }

    pub fn try_bake_fixtures_gpu(
        _pref: ComputeBackendPreference,
        _coords: &[TileCoord],
        _fluids: &BTreeMap<TileCoord, Box<SpectralFluidTile>>,
        _fixtures: &mut BTreeMap<TileCoord, Box<SpectralFixtureTile>>,
        _micro_cov_scale: f32,
    ) -> Option<ActiveComputeBackend> {
        None
    }
}

pub use gpu_impl::{
    init_spectral_gpu_async, query_status, try_bake_fixtures_gpu, try_bake_substrates_gpu,
    try_render_km8_gpu, try_snapshot_km8_gpu, try_step_pme_fluid_gpu,
};
