//! 空间多采样模糊（动感模糊 `motion_blur` + 径向缩放模糊 `radial_blur`）WebGPU Compute Shader 加速模块。
//!
//! - 共用单个 `wgpu::Device`、`buffer_pool` 与 `readback_pool`，避免重复建设备与显存抖动。
//! - 默认拒绝软件 CPU 适配器（除非显式 `allow_software = true` 或设置 `YANSHI_GPU_ALLOW_SOFTWARE=1`），
//!   无硬件 GPU 时由调用方无缝回退到 CPU 多线程 SIMD 管线。

use crate::spectral::allow_software_from_env;
use crate::{block_on, supports_sync_init, DeviceClass};

const SHADER_MOTION_BLUR: &str = include_str!("shaders/motion_blur.wgsl");
const SHADER_RADIAL_BLUR: &str = include_str!("shaders/radial_blur.wgsl");
const SHADER_EDGE_DETECT: &str = include_str!("shaders/edge_detect.wgsl");
const SHADER_GEO_WARP: &str = include_str!("shaders/geo_warp.wgsl");
const SHADER_RELIEF: &str = include_str!("shaders/relief.wgsl");
const SHADER_VIGNETTE: &str = include_str!("shaders/vignette.wgsl");

static MOTION_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static RADIAL_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static EDGE_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static GEO_WARP_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static RELIEF_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static VIGNETTE_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SPATIAL_LAST_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 读取空间滤镜 GPU 管线累计命中次数与最近一次执行耗时：
/// `(motion_blur_calls, radial_blur_calls, edge_detect_calls, geo_warp_calls, relief_calls, vignette_calls, last_us)`。
#[must_use]
pub fn spatial_blur_gpu_stats() -> (u64, u64, u64, u64, u64, u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    (
        MOTION_CALLS.load(Relaxed),
        RADIAL_CALLS.load(Relaxed),
        EDGE_CALLS.load(Relaxed),
        GEO_WARP_CALLS.load(Relaxed),
        RELIEF_CALLS.load(Relaxed),
        VIGNETTE_CALLS.load(Relaxed),
        SPATIAL_LAST_US.load(Relaxed),
    )
}


/// 空间多采样模糊 GPU 加速最小像素阈值（按适配器等级区分）。
#[must_use]
pub const fn spatial_blur_min_pixels(class: DeviceClass) -> usize {
    match class {
        DeviceClass::Discrete => 131_072,
        DeviceClass::Integrated | DeviceClass::Virtual => 262_144,
        DeviceClass::Cpu | DeviceClass::Other => usize::MAX,
    }
}

/// 空间多采样模糊 WebGPU Compute 运行时（覆盖动感模糊与径向缩放模糊）。
pub struct SpatialBlurGpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    motion_pipeline: wgpu::ComputePipeline,
    radial_pipeline: wgpu::ComputePipeline,
    edge_pipeline: wgpu::ComputePipeline,
    geo_warp_pipeline: wgpu::ComputePipeline,
    relief_pipeline: wgpu::ComputePipeline,
    vignette_pipeline: wgpu::ComputePipeline,
    buffer_pool: std::sync::Mutex<Vec<(u64, u32, wgpu::Buffer)>>,
    readback_pool: std::sync::Mutex<Option<(u64, wgpu::Buffer)>>,
    upload_scratch: std::sync::Mutex<Vec<u8>>,
    adapter_note: String,
    device_class: DeviceClass,
}

impl SpatialBlurGpu {
    const MAX_POOLED_BUFFERS: usize = 12;
    const MAX_POOL_BYTES: u64 = 256 * 1024 * 1024;

    /// 同步初始化空间模糊 GPU 运行时（默认拒绝软件 CPU 适配器，除非设置 `YANSHI_GPU_ALLOW_SOFTWARE=1`）。
    pub fn new() -> Result<Self, String> {
        Self::new_with_options(allow_software_from_env())
    }

    /// 同步初始化空间模糊 GPU 运行时，可显式指定是否允许软件渲染器（供测试/CI 验证）。
    pub fn new_with_options(allow_software: bool) -> Result<Self, String> {
        if !supports_sync_init() {
            return Err("sync_init_unsupported_on_wasm32".to_owned());
        }
        block_on(Self::new_async(allow_software))
    }

    /// 异步初始化空间模糊 GPU 运行时（Native 与 wasm32 通用）。
    pub async fn new_async(allow_software: bool) -> Result<Self, String> {
        let shared = crate::shared_device::acquire_shared_device(allow_software).await?;
        let device = shared.device;
        let queue = shared.queue;
        let device_class = shared.device_class;
        let adapter_note = format!("spatial-blur-gpu:{}", shared.adapter_info);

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

        let motion_pipeline = make_pipeline("motion-blur-pipeline", SHADER_MOTION_BLUR);
        let radial_pipeline = make_pipeline("radial-blur-pipeline", SHADER_RADIAL_BLUR);
        let edge_pipeline = make_pipeline("edge-detect-pipeline", SHADER_EDGE_DETECT);
        let geo_warp_pipeline = make_pipeline("geo-warp-pipeline", SHADER_GEO_WARP);
        let relief_pipeline = make_pipeline("relief-pipeline", SHADER_RELIEF);
        let vignette_pipeline = make_pipeline("vignette-pipeline", SHADER_VIGNETTE);

        Ok(Self {
            device,
            queue,
            motion_pipeline,
            radial_pipeline,
            edge_pipeline,
            geo_warp_pipeline,
            relief_pipeline,
            vignette_pipeline,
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
                label: Some("spatial-blur-readback"),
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

    fn dispatch_2d(
        &self,
        pipeline: &wgpu::ComputePipeline,
        uniform_bytes: &[u8],
        pixels: &mut [f32],
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        let total_px = (width as usize).saturating_mul(height as usize);
        if total_px == 0 {
            return Ok(());
        }
        let t0 = std::time::Instant::now();
        if pixels.len() != total_px * 4 {
            return Err("spatial_blur_pixels_length_mismatch".to_owned());
        }
        let byte_len = pixels.len() * 4;
        if byte_len as u64 > self.device.limits().max_storage_buffer_binding_size as u64 {
            return Err("spatial_blur_exceeds_max_binding_size".to_owned());
        }

        let u_usage = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;
        let s_usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let out_usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;

        let u_buf = self.upload_bytes("sb-u", uniform_bytes, wgpu::BufferUsages::UNIFORM);

        let mut src_bytes = self
            .upload_scratch
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default();
        src_bytes.clear();
        src_bytes.reserve(byte_len);
        for &v in pixels.iter() {
            src_bytes.extend_from_slice(&v.to_le_bytes());
        }
        let src_buf = self.upload_bytes("sb-src", &src_bytes, wgpu::BufferUsages::STORAGE);
        if src_bytes.capacity() <= 64 * 1024 * 1024 {
            src_bytes.clear();
            if let Ok(mut g) = self.upload_scratch.lock() {
                *g = src_bytes;
            }
        }
        let dst_buf = self.acquire_buffer("sb-dst", byte_len as u64, out_usage);
        let copy_len = ((byte_len + 3) & !3) as u64;
        let staging = self.acquire_staging(copy_len);

        let bg_layout = pipeline.get_bind_group_layout(0);
        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sb-bg"),
            layout: &bg_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: u_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: src_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: dst_buf.as_entire_binding(),
                },
            ],
        });

        let wg_x = width.div_ceil(16);
        let wg_y = height.div_ceil(16);
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("sb-enc"),
            });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("sb-pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(wg_x, wg_y, 1);
        }
        // 单次提交合并 Compute 与回读拷贝，消除第二次 queue.submit 与中间 Vec<u8> 分配
        enc.copy_buffer_to_buffer(&dst_buf, 0, &staging, 0, copy_len);
        self.queue.submit(Some(enc.finish()));

        let res = self.finish_readback_with(staging, byte_len, copy_len, |raw| {
            for (dst, c) in pixels.iter_mut().zip(raw.chunks_exact(4)) {
                *dst = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            }
        });
        self.release_buffer(u_buf, u_usage);
        self.release_buffer(src_buf, s_usage);
        self.release_buffer(dst_buf, out_usage);
        res?;
        SPATIAL_LAST_US.store(t0.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    /// 原地对预乘 RGBA `f32` 图像执行动感模糊（`samples` 范围为 `2..=64`）。
    pub fn apply_motion_blur(
        &self,
        pixels: &mut [f32],
        width: u32,
        height: u32,
        distance: f32,
        dx: f32,
        dy: f32,
        samples: u32,
    ) -> Result<(), String> {
        if samples < 2 || distance <= 0.0 {
            return Ok(());
        }
        let scale = 1.0 / samples as f32;
        let mut u = [0u8; 32];
        u[0..4].copy_from_slice(&width.to_le_bytes());
        u[4..8].copy_from_slice(&height.to_le_bytes());
        u[8..12].copy_from_slice(&samples.to_le_bytes());
        u[16..20].copy_from_slice(&distance.to_le_bytes());
        u[20..24].copy_from_slice(&dx.to_le_bytes());
        u[24..28].copy_from_slice(&dy.to_le_bytes());
        u[28..32].copy_from_slice(&scale.to_le_bytes());
        self.dispatch_2d(&self.motion_pipeline, &u, pixels, width, height)?;
        MOTION_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    /// 原地对预乘 RGBA `f32` 图像执行径向缩放模糊（`samples` 范围为 `2..=32`）。
    #[allow(clippy::too_many_arguments)]
    pub fn apply_radial_blur(
        &self,
        pixels: &mut [f32],
        width: u32,
        height: u32,
        cx: f32,
        cy: f32,
        samples: u32,
        step_t: f32,
        inv_n: f32,
    ) -> Result<(), String> {
        if samples < 2 {
            return Ok(());
        }
        let mut u = [0u8; 32];
        u[0..4].copy_from_slice(&width.to_le_bytes());
        u[4..8].copy_from_slice(&height.to_le_bytes());
        u[8..12].copy_from_slice(&samples.to_le_bytes());
        u[16..20].copy_from_slice(&cx.to_le_bytes());
        u[20..24].copy_from_slice(&cy.to_le_bytes());
        u[24..28].copy_from_slice(&step_t.to_le_bytes());
        u[28..32].copy_from_slice(&inv_n.to_le_bytes());
        self.dispatch_2d(&self.radial_pipeline, &u, pixels, width, height)?;
        RADIAL_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    /// 原地对预乘 RGBA `f32` 图像执行 3×3 Sobel 边缘检测。
    pub fn apply_edge_detect(
        &self,
        pixels: &mut [f32],
        width: u32,
        height: u32,
        strength: f32,
    ) -> Result<(), String> {
        if width < 2 || height < 2 || strength <= 0.0 {
            return Ok(());
        }
        let mut u = [0u8; 16];
        u[0..4].copy_from_slice(&width.to_le_bytes());
        u[4..8].copy_from_slice(&height.to_le_bytes());
        u[8..12].copy_from_slice(&strength.to_le_bytes());
        self.dispatch_2d(&self.edge_pipeline, &u, pixels, width, height)?;
        EDGE_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    /// 原地对预乘 RGBA `f32` 图像执行统一几何逆映射（镜头畸变/色差/暗角 + 透视单应性 + 16-tap Catmull-Rom）。
    #[allow(clippy::too_many_arguments)]
    pub fn apply_geo_warp(
        &self,
        pixels: &mut [f32],
        width: u32,
        height: u32,
        hom: Option<[f32; 8]>,
        k1: f32,
        k2: f32,
        tca_r: f32,
        tca_b: f32,
        v1: f32,
        v2: f32,
        scale: f32,
        wf: f32,
        hf: f32,
        fox: f32,
        foy: f32,
    ) -> Result<(), String> {
        let mut u = [0u8; 96];
        u[0..4].copy_from_slice(&width.to_le_bytes());
        u[4..8].copy_from_slice(&height.to_le_bytes());
        let (has_hom, h) = match hom {
            Some(arr) => (1u32, arr),
            None => (0u32, [0.0f32; 8]),
        };
        u[8..12].copy_from_slice(&has_hom.to_le_bytes());
        let inv_scale = 1.0 / scale;
        let floats: [f32; 20] = [
            h[0], h[1], h[2], h[3],
            h[4], h[5], h[6], h[7],
            k1, k2, tca_r, tca_b,
            v1, v2, scale, inv_scale,
            wf, hf, fox, foy,
        ];
        for (i, v) in floats.iter().enumerate() {
            let off = 16 + i * 4;
            u[off..off + 4].copy_from_slice(&v.to_le_bytes());
        }
        self.dispatch_2d(&self.geo_warp_pipeline, &u, pixels, width, height)?;
        GEO_WARP_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    /// 原地对预乘 RGBA `f32` 图像执行定向浮雕光照（Luma 或 Alpha 高度图）。
    #[allow(clippy::too_many_arguments)]
    pub fn apply_relief(
        &self,
        pixels: &mut [f32],
        width: u32,
        height: u32,
        is_alpha_height: bool,
        half_gain: f32,
        lx: f32,
        ly: f32,
        strength: f32,
    ) -> Result<(), String> {
        if width < 3 || height < 3 || strength <= 0.0 {
            return Ok(());
        }
        let mut u = [0u8; 32];
        u[0..4].copy_from_slice(&width.to_le_bytes());
        u[4..8].copy_from_slice(&height.to_le_bytes());
        u[8..12].copy_from_slice(&u32::from(is_alpha_height).to_le_bytes());
        u[16..20].copy_from_slice(&half_gain.to_le_bytes());
        u[20..24].copy_from_slice(&lx.to_le_bytes());
        u[24..28].copy_from_slice(&ly.to_le_bytes());
        u[28..32].copy_from_slice(&strength.to_le_bytes());
        self.dispatch_2d(&self.relief_pipeline, &u, pixels, width, height)?;
        RELIEF_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    /// 原地对预乘 RGBA `f32` 图像执行暗角衰减（sRGB 感知空间平滑衰减）。
    #[allow(clippy::too_many_arguments)]
    pub fn apply_vignette(
        &self,
        pixels: &mut [f32],
        width: u32,
        height: u32,
        origin_minus_cx: f32,
        origin_minus_cy: f32,
        inv_max: f32,
        radius: f32,
        inv_soft: f32,
        strength: f32,
    ) -> Result<(), String> {
        if width == 0 || height == 0 || strength <= 0.0 {
            return Ok(());
        }
        let radius_sq = radius * radius;
        let mut u = [0u8; 48];
        u[0..4].copy_from_slice(&width.to_le_bytes());
        u[4..8].copy_from_slice(&height.to_le_bytes());
        u[16..20].copy_from_slice(&origin_minus_cx.to_le_bytes());
        u[20..24].copy_from_slice(&origin_minus_cy.to_le_bytes());
        u[24..28].copy_from_slice(&inv_max.to_le_bytes());
        u[28..32].copy_from_slice(&radius.to_le_bytes());
        u[32..36].copy_from_slice(&radius_sq.to_le_bytes());
        u[36..40].copy_from_slice(&inv_soft.to_le_bytes());
        u[40..44].copy_from_slice(&strength.to_le_bytes());
        self.dispatch_2d(&self.vignette_pipeline, &u, pixels, width, height)?;
        VIGNETTE_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spatial_blur_motion_and_radial_compile_and_execute_on_lavapipe() {
        let gpu = match SpatialBlurGpu::new_with_options(true) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("无 GPU/软件 Vulkan 适配器，跳过空间模糊着色器测试: {e}");
                return;
            }
        };
        let (w, h) = (32u32, 24u32);
        let mut px = vec![0.0f32; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                px[idx] = x as f32 / w as f32;
                px[idx + 1] = y as f32 / h as f32;
                px[idx + 2] = 0.5;
                px[idx + 3] = 1.0;
            }
        }
        let mut m_px = px.clone();
        gpu.apply_motion_blur(&mut m_px, w, h, 8.0, 0.8, 0.6, 12)
            .expect("GPU motion_blur failed");
        assert!(m_px.iter().all(|v| v.is_finite()));

        let mut r_px = px.clone();
        gpu.apply_radial_blur(&mut r_px, w, h, 16.0, 12.0, 10, 0.04, 0.1)
            .expect("GPU radial_blur failed");
        assert!(r_px.iter().all(|v| v.is_finite()));

        let mut e_px = px.clone();
        gpu.apply_edge_detect(&mut e_px, w, h, 1.5)
            .expect("GPU edge_detect failed");
        assert!(e_px.iter().all(|v| v.is_finite()));

        let mut g_px = px;
        gpu.apply_geo_warp(
            &mut g_px,
            w,
            h,
            None,
            -0.12,
            0.03,
            1.005,
            0.995,
            0.1,
            0.05,
            1.0,
            w as f32,
            h as f32,
            0.0,
            0.0,
        )
        .expect("GPU geo_warp failed");
        assert!(g_px.iter().all(|v| v.is_finite()));

        gpu.apply_relief(&mut g_px, w, h, false, 1.5, 0.7, 0.7, 0.8)
            .expect("GPU relief failed");
        assert!(g_px.iter().all(|v| v.is_finite()));

        gpu.apply_vignette(&mut g_px, w, h, -16.0, -12.0, 0.05, 0.4, 2.0, 0.7)
            .expect("GPU vignette failed");
        assert!(g_px.iter().all(|v| v.is_finite()));
    }
}
