//! 光谱宣纸墨韵引擎（`spectral_engine`）的 WebGPU / `wgpu` Compute Shader 加速管线。
//!
//! 包含 4 条零 `unsafe` 的计算管线，全部满足 WebGPU 默认限制（单阶段 `<= 8` 个 storage buffer）：
//! 1. **基底纤维张量批量烘焙**（`spectral_substrate_bake.wgsl`）
//! 2. **4 色确定性双相浅水 + 退化 PME 渗流**（`spectral_pme_fluid.wgsl`，支持多步 GPU 驻留单次提交）
//! 3. **8 波段 Kubelka-Munk + Saunderson 渲染 / 透明增量导出**（`spectral_km8_render.wgsl`）
//! 4. **干透瓦片 8 波段固着层批量烘焙**（`spectral_fixture_bake.wgsl`）

use crate::{block_on, supports_sync_init, DeviceClass};

const SHADER_SUBSTRATE_BAKE: &str = include_str!("shaders/spectral_substrate_bake.wgsl");
const SHADER_PME_FLUID: &str = include_str!("shaders/spectral_pme_fluid.wgsl");
const SHADER_KM8_RENDER: &str = include_str!("shaders/spectral_km8_render.wgsl");
const SHADER_FIXTURE_BAKE: &str = include_str!("shaders/spectral_fixture_bake.wgsl");
const SHADER_KM8_SNAPSHOT: &str = include_str!("shaders/spectral_km8_snapshot.wgsl");

static SPEC_UPLOAD_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SPEC_SUBMIT_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SPEC_READBACK_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SPEC_CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// 读取最近一次光谱 GPU 调度的分段计时（微秒：`upload_us, submit_us, readback_us, calls`）。
#[must_use]
pub fn last_spectral_stage_timing_us() -> (u64, u64, u64, u32) {
    use std::sync::atomic::Ordering::Relaxed;
    (
        SPEC_UPLOAD_NS.load(Relaxed) / 1000,
        SPEC_SUBMIT_NS.load(Relaxed) / 1000,
        SPEC_READBACK_NS.load(Relaxed) / 1000,
        SPEC_CALLS.load(Relaxed),
    )
}

/// 无邻居 / 无基底瓦片的哨兵索引（与 WGSL `NONE_TILE` 一致）。
pub const NONE_TILE: u32 = 0xFFFF_FFFF;

/// 读取环境变量 `YANSHI_GPU_ALLOW_SOFTWARE=1`，决定是否允许在软件 Vulkan/Lavapipe 上运行。
#[must_use]
pub fn allow_software_from_env() -> bool {
    std::env::var("YANSHI_GPU_ALLOW_SOFTWARE")
        .ok()
        .map(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes"))
        .unwrap_or(false)
}

/// 基底纤维张量烘焙统一参数（32B，16B 对齐）。
#[derive(Debug, Clone, Copy)]
pub struct SubstrateBakeParamsGpu {
    /// 像素物理步长（mm）。
    pub dx_mm: f32,
    /// 帘纹或绢丝节距（mm）。
    pub screen_pitch_mm: f32,
    /// 各向异性比例。
    pub anisotropy_ratio: f32,
    /// 是否为绢本平纹编织（0 = 宣/皮纸纤维，1 = 绢本）。
    pub is_silk_weave: u32,
    /// 本批烘焙瓦片数量。
    pub tile_count: u32,
    /// 纤维数组总长度。
    pub fiber_count: u32,
}

impl SubstrateBakeParamsGpu {
    fn to_le_bytes(self) -> [u8; 32] {
        let mut out = [0u8; 32];
        out[0..4].copy_from_slice(&self.dx_mm.to_le_bytes());
        out[4..8].copy_from_slice(&self.screen_pitch_mm.to_le_bytes());
        out[8..12].copy_from_slice(&self.anisotropy_ratio.to_le_bytes());
        out[12..16].copy_from_slice(&self.is_silk_weave.to_le_bytes());
        out[16..20].copy_from_slice(&self.tile_count.to_le_bytes());
        out[20..24].copy_from_slice(&self.fiber_count.to_le_bytes());
        out
    }
}

/// 单个待烘焙基底瓦片的坐标与纤维切片索引（16B）。
#[derive(Debug, Clone, Copy)]
pub struct TileOriginGpu {
    /// 瓦片 X 坐标。
    pub tx: i32,
    /// 瓦片 Y 坐标。
    pub ty: i32,
    /// 纤维数组起始偏移。
    pub fiber_start: u32,
    /// 覆盖该瓦片的纤维数量。
    pub fiber_len: u32,
}

impl TileOriginGpu {
    fn push_le_bytes(self, dst: &mut Vec<u8>) {
        dst.extend_from_slice(&self.tx.to_le_bytes());
        dst.extend_from_slice(&self.ty.to_le_bytes());
        dst.extend_from_slice(&self.fiber_start.to_le_bytes());
        dst.extend_from_slice(&self.fiber_len.to_le_bytes());
    }
}

/// 单根预计算宣纸纤维段参数（48B，与 WGSL `FiberGpu` 字段一一对应）。
#[derive(Debug, Clone, Copy)]
pub struct FiberGpu {
    /// 纤维中心 X（mm）。
    pub fx: f32,
    /// 纤维中心 Y（mm）。
    pub fy: f32,
    /// 纤维切向单位向量 X。
    pub tx_f: f32,
    /// 纤维切向单位向量 Y。
    pub ty_f: f32,
    /// 纤维半长倒数（1/mm）。
    pub inv_half_len: f32,
    /// 纤维二次弯曲挠度（mm）。
    pub bend: f32,
    /// 法向截断距离（mm）。
    pub cutoff: f32,
    /// 高斯方差倒数 `1 / (2 * r^2)`。
    pub inv_var: f32,
    /// 渗透张量权重 `w_xx`。
    pub w_xx: f32,
    /// 渗透张量权重 `w_yy`。
    pub w_yy: f32,
    /// 渗透张量权重 `w_xy`。
    pub w_xy: f32,
    /// 归一化纤维强度。
    pub norm_str: f32,
}

impl FiberGpu {
    fn push_le_bytes(self, dst: &mut Vec<u8>) {
        for v in [
            self.fx,
            self.fy,
            self.tx_f,
            self.ty_f,
            self.inv_half_len,
            self.bend,
            self.cutoff,
            self.inv_var,
            self.w_xx,
            self.w_yy,
            self.w_xy,
            self.norm_str,
        ] {
            dst.extend_from_slice(&v.to_le_bytes());
        }
    }
}

/// 64B 对齐的 PME 流体步进 Uniform（与 `spectral_engine::pme_fluid::FluidStepUniforms` 字节布局一致）。
#[derive(Debug, Clone, Copy)]
pub struct FluidStepUniformsGpu {
    /// 单步时间步长（秒）。
    pub dt_s: f32,
    /// 像素物理步长（mm）。
    pub dx_mm: f32,
    /// `1 / dx_mm`。
    pub inv_dx: f32,
    /// `1 / dx_mm^2`。
    pub inv_dx2: f32,
    /// 有效重力加速度。
    pub g_eff: f32,
    /// 表层水膜基底阻尼。
    pub nu_drag_0: f32,
    /// 纸张最大毛细储水厚度（mm）。
    pub h_cap_max_mm: f32,
    /// 毛细渗流基准扩散系数（mm^2/s）。
    pub d0_cap_mm2_s: f32,
    /// 退化 PME 非线性指数 `m`。
    pub pme_exponent_m: f32,
    /// 基底蒸发速率（mm/s）。
    pub evap_base_mm_s: f32,
    /// Deegan 边缘增强蒸发速率（mm/s）。
    pub evap_rim_boost: f32,
    /// 润湿滞后系数。
    pub hyst_kappa: f32,
    /// 活跃瓦片总数。
    pub active_tile_count: u32,
    /// 当前 4 色调度颜色编号（0..3）。
    pub color_pass_id: u32,
    /// 仿真模式标志位。
    pub sim_mode_flags: u32,
    /// 垂向毛细下渗速率（mm/s）。
    pub k_vert_mm_s: f32,
}

impl FluidStepUniformsGpu {
    /// 序列化为 64B 小端字节（严格 16B 对齐）。
    #[must_use]
    pub fn to_le_bytes(self) -> [u8; 64] {
        let mut out = [0u8; 64];
        out[0..4].copy_from_slice(&self.dt_s.to_le_bytes());
        out[4..8].copy_from_slice(&self.dx_mm.to_le_bytes());
        out[8..12].copy_from_slice(&self.inv_dx.to_le_bytes());
        out[12..16].copy_from_slice(&self.inv_dx2.to_le_bytes());
        out[16..20].copy_from_slice(&self.g_eff.to_le_bytes());
        out[20..24].copy_from_slice(&self.nu_drag_0.to_le_bytes());
        out[24..28].copy_from_slice(&self.h_cap_max_mm.to_le_bytes());
        out[28..32].copy_from_slice(&self.d0_cap_mm2_s.to_le_bytes());
        out[32..36].copy_from_slice(&self.pme_exponent_m.to_le_bytes());
        out[36..40].copy_from_slice(&self.evap_base_mm_s.to_le_bytes());
        out[40..44].copy_from_slice(&self.evap_rim_boost.to_le_bytes());
        out[44..48].copy_from_slice(&self.hyst_kappa.to_le_bytes());
        out[48..52].copy_from_slice(&self.active_tile_count.to_le_bytes());
        out[52..56].copy_from_slice(&self.color_pass_id.to_le_bytes());
        out[56..60].copy_from_slice(&self.sim_mode_flags.to_le_bytes());
        out[60..64].copy_from_slice(&self.k_vert_mm_s.to_le_bytes());
        out
    }
}

/// 活跃流体瓦片的拓扑邻接与基底索引元数据（32B）。
#[derive(Debug, Clone, Copy)]
pub struct TileMetaGpu {
    /// 4 色棋盘格颜色 `((tx & 1) | ((ty & 1) << 1))`。
    pub color: u32,
    /// 西邻居瓦片索引或 `NONE_TILE`。
    pub n_w: u32,
    /// 东邻居瓦片索引或 `NONE_TILE`。
    pub n_e: u32,
    /// 北邻居瓦片索引或 `NONE_TILE`。
    pub n_n: u32,
    /// 南邻居瓦片索引或 `NONE_TILE`。
    pub n_s: u32,
    /// 基底瓦片在 `substrates` 数组中的索引或 `NONE_TILE`。
    pub sub_idx: u32,
    /// 是否休眠（1 = 休眠跳过，0 = 活跃）。
    pub sleeping: u32,
}

impl TileMetaGpu {
    fn push_le_bytes(self, dst: &mut Vec<u8>) {
        for v in [
            self.color,
            self.n_w,
            self.n_e,
            self.n_n,
            self.n_s,
            self.sub_idx,
            self.sleeping,
            0u32,
        ] {
            dst.extend_from_slice(&v.to_le_bytes());
        }
    }
}

/// 单个颜料槽位的流体输运与沉降/再悬浮物理参数（32B）。
#[derive(Debug, Clone, Copy, Default)]
pub struct SlotSpecGpu {
    /// 槽位是否激活（1 = 有颜料，0 = 空槽）。
    pub active: u32,
    /// 表层水迁移率。
    pub mobility_surf: f32,
    /// 孔隙毛细水迁移率。
    pub mobility_pore: f32,
    /// 沉降速率常数（1/s）。
    pub settling_rate_s: f32,
    /// 纸纹谷底聚集亲和度。
    pub valley_affinity: f32,
    /// 纤维染色固着亲和度。
    pub staining_affinity: f32,
    /// 剪切再悬浮临界应力（Pa）。
    pub tau_crit_pa: f32,
}

impl SlotSpecGpu {
    fn push_le_bytes(self, dst: &mut Vec<u8>) {
        dst.extend_from_slice(&self.active.to_le_bytes());
        for v in [
            self.mobility_surf,
            self.mobility_pore,
            self.settling_rate_s,
            self.valley_affinity,
            self.staining_affinity,
            self.tau_crit_pa,
            0.0f32,
        ] {
            dst.extend_from_slice(&v.to_le_bytes());
        }
    }
}

/// 单像素 Ping-Pong 流体场（32B：`water` + `cmob`）。
#[derive(Debug, Clone, Copy, Default)]
pub struct FluidPingGpu {
    /// `[h_surf, u_x, u_y, theta_cap]`。
    pub water: [f32; 4],
    /// 4 槽移动颜料质量 `c_mobile`。
    pub cmob: [f32; 4],
}

impl FluidPingGpu {
    fn push_le_bytes(self, dst: &mut Vec<u8>) {
        for v in self.water {
            dst.extend_from_slice(&v.to_le_bytes());
        }
        for v in self.cmob {
            dst.extend_from_slice(&v.to_le_bytes());
        }
    }

    fn from_le_chunk(chunk: &[u8]) -> Self {
        let f = |i: usize| {
            f32::from_le_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ])
        };
        Self {
            water: [f(0), f(1), f(2), f(3)],
            cmob: [f(4), f(5), f(6), f(7)],
        }
    }
}

/// 单像素就地演化状态（32B：`cpin` + `aux`）。
#[derive(Debug, Clone, Copy, Default)]
pub struct PixelStateIoGpu {
    /// 4 槽固着颜料质量 `c_pinned`。
    pub cpin: [f32; 4],
    /// `[theta_max_hist, pore_clog, wet_age_ds, active_flag]`。
    pub aux: [f32; 4],
}

impl PixelStateIoGpu {
    fn push_le_bytes(self, dst: &mut Vec<u8>) {
        for v in self.cpin {
            dst.extend_from_slice(&v.to_le_bytes());
        }
        for v in self.aux {
            dst.extend_from_slice(&v.to_le_bytes());
        }
    }

    fn from_le_chunk(chunk: &[u8]) -> Self {
        let f = |i: usize| {
            f32::from_le_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ])
        };
        Self {
            cpin: [f(0), f(1), f(2), f(3)],
            aux: [f(4), f(5), f(6), f(7)],
        }
    }
}

/// 8 波段 Kubelka-Munk 槽位光学系数（64B：`K[8]` + `S[8]`）。
#[derive(Debug, Clone, Copy, Default)]
pub struct KmSlotOpticsGpu {
    /// 0..3 波段吸收系数 `K`。
    pub k_lo: [f32; 4],
    /// 4..7 波段吸收系数 `K`。
    pub k_hi: [f32; 4],
    /// 0..3 波段散射系数 `S`。
    pub s_lo: [f32; 4],
    /// 4..7 波段散射系数 `S`。
    pub s_hi: [f32; 4],
}

impl KmSlotOpticsGpu {
    fn push_le_bytes(self, dst: &mut Vec<u8>) {
        for arr in [self.k_lo, self.k_hi, self.s_lo, self.s_hi] {
            for v in arr {
                dst.extend_from_slice(&v.to_le_bytes());
            }
        }
    }
}

/// 8 波段 KM 渲染 / 透明增量导出参数（32B）。
#[derive(Debug, Clone, Copy)]
pub struct KmRenderParamsGpu {
    /// 渲染矩形宽度（像素）。
    pub width: u32,
    /// 渲染矩形高度（像素）。
    pub height: u32,
    /// 模式：0 = 不透明 sRGB 合成，1 = 透明增量 RGBA8 导出。
    pub mode: u32,
    /// 透明增量模式是否使用不透明矿物 SourceOver（0 = ink_multiply，1 = SourceOver）。
    pub opaque_mineral_mode: u32,
    /// 纸基线性 sRGB R。
    pub paper_lin_r: f32,
    /// 纸基线性 sRGB G。
    pub paper_lin_g: f32,
    /// 纸基线性 sRGB B。
    pub paper_lin_b: f32,
}

impl KmRenderParamsGpu {
    fn to_le_bytes(self) -> [u8; 32] {
        let mut out = [0u8; 32];
        out[0..4].copy_from_slice(&self.width.to_le_bytes());
        out[4..8].copy_from_slice(&self.height.to_le_bytes());
        out[8..12].copy_from_slice(&self.mode.to_le_bytes());
        out[12..16].copy_from_slice(&self.opaque_mineral_mode.to_le_bytes());
        out[16..20].copy_from_slice(&self.paper_lin_r.to_le_bytes());
        out[20..24].copy_from_slice(&self.paper_lin_g.to_le_bytes());
        out[24..28].copy_from_slice(&self.paper_lin_b.to_le_bytes());
        out
    }
}

/// 单像素 KM8 渲染输入（80B，16B 对齐）。
#[derive(Debug, Clone, Copy, Default)]
pub struct PixelOpticalInputGpu {
    /// 干底/纸基 0..3 波段反射率。
    pub r_bg_lo: [f32; 4],
    /// 干底/纸基 4..7 波段反射率。
    pub r_bg_hi: [f32; 4],
    /// 4 槽湿颜料总质量 `c_mobile + c_pinned`。
    pub masses: [f32; 4],
    /// `[h_surf, theta_cap, glue_seal, slot_base_idx as f32]`。
    pub wet_aux: [f32; 4],
    /// 笔触前线性 sRGB（`mode == 1` 时有效，第 4 分量保留为 0）。
    pub old_lin: [f32; 4],
}

impl PixelOpticalInputGpu {
    fn push_le_bytes(self, dst: &mut Vec<u8>) {
        for arr in [
            self.r_bg_lo,
            self.r_bg_hi,
            self.masses,
            self.wet_aux,
            self.old_lin,
        ] {
            for v in arr {
                dst.extend_from_slice(&v.to_le_bytes());
            }
        }
    }
}

/// 批量固着层烘焙参数（16B）。
#[derive(Debug, Clone, Copy)]
pub struct FixtureBakeParamsGpu {
    /// 瓦片总数。
    pub tile_count: u32,
    /// 亚像素覆盖率标度系数（默认 `3.2`）。
    pub micro_cov_scale: f32,
}

impl FixtureBakeParamsGpu {
    fn to_le_bytes(self) -> [u8; 16] {
        let mut out = [0u8; 16];
        out[0..4].copy_from_slice(&self.tile_count.to_le_bytes());
        out[4..8].copy_from_slice(&self.micro_cov_scale.to_le_bytes());
        out
    }
}

/// 光谱引擎 GPU 计算运行时，封装 4 条 WebGPU Compute Pipeline。
pub struct SpectralGpuEngine {
    device: wgpu::Device,
    queue: wgpu::Queue,
    substrate_pipeline: wgpu::ComputePipeline,
    pme_pipeline: wgpu::ComputePipeline,
    km8_pipeline: wgpu::ComputePipeline,
    snapshot_pipeline: wgpu::ComputePipeline,
    fixture_pipeline: wgpu::ComputePipeline,
    buffer_pool: std::sync::Mutex<Vec<(u64, u32, wgpu::Buffer)>>,
    readback_pool: std::sync::Mutex<Option<(u64, wgpu::Buffer)>>,
    upload_scratch: std::sync::Mutex<Vec<u8>>,
    adapter_note: String,
    device_class: DeviceClass,
}

impl SpectralGpuEngine {
    /// 同步初始化光谱 GPU 引擎（默认拒绝软件 CPU 适配器，除非设置 `YANSHI_GPU_ALLOW_SOFTWARE=1`）。
    pub fn new() -> Result<Self, String> {
        Self::new_with_options(allow_software_from_env())
    }

    /// 同步初始化光谱 GPU 引擎，可显式指定是否允许软件渲染器（如 Mesa Lavapipe，供测试/CI 验证）。
    pub fn new_with_options(allow_software: bool) -> Result<Self, String> {
        if !supports_sync_init() {
            return Err(
                "sync_init_unsupported_on_wasm32：wasm32 请使用 SpectralGpuEngine::new_async 或回退 CPU"
                    .to_owned(),
            );
        }
        block_on(Self::new_async(allow_software))
    }

    /// 异步初始化光谱 GPU 引擎（Native 与 wasm32/WebGPU 通用）。
    pub async fn new_async(allow_software: bool) -> Result<Self, String> {
        let shared = crate::shared_device::acquire_shared_device(allow_software).await?;
        let device = shared.device;
        let queue = shared.queue;
        let device_class = shared.device_class;
        let adapter_note = format!("spectral-gpu:{}", shared.adapter_info);

        let make_pipeline = |label: &str, wgsl: &str| {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(wgsl.into()),
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: None,
                module: &shader,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            })
        };

        let substrate_pipeline = make_pipeline("spectral-substrate-bake", SHADER_SUBSTRATE_BAKE);
        let pme_pipeline = make_pipeline("spectral-pme-fluid", SHADER_PME_FLUID);
        let km8_pipeline = make_pipeline("spectral-km8-render", SHADER_KM8_RENDER);
        let snapshot_pipeline = make_pipeline("spectral-km8-snapshot", SHADER_KM8_SNAPSHOT);
        let fixture_pipeline = make_pipeline("spectral-fixture-bake", SHADER_FIXTURE_BAKE);

        Ok(Self {
            device,
            queue,
            substrate_pipeline,
            pme_pipeline,
            km8_pipeline,
            snapshot_pipeline,
            fixture_pipeline,
            buffer_pool: std::sync::Mutex::new(Vec::new()),
            readback_pool: std::sync::Mutex::new(None),
            upload_scratch: std::sync::Mutex::new(Vec::new()),
            adapter_note,
            device_class,
        })
    }

    /// 返回当前 GPU 适配器描述信息。
    #[must_use]
    pub fn adapter_note(&self) -> &str {
        &self.adapter_note
    }

    /// 返回当前 GPU 适配器等级。
    #[must_use]
    pub fn device_class(&self) -> DeviceClass {
        self.device_class
    }

    /// 判断是否为硬件加速设备（排除软件 CPU 渲染器）。
    #[must_use]
    pub fn is_hardware_accelerated(&self) -> bool {
        !matches!(self.device_class, DeviceClass::Cpu)
    }

    const MAX_POOLED_BUFFERS: usize = 24;
    const MAX_POOL_BYTES: u64 = 256 * 1024 * 1024;

    fn acquire_buffer(
        &self,
        label: &str,
        size_bytes: u64,
        usage: wgpu::BufferUsages,
    ) -> wgpu::Buffer {
        let want = (size_bytes.max(16) + 15) & !15;
        let usage_bits = usage.bits();
        if let Ok(mut pool) = self.buffer_pool.lock() {
            if let Some(pos) = pool.iter().position(|(cap, u, _)| {
                *u == usage_bits && *cap >= want && *cap <= want.saturating_mul(2)
            }) {
                return pool.swap_remove(pos).2;
            }
        }
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: want,
            usage,
            mapped_at_creation: false,
        })
    }

    fn release_buffer(&self, buf: wgpu::Buffer, usage: wgpu::BufferUsages) {
        let size = buf.size();
        if let Ok(mut pool) = self.buffer_pool.lock() {
            let total: u64 = pool.iter().map(|(c, _, _)| *c).sum();
            if pool.len() < Self::MAX_POOLED_BUFFERS
                && total.saturating_add(size) <= Self::MAX_POOL_BYTES
            {
                pool.push((size, usage.bits(), buf));
            }
        }
    }

    fn create_buffer_with_bytes(
        &self,
        label: &str,
        bytes: &[u8],
        usage: wgpu::BufferUsages,
    ) -> wgpu::Buffer {
        let t0 = std::time::Instant::now();
        let padded_len = (bytes.len().max(16) + 15) & !15;
        let full_usage = usage | wgpu::BufferUsages::COPY_DST;
        let buf = self.acquire_buffer(label, padded_len as u64, full_usage);
        if !bytes.is_empty() {
            if bytes.len() == padded_len {
                self.queue.write_buffer(&buf, 0, bytes);
            } else {
                let mut padded = vec![0u8; padded_len];
                padded[..bytes.len()].copy_from_slice(bytes);
                self.queue.write_buffer(&buf, 0, &padded);
            }
        }
        SPEC_UPLOAD_NS.store(
            t0.elapsed().as_nanos() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        buf
    }

    fn upload_buffer_with<F: FnOnce(&mut Vec<u8>)>(
        &self,
        label: &str,
        usage: wgpu::BufferUsages,
        cap_hint: usize,
        fill: F,
    ) -> wgpu::Buffer {
        let mut scratch = self
            .upload_scratch
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default();
        scratch.clear();
        if scratch.capacity() < cap_hint {
            scratch.reserve(cap_hint - scratch.len());
        }
        fill(&mut scratch);
        let buf = self.create_buffer_with_bytes(label, &scratch, usage);
        if scratch.capacity() <= 64 * 1024 * 1024 {
            if let Ok(mut g) = self.upload_scratch.lock() {
                *g = scratch;
            }
        }
        buf
    }

    fn acquire_staging(&self, copy_len: u64) -> wgpu::Buffer {
        let mut slot = self.readback_pool.lock().ok();
        let reused = slot
            .as_mut()
            .and_then(|opt| opt.take())
            .filter(|(cap, _)| *cap >= copy_len);
        match reused {
            Some((_, b)) => b,
            None => self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("spectral-readback"),
                size: copy_len.next_power_of_two().max(4096),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
        }
    }

    fn submit_and_readback_with<T, F: FnOnce(&[u8]) -> T>(
        &self,
        enc: wgpu::CommandEncoder,
        staging: wgpu::Buffer,
        byte_len: usize,
        copy_len: u64,
        decode: F,
    ) -> Result<T, String> {
        let t_sub = std::time::Instant::now();
        self.queue.submit(Some(enc.finish()));
        SPEC_SUBMIT_NS.store(
            t_sub.elapsed().as_nanos() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );

        let t0 = std::time::Instant::now();
        let slice = staging.slice(..copy_len);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = self.device.poll(wgpu::PollType::Wait);
        let result = match rx.recv_timeout(std::time::Duration::from_secs(30)) {
            Ok(Ok(())) => {
                let data = slice.get_mapped_range();
                let val = decode(&data[..byte_len]);
                drop(data);
                staging.unmap();
                Ok(val)
            }
            Ok(Err(e)) => Err(format!("gpu_map_error:{e:?}")),
            Err(e) => Err(format!("gpu_readback_timeout:{e:?}")),
        };
        if result.is_ok() {
            if let Ok(mut slot) = self.readback_pool.lock() {
                *slot = Some((staging.size(), staging));
            }
        }
        SPEC_READBACK_NS.store(
            t0.elapsed().as_nanos() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        SPEC_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        result
    }

    /// 1. 批量烘焙 64×64 基底纤维张量瓦片，返回每瓦片 4096 个打包 `u32`。
    pub fn bake_substrate_tiles(
        &self,
        params: SubstrateBakeParamsGpu,
        origins: &[TileOriginGpu],
        fibers: &[FiberGpu],
    ) -> Result<Vec<u32>, String> {
        if origins.is_empty() {
            return Ok(Vec::new());
        }
        let tile_count = origins.len() as u32;
        let mut p = params;
        p.tile_count = tile_count;
        p.fiber_count = fibers.len() as u32;

        let u_buf = self.create_buffer_with_bytes(
            "sub-params",
            &p.to_le_bytes(),
            wgpu::BufferUsages::UNIFORM,
        );

        let origin_buf = self.upload_buffer_with(
            "sub-origins",
            wgpu::BufferUsages::STORAGE,
            origins.len() * 16,
            |buf| {
                for o in origins {
                    o.push_le_bytes(buf);
                }
            },
        );
        let fiber_buf = self.upload_buffer_with(
            "sub-fibers",
            wgpu::BufferUsages::STORAGE,
            fibers.len().max(1) * 48,
            |buf| {
                if fibers.is_empty() {
                    buf.resize(48, 0);
                } else {
                    for f in fibers {
                        f.push_le_bytes(buf);
                    }
                }
            },
        );

        let out_u32_len = origins.len() * 4096;
        let out_bytes_len = out_u32_len * 4;
        let u_usage = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;
        let s_usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let out_usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
        let out_buf = self.acquire_buffer("sub-out", out_bytes_len as u64, out_usage);

        let bg_layout = self.substrate_pipeline.get_bind_group_layout(0);
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sub-bg"),
            layout: &bg_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: u_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: origin_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: fiber_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: out_buf.as_entire_binding(),
                },
            ],
        });

        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("sub-enc"),
            });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("sub-pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.substrate_pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(8, 8, tile_count);
        }
        let copy_len = ((out_bytes_len + 3) & !3) as u64;
        let staging = self.acquire_staging(copy_len);
        enc.copy_buffer_to_buffer(&out_buf, 0, &staging, 0, copy_len);

        let res = self.submit_and_readback_with(enc, staging, out_bytes_len, copy_len, |raw| {
            let mut out = Vec::with_capacity(out_u32_len);
            for c in raw.chunks_exact(4) {
                out.push(u32::from_le_bytes([c[0], c[1], c[2], c[3]]));
            }
            out
        });
        self.release_buffer(u_buf, u_usage);
        self.release_buffer(origin_buf, s_usage);
        self.release_buffer(fiber_buf, s_usage);
        self.release_buffer(out_buf, out_usage);
        res
    }

    /// 2. 4 色确定性 PME 双相流体多步 GPU 驻留演进（单次提交 `steps * 4` 个色阶 pass，零中间回读）。
    #[allow(clippy::too_many_arguments)]
    pub fn step_pme_fluid(
        &self,
        base_uniforms: FluidStepUniformsGpu,
        steps: usize,
        metas: &[TileMetaGpu],
        slot_specs: &[SlotSpecGpu],
        substrates: &[u32],
        fluid_in: &[FluidPingGpu],
        state_io: &[PixelStateIoGpu],
    ) -> Result<(Vec<FluidPingGpu>, Vec<PixelStateIoGpu>), String> {
        let tile_count = metas.len();
        if tile_count == 0 || steps == 0 {
            return Ok((fluid_in.to_vec(), state_io.to_vec()));
        }
        let total_px = tile_count * 4096;
        if fluid_in.len() != total_px
            || state_io.len() != total_px
            || slot_specs.len() != tile_count * 4
        {
            return Err("pme_input_length_mismatch".to_owned());
        }

        let u_usage = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;
        let s_usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let rw_usage = wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST;

        let mut u = base_uniforms;
        u.active_tile_count = tile_count as u32;
        u.color_pass_id = 0;
        let u_buf =
            self.create_buffer_with_bytes("pme-u", &u.to_le_bytes(), wgpu::BufferUsages::UNIFORM);

        let meta_buf = self.upload_buffer_with(
            "pme-metas",
            wgpu::BufferUsages::STORAGE,
            tile_count * 32,
            |buf| {
                for m in metas {
                    m.push_le_bytes(buf);
                }
            },
        );
        let spec_buf = self.upload_buffer_with(
            "pme-specs",
            wgpu::BufferUsages::STORAGE,
            slot_specs.len() * 32,
            |buf| {
                for s in slot_specs {
                    s.push_le_bytes(buf);
                }
            },
        );
        let sub_buf = self.upload_buffer_with(
            "pme-subs",
            wgpu::BufferUsages::STORAGE,
            substrates.len().max(1) * 4,
            |buf| {
                if substrates.is_empty() {
                    buf.resize(16, 0);
                } else {
                    for &v in substrates {
                        buf.extend_from_slice(&v.to_le_bytes());
                    }
                }
            },
        );
        let fluid_byte_len = total_px * 32;
        let fluid_a = self.upload_buffer_with(
            "pme-fluid-a",
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            fluid_byte_len,
            |buf| {
                for p in fluid_in {
                    p.push_le_bytes(buf);
                }
            },
        );
        let fluid_b = self.acquire_buffer("pme-fluid-b", fluid_byte_len as u64, rw_usage);
        let state_buf = self.upload_buffer_with(
            "pme-state",
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            total_px * 32,
            |buf| {
                for s in state_io {
                    s.push_le_bytes(buf);
                }
            },
        );

        let bg_layout = self.pme_pipeline.get_bind_group_layout(0);
        let make_bg = |in_buf: &wgpu::Buffer, out_buf: &wgpu::Buffer| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("pme-bg"),
                layout: &bg_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: u_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: meta_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: spec_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: sub_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: in_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: out_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: state_buf.as_entire_binding(),
                    },
                ],
            })
        };
        let bg_a_to_b = make_bg(&fluid_a, &fluid_b);
        let bg_b_to_a = make_bg(&fluid_b, &fluid_a);

        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("pme-enc"),
            });
        // 双缓冲严格对称有限体积通量：每步仅 1 次 Dispatch（无需 4 色串行，4x 提速且跨瓦片严格守恒）
        let mut read_from_a = true;
        for _step in 0..steps {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("pme-pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pme_pipeline);
            if read_from_a {
                pass.set_bind_group(0, &bg_a_to_b, &[]);
            } else {
                pass.set_bind_group(0, &bg_b_to_a, &[]);
            }
            pass.dispatch_workgroups(8, 8, tile_count as u32);
            read_from_a = !read_from_a;
        }
        let final_fluid_buf = if read_from_a { &fluid_a } else { &fluid_b };
        let half_bytes = total_px * 32;
        let total_bytes = half_bytes * 2;
        let copy_len = total_bytes as u64;
        let staging = self.acquire_staging(copy_len);
        // 单次提交合并多步 Compute + 双输出回读拷贝，消除 2 次多余 queue.submit 与第 2 次 poll 等待
        enc.copy_buffer_to_buffer(final_fluid_buf, 0, &staging, 0, half_bytes as u64);
        enc.copy_buffer_to_buffer(
            &state_buf,
            0,
            &staging,
            half_bytes as u64,
            half_bytes as u64,
        );

        let res = self.submit_and_readback_with(enc, staging, total_bytes, copy_len, |raw| {
            let (fluid_raw, state_raw) = raw.split_at(half_bytes);
            let mut fluid_out = Vec::with_capacity(total_px);
            for c in fluid_raw.chunks_exact(32) {
                fluid_out.push(FluidPingGpu::from_le_chunk(c));
            }
            let mut state_out = Vec::with_capacity(total_px);
            for c in state_raw.chunks_exact(32) {
                state_out.push(PixelStateIoGpu::from_le_chunk(c));
            }
            (fluid_out, state_out)
        });
        self.release_buffer(u_buf, u_usage);
        self.release_buffer(meta_buf, s_usage);
        self.release_buffer(spec_buf, s_usage);
        self.release_buffer(sub_buf, s_usage);
        self.release_buffer(fluid_a, rw_usage);
        self.release_buffer(fluid_b, rw_usage);
        self.release_buffer(state_buf, rw_usage);
        res
    }

    /// 2b. 创建显存驻留 PME 流体演进会话（一次上传，跨多批次连续推进，按需回读）。
    pub fn begin_pme_session(
        &self,
        base_uniforms: FluidStepUniformsGpu,
        metas: &[TileMetaGpu],
        slot_specs: &[SlotSpecGpu],
        substrates: &[u32],
        fluid_in: &[FluidPingGpu],
        state_io: &[PixelStateIoGpu],
    ) -> Result<PmeResidentSession<'_>, String> {
        let tile_count = metas.len();
        if tile_count == 0 {
            return Err("pme_empty_tiles".to_owned());
        }
        let total_px = tile_count * 4096;
        if fluid_in.len() != total_px
            || state_io.len() != total_px
            || slot_specs.len() != tile_count * 4
        {
            return Err("pme_input_length_mismatch".to_owned());
        }

        let rw_usage = wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST;

        let mut u = base_uniforms;
        u.active_tile_count = tile_count as u32;
        u.color_pass_id = 0;
        let u_buf = self.create_buffer_with_bytes(
            "pme-session-u",
            &u.to_le_bytes(),
            wgpu::BufferUsages::UNIFORM,
        );
        let meta_buf = self.upload_buffer_with(
            "pme-session-metas",
            wgpu::BufferUsages::STORAGE,
            tile_count * 32,
            |buf| {
                for m in metas {
                    m.push_le_bytes(buf);
                }
            },
        );
        let spec_buf = self.upload_buffer_with(
            "pme-session-specs",
            wgpu::BufferUsages::STORAGE,
            slot_specs.len() * 32,
            |buf| {
                for s in slot_specs {
                    s.push_le_bytes(buf);
                }
            },
        );
        let sub_buf = self.upload_buffer_with(
            "pme-session-subs",
            wgpu::BufferUsages::STORAGE,
            substrates.len().max(1) * 4,
            |buf| {
                if substrates.is_empty() {
                    buf.resize(16, 0);
                } else {
                    for &v in substrates {
                        buf.extend_from_slice(&v.to_le_bytes());
                    }
                }
            },
        );
        let fluid_byte_len = total_px * 32;
        let fluid_a = self.upload_buffer_with(
            "pme-session-fluid-a",
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            fluid_byte_len,
            |buf| {
                for p in fluid_in {
                    p.push_le_bytes(buf);
                }
            },
        );
        let fluid_b = self.acquire_buffer("pme-session-fluid-b", fluid_byte_len as u64, rw_usage);
        let state_buf = self.upload_buffer_with(
            "pme-session-state",
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            total_px * 32,
            |buf| {
                for s in state_io {
                    s.push_le_bytes(buf);
                }
            },
        );

        let bg_layout = self.pme_pipeline.get_bind_group_layout(0);
        let make_bg = |in_buf: &wgpu::Buffer, out_buf: &wgpu::Buffer| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("pme-session-bg"),
                layout: &bg_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: u_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: meta_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: spec_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: sub_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: in_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: out_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: state_buf.as_entire_binding(),
                    },
                ],
            })
        };
        let bg_a_to_b = make_bg(&fluid_a, &fluid_b);
        let bg_b_to_a = make_bg(&fluid_b, &fluid_a);

        Ok(PmeResidentSession {
            engine: self,
            tile_count,
            total_px,
            u_buf: Some(u_buf),
            meta_buf: Some(meta_buf),
            spec_buf: Some(spec_buf),
            sub_buf: Some(sub_buf),
            fluid_a: Some(fluid_a),
            fluid_b: Some(fluid_b),
            state_buf: Some(state_buf),
            bg_a_to_b,
            bg_b_to_a,
            read_from_a: true,
            total_steps: 0,
        })
    }

    /// 3. 8 波段 Kubelka-Munk + Saunderson 渲染或透明增量 RGBA8 导出。
    pub fn render_km8(
        &self,
        params: KmRenderParamsGpu,
        slot_optics: &[KmSlotOpticsGpu],
        pixels_in: &[PixelOpticalInputGpu],
    ) -> Result<Vec<u8>, String> {
        let total_px = (params.width as usize) * (params.height as usize);
        if total_px == 0 {
            return Ok(Vec::new());
        }
        if pixels_in.len() != total_px {
            return Err("km8_pixels_length_mismatch".to_owned());
        }

        let u_buf = self.create_buffer_with_bytes(
            "km8-params",
            &params.to_le_bytes(),
            wgpu::BufferUsages::UNIFORM,
        );

        let opt_buf = self.upload_buffer_with(
            "km8-optics",
            wgpu::BufferUsages::STORAGE,
            slot_optics.len().max(1) * 64,
            |buf| {
                if slot_optics.is_empty() {
                    buf.resize(64, 0);
                } else {
                    for o in slot_optics {
                        o.push_le_bytes(buf);
                    }
                }
            },
        );
        let px_buf = self.upload_buffer_with(
            "km8-pixels",
            wgpu::BufferUsages::STORAGE,
            total_px * 80,
            |buf| {
                for p in pixels_in {
                    p.push_le_bytes(buf);
                }
            },
        );

        let out_bytes_len = total_px * 4;
        let out_buf = self.acquire_buffer(
            "km8-rgba-out",
            out_bytes_len as u64,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        );

        let bg_layout = self.km8_pipeline.get_bind_group_layout(0);
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("km8-bg"),
            layout: &bg_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: u_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: opt_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: px_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: out_buf.as_entire_binding(),
                },
            ],
        });

        let wg_x = params.width.div_ceil(8);
        let wg_y = params.height.div_ceil(8);
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("km8-enc"),
            });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("km8-pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.km8_pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(wg_x, wg_y, 1);
        }
        let copy_len = ((out_bytes_len + 3) & !3) as u64;
        let staging = self.acquire_staging(copy_len);
        enc.copy_buffer_to_buffer(&out_buf, 0, &staging, 0, copy_len);

        let res = self
            .submit_and_readback_with(enc, staging, out_bytes_len, copy_len, |raw| raw.to_vec());
        self.release_buffer(
            u_buf,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        self.release_buffer(
            opt_buf,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        self.release_buffer(
            px_buf,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        self.release_buffer(
            out_buf,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        );
        res
    }

    /// 5. 8 波段 Kubelka-Munk + Saunderson 线性 sRGB 快照（`snapshot_rect_linear_srgb`）。
    pub fn snapshot_km8_linear_rgb(
        &self,
        params: KmRenderParamsGpu,
        slot_optics: &[KmSlotOpticsGpu],
        pixels_in: &[PixelOpticalInputGpu],
    ) -> Result<Vec<[f32; 3]>, String> {
        let total_px = (params.width as usize) * (params.height as usize);
        if total_px == 0 {
            return Ok(Vec::new());
        }
        if pixels_in.len() != total_px {
            return Err("km8_snapshot_pixels_length_mismatch".to_owned());
        }

        let u_usage = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;
        let s_usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let out_usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;

        let u_buf = self.create_buffer_with_bytes(
            "km8-snap-params",
            &params.to_le_bytes(),
            wgpu::BufferUsages::UNIFORM,
        );

        let opt_buf = self.upload_buffer_with(
            "km8-snap-optics",
            wgpu::BufferUsages::STORAGE,
            slot_optics.len().max(1) * 64,
            |buf| {
                if slot_optics.is_empty() {
                    buf.resize(64, 0);
                } else {
                    for o in slot_optics {
                        o.push_le_bytes(buf);
                    }
                }
            },
        );
        let px_buf = self.upload_buffer_with(
            "km8-snap-pixels",
            wgpu::BufferUsages::STORAGE,
            total_px * 80,
            |buf| {
                for p in pixels_in {
                    p.push_le_bytes(buf);
                }
            },
        );

        let out_bytes_len = total_px * 16;
        let out_buf = self.acquire_buffer("km8-snap-out", out_bytes_len as u64, out_usage);

        let bg_layout = self.snapshot_pipeline.get_bind_group_layout(0);
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("km8-snap-bg"),
            layout: &bg_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: u_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: opt_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: px_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: out_buf.as_entire_binding(),
                },
            ],
        });

        let wg_x = params.width.div_ceil(8);
        let wg_y = params.height.div_ceil(8);
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("km8-snap-enc"),
            });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("km8-snap-pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.snapshot_pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(wg_x, wg_y, 1);
        }
        let copy_len = ((out_bytes_len + 3) & !3) as u64;
        let staging = self.acquire_staging(copy_len);
        enc.copy_buffer_to_buffer(&out_buf, 0, &staging, 0, copy_len);

        let res = self.submit_and_readback_with(enc, staging, out_bytes_len, copy_len, |raw| {
            let mut out = Vec::with_capacity(total_px);
            for c in raw.chunks_exact(16) {
                let f = |i: usize| {
                    f32::from_le_bytes([c[i * 4], c[i * 4 + 1], c[i * 4 + 2], c[i * 4 + 3]])
                };
                out.push([f(0), f(1), f(2)]);
            }
            out
        });
        self.release_buffer(u_buf, u_usage);
        self.release_buffer(opt_buf, s_usage);
        self.release_buffer(px_buf, s_usage);
        self.release_buffer(out_buf, out_usage);
        res
    }

    /// 4. 批量固着层 8 波段 Kubelka-Munk 烘焙（`dry_all_to_fixture`）。
    #[allow(clippy::type_complexity)]
    pub fn bake_fixtures(
        &self,
        params: FixtureBakeParamsGpu,
        slot_optics: &[KmSlotOpticsGpu],
        masses_in: &[[f32; 4]],
        theta_hist_in: &[f32],
        spec_lo_in: &[[f32; 4]],
        spec_hi_in: &[[f32; 4]],
    ) -> Result<(Vec<[f32; 4]>, Vec<[f32; 4]>), String> {
        let tile_count = params.tile_count as usize;
        if tile_count == 0 {
            return Ok((Vec::new(), Vec::new()));
        }
        let total_px = tile_count * 4096;
        if masses_in.len() != total_px
            || theta_hist_in.len() != total_px
            || spec_lo_in.len() != total_px
            || spec_hi_in.len() != total_px
            || slot_optics.len() != tile_count * 4
        {
            return Err("fixture_bake_length_mismatch".to_owned());
        }

        let u_buf = self.create_buffer_with_bytes(
            "fix-params",
            &params.to_le_bytes(),
            wgpu::BufferUsages::UNIFORM,
        );

        let opt_buf = self.upload_buffer_with(
            "fix-optics",
            wgpu::BufferUsages::STORAGE,
            slot_optics.len() * 64,
            |buf| {
                for o in slot_optics {
                    o.push_le_bytes(buf);
                }
            },
        );
        let upload_vec4s =
            |label: &str, slice: &[[f32; 4]], usage: wgpu::BufferUsages| -> wgpu::Buffer {
                self.upload_buffer_with(label, usage, slice.len() * 16, |buf| {
                    for arr in slice {
                        for v in arr {
                            buf.extend_from_slice(&v.to_le_bytes());
                        }
                    }
                })
            };
        let masses_buf = upload_vec4s("fix-masses", masses_in, wgpu::BufferUsages::STORAGE);
        let hist_buf = self.upload_buffer_with(
            "fix-hist",
            wgpu::BufferUsages::STORAGE,
            theta_hist_in.len() * 4,
            |buf| {
                for &v in theta_hist_in {
                    buf.extend_from_slice(&v.to_le_bytes());
                }
            },
        );
        let lo_buf = upload_vec4s(
            "fix-lo",
            spec_lo_in,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        );
        let hi_buf = upload_vec4s(
            "fix-hi",
            spec_hi_in,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        );

        let bg_layout = self.fixture_pipeline.get_bind_group_layout(0);
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fix-bg"),
            layout: &bg_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: u_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: opt_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: masses_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: hist_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: lo_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: hi_buf.as_entire_binding(),
                },
            ],
        });

        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("fix-enc"),
            });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("fix-pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.fixture_pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(8, 8, params.tile_count);
        }
        let half_bytes = total_px * 16;
        let total_bytes = half_bytes * 2;
        let copy_len = total_bytes as u64;
        let staging = self.acquire_staging(copy_len);
        // 单次提交合并固着烘焙与 lo/hi 双通道回读拷贝
        enc.copy_buffer_to_buffer(&lo_buf, 0, &staging, 0, half_bytes as u64);
        enc.copy_buffer_to_buffer(&hi_buf, 0, &staging, half_bytes as u64, half_bytes as u64);

        let res = self.submit_and_readback_with(enc, staging, total_bytes, copy_len, |raw| {
            let (lo_raw, hi_raw) = raw.split_at(half_bytes);
            let unpack_vec4s = |slice: &[u8]| {
                let mut out = Vec::with_capacity(total_px);
                for c in slice.chunks_exact(16) {
                    let f = |i: usize| {
                        f32::from_le_bytes([c[i * 4], c[i * 4 + 1], c[i * 4 + 2], c[i * 4 + 3]])
                    };
                    out.push([f(0), f(1), f(2), f(3)]);
                }
                out
            };
            (unpack_vec4s(lo_raw), unpack_vec4s(hi_raw))
        });
        self.release_buffer(
            u_buf,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        self.release_buffer(
            opt_buf,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        self.release_buffer(
            masses_buf,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        self.release_buffer(
            hist_buf,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        self.release_buffer(
            lo_buf,
            wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
        );
        self.release_buffer(
            hi_buf,
            wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
        );
        res
    }
}

/// 显存驻留 PME 双相流体演进会话（跨多批次演进免去重复上传/回读）。
///
/// 适用场景：连续交互式渗流推演、动态调节蒸发/时间步参数的分阶段模拟。
/// 会话销毁时自动将全部显存缓冲归还至 [`SpectralGpuEngine`] 缓冲池。
pub struct PmeResidentSession<'a> {
    engine: &'a SpectralGpuEngine,
    tile_count: usize,
    total_px: usize,
    u_buf: Option<wgpu::Buffer>,
    meta_buf: Option<wgpu::Buffer>,
    spec_buf: Option<wgpu::Buffer>,
    sub_buf: Option<wgpu::Buffer>,
    fluid_a: Option<wgpu::Buffer>,
    fluid_b: Option<wgpu::Buffer>,
    state_buf: Option<wgpu::Buffer>,
    bg_a_to_b: wgpu::BindGroup,
    bg_b_to_a: wgpu::BindGroup,
    read_from_a: bool,
    total_steps: usize,
}

impl<'a> PmeResidentSession<'a> {
    /// 当前会话托管的活跃湿瓦片数。
    #[must_use]
    pub fn tile_count(&self) -> usize {
        self.tile_count
    }

    /// 累计已在显存中推进的 PME 流体步数。
    #[must_use]
    pub fn total_steps(&self) -> usize {
        self.total_steps
    }

    /// 在显存中继续推进 `steps` 步 PME 双相流体演进（零 CPU 回读）。
    ///
    /// 可选传入 `uniforms_override` 以在批次间动态更新物理参数（如时间步 `dt_s` 或蒸发开关）。
    pub fn step(
        &mut self,
        steps: usize,
        uniforms_override: Option<FluidStepUniformsGpu>,
    ) -> Result<(), String> {
        if steps == 0 {
            return Ok(());
        }
        if let Some(mut u) = uniforms_override {
            u.active_tile_count = self.tile_count as u32;
            u.color_pass_id = 0;
            if let Some(ref u_buf) = self.u_buf {
                self.engine.queue.write_buffer(u_buf, 0, &u.to_le_bytes());
            }
        }
        let mut enc = self
            .engine
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("pme-session-step-enc"),
            });
        for _ in 0..steps {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("pme-session-pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.engine.pme_pipeline);
            if self.read_from_a {
                pass.set_bind_group(0, &self.bg_a_to_b, &[]);
            } else {
                pass.set_bind_group(0, &self.bg_b_to_a, &[]);
            }
            pass.dispatch_workgroups(8, 8, self.tile_count as u32);
            self.read_from_a = !self.read_from_a;
        }
        self.engine.queue.submit(Some(enc.finish()));
        self.total_steps += steps;
        Ok(())
    }

    /// 将当前显存中的最新流体场与固着颜料状态合并回读到 CPU（会话仍可继续推进）。
    pub fn readback(&self) -> Result<(Vec<FluidPingGpu>, Vec<PixelStateIoGpu>), String> {
        let final_fluid_buf = if self.read_from_a {
            self.fluid_a.as_ref()
        } else {
            self.fluid_b.as_ref()
        }
        .ok_or_else(|| "pme_session_buffer_missing".to_owned())?;
        let state_buf = self
            .state_buf
            .as_ref()
            .ok_or_else(|| "pme_session_state_missing".to_owned())?;

        let half_bytes = self.total_px * 32;
        let total_bytes = half_bytes * 2;
        let copy_len = total_bytes as u64;
        let staging = self.engine.acquire_staging(copy_len);
        let mut enc = self
            .engine
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("pme-session-readback-enc"),
            });
        enc.copy_buffer_to_buffer(final_fluid_buf, 0, &staging, 0, half_bytes as u64);
        enc.copy_buffer_to_buffer(state_buf, 0, &staging, half_bytes as u64, half_bytes as u64);

        self.engine
            .submit_and_readback_with(enc, staging, total_bytes, copy_len, |raw| {
                let (fluid_raw, state_raw) = raw.split_at(half_bytes);
                let mut fluid_out = Vec::with_capacity(self.total_px);
                for c in fluid_raw.chunks_exact(32) {
                    fluid_out.push(FluidPingGpu::from_le_chunk(c));
                }
                let mut state_out = Vec::with_capacity(self.total_px);
                for c in state_raw.chunks_exact(32) {
                    state_out.push(PixelStateIoGpu::from_le_chunk(c));
                }
                (fluid_out, state_out)
            })
    }

    /// 回读最终流体与固着状态并结束会话，立即归还全部显存缓冲。
    pub fn finish(self) -> Result<(Vec<FluidPingGpu>, Vec<PixelStateIoGpu>), String> {
        self.readback()
    }
}

impl Drop for PmeResidentSession<'_> {
    fn drop(&mut self) {
        let u_usage = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;
        let s_usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let rw_usage = wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST;
        if let Some(b) = self.u_buf.take() {
            self.engine.release_buffer(b, u_usage);
        }
        if let Some(b) = self.meta_buf.take() {
            self.engine.release_buffer(b, s_usage);
        }
        if let Some(b) = self.spec_buf.take() {
            self.engine.release_buffer(b, s_usage);
        }
        if let Some(b) = self.sub_buf.take() {
            self.engine.release_buffer(b, s_usage);
        }
        if let Some(b) = self.fluid_a.take() {
            self.engine.release_buffer(b, rw_usage);
        }
        if let Some(b) = self.fluid_b.take() {
            self.engine.release_buffer(b, rw_usage);
        }
        if let Some(b) = self.state_buf.take() {
            self.engine.release_buffer(b, rw_usage);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spectral_gpu_all_four_pipelines_compile_and_execute() {
        let engine = match SpectralGpuEngine::new_with_options(true) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("无任何 GPU/软件 Vulkan 适配器，跳过着色器执行测试：{e}");
                return;
            }
        };
        eprintln!(
            "SpectralGpuEngine 初始化成功：{} (hw={})",
            engine.adapter_note(),
            engine.is_hardware_accelerated()
        );

        // 1. 测试基底烘焙（绢本模式，零纤维输入）
        let sub_out = engine
            .bake_substrate_tiles(
                SubstrateBakeParamsGpu {
                    dx_mm: 0.25,
                    screen_pitch_mm: 0.35,
                    anisotropy_ratio: 1.4,
                    is_silk_weave: 1,
                    tile_count: 1,
                    fiber_count: 0,
                },
                &[TileOriginGpu {
                    tx: 0,
                    ty: 0,
                    fiber_start: 0,
                    fiber_len: 0,
                }],
                &[],
            )
            .expect("bake_substrate_tiles 失败");
        assert_eq!(sub_out.len(), 4096);
        assert!(sub_out.iter().any(|&v| v != 0));

        // 2. 测试 4 色 PME 流体步进（1 个瓦片，4 步）
        let mut fluid_in = vec![FluidPingGpu::default(); 4096];
        fluid_in[32 * 64 + 32].water = [0.25, 0.0, 0.0, 0.6];
        fluid_in[32 * 64 + 32].cmob = [0.8, 0.0, 0.0, 0.0];
        let state_in = vec![PixelStateIoGpu::default(); 4096];
        let mut specs = [SlotSpecGpu::default(); 4];
        specs[0] = SlotSpecGpu {
            active: 1,
            mobility_surf: 0.9,
            mobility_pore: 0.4,
            settling_rate_s: 0.8,
            valley_affinity: 0.3,
            staining_affinity: 0.5,
            tau_crit_pa: 0.4,
        };
        let (fluid_out, state_out) = engine
            .step_pme_fluid(
                FluidStepUniformsGpu {
                    dt_s: 0.02,
                    dx_mm: 0.25,
                    inv_dx: 4.0,
                    inv_dx2: 16.0,
                    g_eff: 120.0,
                    nu_drag_0: 0.08,
                    h_cap_max_mm: 0.16,
                    d0_cap_mm2_s: 2.2,
                    pme_exponent_m: 2.4,
                    evap_base_mm_s: 0.002,
                    evap_rim_boost: 0.006,
                    hyst_kappa: 1.2,
                    active_tile_count: 1,
                    color_pass_id: 0,
                    sim_mode_flags: 0,
                    k_vert_mm_s: 1.8,
                },
                4,
                &[TileMetaGpu {
                    color: 0,
                    n_w: NONE_TILE,
                    n_e: NONE_TILE,
                    n_n: NONE_TILE,
                    n_s: NONE_TILE,
                    sub_idx: 0,
                    sleeping: 0,
                }],
                &specs,
                &sub_out,
                &fluid_in,
                &state_in,
            )
            .expect("step_pme_fluid 失败");
        assert_eq!(fluid_out.len(), 4096);
        assert_eq!(state_out.len(), 4096);
        // 中心水膜下渗且向邻格扩散，固着颜料增加
        assert!(fluid_out[32 * 64 + 32].water[0] < 0.25);
        assert!(fluid_out[32 * 64 + 33].water[3] > 0.0);
        assert!(state_out[32 * 64 + 32].cpin[0] > 0.0);

        // 3. 测试 KM8 渲染（8x8）
        let opt = KmSlotOpticsGpu {
            k_lo: [10.0; 4],
            k_hi: [10.0; 4],
            s_lo: [0.05; 4],
            s_hi: [0.05; 4],
        };
        let px_in = vec![
            PixelOpticalInputGpu {
                r_bg_lo: [0.88; 4],
                r_bg_hi: [0.92; 4],
                masses: [0.5, 0.0, 0.0, 0.0],
                wet_aux: [0.02, 0.4, 0.1, 0.0],
                old_lin: [0.85, 0.85, 0.85, 0.0],
            };
            64
        ];
        let rgba = engine
            .render_km8(
                KmRenderParamsGpu {
                    width: 8,
                    height: 8,
                    mode: 0,
                    opaque_mineral_mode: 0,
                    paper_lin_r: 0.9,
                    paper_lin_g: 0.9,
                    paper_lin_b: 0.85,
                },
                &[opt; 4],
                &px_in,
            )
            .expect("render_km8 失败");
        assert_eq!(rgba.len(), 64 * 4);
        assert_eq!(rgba[3], 255);
        assert!(rgba[0] < 80, "重墨渲染应明显变暗，实际 R={}", rgba[0]);

        // 4. 测试固着层烘焙（1 瓦片）
        let masses = vec![[0.6, 0.0, 0.0, 0.0]; 4096];
        let spec_lo = vec![[0.88; 4]; 4096];
        let spec_hi = vec![[0.92; 4]; 4096];
        let hist = vec![0.8f32; 4096];
        let (out_lo, out_hi) = engine
            .bake_fixtures(
                FixtureBakeParamsGpu {
                    tile_count: 1,
                    micro_cov_scale: 0.85,
                },
                &[opt; 4],
                &masses,
                &hist,
                &spec_lo,
                &spec_hi,
            )
            .expect("bake_fixtures 失败");
        assert_eq!(out_lo.len(), 4096);
        assert_eq!(out_hi.len(), 4096);
        assert!(out_lo[0][0] < 0.30, "固化重墨反射率应明显下降");
    }

    #[test]
    fn pme_resident_session_matches_oneshot_bit_identically() {
        let engine = match SpectralGpuEngine::new_with_options(true) {
            Ok(e) => e,
            Err(_) => return,
        };
        let sub_out = engine
            .bake_substrate_tiles(
                SubstrateBakeParamsGpu {
                    dx_mm: 0.25,
                    screen_pitch_mm: 0.35,
                    anisotropy_ratio: 1.4,
                    is_silk_weave: 1,
                    tile_count: 1,
                    fiber_count: 0,
                },
                &[TileOriginGpu {
                    tx: 0,
                    ty: 0,
                    fiber_start: 0,
                    fiber_len: 0,
                }],
                &[],
            )
            .expect("bake_substrate_tiles 失败");

        let mut fluid_in = vec![FluidPingGpu::default(); 4096];
        fluid_in[32 * 64 + 32].water = [0.25, 0.0, 0.0, 0.6];
        fluid_in[32 * 64 + 32].cmob = [0.8, 0.0, 0.0, 0.0];
        let state_in = vec![PixelStateIoGpu::default(); 4096];
        let mut specs = [SlotSpecGpu::default(); 4];
        specs[0] = SlotSpecGpu {
            active: 1,
            mobility_surf: 0.9,
            mobility_pore: 0.4,
            settling_rate_s: 0.8,
            valley_affinity: 0.3,
            staining_affinity: 0.5,
            tau_crit_pa: 0.4,
        };
        let metas = [TileMetaGpu {
            color: 0,
            n_w: NONE_TILE,
            n_e: NONE_TILE,
            n_n: NONE_TILE,
            n_s: NONE_TILE,
            sub_idx: 0,
            sleeping: 0,
        }];
        let u = FluidStepUniformsGpu {
            dt_s: 0.02,
            dx_mm: 0.25,
            inv_dx: 4.0,
            inv_dx2: 16.0,
            g_eff: 120.0,
            nu_drag_0: 0.08,
            h_cap_max_mm: 0.16,
            d0_cap_mm2_s: 2.2,
            pme_exponent_m: 2.4,
            evap_base_mm_s: 0.002,
            evap_rim_boost: 0.006,
            hyst_kappa: 1.2,
            active_tile_count: 1,
            color_pass_id: 0,
            sim_mode_flags: 0,
            k_vert_mm_s: 1.8,
        };

        let (ref_fluid, ref_state) = engine
            .step_pme_fluid(u, 12, &metas, &specs, &sub_out, &fluid_in, &state_in)
            .expect("oneshot step_pme_fluid");

        let mut sess = engine
            .begin_pme_session(u, &metas, &specs, &sub_out, &fluid_in, &state_in)
            .expect("begin_pme_session");
        assert_eq!(sess.tile_count(), 1);
        sess.step(5, None).expect("session step 5");
        sess.step(7, None).expect("session step 7");
        assert_eq!(sess.total_steps(), 12);
        let (sess_fluid, sess_state) = sess.finish().expect("session finish");

        assert_eq!(ref_fluid.len(), sess_fluid.len());
        assert_eq!(ref_state.len(), sess_state.len());
        for i in 0..ref_fluid.len() {
            for k in 0..4 {
                assert_eq!(
                    ref_fluid[i].water[k].to_bits(),
                    sess_fluid[i].water[k].to_bits(),
                    "water mismatch at px={i} ch={k}"
                );
                assert_eq!(
                    ref_fluid[i].cmob[k].to_bits(),
                    sess_fluid[i].cmob[k].to_bits(),
                    "cmob mismatch at px={i} ch={k}"
                );
                assert_eq!(
                    ref_state[i].cpin[k].to_bits(),
                    sess_state[i].cpin[k].to_bits(),
                    "cpin mismatch at px={i} ch={k}"
                );
                assert_eq!(
                    ref_state[i].aux[k].to_bits(),
                    sess_state[i].aux[k].to_bits(),
                    "aux mismatch at px={i} ch={k}"
                );
            }
        }
    }
}
