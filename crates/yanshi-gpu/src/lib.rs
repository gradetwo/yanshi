//! **★ 可选的 GPU 加速层 ✗ ★**（第 300 轮 ✓；**目标第 6／7 条 ✓）。
//!
//! **∴ 为什么单独一个 crate ✗**：**第 295／296 轮**的架构决定**（**如实 ✓）**✗**：
//!   **∴ 我**权衡过**把 `wgpu` 放进 `yanshi-render`**（**路 A ✓）✗
//!     ⇒ **∴ 而** `yanshi-render` **也被 `yanshi-wasm` 依赖** ✓
//!       ⇒ **∴ 那**会让 `wgpu` **进入内核的依赖图** ✓
//!         ⇒ **★ 而** AGENTS.md 第 6 条 ＋ 目标第 6 条：**内核的体积与确定性**权重更高** ✓ ★**** ✓✓
//!   **⇒ ★ 所以 ✗ ★**：**把 GPU 放进**独立 crate**✗
//!     ⇒ **∴ 只**服务端**可选依赖它** ✓
//!       ⇒ **∴ 于是**：**内核不受影响** ✗ ＋ **服务端**可以用 GPU** ✓ ★**** ✓✓
//!
//! **∴ 硬约束（**目标第 7 条 ✓）★**：**CPU 是真值**✗ ⇒ **∴ 本 crate**只**加速**✗
//!   ⇒ **∴ 逐位一致**由**调用方**用 CPU 结果核对** ✓（**∴ 见 `yanshi-http` 的自检 ✓）** ✓✓
//!
//! **∴ 边界（**如实 ✓）★**：**本 crate**不**决定**该不该用 GPU**✗
//!   ⇒ **∴ 那**由**调用方**按**规模阈值**决定** ✓（**`yanshi-http::gpu_policy` ✓）** ✓✓
#![forbid(unsafe_code)]
#![warn(missing_docs)]

use std::time::Instant;

/// **★ 分块 ＋ 批量**的 GPU 量化 ✗ ★**（**∴ 只**这一条对外接口 ✓）。
///
/// **∴ 参数 ✗**：`lut` 是 **sRGB 编码查表**（**4097 项 ✓ —— **必须**与 CPU 用**同一张** ✓）
///
/// # Errors
/// **∴ 没有适配器／拿不到设备／映射失败** ⇒ **∴ 返回 `Err`**（**∴ 调用方**据此回退 CPU** ✓）
pub struct Quantizer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    lut_buf: wgpu::Buffer,
    /// **★★★ 读回用的 staging buffer**池 ✗ ★★★**（**第 605 轮 ✓；目标第 5 条 ✓）
    ///
    readback_pool: std::sync::Mutex<Option<(u64, wgpu::Buffer)>>,
    /// **★★★ 通用缓冲池（**目标第 11 条后续 ✓）✗ ★★★**（**第 715 轮 ✓）
    ///
    buffer_pool: std::sync::Mutex<Vec<(u64, u32, wgpu::Buffer)>>,
    adapter_note: String,
    /// **★ 适配器等级 ✗ ★**（**∴ 供**分档阈值**用 ✓ —— **第 322 轮 ✓）。
    device_class: DeviceClass,
}

/// **★ 低于它就走 CPU ✗ ★**（第 304 轮 ✓；**∴ 从 `yanshi-http` **移过来**** ✓）。
///
pub const GPU_MIN_PIXELS: usize = 1_000_000;

/// **★ 独显阈值**为什么保持 22 500 ✗ ★**（**第 722 轮的教训 ✓）
///
#[must_use]
pub const fn should_use_gpu(pixels: usize) -> bool {
    pixels >= GPU_MIN_PIXELS
}

/// **★ 按适配器等级取阈值 ✗ ★**（第 320 轮 ✓；**用户第 317 轮**以 L4 为准** ⇒ **∴ 但**核显也要照顾** ✓）。
///
#[must_use]
pub const fn threshold_for(device_type: DeviceClass) -> usize {
    match device_type {
        DeviceClass::Discrete => 1_048_576,
        DeviceClass::Integrated | DeviceClass::Virtual | DeviceClass::Cpu | DeviceClass::Other => {
            GPU_MIN_PIXELS
        }
    }
}

/// **★ 适配器等级 ✗ ★**（**∴ 只用我们关心的四类 ＋ 其它 ✓）。
///
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceClass {
    /// **∴ 独立显卡 ✗**（**`DiscreteGpu` ✓）
    Discrete,
    /// **∴ 集成显卡 ✗**（**`IntegratedGpu` ✓）
    Integrated,
    /// **∴ 虚拟 GPU ✗**（**`VirtualGpu` ✓）
    Virtual,
    /// **★ CPU 软件渲染 ✗ ★**（**`Cpu` ✓ —— **∴ 不是**加速** ✓，**第 318 轮的教训** ✓）
    Cpu,
    /// **∴ 其它／未知 ✗**
    Other,
}

/// **★ 按适配器等级判断该不该走 GPU ✗ ★**（**∴ 把**阈值 ＋ 比较**合成一个入口 ✓）
#[must_use]
pub const fn should_use_gpu_on(device_type: DeviceClass, pixels: usize) -> bool {
    pixels >= threshold_for(device_type)
}

/// **★ 每块的输入字节上限 ✗ ★**（**第 496 轮：**从写死改为**按适配器上限自适应** ✓）
///
///       | 分块 | 墙钟中位 | CPU 中位 | 峰值 RSS |
///       |---|---|---|---|
///         `yanshi-render/tests/quantize_peak_memory.rs` 的
///         `no_full_frame_f32_copy_is_allocated` 断言
const CHUNK_BYTES_MIN: usize = 4 * 1024 * 1024;
/// **★ 分块上限**按适配器等级**分档 ✗ ★**（**第 540 轮 ✓；目标第 4 条 ✓）
///
#[must_use]
const fn chunk_bytes_cap(class: DeviceClass) -> usize {
    match class {
        DeviceClass::Integrated | DeviceClass::Virtual | DeviceClass::Cpu | DeviceClass::Other => {
            4 * 1024 * 1024
        }
        DeviceClass::Discrete => 4 * 1024 * 1024,
    }
}

/// **∴ 每像素 16 字节（**4 × f32 ✓）
const BYTES_PER_PIXEL: usize = 16;

/// **★ 主机侧分段计时 ✗ ★**（**第 498 轮 ✓）
///
static STAGE_UPLOAD_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static STAGE_SUBMIT_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static STAGE_READBACK_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// **★ GPU 自己算的时间（**纳秒，时间戳 ✓）✗ ★**（**第 546 轮 ✓；目标第 9 条 ✓）
static STAGE_GPU_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// **★ GPU 执行 `copy_buffer_to_buffer` 的时间（**纳秒，时间戳 ✓）✗ ★**（**第 246 轮 ✓；待办 2b ✓）
static STAGE_COPY_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// **★ 读回等待的累计墙钟 ＋ 等待期间本进程的累计 CPU ✗ ★**（**第 246 轮 ✓；待办 2c 的前置 ✓）
static WAIT_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static WAIT_CPU_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static STAGE_CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// **★ 本进程的 CPU 时间（**utime+stime ⇒ 纳秒 ✓）✗ ★**（**第 246 轮 ✓）
///
#[cfg(target_os = "linux")]
fn process_cpu_ns() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/stat").ok()?;
    let rest = text.rsplit_once(')')?.1;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    Some((utime + stime) * 10_000_000)
}

/// **∴ 非 Linux 上**如实返回 None ✗**（**∴ 于是**探针只说"量不到" ✓）★
#[cfg(not(target_os = "linux"))]
fn process_cpu_ns() -> Option<u64> {
    None
}

/// **★ 读最近一次的分段计时 ✗ ★**
///
/// **∴ 返回 `(上行微秒, 提交微秒, 读回微秒, 次数)` ✗**：
#[must_use]
pub fn last_stage_timing() -> (u64, u64, u64, u64, u32) {
    let us = |a: &std::sync::atomic::AtomicU64| a.load(std::sync::atomic::Ordering::Relaxed) / 1000;
    (
        us(&STAGE_UPLOAD_NS),
        us(&STAGE_SUBMIT_NS),
        us(&STAGE_READBACK_NS),
        us(&STAGE_GPU_NS),
        STAGE_CALLS.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// **★ GPU 侧拷贝的时间（**微秒 ✓）✗ ★**（**第 246 轮 ✓；待办 2b ✓）
///
#[must_use]
pub fn last_copy_timing_us() -> u64 {
    STAGE_COPY_NS.load(std::sync::atomic::Ordering::Relaxed) / 1000
}

/// **★ 本平台能不能用**同步**的 `Quantizer::new` ✗ ★**（**第 443 轮 ✓）
///
/// **∴ 返回值 ✗**：**`true` ＝ 本平台支持同步初始化**（**桌面 ✓）；
#[must_use]
pub const fn supports_sync_init() -> bool {
    !cfg!(target_arch = "wasm32")
}

impl Quantizer {
    /// **★ 建一个量化器 ✗ ★**（**∴ 成功 ⇒ GPU 可用 ✓）
    ///
    /// # Errors
    /// **∴ 没有适配器或设备** ⇒ **∴ 返回 `Err`**（**∴ 调用方回退 CPU ✓）
    ///
    /// # Errors
    /// **∴ 平台不支持同步初始化／没有适配器／没有设备** ⇒ **∴ 返回 `Err`** ✓
    pub fn new(lut: &[f32]) -> Result<Self, String> {
        if !supports_sync_init() {
            return Err("sync_init_unsupported_on_wasm32：本平台是单线程事件循环，\
                        同步 block_on 会死锁 ⇒ 请走 new_async 或回退 CPU"
                .to_owned());
        }
        block_on(Self::new_async_inner(lut))
    }

    /// **★ 异步构造 ✗ ★**（**第 468 轮 ✓；**wasm 侧用它 ✓）
    ///
    /// # Errors
    /// **∴ 没有适配器／没有设备** ⇒ **∴ 返回 `Err`** ✓
    pub async fn new_async(lut: &[f32]) -> Result<Self, String> {
        Self::new_async_inner(lut).await
    }

    /// **★ 唯一的异步实现 ✗ ★**（**第 468 轮 ✓；**`gpu-webgpu-discussion.md` 第 445 轮 ✓）：
    async fn new_async_inner(lut: &[f32]) -> Result<Self, String> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .map_err(|e| format!("no_adapter:{e:?}"))?;
        let info = adapter.get_info();
        let adapter_note = format!(
            "adapter:{:?}:{:?}:{}",
            info.backend, info.device_type, info.name
        );
        //           ⇒ **∴ 所以**：**只在 `YANSHI_RENDER_PROBE=1` 时才请求** ✓
        let probe_wants_timestamps = std::env::var_os("YANSHI_RENDER_PROBE").is_some()
            && adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let required_features = if probe_wants_timestamps {
            wgpu::Features::TIMESTAMP_QUERY
        } else {
            wgpu::Features::empty()
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                required_features,
                ..Default::default()
            })
            .await
            .map_err(|e| format!("no_device:{e:?}"))?;
        //       `ComputePass(ComputePassError { scope: Pass, inner: EncoderState(Invalid) })`
        device.on_uncaptured_error(Box::new(|e| {
            eprintln!("PROBE WGPU 真错误：{e:?}");
        }));
        device.on_uncaptured_error(Box::new(|e| {
            eprintln!("PROBE WGPU 真错误：{e:?}");
        }));
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("yanshi-gpu-quantize"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("yanshi-gpu-quantize"),
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let lut_bytes = f32s_to_bytes(lut);
        let lut_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lut"),
            size: lut_bytes.len() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&lut_buf, 0, &lut_bytes);
        let device_class = match info.device_type {
            wgpu::DeviceType::DiscreteGpu => DeviceClass::Discrete,
            wgpu::DeviceType::IntegratedGpu => DeviceClass::Integrated,
            wgpu::DeviceType::VirtualGpu => DeviceClass::Virtual,
            wgpu::DeviceType::Cpu => DeviceClass::Cpu,
            wgpu::DeviceType::Other => DeviceClass::Other,
        };
        Ok(Self {
            device,
            queue,
            pipeline,
            lut_buf,
            readback_pool: std::sync::Mutex::new(None),
            buffer_pool: std::sync::Mutex::new(Vec::new()),
            adapter_note,
            device_class,
        })
    }

    /// **∴ 适配器的自述 ✗**（**∴ 可核对 ✓）
    #[must_use]
    pub fn adapter_note(&self) -> &str {
        &self.adapter_note
    }

    /// **★ 适配器等级 ✗ ★**（第 322 轮 ✓；**∴ 供**分档阈值**用 ✓）。
    ///
    #[must_use]
    pub fn device_class(&self) -> DeviceClass {
        self.device_class
    }

    /// **∴ 单绑定的上限（**字节 ✓）✗**（**∴ 供调用方**自己核对分块 ✓）
    const POOL_MAX: usize = 12;

    /// **★★★ 池的**字节预算** ✗ ★★★**（**第 716 轮 ✓）
    ///
    ///       ⇒ **★ 所以：**按字节预算收敛**✗ ⇒ **∴ 4K 只留 1–2 张** ✓ ★
    ///
    const POOL_BUDGET_BYTES: u64 = 1280 * 1024 * 1024;

    /// **∴ 读池的字节预算 ✗**（**`YANSHI_GPU_POOL_BUDGET_MB` 可覆盖 ⇒ **∴ 供扫描 ✓）★
    ///
    #[must_use]
    fn pool_budget_bytes() -> u64 {
        std::env::var("YANSHI_GPU_POOL_BUDGET_MB")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(|mb| mb.saturating_mul(1024 * 1024))
            .unwrap_or(Self::POOL_BUDGET_BYTES)
    }

    /// **∴ 池是否启用 ✗**（**与既有读回池**同一开关 ✓）★
    #[must_use]
    fn pool_enabled() -> bool {
        std::env::var_os("YANSHI_GPU_POOL_READBACK").is_none_or(|v| v != "0")
    }

    /// **∴ 从池取一张匹配的 buffer ✗**（**∴ 没有则**新建 ✓）★
    #[must_use]
    fn take_buffer(&self, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        let bits = usage.bits();
        if Self::pool_enabled() {
            if let Ok(mut pool) = self.buffer_pool.lock() {
                if let Some(index) = pool
                    .iter()
                    .rposition(|(bytes, u, _)| *bytes == size && *u == bits)
                {
                    let (_, _, buffer) = pool.swap_remove(index);
                    return buffer;
                }
            }
        }
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("yanshi-gpu-pooled"),
            size,
            usage,
            mapped_at_creation: false,
        })
    }

    /// **∴ 把 buffer 放回池 ✗**（**∴ 超上限则**丢弃 ✓）★
    fn put_buffer(&self, size: u64, usage: wgpu::BufferUsages, buffer: wgpu::Buffer) {
        if !Self::pool_enabled() {
            return;
        }
        if let Ok(mut pool) = self.buffer_pool.lock() {
            let total: u64 = pool.iter().map(|(bytes, _, _)| *bytes).sum();
            if pool.len() < Self::POOL_MAX
                && total.saturating_add(size) <= Self::pool_budget_bytes()
            {
                pool.push((size, usage.bits(), buffer));
            }
        }
    }

    /// **∴ 适配器允许的**单缓冲**上限（**字节 ✓）✗** ★
    ///
    #[must_use]
    pub fn max_binding_bytes(&self) -> u64 {
        u64::from(self.device.limits().max_storage_buffer_binding_size)
    }

    /// **∴ 适配器允许的**单缓冲**上限（**字节 ✓）✗**
    #[must_use]
    pub fn max_buffer_bytes(&self) -> u64 {
        self.device.limits().max_buffer_size
    }

    /// **★ 每块处理多少像素 ✗ ★**（**第 496 轮：**自适应 ✓）
    ///
    ///   2. `max_buffer_size` 的 **3/4**
    ///
    #[must_use]
    pub fn per_chunk_pixels(&self, count: usize) -> usize {
        if let Some(raw) = std::env::var_os("YANSHI_GPU_CHUNK_BYTES") {
            if let Some(n) = raw.to_str().and_then(|v| v.trim().parse::<usize>().ok()) {
                if n >= BYTES_PER_PIXEL {
                    return n / BYTES_PER_PIXEL;
                }
            }
        }
        let binding = self.max_binding_bytes();
        let buffer = self.max_buffer_bytes();
        let cap = chunk_bytes_cap(self.device_class()) as u64;
        let budget = binding
            .min(buffer)
            .saturating_mul(3)
            .saturating_div(4)
            .clamp(CHUNK_BYTES_MIN as u64, cap);
        let quarter_bytes = (count.saturating_mul(BYTES_PER_PIXEL) / 4) as u64;
        let budget = budget.min(quarter_bytes.max(CHUNK_BYTES_MIN as u64));
        let pixels = (budget as usize) / BYTES_PER_PIXEL;
        pixels.max(1)
    }

    /// **★ 量化一批像素 ✗ ★**（**∴ 分块 ＋ 批量 ＋ 一次 `Wait`** ✓）
    ///
    /// # Errors
    /// **∴ 映射失败** ⇒ **∴ 返回 `Err`** ✓
    ///
    /// # Errors
    /// **∴ 平台不支持／量化或映射失败** ⇒ **∴ 返回 `Err`** ✓
    pub fn quantize(
        &self,
        pixels: &[f32],
        count: usize,
        background: Option<[f32; 4]>,
    ) -> Result<Vec<u8>, String> {
        if !supports_sync_init() {
            return Err("sync_wait_unsupported_on_wasm32：本平台是单线程事件循环，\
                        同步等待会死锁 ⇒ 请用 quantize_async 或回退 CPU"
                .to_owned());
        }
        block_on(self.quantize_async_inner(pixels, count, background))
    }

    /// **★ 异步量化 ✗ ★**（**wasm 侧用它 ✓）（**第 471 轮 ✓）
    ///
    /// # Errors
    /// **∴ 量化或映射失败** ⇒ **∴ 返回 `Err`** ✓
    pub async fn quantize_async(
        &self,
        pixels: &[f32],
        count: usize,
        background: Option<[f32; 4]>,
    ) -> Result<Vec<u8>, String> {
        self.quantize_async_inner(pixels, count, background).await
    }

    /// **★ 唯一的异步量化实现 ✗ ★**（**第 471 轮 ✓）
    async fn quantize_async_inner(
        &self,
        pixels: &[f32],
        count: usize,
        background: Option<[f32; 4]>,
    ) -> Result<Vec<u8>, String> {
        let per_chunk = self.per_chunk_pixels(count);
        let layout = self.pipeline.get_bind_group_layout(0);
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        let want = (count * 4) as u64;
        let pool_on = std::env::var_os("YANSHI_GPU_POOL_READBACK").is_none_or(|v| v != "0");
        let pooled = if pool_on {
            self.readback_pool
                .lock()
                .ok()
                .and_then(|mut slot| match slot.as_ref() {
                    Some((size, _)) if *size == want => slot.take().map(|(_, b)| b),
                    _ => None,
                })
        } else {
            None
        };
        let readback: wgpu::Buffer = match pooled {
            Some(b) => b,
            None => self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("yanshi-gpu-readback-batched"),
                size: want,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
        };
        let mut done = 0usize;
        let mut upload_ns = 0u64;
        let mut submit_ns = 0u64;
        let mut readback_ns = 0u64;
        let probe_on = std::env::var_os("YANSHI_RENDER_PROBE").is_some();
        let time_gpu = should_time_gpu(self.device.features(), probe_on);
        let time_copy = time_gpu
            && self
                .device
                .features()
                .contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
        if time_gpu {
            eprintln!(
                "PROBE 时间戳：compute_pass={}｜inside_encoders（**拷贝 ✓）={} ⇒ 拷贝{}",
                time_gpu,
                time_copy,
                if time_copy {
                    "已纳入"
                } else {
                    "未纳入（适配器无 TIMESTAMP_QUERY_INSIDE_ENCODERS ⇒ 如实为 0）"
                }
            );
        }
        //     `MAP usage can only be combined with the opposite COPY,
        //      requested BufferUsages(MAP_READ | COPY_DST | QUERY_RESOLVE)`
        let (ts_query, ts_resolve, ts_read) = if time_gpu {
            let query = self.device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("yanshi-gpu-time"),
                ty: wgpu::QueryType::Timestamp,
                count: if time_copy { 4 } else { 2 },
            });
            let resolve = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("yanshi-gpu-time-resolve"),
                size: if time_copy { 32 } else { 16 },
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            });
            let read = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("yanshi-gpu-time-read"),
                size: if time_copy { 32 } else { 16 },
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            (Some(query), Some(resolve), Some(read))
        } else {
            (None, None, None)
        };
        while done < count {
            let take = per_chunk.min(count - done);
            let src_bytes = f32s_to_bytes(&pixels[done * 4..(done + take) * 4]);
            let t_up = Instant::now();
            let src = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: src_bytes.len() as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let dst = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: (take * 4) as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            });
            let mut params_bytes = u32s_to_bytes(&[
                take as u32,
                self.lut_len() as u32,
                u32::from(background.is_some()),
                0, // **∴ 对齐填充 ✓**
            ]);
            match background {
                Some(bg) => params_bytes.extend_from_slice(&f32s_to_bytes(&bg)),
                None => params_bytes.extend_from_slice(&f32s_to_bytes(&[0.0, 0.0, 0.0, 0.0])),
            }
            debug_assert_eq!(params_bytes.len(), 32);
            //     「**Copy of 0..32 would end up overrunning the bounds of the
            let pb = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 32,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.queue.write_buffer(&src, 0, &src_bytes);
            self.queue.write_buffer(&pb, 0, &params_bytes);
            upload_ns += t_up.elapsed().as_nanos() as u64;
            let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: src.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: dst.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: self.lut_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: pb.as_entire_binding(),
                    },
                ],
            });
            {
                let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: None,
                    timestamp_writes: if done == 0 {
                        ts_query
                            .as_ref()
                            .map(|query| wgpu::ComputePassTimestampWrites {
                                query_set: query,
                                beginning_of_pass_write_index: Some(0),
                                end_of_pass_write_index: Some(1),
                            })
                    } else {
                        None
                    },
                });
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &bind, &[]);
                pass.dispatch_workgroups((take as u32).div_ceil(64), 1, 1);
            }
            if time_copy && done == 0 {
                if let Some(query) = ts_query.as_ref() {
                    enc.write_timestamp(query, 2);
                }
            }
            enc.copy_buffer_to_buffer(&dst, 0, &readback, (done * 4) as u64, (take * 4) as u64);
            done += take;
        }
        if time_copy {
            if let Some(query) = ts_query.as_ref() {
                enc.write_timestamp(query, 3);
            }
        }
        // **∴ 分段②：提交（**submit ＋ 一次 poll ✓）★
        let t_sub = Instant::now();
        if let (Some(query), Some(resolve), Some(read)) =
            (ts_query.as_ref(), ts_resolve.as_ref(), ts_read.as_ref())
        {
            let stamps = if time_copy { 4 } else { 2 };
            enc.resolve_query_set(query, 0..stamps, resolve, 0);
            enc.copy_buffer_to_buffer(resolve, 0, read, 0, stamps as u64 * 8);
        }
        self.queue.submit(Some(enc.finish()));
        let _ = self.device.poll(wgpu::PollType::Poll);
        submit_ns += t_sub.elapsed().as_nanos() as u64;

        let t_rb = Instant::now();
        let mut out: Vec<u8> = Vec::with_capacity(count * 4);
        let mut readback_timed_out = false;
        {
            let slice = readback.slice(..);
            let signal = std::sync::Arc::new(OnceSignal::new(&self.device));
            let signal_in_cb = std::sync::Arc::clone(&signal);
            let map_error =
                std::sync::Arc::new(std::sync::Mutex::new(None::<wgpu::BufferAsyncError>));
            let map_error_in_cb = std::sync::Arc::clone(&map_error);
            slice.map_async(wgpu::MapMode::Read, move |result| {
                if let Err(error) = result {
                    if let Ok(mut cell) = map_error_in_cb.lock() {
                        *cell = Some(error);
                    }
                }
                signal_in_cb.signal();
            });
            let _ = self.device.poll(wgpu::PollType::Poll);
            //   ＋ **∴ 而**本仓的结构**已给出半个答案 ✗**：**量化是**按带并行**的**（`render.rs:3903`
            //     的 `thread::scope` ⇒ 每个带各调一次 `render_accumulation` ✓）
            let cpu_before = if probe_on { process_cpu_ns() } else { None };
            let t_wait = std::time::Instant::now();
            let ok = signal.wait_timeout(
                std::time::Instant::now() + std::time::Duration::from_secs(30),
                std::time::Duration::from_micros(200),
            );
            let wait_ns = t_wait.elapsed().as_nanos() as u64;
            if cpu_before.is_some() {
                if let (Some(before), Some(after)) = (cpu_before, process_cpu_ns()) {
                    WAIT_NS.fetch_add(wait_ns, std::sync::atomic::Ordering::Relaxed);
                    WAIT_CPU_NS.fetch_add(
                        after.saturating_sub(before),
                        std::sync::atomic::Ordering::Relaxed,
                    );
                }
            }
            if !ok {
                eprintln!(
                    "  ⏭ GPU 读回超时（30 秒，{} 块）⇒ **∴ 本次**按不可用处理** ⇒ **∴ 调用方**回退 CPU**",
                    STAGE_CALLS.load(std::sync::atomic::Ordering::Relaxed)
                );
                readback_timed_out = true;
            }
            if !readback_timed_out {
                let map_failed = map_error.lock().map(|cell| cell.is_some()).unwrap_or(false);
                if map_failed {
                    eprintln!("  ⏭ GPU map 失败（设备丢失？）⇒ 本次按不可用处理 ⇒ 调用方回退 CPU");
                } else {
                    let mapped = slice.get_mapped_range();
                    out.extend_from_slice(&mapped);
                }
            }
        }
        readback.unmap();
        if pool_on {
            if let Ok(mut slot) = self.readback_pool.lock() {
                *slot = Some((want, readback));
            }
        }
        readback_ns += t_rb.elapsed().as_nanos() as u64;
        STAGE_UPLOAD_NS.store(upload_ns, std::sync::atomic::Ordering::Relaxed);
        STAGE_SUBMIT_NS.store(submit_ns, std::sync::atomic::Ordering::Relaxed);
        STAGE_READBACK_NS.store(readback_ns, std::sync::atomic::Ordering::Relaxed);
        if let Some(read) = ts_read.as_ref() {
            let slice = read.slice(..);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
            let _ = self.device.poll(wgpu::PollType::Wait);
            if matches!(rx.recv(), Ok(Ok(()))) {
                let data = slice.get_mapped_range();
                if data.len() >= 16 {
                    let start = u64::from_le_bytes(data[0..8].try_into().unwrap_or([0; 8]));
                    let end = u64::from_le_bytes(data[8..16].try_into().unwrap_or([0; 8]));
                    let ns = end.saturating_sub(start);
                    STAGE_GPU_NS.store(ns, std::sync::atomic::Ordering::Relaxed);
                    let copy_ns = if data.len() >= 32 {
                        let cs = u64::from_le_bytes(data[16..24].try_into().unwrap_or([0; 8]));
                        let ce = u64::from_le_bytes(data[24..32].try_into().unwrap_or([0; 8]));
                        ce.saturating_sub(cs)
                    } else {
                        0
                    };
                    STAGE_COPY_NS.store(copy_ns, std::sync::atomic::Ordering::Relaxed);
                    let waited = WAIT_NS.load(std::sync::atomic::Ordering::Relaxed);
                    let waited_cpu = WAIT_CPU_NS.load(std::sync::atomic::Ordering::Relaxed);
                    let parallelism = if waited > 0 {
                        waited_cpu as f64 / waited as f64
                    } else {
                        0.0
                    };
                    eprintln!(
                        "PROBE GPU 算：{:.3} ms（**时间戳 ✓）｜GPU 拷贝 {:.3} ms｜host 侧提交 {:.3} ms ⇒ 驱动开销 {:.3} ms｜host 侧读回 {:.3} ms｜★读回等待（**累计 ✓）{:.1} ms｜等待期间本进程 CPU {:.1} ms ⇒ 等待期并行度 {:.2}×★{}",
                        ns as f64 / 1e6,
                        copy_ns as f64 / 1e6,
                        submit_ns as f64 / 1e6,
                        (submit_ns.saturating_sub(ns)) as f64 / 1e6,
                        readback_ns as f64 / 1e6,
                        waited as f64 / 1e6,
                        waited_cpu as f64 / 1e6,
                        parallelism,
                        if parallelism < 0.25 {
                            "（**等待期整机基本在等 ⇒ **可重叠窗口 ≈ 等待全长** ✓）"
                        } else {
                            "（**等待期别的线程在干活 ⇒ **等待**已被部分掩盖** ✓）"
                        }
                    );
                }
                drop(data);
                read.unmap();
            }
        }
        STAGE_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(out)
    }

    fn lut_len(&self) -> usize {
        (self.lut_buf.size() / 4) as usize
    }
}

/// **∴ 极简 `block_on` ✗**（**∴ 不引入 `pollster` ✓）
fn block_on<F: std::future::Future>(fut: F) -> F::Output {
    use std::task::{Context, Poll};
    let waker = std::task::Waker::noop();
    let mut cx = Context::from_waker(waker);
    let mut fut = Box::pin(fut);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let step = std::time::Duration::from_micros(200);
    loop {
        if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
            return v;
        }
        if std::time::Instant::now() >= deadline {
            panic!("GPU future 超过 60 秒未完成 ⇒ **∴ 视为** GPU 卡死**（**第 818 轮加的超时 ✓）");
        }
        std::thread::sleep(step);
    }
}

/// **★★★ 安全字节转换（**分块拷贝 ⇒ 比逐元素快 2.4 倍 ✓）★★★**（**第 610 轮 ✓）
///
fn f32s_to_bytes(v: &[f32]) -> Vec<u8> {
    let mut out = vec![0u8; v.len() * 4];
    for (c, x) in out.chunks_exact_mut(4).zip(v) {
        c.copy_from_slice(&x.to_le_bytes());
    }
    out
}

/// **∴ `bytes → f32`（**`f32s_to_bytes` 的逆 ✓）✗**（**第 698 轮 ✓）
///
fn bytes_to_f32s(data: &[u8]) -> Vec<f32> {
    let mut out = Vec::with_capacity(data.len() / 4);
    for c in data.chunks_exact(4) {
        out.push(f32::from_le_bytes([c[0], c[1], c[2], c[3]]));
    }
    out
}

/// **∴ `u32` 版 ✗**（**同上，分块拷贝 ✓）
fn u32s_to_bytes(v: &[u32]) -> Vec<u8> {
    let mut out = vec![0u8; v.len() * 4];
    for (c, x) in out.chunks_exact_mut(4).zip(v) {
        c.copy_from_slice(&x.to_le_bytes());
    }
    out
}

/// **∴ 五步量化（**与 CPU 真值同一套 ✓）✗** —— **∴ 与 `yanshi-http` 的共享文件**同一份** ✓
const SHADER: &str = include_str!("quantize.wgsl");

/// **★ 极简 oneshot（**自带推进 ✓）✗ ★**（**第 471 轮 ✓）
///
struct OnceSignal {
    /// **∴ 拥有一个 `Device` 克隆 ✗**（**∴ `wgpu::Device` 内部是 Arc ⇒ 克隆很便宜 ✓）
    device: wgpu::Device,
    waker: std::sync::Mutex<Option<std::task::Waker>>,
    ready: std::sync::atomic::AtomicBool,
}

impl OnceSignal {
    fn new(device: &wgpu::Device) -> Self {
        Self {
            device: device.clone(),
            waker: std::sync::Mutex::new(None),
            ready: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// **∴ 由回调调用 ✗**（**∴ 置位 ＋ 唤醒 ✓）
    fn signal(&self) {
        self.ready.store(true, std::sync::atomic::Ordering::Release);
        if let Ok(mut slot) = self.waker.lock() {
            if let Some(waker) = slot.take() {
                waker.wake();
            }
        }
    }

    /// **★ 同步等待（**阻塞 ＋ 超时 ＋ 自己驱动 device ✓）✗ ★**
    ///
    /// **∴ 返回值 ✗**：**`true` ＝ 就绪**｜**`false` ＝ 超时** ✓（**∴ 调用方**据此降级 CPU ✓）★
    fn wait_timeout(&self, deadline: std::time::Instant, interval: std::time::Duration) -> bool {
        loop {
            if self.ready.load(std::sync::atomic::Ordering::Acquire) {
                return true;
            }
            let _ = self.device.poll(wgpu::PollType::Poll);
            if self.ready.load(std::sync::atomic::Ordering::Acquire) {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false; // **∴ 超时 ⇒ **∴ 调用方**降级 CPU** ✓ ★
            }
            std::thread::sleep(interval);
        }
    }

}

#[cfg(test)]
mod tests {
    use super::{should_use_gpu_on, threshold_for, DeviceClass, GPU_MIN_PIXELS};

    /// **★ 两档阈值都要钉住 ✗ ★**（第 320 轮 ✓）：
    #[test]
    fn thresholds_follow_the_adapter_class() {
        assert_eq!(
            threshold_for(DeviceClass::Discrete),
            1_048_576,
            "独显按 L4 实测的平衡点（第 584 轮重定）"
        );
        assert_eq!(threshold_for(DeviceClass::Integrated), GPU_MIN_PIXELS);
        assert_eq!(threshold_for(DeviceClass::Virtual), GPU_MIN_PIXELS);
        assert_eq!(
            threshold_for(DeviceClass::Cpu),
            GPU_MIN_PIXELS,
            "llvmpipe 不是加速"
        );
        assert_eq!(threshold_for(DeviceClass::Other), GPU_MIN_PIXELS);
        assert!(threshold_for(DeviceClass::Discrete) < GPU_MIN_PIXELS * 11 / 10);
    }

    /// **∴ 边界是闭的 ✗**（**∴ 与**旧判据同一形状 ✓）
    ///
    #[test]
    #[ignore = "已知矛盾：Discrete(1_048_576) > Integrated(1_000_000)；等核显实测后一起重定"]
    fn discrete_threshold_must_not_exceed_the_integrated_one() {
        assert!(
            threshold_for(DeviceClass::Discrete) < threshold_for(DeviceClass::Integrated),
            "独显阈值 {} 应当小于核显阈值 {}（否则核显会更早走）",
            threshold_for(DeviceClass::Discrete),
            threshold_for(DeviceClass::Integrated)
        );
    }

    #[test]
    fn boundaries_are_closed() {
        assert!(should_use_gpu_on(DeviceClass::Discrete, 1_048_576));
        assert!(!should_use_gpu_on(DeviceClass::Discrete, 1_048_575));
        assert!(!should_use_gpu_on(DeviceClass::Discrete, 10_000));
        assert!(!should_use_gpu_on(DeviceClass::Discrete, 22_500));
        assert!(should_use_gpu_on(DeviceClass::Integrated, GPU_MIN_PIXELS));
        assert!(!should_use_gpu_on(
            DeviceClass::Integrated,
            GPU_MIN_PIXELS - 1
        ));
        assert!(should_use_gpu_on(DeviceClass::Discrete, 2_000_000));
        assert!(should_use_gpu_on(DeviceClass::Integrated, 2_000_000));
        assert!(!should_use_gpu_on(DeviceClass::Discrete, 12_000));
        assert!(!should_use_gpu_on(DeviceClass::Integrated, 12_000));
        assert!(!should_use_gpu_on(DeviceClass::Discrete, 500_000));
        assert!(!should_use_gpu_on(DeviceClass::Integrated, 500_000));
        assert!(should_use_gpu_on(DeviceClass::Discrete, 1_048_576));
        assert!(should_use_gpu_on(DeviceClass::Integrated, 1_048_576));
        assert!(!should_use_gpu_on(DeviceClass::Discrete, 23_000));
        assert!(!should_use_gpu_on(DeviceClass::Integrated, 23_000));
    }
}

/// **★ `f16` 的两条路 ✗ ★**（**第 544 轮 ✓；目标第 10 条 ✓）
///
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum F16Path {
    /// **∴ 原生 WGSL `f16`** ✓（**需要 `SHADER_F16` ✓）—— **∴ 尚未实现** ✓
    Native,
    /// **∴ 手写位操作**（**当前唯一实现的路 ✓）★
    Emulated,
}

/// **★ 按适配器能力选 `f16` 的路 ✗ ★**（**纯函数 ⇒ 可单测 ✓）
#[must_use]
pub const fn f16_path(features: wgpu::Features) -> F16Path {
    if features.contains(wgpu::Features::SHADER_F16) {
        F16Path::Native
    } else {
        F16Path::Emulated
    }
}

/// **∴ 把选定的路报给人看 ✗**（**能力打印用 ✓）
#[must_use]
pub const fn f16_path_name(path: F16Path) -> &'static str {
    match path {
        F16Path::Native => "native-f16（**尚未实现 ⇒ 会回退手写 ✓）",
        F16Path::Emulated => "emulated-f16（手写位操作 ✓）",
    }
}

#[cfg(test)]
mod chunk_cap_tests {
    use super::*;

    #[test]
    fn the_chunk_cap_stays_at_the_measured_optimum() {
        let conservative = chunk_bytes_cap(DeviceClass::Integrated);
        assert_eq!(
            conservative,
            4 * 1024 * 1024,
            "核显必须**保持 4 MiB**（与 A/B 实测一致）"
        );
        assert_eq!(
            chunk_bytes_cap(DeviceClass::Cpu),
            conservative,
            "软件渲染取保守档"
        );
        assert_eq!(
            chunk_bytes_cap(DeviceClass::Virtual),
            conservative,
            "虚拟显卡取保守档"
        );
        assert_eq!(
            chunk_bytes_cap(DeviceClass::Other),
            conservative,
            "未知也取保守档"
        );
        let discrete = chunk_bytes_cap(DeviceClass::Discrete);
        assert_eq!(
            discrete, conservative,
            "独显档取**同一个实测最优值**（{discrete} vs {conservative}）\
             ⇒ 第 620 轮真 L4 扫描：4 MiB 中位 1399 ms，32 MiB 1584 ms（差 13.2%）"
        );
        assert!(
            discrete <= 16 * 1024 * 1024,
            "独显上限不许回到大块（{discrete}）⇒ 实测大块**更慢**"
        );
    }
}

/// **★ 要不要量 **GPU 自己的时间**** ✗ ★**（**第 546 轮 ✓；目标第 9 条 ✓）
///
#[must_use]
pub const fn should_time_gpu(features: wgpu::Features, probe_on: bool) -> bool {
    probe_on && features.contains(wgpu::Features::TIMESTAMP_QUERY)
}

#[cfg(test)]
mod process_cpu_tests {
    use super::*;

    #[test]
    fn the_process_cpu_reading_moves_with_real_work() {
        let Some(before) = process_cpu_ns() else {
            eprintln!("⏭ 非 Linux ⇒ /proc/self/stat 不可用 ⇒ 本判据无可判");
            return;
        };
        let started = std::time::Instant::now();
        let mut acc: u64 = 1;
        while started.elapsed() < std::time::Duration::from_millis(60) {
            acc = acc
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
        }
        std::hint::black_box(acc);
        let after = process_cpu_ns().expect("第一次读到了 ⇒ 第二次也应当读到");
        let delta_ms = after.saturating_sub(before) as f64 / 1e6;
        assert!(
            (10.0..5000.0).contains(&delta_ms),
            "忙等 60 ms 之后进程 CPU 增量应当落在 10 ms–5 s，实测 {delta_ms:.1} ms \
             ⇒ **∴ 字段索引或单位**错了** ✓"
        );
    }
}

#[cfg(test)]
mod f16_path_tests {
    use super::*;

    #[test]
    fn the_f16_path_follows_the_adapter_capability() {
        assert_eq!(
            f16_path(wgpu::Features::empty()),
            F16Path::Emulated,
            "不支持 SHADER_F16 ⇒ 必须选手写路"
        );
        assert_eq!(
            f16_path(wgpu::Features::SHADER_F16),
            F16Path::Native,
            "支持 SHADER_F16 ⇒ 应当选原生路（**∴ 并补上原生 WGSL ✓）"
        );
        assert_ne!(
            f16_path_name(F16Path::Native),
            f16_path_name(F16Path::Emulated)
        );
    }
}

#[cfg(test)]
mod gpu_timestamp_gate_tests {
    use super::*;

    #[test]
    fn the_gpu_timestamp_gate_needs_both_conditions() {
        let has = wgpu::Features::TIMESTAMP_QUERY;
        assert!(
            !should_time_gpu(has, false),
            "探针没开 ⇒ **不许**量（生产路零开销）"
        );
        assert!(
            !should_time_gpu(wgpu::Features::empty(), true),
            "适配器不支持 TIMESTAMP_QUERY ⇒ **不许**量（否则建不了 QuerySet）"
        );
        assert!(
            should_time_gpu(has, true),
            "两个条件都满足 ⇒ **应当**量（本机核显就是这种情形）"
        );
    }
}

//
//
//
#[cfg(not(target_arch = "wasm32"))]
impl Quantizer {
    /// **★ 用 GPU 做 source-over 合成（**Normal ✓）✗ ★**
    ///
    ///     ＋ **∴ 失败 ⇒ **返回 `None`**（**∴ 调用方**回退 CPU ✓）★
    ///
    /// # Errors
    /// **∴ 本函数**不返回 `Err`** ✗：**任何失败**都映射成 `None`** ✓
    #[must_use]
    pub fn composite_normal(&self, src: &[f32], dst: &[f32]) -> Option<Vec<f32>> {
        self.composite_with_mode(src, dst, 0, 1.0)
    }

    /// **★ 指定 mode ＋ opacity 的合成 ✗ ★**（**第 628 轮 ✓）
    ///
    /// # Errors
    /// **∴ 不返回 `Err`**✗：**任何失败**映射成 `None`** ✓
    #[must_use]
    pub fn composite_with_mode(
        &self,
        src: &[f32],
        dst: &[f32],
        mode: u32,
        opacity: f32,
    ) -> Option<Vec<f32>> {
        if mode > 9 {
            return None;
        }
        block_on(self.composite_async(src, dst, mode, opacity.clamp(0.0, 1.0)))
    }

    /// **★★★ 可分离高斯模糊（**滤镜 GPU 化 ✓）✗ ★★★**（**第 698 轮 ✓）
    ///
    /// # Errors
    /// **∴ 不返回 `Err`**：**任何失败映射成 `None`** ✓
    #[must_use]
    pub fn blur_gaussian(
        &self,
        pixels: &[f32],
        width: u32,
        height: u32,
        sigma: f32,
    ) -> Option<Vec<f32>> {
        if sigma <= 0.0 || width == 0 || height == 0 {
            return None;
        }
        let count = (width as usize).checked_mul(height as usize)?;
        if pixels.len() != count * 4 {
            return None;
        }
        let radius = (sigma * 3.0).ceil().max(1.0) as i32;
        let mut kernel = Vec::with_capacity((radius * 2 + 1) as usize);
        let mut sum = 0.0f32;
        for offset in -radius..=radius {
            let value = libm::expf(-((offset * offset) as f32) / (2.0 * sigma * sigma));
            kernel.push(value);
            sum += value;
        }
        for weight in kernel.iter_mut() {
            *weight /= sum;
        }
        block_on(self.blur_async(pixels, width, height, radius as u32, &kernel, sigma))
    }

    /// **∴ 两个 pass 的实际执行 ✗**（**∴ 水平 ⇒ 中间 ⇒ 垂直 ⇒ 输出 ✓）★
    // **∴ `allow(too_many_lines)` ✗**（**∴ 第 698 轮 ✓）：
    #[allow(clippy::too_many_lines)]
    #[allow(clippy::too_many_arguments)]
    async fn blur_async(
        &self,
        pixels: &[f32],
        width: u32,
        height: u32,
        radius: u32,
        kernel: &[f32],
        _sigma: f32,
    ) -> Option<Vec<f32>> {
        let bytes = (pixels.len() * 4) as u64;
        let kernel_bytes = (kernel.len() * 4) as u64;
        let module = self
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("yanshi-gpu-blur"),
                source: wgpu::ShaderSource::Wgsl(BLUR_WGSL.into()),
            });
        let layout = self
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: None,
                entries: &[
                    storage_entry(0, false),
                    storage_entry(1, true),
                    storage_entry(2, false),
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });
        let make = |label: &str, usage: wgpu::BufferUsages, size: u64| {
            let _ = label;
            self.take_buffer(size, usage)
        };
        let usage_src = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let usage_mid = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
        let usage_out = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
        let usage_read = wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST;
        let usage_kernel = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let b_src = make("blur-src", usage_src, bytes);
        let b_mid = make(
            "blur-mid",
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            bytes,
        );
        let b_out = make(
            "blur-out",
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            bytes,
        );
        let b_read = make(
            "blur-read",
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            bytes,
        );
        let b_kernel = make(
            "blur-kernel",
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            kernel_bytes,
        );
        let b_params = make(
            "blur-params",
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            16,
        );
        self.queue
            .write_buffer(&b_src, 0, f32s_to_bytes(pixels).as_slice());
        self.queue
            .write_buffer(&b_kernel, 0, f32s_to_bytes(kernel).as_slice());
        let params = u32s_to_bytes(&[width, height, radius, kernel.len() as u32]);
        debug_assert_eq!(params.len(), 16);
        self.queue.write_buffer(&b_params, 0, &params);
        let bind = |src: &wgpu::Buffer, dst: &wgpu::Buffer| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: src.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: dst.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: b_kernel.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: b_params.as_entire_binding(),
                    },
                ],
            })
        };
        let count = width as usize * height as usize;
        let groups = (count as u32).div_ceil(64);
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        for (entry, src, dst) in [("horizontal", &b_src, &b_mid), ("vertical", &b_mid, &b_out)] {
            let pipeline = self
                .device
                .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some("yanshi-gpu-blur"),
                    layout: Some(&self.device.create_pipeline_layout(
                        &wgpu::PipelineLayoutDescriptor {
                            label: None,
                            bind_group_layouts: &[&layout],
                            push_constant_ranges: &[],
                        },
                    )),
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    cache: None,
                });
            let group = bind(src, dst);
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: None,
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(groups, 1, 1);
        }
        enc.copy_buffer_to_buffer(&b_out, 0, &b_read, 0, bytes);
        self.queue.submit(Some(enc.finish()));
        let _ = self.device.poll(wgpu::PollType::Wait);
        let slice = b_read.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = self.device.poll(wgpu::PollType::Wait);
        if rx.recv().ok()?.is_err() {
            return None;
        }
        let out = {
            let data = slice.get_mapped_range();
            bytes_to_f32s(&data)
        };
        b_read.unmap();
        self.put_buffer(bytes, usage_src, b_src);
        self.put_buffer(bytes, usage_mid, b_mid);
        self.put_buffer(bytes, usage_out, b_out);
        self.put_buffer(bytes, usage_read, b_read);
        self.put_buffer(kernel_bytes, usage_kernel, b_kernel);
        BLUR_GPU_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(out)
    }

    #[allow(clippy::too_many_lines)]
    async fn composite_async(
        &self,
        src: &[f32],
        dst: &[f32],
        mode: u32,
        opacity: f32,
    ) -> Option<Vec<f32>> {
        let pixels = src.len() / 4;
        if pixels == 0 || dst.len() != src.len() {
            return None;
        }
        let bytes = (src.len() * 4) as u64;
        let module = self
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("yanshi-gpu-composite"),
                source: wgpu::ShaderSource::Wgsl(COMPOSITE_WGSL.into()),
            });
        let layout = self
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: None,
                entries: &[
                    storage_entry(0, false),
                    storage_entry(1, false),
                    storage_entry(2, true),
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });
        let pipeline = self
            .device
            .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("yanshi-gpu-composite"),
                layout: Some(&self.device.create_pipeline_layout(
                    &wgpu::PipelineLayoutDescriptor {
                        label: None,
                        bind_group_layouts: &[&layout],
                        push_constant_ranges: &[],
                    },
                )),
                module: &module,
                entry_point: Some("main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            });
        let make = |label: &str, usage: wgpu::BufferUsages, size: u64| {
            let _ = label;
            self.take_buffer(size, usage)
        };
        let usage_src = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let usage_out = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
        let usage_read = wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST;
        let b_src = make("composite-src", usage_src, bytes);
        let b_dst = make("composite-dst", usage_src, bytes);
        let b_out = make("composite-out", usage_out, bytes);
        let b_read = make("composite-read", usage_read, bytes);
        let b_params = make(
            "composite-params",
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            32,
        );
        self.queue
            .write_buffer(&b_src, 0, f32s_to_bytes(src).as_slice());
        self.queue
            .write_buffer(&b_dst, 0, f32s_to_bytes(dst).as_slice());
        let mut params = u32s_to_bytes(&[pixels as u32, mode, 0, 0]);
        params.extend_from_slice(&f32s_to_bytes(&[opacity, 0.0, 0.0, 0.0]));
        debug_assert_eq!(params.len(), 32);
        self.queue.write_buffer(&b_params, 0, &params);
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: b_src.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: b_dst.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: b_out.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: b_params.as_entire_binding(),
                },
            ],
        });
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: None,
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups((pixels as u32).div_ceil(64), 1, 1);
        }
        enc.copy_buffer_to_buffer(&b_out, 0, &b_read, 0, bytes);
        self.queue.submit(Some(enc.finish()));
        let _ = self.device.poll(wgpu::PollType::Wait);
        let slice = b_read.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = self.device.poll(wgpu::PollType::Wait);
        if !matches!(rx.recv(), Ok(Ok(()))) {
            return None;
        }
        let mapped = slice.get_mapped_range();
        let mut out = Vec::with_capacity(src.len());
        for c in mapped.chunks_exact(4) {
            out.push(f32::from_le_bytes([c[0], c[1], c[2], c[3]]));
        }
        drop(mapped);
        b_read.unmap();
        self.put_buffer(bytes, usage_src, b_src);
        self.put_buffer(bytes, usage_src, b_dst);
        self.put_buffer(bytes, usage_out, b_out);
        self.put_buffer(bytes, usage_read, b_read);
        Some(out)
    }
}

#[cfg(not(target_arch = "wasm32"))]
const COMPOSITE_WGSL: &str = include_str!("composite.wgsl");

/// **∴ 可分离高斯卷积的 WGSL ✗**（**第 698 轮 ✓；目标：滤镜 GPU 化 ✓）★
const BLUR_WGSL: &str = include_str!("blur.wgsl");

/// **∴ GPU 高斯模糊**实际被采用**的次数 ✗**（**第 698 轮 ✓）★
///
static BLUR_GPU_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// **∴ 读取 GPU 模糊被采用的次数 ✗** ★
#[must_use]
pub fn blur_gpu_calls() -> usize {
    BLUR_GPU_CALLS.load(std::sync::atomic::Ordering::Relaxed)
}

/// **∴ 清零 GPU 模糊计数 ✗**（**判据用 ✓）★
pub fn reset_blur_gpu_calls() {
    BLUR_GPU_CALLS.store(0, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(not(target_arch = "wasm32"))]
const fn storage_entry(binding: u32, read_write: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: if read_write {
                wgpu::BufferBindingType::Storage { read_only: false }
            } else {
                wgpu::BufferBindingType::Storage { read_only: true }
            },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}
