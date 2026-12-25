//! 跨管线共享的 `wgpu::Device` / `wgpu::Queue` 缓存。
//!
//! 避免 `SpectralGpuEngine`、`ColorLutGpu`、`SpatialBlurGpu` 各自重复创建独立的
//! Vulkan/Metal/DX12 逻辑设备与驱动线程池，同时保持默认拒绝软件 CPU 适配器的回退策略。
//! 支持设备丢失回调（`set_device_lost_callback`）自动失效缓存与重建恢复。

use crate::DeviceClass;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex, OnceLock,
};

/// 共享的逻辑设备句柄（`wgpu::Device` 与 `wgpu::Queue` 内部均为轻量引用计数克隆）。
#[derive(Clone)]
pub(crate) struct SharedGpuDevice {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub adapter_info: String,
    pub device_class: DeviceClass,
    lost: Arc<AtomicBool>,
}

impl SharedGpuDevice {
    /// 返回该逻辑设备是否已被驱动报告丢失（TDR / 显存 OOM / 休眠唤醒等）。
    #[allow(dead_code)]
    pub(crate) fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }
}

static HW_DEVICE: OnceLock<Mutex<Option<SharedGpuDevice>>> = OnceLock::new();
static SW_DEVICE: OnceLock<Mutex<Option<SharedGpuDevice>>> = OnceLock::new();

fn evict_if_matching(
    slot_cell: &OnceLock<Mutex<Option<SharedGpuDevice>>>,
    target: &Arc<AtomicBool>,
) {
    if let Some(slot) = slot_cell.get() {
        if let Ok(mut guard) = slot.lock() {
            if guard
                .as_ref()
                .is_some_and(|cached| Arc::ptr_eq(&cached.lost, target) || cached.is_lost())
            {
                *guard = None;
            }
        }
    }
}

/// 获取或初始化共享的 `wgpu::Device` 与 `wgpu::Queue`。
///
/// - `allow_software = false`：仅接受硬件 GPU（`Discrete`/`Integrated`/`Virtual`），若仅存在软件 CPU 适配器则返回错误供调用方回退 CPU。
/// - `allow_software = true`：允许复用软件渲染器（如 Lavapipe）供测试/CI 验证。
/// - 若已缓存的设备因 TDR/OOM/休眠触发了 `device_lost` 回调，自动淘汰失效缓存并重新申请设备。
pub(crate) async fn acquire_shared_device(allow_software: bool) -> Result<SharedGpuDevice, String> {
    let slot = if allow_software {
        SW_DEVICE.get_or_init(|| Mutex::new(None))
    } else {
        HW_DEVICE.get_or_init(|| Mutex::new(None))
    };

    if let Ok(mut guard) = slot.lock() {
        if let Some(cached) = guard.as_ref() {
            if !cached.is_lost() {
                return Ok(cached.clone());
            }
            *guard = None;
        }
    }

    // 若允许软件渲染器但硬件设备已经就绪且未丢失，优先直接复用硬件设备
    if allow_software {
        if let Some(hw_slot) = HW_DEVICE.get() {
            if let Ok(mut guard) = hw_slot.lock() {
                if let Some(cached) = guard.as_ref() {
                    if !cached.is_lost() {
                        return Ok(cached.clone());
                    }
                    *guard = None;
                }
            }
        }
    }

    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
        })
        .await
        .map_err(|e| format!("no_adapter:{e:?}"))?;

    let info = adapter.get_info();
    let device_class = match info.device_type {
        wgpu::DeviceType::DiscreteGpu => DeviceClass::Discrete,
        wgpu::DeviceType::IntegratedGpu => DeviceClass::Integrated,
        wgpu::DeviceType::VirtualGpu => DeviceClass::Virtual,
        wgpu::DeviceType::Cpu => DeviceClass::Cpu,
        wgpu::DeviceType::Other => DeviceClass::Other,
    };
    let adapter_info = format!("{:?}:{:?}:{}", info.backend, info.device_type, info.name);

    if device_class == DeviceClass::Cpu && !allow_software {
        return Err(format!("software_adapter_skipped:{adapter_info}"));
    }

    let probe_wants_timestamps = std::env::var_os("YANSHI_RENDER_PROBE").is_some()
        && adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
    let required_features = if probe_wants_timestamps {
        wgpu::Features::TIMESTAMP_QUERY
    } else {
        wgpu::Features::empty()
    };
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("yanshi-shared-compute-device"),
            required_features,
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        })
        .await
        .map_err(|e| format!("no_device:{e:?}"))?;

    let lost = Arc::new(AtomicBool::new(false));
    let lost_for_cb = Arc::clone(&lost);
    device.set_device_lost_callback(move |reason, message| {
        lost_for_cb.store(true, Ordering::Release);
        evict_if_matching(&HW_DEVICE, &lost_for_cb);
        evict_if_matching(&SW_DEVICE, &lost_for_cb);
        eprintln!("yanshi-gpu: shared device lost ({reason:?}): {message}");
    });
    device.on_uncaptured_error(Box::new(|e| {
        eprintln!("PROBE WGPU 真错误：{e:?}");
    }));

    let shared = SharedGpuDevice {
        device,
        queue,
        adapter_info,
        device_class,
        lost,
    };

    if let Ok(mut guard) = slot.lock() {
        if guard.as_ref().is_none_or(SharedGpuDevice::is_lost) {
            *guard = Some(shared.clone());
        }
    }
    if !matches!(device_class, DeviceClass::Cpu) && allow_software {
        let hw_slot = HW_DEVICE.get_or_init(|| Mutex::new(None));
        if let Ok(mut guard) = hw_slot.lock() {
            if guard.as_ref().is_none_or(SharedGpuDevice::is_lost) {
                *guard = Some(shared.clone());
            }
        }
    }

    Ok(shared)
}

/// 跨管线共享显存缓冲池默认预算（1280 MiB，可通过 `YANSHI_GPU_POOL_BUDGET_MB` 覆盖）。
pub(crate) const DEFAULT_SHARED_POOL_BUDGET_BYTES: u64 = 1280 * 1024 * 1024;

static SHARED_POOL_USED_BYTES: AtomicU64 = AtomicU64::new(0);

/// 读取跨管线统一的显存缓冲池预算（字节）。
#[must_use]
pub(crate) fn shared_pool_budget_bytes() -> u64 {
    std::env::var("YANSHI_GPU_POOL_BUDGET_MB")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|mb| mb.saturating_mul(1024 * 1024))
        .unwrap_or(DEFAULT_SHARED_POOL_BUDGET_BYTES)
}

/// 当前已计入跨管线共享缓冲池的显存字节数。
#[must_use]
pub(crate) fn shared_pool_used_bytes() -> u64 {
    SHARED_POOL_USED_BYTES.load(Ordering::Acquire)
}

/// 尝试为缓冲池预留 `bytes` 字节显存配额；若超出全局预算返回 `false`。
#[must_use]
pub(crate) fn try_reserve_pool_bytes(bytes: u64) -> bool {
    let budget = shared_pool_budget_bytes();
    let mut cur = SHARED_POOL_USED_BYTES.load(Ordering::Acquire);
    loop {
        let Some(next) = cur.checked_add(bytes) else {
            return false;
        };
        if next > budget {
            return false;
        }
        match SHARED_POOL_USED_BYTES.compare_exchange_weak(
            cur,
            next,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return true,
            Err(observed) => cur = observed,
        }
    }
}

/// 从跨管线共享缓冲池计数中归还 `bytes` 字节配额（饱和减法，防下溢）。
pub(crate) fn release_pool_bytes(bytes: u64) {
    let mut cur = SHARED_POOL_USED_BYTES.load(Ordering::Acquire);
    loop {
        let next = cur.saturating_sub(bytes);
        match SHARED_POOL_USED_BYTES.compare_exchange_weak(
            cur,
            next,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return,
            Err(observed) => cur = observed,
        }
    }
}
