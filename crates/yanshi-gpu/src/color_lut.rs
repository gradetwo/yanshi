//! 3D 颜色 LUT（三线性插值）WebGPU Compute Shader 加速模块。
//!
//! - 与 `yanshi-render::simd::color_lut_row` 保持逐通道数值一致（预乘 RGBA `f32`，`alpha <= 0` 跳过）。
//! - 默认拒绝软件 CPU 适配器（除非显式 `allow_software = true` 或设置 `YANSHI_GPU_ALLOW_SOFTWARE=1`），
//!   无硬件 GPU 时由调用方无缝回退到 CPU 多线程 SIMD 管线。

use crate::spectral::allow_software_from_env;
use crate::{block_on, supports_sync_init, DeviceClass};

const SHADER_COLOR_LUT_3D: &str = include_str!("shaders/color_lut_3d.wgsl");

static COLOR_LUT_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static COLOR_LUT_LAST_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 读取 3D Color LUT GPU 管线累计命中次数与最近一次执行耗时（微秒）。
#[must_use]
pub fn color_lut_gpu_stats() -> (u64, u64) {
    (
        COLOR_LUT_CALLS.load(std::sync::atomic::Ordering::Relaxed),
        COLOR_LUT_LAST_US.load(std::sync::atomic::Ordering::Relaxed),
    )
}


/// 单次派发最大像素数（4M 像素 = 64 MiB，满足 WebGPU 单维 65535 workgroup 与显存预算）。
const MAX_CHUNK_PIXELS: usize = 4_194_304;

/// 3D Color LUT GPU 加速最小像素阈值（按适配器等级区分）。
#[must_use]
pub const fn color_lut_min_pixels(class: DeviceClass) -> usize {
    match class {
        DeviceClass::Discrete => 262_144,
        DeviceClass::Integrated | DeviceClass::Virtual => 1_000_000,
        DeviceClass::Cpu | DeviceClass::Other => usize::MAX,
    }
}

/// 3D Color LUT WebGPU Compute 运行时，带 GPU 缓冲池与 staging 回读复用。
pub struct ColorLutGpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    buffer_pool: std::sync::Mutex<Vec<(u64, u32, wgpu::Buffer)>>,
    readback_pool: std::sync::Mutex<Option<(u64, wgpu::Buffer)>>,
    upload_scratch: std::sync::Mutex<Vec<u8>>,
    adapter_note: String,
    device_class: DeviceClass,
}

impl ColorLutGpu {
    const MAX_POOLED_BUFFERS: usize = 12;
    const MAX_POOL_BYTES: u64 = 128 * 1024 * 1024;

    /// 同步初始化 3D LUT GPU 运行时（默认拒绝软件 CPU 适配器，除非设置 `YANSHI_GPU_ALLOW_SOFTWARE=1`）。
    pub fn new() -> Result<Self, String> {
        Self::new_with_options(allow_software_from_env())
    }

    /// 同步初始化 3D LUT GPU 运行时，可显式指定是否允许软件渲染器（供测试/CI 验证）。
    pub fn new_with_options(allow_software: bool) -> Result<Self, String> {
        if !supports_sync_init() {
            return Err("sync_init_unsupported_on_wasm32".to_owned());
        }
        block_on(Self::new_async(allow_software))
    }

    /// 异步初始化 3D LUT GPU 运行时（Native 与 wasm32 通用）。
    pub async fn new_async(allow_software: bool) -> Result<Self, String> {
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
        let adapter_note = format!(
            "color-lut-gpu:{:?}:{:?}:{}",
            info.backend, info.device_type, info.name
        );

        if device_class == DeviceClass::Cpu && !allow_software {
            return Err(format!("software_adapter_skipped:{adapter_note}"));
        }

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("yanshi-color-lut-gpu-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::Performance,
                trace: wgpu::Trace::Off,
            })
            .await
            .map_err(|e| format!("no_device:{e:?}"))?;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("color-lut-3d-shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER_COLOR_LUT_3D.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("color-lut-3d-pipeline"),
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });

        Ok(Self {
            device,
            queue,
            pipeline,
            buffer_pool: std::sync::Mutex::new(Vec::new()),
            readback_pool: std::sync::Mutex::new(None),
            upload_scratch: std::sync::Mutex::new(Vec::new()),
            adapter_note,
            device_class,
        })
    }

    /// 返回适配器描述信息。
    #[must_use]
    pub fn adapter_note(&self) -> &str {
        &self.adapter_note
    }

    /// 返回适配器等级。
    #[must_use]
    pub fn device_class(&self) -> DeviceClass {
        self.device_class
    }

    /// 判断是否为硬件加速设备。
    #[must_use]
    pub fn is_hardware_accelerated(&self) -> bool {
        !matches!(self.device_class, DeviceClass::Cpu)
    }

    fn acquire_buffer(&self, label: &str, size_bytes: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        let want = (size_bytes.max(16) + 15) & !15;
        let usage_bits = usage.bits();
        if let Ok(mut pool) = self.buffer_pool.lock() {
            if let Some(pos) = pool
                .iter()
                .position(|(cap, u, _)| *u == usage_bits && *cap >= want && *cap <= want.saturating_mul(2))
            {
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
            if pool.len() < Self::MAX_POOLED_BUFFERS && total.saturating_add(size) <= Self::MAX_POOL_BYTES {
                pool.push((size, usage.bits(), buf));
            }
        }
    }

    fn upload_bytes(&self, label: &str, bytes: &[u8], usage: wgpu::BufferUsages) -> wgpu::Buffer {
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
                label: Some("color-lut-readback"),
                size: copy_len.next_power_of_two().max(4096),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
        }
    }

    fn finish_readback_with<T, F: FnOnce(&[u8]) -> T>(
        &self,
        staging: wgpu::Buffer,
        byte_len: usize,
        copy_len: u64,
        decode: F,
    ) -> Result<T, String> {
        let slice = staging.slice(..copy_len);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = self.device.poll(wgpu::PollType::Wait);
        let res = match rx.recv_timeout(std::time::Duration::from_secs(30)) {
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
        if res.is_ok() {
            if let Ok(mut slot) = self.readback_pool.lock() {
                *slot = Some((staging.size(), staging));
            }
        }
        res
    }

    /// 原地对预乘 RGBA `f32` 像素缓冲应用 3D Color LUT（自动按 4M 像素分块，零额外显存泄漏）。
    pub fn apply_color_lut(
        &self,
        pixels: &mut [f32],
        size: u32,
        table: &[f32],
    ) -> Result<(), String> {
        let sz = size as usize;
        if sz < 2 || table.len() != sz * sz * sz * 3 {
            return Err("invalid_lut_dimensions".to_owned());
        }
        if !pixels.len().is_multiple_of(4) {
            return Err("pixels_not_rgba".to_owned());
        }
        let total_px = pixels.len() / 4;
        if total_px == 0 {
            return Ok(());
        }
        let t0 = std::time::Instant::now();

        let u_usage = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;
        let s_usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let rw_usage =
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC;

        let mut table_bytes = Vec::with_capacity(table.len() * 4);
        for &v in table {
            table_bytes.extend_from_slice(&v.to_le_bytes());
        }
        let lut_buf = self.upload_bytes("color-lut-table", &table_bytes, wgpu::BufferUsages::STORAGE);

        let y_stride = size * 3;
        let z_stride = size * size * 3;
        let bg_layout = self.pipeline.get_bind_group_layout(0);

        let mut chunk_bytes = self
            .upload_scratch
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default();
        let mut offset_px = 0usize;
        let mut result: Result<(), String> = Ok(());
        while offset_px < total_px {
            let chunk_px = (total_px - offset_px).min(MAX_CHUNK_PIXELS);
            let slice = &mut pixels[offset_px * 4..(offset_px + chunk_px) * 4];
            let byte_len = slice.len() * 4;
            let copy_len = ((byte_len + 3) & !3) as u64;

            let mut u_bytes = [0u8; 16];
            u_bytes[0..4].copy_from_slice(&(chunk_px as u32).to_le_bytes());
            u_bytes[4..8].copy_from_slice(&size.to_le_bytes());
            u_bytes[8..12].copy_from_slice(&y_stride.to_le_bytes());
            u_bytes[12..16].copy_from_slice(&z_stride.to_le_bytes());
            let u_buf = self.upload_bytes("color-lut-u", &u_bytes, wgpu::BufferUsages::UNIFORM);

            chunk_bytes.clear();
            chunk_bytes.reserve(byte_len);
            for &v in slice.iter() {
                chunk_bytes.extend_from_slice(&v.to_le_bytes());
            }
            let px_buf = self.upload_bytes(
                "color-lut-px",
                &chunk_bytes,
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            );
            let staging = self.acquire_staging(copy_len);

            let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("color-lut-bg"),
                layout: &bg_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: u_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: lut_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: px_buf.as_entire_binding(),
                    },
                ],
            });

            let wg_x = (chunk_px as u32).div_ceil(256);
            let mut enc = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("color-lut-enc"),
                });
            {
                let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("color-lut-pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &bg, &[]);
                pass.dispatch_workgroups(wg_x, 1, 1);
            }
            // 单次提交合并 Compute 与回读拷贝，消除第二次 queue.submit 驱动开销
            enc.copy_buffer_to_buffer(&px_buf, 0, &staging, 0, copy_len);
            self.queue.submit(Some(enc.finish()));

            let read_res = self.finish_readback_with(staging, byte_len, copy_len, |raw| {
                for (dst, c) in slice.iter_mut().zip(raw.chunks_exact(4)) {
                    *dst = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                }
            });
            self.release_buffer(u_buf, u_usage);
            self.release_buffer(px_buf, rw_usage);

            if let Err(e) = read_res {
                result = Err(e);
                break;
            }
            offset_px += chunk_px;
        }
        if chunk_bytes.capacity() <= 64 * 1024 * 1024 {
            chunk_bytes.clear();
            if let Ok(mut g) = self.upload_scratch.lock() {
                *g = chunk_bytes;
            }
        }
        self.release_buffer(lut_buf, s_usage);
        result?;

        COLOR_LUT_LAST_US.store(t0.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        COLOR_LUT_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cpu_reference_lut(pixels: &mut [f32], size: usize, table: &[f32]) {
        let scale = (size - 1) as f32;
        let max_lo = size - 2;
        let y_stride = size * 3;
        let z_stride = size * size * 3;
        for p in pixels.chunks_exact_mut(4) {
            let alpha = p[3];
            if alpha <= 0.0 {
                continue;
            }
            let col = if alpha == 1.0 {
                [p[0], p[1], p[2]]
            } else {
                [p[0] / alpha, p[1] / alpha, p[2] / alpha]
            };
            let pr = col[0].clamp(0.0, 1.0) * scale;
            let pg = col[1].clamp(0.0, 1.0) * scale;
            let pb = col[2].clamp(0.0, 1.0) * scale;
            let r0 = (pr as usize).min(max_lo);
            let g0 = (pg as usize).min(max_lo);
            let b0 = (pb as usize).min(max_lo);
            let fr = pr - r0 as f32;
            let fg = pg - g0 as f32;
            let fb = pb - b0 as f32;
            let i000 = b0 * z_stride + g0 * y_stride + r0 * 3;
            let mut out = [0.0f32; 3];
            for c in 0..3 {
                let v000 = table[i000 + c];
                let v100 = table[i000 + 3 + c];
                let v010 = table[i000 + y_stride + c];
                let v110 = table[i000 + y_stride + 3 + c];
                let v001 = table[i000 + z_stride + c];
                let v101 = table[i000 + z_stride + 3 + c];
                let v011 = table[i000 + z_stride + y_stride + c];
                let v111 = table[i000 + z_stride + y_stride + 3 + c];
                let c00 = v000 + (v100 - v000) * fr;
                let c10 = v010 + (v110 - v010) * fr;
                let c01 = v001 + (v101 - v001) * fr;
                let c11 = v011 + (v111 - v011) * fr;
                let c0 = c00 + (c10 - c00) * fg;
                let c1 = c01 + (c11 - c01) * fg;
                out[c] = (c0 + (c1 - c0) * fb).clamp(0.0, 1.0);
            }
            if alpha == 1.0 {
                p[0] = out[0];
                p[1] = out[1];
                p[2] = out[2];
            } else {
                p[0] = out[0] * alpha;
                p[1] = out[1] * alpha;
                p[2] = out[2] * alpha;
            }
        }
    }

    #[test]
    fn color_lut_gpu_matches_cpu_trilinear_on_lavapipe() {
        let gpu = match ColorLutGpu::new_with_options(true) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("无任何 GPU/软件 Vulkan 适配器，跳过 3D LUT 着色器测试：{e}");
                return;
            }
        };
        let size = 9usize;
        let mut table = Vec::with_capacity(size * size * size * 3);
        for b in 0..size {
            for g in 0..size {
                for r in 0..size {
                    let rf = r as f32 / (size - 1) as f32;
                    let gf = g as f32 / (size - 1) as f32;
                    let bf = b as f32 / (size - 1) as f32;
                    // 非线性暖色调胶片曲线
                    table.push((rf * 0.92 + 0.05 * gf).clamp(0.0, 1.0));
                    table.push((gf * gf * 0.6 + gf * 0.4).clamp(0.0, 1.0));
                    table.push((bf * 0.85 + 0.04).clamp(0.0, 1.0));
                }
            }
        }

        let mut pixels_gpu = Vec::with_capacity(512 * 4);
        for i in 0..512usize {
            let a = match i % 5 {
                0 => 0.0,
                1 => 1.0,
                _ => ((i % 7) as f32 + 1.0) / 8.0,
            };
            let r = ((i * 37) % 256) as f32 / 255.0 * a;
            let g = ((i * 73) % 256) as f32 / 255.0 * a;
            let b = ((i * 113) % 256) as f32 / 255.0 * a;
            pixels_gpu.extend_from_slice(&[r, g, b, a]);
        }
        let mut pixels_cpu = pixels_gpu.clone();

        gpu.apply_color_lut(&mut pixels_gpu, size as u32, &table)
            .expect("GPU 3D LUT 执行失败");
        cpu_reference_lut(&mut pixels_cpu, size, &table);

        let max_err = pixels_gpu
            .iter()
            .zip(pixels_cpu.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_err < 1e-5,
            "3D Color LUT GPU 与 CPU 误差过大: max_err={max_err}"
        );
    }
}
