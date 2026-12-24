//! 跨管线共享的 `wgpu::Device` / `wgpu::Queue` 缓存。
//!
//! 避免 `SpectralGpuEngine`、`ColorLutGpu`、`SpatialBlurGpu` 各自重复创建独立的
//! Vulkan/Metal/DX12 逻辑设备与驱动线程池，同时保持默认拒绝软件 CPU 适配器的回退策略。

use crate::DeviceClass;
use std::sync::{Mutex, OnceLock};

/// 共享的逻辑设备句柄（`wgpu::Device` 与 `wgpu::Queue` 内部均为轻量引用计数克隆）。
#[derive(Clone)]
pub(crate) struct SharedGpuDevice {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub adapter_info: String,
    pub device_class: DeviceClass,
}

static HW_DEVICE: OnceLock<Mutex<Option<SharedGpuDevice>>> = OnceLock::new();
static SW_DEVICE: OnceLock<Mutex<Option<SharedGpuDevice>>> = OnceLock::new();

/// 获取或初始化共享的 `wgpu::Device` 与 `wgpu::Queue`。
///
/// - `allow_software = false`：仅接受硬件 GPU（`Discrete`/`Integrated`/`Virtual`），若仅存在软件 CPU 适配器则返回错误供调用方回退 CPU。
/// - `allow_software = true`：允许复用软件渲染器（如 Lavapipe）供测试/CI 验证。
pub(crate) async fn acquire_shared_device(
    allow_software: bool,
) -> Result<SharedGpuDevice, String> {
    let slot = if allow_software {
        SW_DEVICE.get_or_init(|| Mutex::new(None))
    } else {
        HW_DEVICE.get_or_init(|| Mutex::new(None))
    };

    if let Ok(guard) = slot.lock() {
        if let Some(cached) = guard.as_ref() {
            return Ok(cached.clone());
        }
    }

    // 若允许软件渲染器但硬件设备已经就绪，优先直接复用硬件设备
    if allow_software {
        if let Some(hw_slot) = HW_DEVICE.get() {
            if let Ok(guard) = hw_slot.lock() {
                if let Some(cached) = guard.as_ref() {
                    return Ok(cached.clone());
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
    device.on_uncaptured_error(Box::new(|e| {
        eprintln!("PROBE WGPU 真错误：{e:?}");
    }));

    let shared = SharedGpuDevice {
        device,
        queue,
        adapter_info,
        device_class,
    };

    if let Ok(mut guard) = slot.lock() {
        if guard.is_none() {
            *guard = Some(shared.clone());
        }
    }
    if !matches!(device_class, DeviceClass::Cpu) && allow_software {
        let hw_slot = HW_DEVICE.get_or_init(|| Mutex::new(None));
        if let Ok(mut guard) = hw_slot.lock() {
            if guard.is_none() {
                *guard = Some(shared.clone());
            }
        }
    }

    Ok(shared)
}
