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
const SHADER_COLOR_LUT: &str = include_str!("shaders/color_lut_3d.wgsl");
const SHADER_COLOR_ADJUST: &str = include_str!("shaders/color_adjust.wgsl");
const SHADER_SEPARABLE_BLUR: &str = include_str!("shaders/separable_blur.wgsl");
const SHADER_BLUR_MIX: &str = include_str!("shaders/blur_mix.wgsl");
const SHADER_COLOR_GRADE: &str = include_str!("shaders/color_grade.wgsl");
const SHADER_COLOR_LUT_1D: &str = include_str!("shaders/color_lut_1d.wgsl");
const SHADER_COLOR_RANGES: &str = include_str!("shaders/color_ranges.wgsl");
const SHADER_PIXELATE: &str = include_str!("shaders/pixelate.wgsl");
const SHADER_CHAIN_QUANTIZE_RGBA8: &str = include_str!("shaders/chain_quantize_rgba8.wgsl");

static MOTION_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static RADIAL_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static EDGE_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static GEO_WARP_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static RELIEF_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static VIGNETTE_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static CHAIN_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static CHAIN_OPS_FUSED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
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

/// 读取 GPU 显存直连滤镜链统计：`(chain_calls, chain_ops_fused)`。
#[must_use]
pub fn spatial_blur_chain_stats() -> (u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    (CHAIN_CALLS.load(Relaxed), CHAIN_OPS_FUSED.load(Relaxed))
}

/// 单次 GPU 显存直连滤镜链中的一个空间滤镜操作（ping-pong 显存直连，零中间 CPU↔GPU 回读）。
#[derive(Clone, Debug)]
pub enum SpatialFilterOp {
    /// 动感模糊。
    MotionBlur {
        /// 模糊距离（像素）。
        distance: f32,
        /// 方向单位向量 X。
        dx: f32,
        /// 方向单位向量 Y。
        dy: f32,
        /// 采样点数（2..=64）。
        samples: u32,
    },
    /// 径向缩放模糊。
    RadialBlur {
        /// 中心 X（局部像素坐标）。
        cx: f32,
        /// 中心 Y（局部像素坐标）。
        cy: f32,
        /// 采样点数（2..=32）。
        samples: u32,
        /// 单步步长。
        step_t: f32,
        /// 1.0 / samples。
        inv_n: f32,
    },
    /// 3×3 Sobel 边缘检测。
    EdgeDetect {
        /// 边缘强度。
        strength: f32,
    },
    /// 统一几何逆映射（镜头校正 + 透视变换 + 16-tap Catmull-Rom）。
    GeoWarp {
        /// 可选透视单应性矩阵前 8 项。
        hom: Option<[f32; 8]>,
        /// 二次径向畸变系数。
        k1: f32,
        /// 四次径向畸变系数。
        k2: f32,
        /// 红通道横向色差缩放。
        tca_r: f32,
        /// 蓝通道横向色差缩放。
        tca_b: f32,
        /// 暗角二次项。
        v1: f32,
        /// 暗角四次项。
        v2: f32,
        /// 自动裁切缩放比。
        scale: f32,
        /// 画布宽。
        wf: f32,
        /// 画布高。
        hf: f32,
        /// 局部原点 X。
        fox: f32,
        /// 局部原点 Y。
        foy: f32,
    },
    /// 定向浮雕光照（Luma 或 Alpha 高度图）。
    Relief {
        /// 是否以 Alpha 为高度源（false 表示 RGB 亮度均值）。
        is_alpha_height: bool,
        /// 0.5 * height_gain。
        half_gain: f32,
        /// 光照方向 X。
        lx: f32,
        /// 光照方向 Y。
        ly: f32,
        /// 浮雕强度。
        strength: f32,
    },
    /// 暗角（sRGB 感知空间平滑衰减）。
    Vignette {
        /// 局部原点减去画布中心 X。
        origin_minus_cx: f32,
        /// 局部原点减去画布中心 Y。
        origin_minus_cy: f32,
        /// 1.0 / max_distance。
        inv_max: f32,
        /// 起始半径。
        radius: f32,
        /// 1.0 / softness。
        inv_soft: f32,
        /// 衰减强度。
        strength: f32,
    },
    /// 3D 颜色查找表（三线性插值，显存就地执行，零中间回读）。
    ColorLut {
        /// LUT 边长（2..=65）。
        size: u32,
        /// 展平的 RGB LUT 表（长度为 `size^3 * 3`）。
        table: Vec<f32>,
    },
    /// 曝光调整（线性空间按 `2^ev` 缩放，显存就地执行，支持半透明 `opacity`）。
    Exposure {
        /// 曝光补偿（EV，`-10.0..=10.0`）。
        ev: f32,
        /// 混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 亮度与对比度调整（显示空间枢轴 + 亮度比保色相，显存就地执行，支持半透明 `opacity`）。
    BrightnessContrast {
        /// 亮度偏移。
        brightness: f32,
        /// 对比度系数。
        contrast: f32,
        /// 混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 饱和度调整（线性亮度插值，显存就地执行，支持半透明 `opacity`）。
    Saturation {
        /// 饱和度系数（`>= 0.0`，`1.0` 为恒等）。
        amount: f32,
        /// 混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 反相（线性空间 `alpha - rgb`，显存就地执行，支持半透明 `opacity`）。
    Invert {
        /// 混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 色阶调整（显示空间黑白点 + gamma，按通道 `0=R, 1=G, 2=B, 3=RGB` 显存就地执行）。
    Levels {
        /// 输入黑点（`0.0..=0.999`）。
        black: f32,
        /// 输入白点（`black+1e-3..=1.0`）。
        white: f32,
        /// 中间调 gamma（`> 0.0`）。
        gamma: f32,
        /// 通道索引：`0=R`, `1=G`, `2=B`, `3=RGB`。
        channel: u32,
        /// 混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 自然饱和度（低饱和像素优先提升，显存就地执行）。
    Vibrance {
        /// 强度（`0.0..=2.0`）。
        amount: f32,
        /// 混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 白平衡（色温与色调线性通道增益，显存就地执行）。
    WhiteBalance {
        /// 色温（`-1.0..=1.0`，正偏暖）。
        temperature: f32,
        /// 色调（`-1.0..=1.0`，正偏品红）。
        tint: f32,
        /// 混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 色调分离（直通通道量化到 `levels` 个台阶，显存就地执行）。
    Posterize {
        /// 台阶数（`2..=64`）。
        levels: u32,
        /// 混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 阈值二值化（Rec.709 亮度阈值输出黑白并保留原 alpha，显存就地执行）。
    Threshold {
        /// 阈值（`0.0..=1.0`）。
        level: f32,
        /// 混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 通道混合 / 三原色校准（3×3 矩阵 + 常量偏移，显存就地执行）。
    ChannelMixer {
        /// 3×3 线性颜色矩阵。
        matrix: [[f32; 3]; 3],
        /// 每通道常量偏移。
        constants: [f32; 3],
        /// 混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 色彩平衡（显示空间阴影/中间调/高光权重映射，显存就地执行）。
    ColorBalance {
        /// 阴影偏移（已预乘 `0.25 * amount`）。
        shadows: [f32; 3],
        /// 中间调偏移（已预乘 `0.25 * amount`）。
        midtones: [f32; 3],
        /// 高光偏移（已预乘 `0.25 * amount`）。
        highlights: [f32; 3],
        /// 混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 分离色调（显示空间阴影/高光平滑过渡 + 线性亮度保持，显存就地执行）。
    SplitToning {
        /// 阴影色调（已预乘 `amount`）。
        shadows: [f32; 3],
        /// 高光色调（已预乘 `amount`）。
        highlights: [f32; 3],
        /// 分界下限 `0.25 + balance * 0.25`。
        lo: f32,
        /// 混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 黑白转换（无色相区间版本，加权灰阶 + 可选着色，显存就地执行）。
    BlackAndWhite {
        /// RGB 灰度权重（缺省 Rec.709）。
        weights: [f32; 3],
        /// 可选着色增益。
        tint: Option<[f32; 3]>,
        /// 混合强度（`0.0..=1.0`）。
        amount: f32,
        /// 图层混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 阴影/高光恢复（显示空间软膝曲线 + 品红调制，显存就地执行）。
    ShadowsHighlights {
        /// 阴影恢复（`-1.0..=1.0`）。
        shadows: f32,
        /// 高光恢复（`-1.0..=1.0`）。
        highlights: f32,
        /// 混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 全局 HSL 调整（色相偏移/饱和度倍率/明度偏移，显存就地执行）。
    Hsl {
        /// 色相归一化偏移（`hue_degrees.clamp(-360.0, 360.0) / 360.0`）。
        hue_shift: f32,
        /// 饱和度倍率（`0.0..=8.0`）。
        saturation: f32,
        /// 明度偏移（`-1.0..=1.0`）。
        lightness: f32,
        /// 混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 曲线调整（4097 项 1D LUT，支持 R/G/B/RGB/Lab L*/HSL H/HSL S 全部 7 通道，显存就地执行）。
    CurvesLut {
        /// 通道编码：`0=R, 1=G, 2=B, 3=RGB, 4=Lab L*, 5=HSL H, 6=HSL S`。
        channel: u32,
        /// 4097 项预采样单调三次曲线查找表。
        lut: Vec<f32>,
        /// 混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 渐变映射（3×1025 项平坦 RGB 1D LUT，按 Rec.709 线性亮度插值，显存就地执行）。
    GradientMapLut {
        /// 长度 3075：`[R(0..1025), G(1025..2050), B(2050..3075)]`。
        lut_rgb: Vec<f32>,
        /// 混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 8 色档 HSL 调整（显示空间色相分档插值，显存就地执行）。
    HslRanges {
        /// 全局色相归一化偏移（`-1.0..=1.0`）。
        hue_shift: f32,
        /// 全局饱和度倍率（`0.0..=8.0`）。
        saturation: f32,
        /// 全局明度偏移（`-1.0..=1.0`）。
        lightness: f32,
        /// 8 色档已钳制偏移 `[hue_turn, sat_delta, light_delta]`。
        ranges: [[f32; 3]; 8],
        /// 混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 8 色档黑白转换（RGB 灰度 + 显示空间色相分档权重缩放 + 可选着色，显存就地执行）。
    BlackAndWhiteRanges {
        /// RGB 灰度权重。
        weights: [f32; 3],
        /// 可选着色增益。
        tint: Option<[f32; 3]>,
        /// 混合强度（`0.0..=1.0`）。
        amount: f32,
        /// 8 色档已钳制权重（`0.0..=2.0`）。
        ranges: [f32; 8],
        /// 图层混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 9 色类可选颜色（ProPhoto 显示空间相对 CMYK 调制，显存就地执行）。
    SelectiveColor {
        /// 9 色类 `[c, m, y, k]` 偏移量。
        ranges: [[f32; 4]; 9],
        /// 非零色类位掩码（bit `0..8`）。
        active_mask: u32,
        /// 混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 像素化 / 马赛克（每块工作组共享内存归约求均值，显存就地执行）。
    Pixelate {
        /// 块边长（像素，`2..=128`）。
        block_size: u32,
        /// 混合不透明度（`0.0..=1.0`）。
        opacity: f32,
    },
    /// 可分离方框模糊（`passes` 趟 H+V ping-pong，边缘按 clamp 复制）。
    BoxBlur {
        /// 模糊半径（像素，建议 `1..=64`）。
        radius: u32,
        /// 迭代趟数（`1..=4`）。
        passes: u32,
    },
    /// 可分离高斯模糊（按 `sigma` 生成归一化 1D 核，H+V 两趟 ping-pong）。
    GaussianBlur {
        /// 高斯标准差（像素，建议 `> 0.0` 且 `<= 64.0`）。
        sigma: f32,
    },
    /// 锐化（非锐化掩模：`src + amount * (src - box_blur(src, radius, 1))`）。
    Sharpen {
        /// 锐化强度（`0.0..=5.0`）。
        amount: f32,
        /// 模糊半径（`1..=8`）。
        radius: u32,
    },
    /// 高通滤镜（`0.5 + (src - box_blur(src, radius, 2))`）。
    HighPass {
        /// 模糊半径（`1..=32`）。
        radius: u32,
    },
    /// 辉光（高光提取 -> 2 趟方框模糊 -> 加性合成）。
    Glow {
        /// 亮度阈值（`0.0..=1.0`）。
        threshold: f32,
        /// 模糊半径（`1..=64`）。
        radius: u32,
        /// 叠加强度（`0.0..=4.0`）。
        intensity: f32,
    },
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
    color_lut_pipeline: wgpu::ComputePipeline,
    color_adjust_pipeline: wgpu::ComputePipeline,
    separable_blur_pipeline: wgpu::ComputePipeline,
    separable_blur_h_tiled_pipeline: wgpu::ComputePipeline,
    separable_blur_v_tiled_pipeline: wgpu::ComputePipeline,
    blur_mix_pipeline: wgpu::ComputePipeline,
    color_grade_pipeline: wgpu::ComputePipeline,
    color_lut_1d_pipeline: wgpu::ComputePipeline,
    color_ranges_pipeline: wgpu::ComputePipeline,
    pixelate_pipeline: wgpu::ComputePipeline,
    chain_quantize_rgba8_pipeline: wgpu::ComputePipeline,
    buffer_pool: std::sync::Mutex<Vec<(u64, u32, wgpu::Buffer)>>,
    readback_pool: std::sync::Mutex<Option<(u64, wgpu::Buffer)>>,
    upload_scratch: std::sync::Mutex<Vec<u8>>,
    adapter_note: String,
    device_class: DeviceClass,
}

enum ChainIo<'a> {
    F32(&'a mut [f32]),
    Rgba8 {
        src: &'a [f32],
        dst: &'a mut [u8],
        bg: Option<[f32; 4]>,
    },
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
        let color_lut_pipeline = make_pipeline("chain-color-lut-pipeline", SHADER_COLOR_LUT);
        let color_adjust_pipeline =
            make_pipeline("chain-color-adjust-pipeline", SHADER_COLOR_ADJUST);
        let sep_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("separable-blur-shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER_SEPARABLE_BLUR.into()),
        });
        let make_sep_entry = |label: &str, entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: None,
                module: &sep_shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let separable_blur_pipeline = make_sep_entry("separable-blur-pipeline", "main");
        let separable_blur_h_tiled_pipeline =
            make_sep_entry("separable-blur-h-tiled-pipeline", "main_h_tiled");
        let separable_blur_v_tiled_pipeline =
            make_sep_entry("separable-blur-v-tiled-pipeline", "main_v_tiled");
        let blur_mix_pipeline = make_pipeline("blur-mix-pipeline", SHADER_BLUR_MIX);
        let color_grade_pipeline = make_pipeline("color-grade-pipeline", SHADER_COLOR_GRADE);
        let color_lut_1d_pipeline = make_pipeline("color-lut-1d-pipeline", SHADER_COLOR_LUT_1D);
        let color_ranges_pipeline = make_pipeline("color-ranges-pipeline", SHADER_COLOR_RANGES);
        let pixelate_pipeline = make_pipeline("pixelate-pipeline", SHADER_PIXELATE);
        let chain_quantize_rgba8_pipeline =
            make_pipeline("chain-quantize-rgba8-pipeline", SHADER_CHAIN_QUANTIZE_RGBA8);

        Ok(Self {
            device,
            queue,
            motion_pipeline,
            radial_pipeline,
            edge_pipeline,
            geo_warp_pipeline,
            relief_pipeline,
            vignette_pipeline,
            color_lut_pipeline,
            color_adjust_pipeline,
            separable_blur_pipeline,
            separable_blur_h_tiled_pipeline,
            separable_blur_v_tiled_pipeline,
            blur_mix_pipeline,
            color_grade_pipeline,
            color_lut_1d_pipeline,
            color_ranges_pipeline,
            pixelate_pipeline,
            chain_quantize_rgba8_pipeline,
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
        SPATIAL_LAST_US.store(
            t0.elapsed().as_micros() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        Ok(())
    }

    /// 原地对预乘 RGBA `f32` 图像执行动感模糊（`samples` 范围为 `2..=64`）。
    #[allow(clippy::too_many_arguments)]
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
            h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], k1, k2, tca_r, tca_b, v1, v2, scale,
            inv_scale, wf, hf, fox, foy,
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

    /// 在 GPU 上执行可分离方框模糊（`passes` 趟 H+V，单次上传 + 单次提交 + 单次回读）。
    pub fn apply_box_blur(
        &self,
        pixels: &mut [f32],
        width: u32,
        height: u32,
        radius: u32,
        passes: u32,
    ) -> Result<(), String> {
        if radius == 0 || passes == 0 {
            return Ok(());
        }
        self.apply_filter_chain(
            pixels,
            width,
            height,
            &[SpatialFilterOp::BoxBlur { radius, passes }],
        )
    }

    /// 在 GPU 上执行可分离高斯模糊（H+V 两趟，单次上传 + 单次提交 + 单次回读）。
    pub fn apply_gaussian_blur(
        &self,
        pixels: &mut [f32],
        width: u32,
        height: u32,
        sigma: f32,
    ) -> Result<(), String> {
        if sigma <= 0.0 {
            return Ok(());
        }
        self.apply_filter_chain(
            pixels,
            width,
            height,
            &[SpatialFilterOp::GaussianBlur { sigma }],
        )
    }

    /// 在 GPU 上执行锐化（非锐化掩模，单次上传 + 单次提交 + 单次回读）。
    pub fn apply_sharpen(
        &self,
        pixels: &mut [f32],
        width: u32,
        height: u32,
        amount: f32,
        radius: u32,
    ) -> Result<(), String> {
        let amt = amount.clamp(0.0, 5.0);
        if amt <= 0.0 {
            return Ok(());
        }
        self.apply_filter_chain(
            pixels,
            width,
            height,
            &[SpatialFilterOp::Sharpen {
                amount: amt,
                radius: radius.clamp(1, 8),
            }],
        )
    }

    /// 在 GPU 上执行高通滤镜（单次上传 + 单次提交 + 单次回读）。
    pub fn apply_high_pass(
        &self,
        pixels: &mut [f32],
        width: u32,
        height: u32,
        radius: u32,
    ) -> Result<(), String> {
        self.apply_filter_chain(
            pixels,
            width,
            height,
            &[SpatialFilterOp::HighPass {
                radius: radius.clamp(1, 32),
            }],
        )
    }

    /// 在 GPU 上执行辉光滤镜（高光提取 + 2 趟方框模糊 + 加性合成，单次提交）。
    pub fn apply_glow(
        &self,
        pixels: &mut [f32],
        width: u32,
        height: u32,
        threshold: f32,
        radius: u32,
        intensity: f32,
    ) -> Result<(), String> {
        let int_c = intensity.clamp(0.0, 4.0);
        if int_c <= 0.0 {
            return Ok(());
        }
        self.apply_filter_chain(
            pixels,
            width,
            height,
            &[SpatialFilterOp::Glow {
                threshold: threshold.clamp(0.0, 1.0),
                radius: radius.clamp(1, 64),
                intensity: int_c,
            }],
        )
    }

    /// 在单一 `CommandEncoder` 与单次 `queue.submit` 内按 ping-pong 显存直连执行多段空间滤镜，
    /// 全程仅上传一次、回读一次，消除滤镜间的全部 CPU↔GPU 往返与同步停顿。
    pub fn apply_filter_chain(
        &self,
        pixels: &mut [f32],
        width: u32,
        height: u32,
        ops: &[SpatialFilterOp],
    ) -> Result<(), String> {
        if ops.is_empty() || width == 0 || height == 0 {
            return Ok(());
        }
        self.apply_filter_chain_inner(width, height, ops, ChainIo::F32(pixels))
    }

    /// 在单一 `CommandEncoder` 与单次 `queue.submit` 内执行多段显存滤镜链，并在链尾直接融合
    /// `f32 -> RGBA8 sRGB` 量化（可选线性背景合成 `bg`），将 PCIe 回读带宽压缩 **4×**（`4 B/px`）。
    pub fn apply_filter_chain_to_rgba8(
        &self,
        src_pixels: &[f32],
        width: u32,
        height: u32,
        ops: &[SpatialFilterOp],
        bg: Option<[f32; 4]>,
        dst_rgba8: &mut [u8],
    ) -> Result<(), String> {
        if width == 0 || height == 0 {
            return Ok(());
        }
        self.apply_filter_chain_inner(
            width,
            height,
            ops,
            ChainIo::Rgba8 {
                src: src_pixels,
                dst: dst_rgba8,
                bg,
            },
        )
    }

    fn apply_filter_chain_inner(
        &self,
        width: u32,
        height: u32,
        ops: &[SpatialFilterOp],
        mut io: ChainIo<'_>,
    ) -> Result<(), String> {
        let pixel_count = (width as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| "spatial_chain_dim_overflow".to_owned())?;
        let expected_len = pixel_count
            .checked_mul(4)
            .ok_or_else(|| "spatial_chain_dim_overflow".to_owned())?;
        let src_slice: &[f32] = match &io {
            ChainIo::F32(p) => p,
            ChainIo::Rgba8 { src, dst, .. } => {
                if dst.len() != expected_len {
                    return Err("spatial_chain_rgba8_len_mismatch".to_owned());
                }
                src
            }
        };
        if src_slice.len() != expected_len {
            return Err(format!(
                "spatial_chain_len_mismatch: got {} expected {}",
                src_slice.len(),
                expected_len
            ));
        }

        let t0 = std::time::Instant::now();
        let byte_len = src_slice.len() * 4;
        let copy_len = ((byte_len as u64 + 3) & !3).max(4);
        let u_usage = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;
        let pp_usage = wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST;

        if byte_len as u64 > self.device.limits().max_storage_buffer_binding_size as u64 {
            return Err("spatial_chain_exceeds_max_binding_size".to_owned());
        }
        let mut src_bytes = self
            .upload_scratch
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default();
        src_bytes.clear();
        if src_bytes.capacity() < byte_len {
            src_bytes.reserve(byte_len - src_bytes.len());
        }
        for &f in src_slice.iter() {
            src_bytes.extend_from_slice(&f.to_le_bytes());
        }
        let buf_a = self.upload_bytes("spatial-chain-a", &src_bytes, pp_usage);
        if src_bytes.capacity() <= 64 * 1024 * 1024 {
            if let Ok(mut g) = self.upload_scratch.lock() {
                *g = src_bytes;
            }
        }
        let buf_b = self.acquire_buffer("spatial-chain-b", byte_len as u64, pp_usage);
        let mut buf_c: Option<wgpu::Buffer> = None;

        let s_usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let mut u_bufs: Vec<wgpu::Buffer> = Vec::with_capacity(ops.len());
        let mut extra_s_bufs: Vec<wgpu::Buffer> = Vec::new();
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("spatial-chain-enc"),
            });
        let wg_x = width.div_ceil(16);
        let wg_y = height.div_ceil(16);
        let mut src_is_a = true;
        let mut executed = 0u64;

        for op in ops {
            let color_adj_u: Option<[u8; 32]> = match *op {
                SpatialFilterOp::Exposure { ev, opacity } => {
                    let ev_c = ev.clamp(-10.0, 10.0);
                    let op_c = opacity.clamp(0.0, 1.0);
                    if ev_c == 0.0 || op_c <= 0.0 {
                        continue;
                    }
                    let factor = libm::powf(2.0, ev_c);
                    let mut u = [0u8; 32];
                    u[0..4].copy_from_slice(&width.saturating_mul(height).to_le_bytes());
                    u[4..8].copy_from_slice(&0u32.to_le_bytes());
                    u[12..16].copy_from_slice(&op_c.to_le_bytes());
                    u[16..20].copy_from_slice(&factor.to_le_bytes());
                    Some(u)
                }
                SpatialFilterOp::BrightnessContrast {
                    brightness,
                    contrast,
                    opacity,
                } => {
                    let op_c = opacity.clamp(0.0, 1.0);
                    if (brightness == 0.0 && contrast == 1.0) || op_c <= 0.0 {
                        continue;
                    }
                    let b_shift = brightness * 0.5 - 0.5;
                    let mut u = [0u8; 32];
                    u[0..4].copy_from_slice(&width.saturating_mul(height).to_le_bytes());
                    u[4..8].copy_from_slice(&1u32.to_le_bytes());
                    u[12..16].copy_from_slice(&op_c.to_le_bytes());
                    u[16..20].copy_from_slice(&b_shift.to_le_bytes());
                    u[20..24].copy_from_slice(&contrast.to_le_bytes());
                    Some(u)
                }
                SpatialFilterOp::Saturation { amount, opacity } => {
                    let amt = amount.max(0.0);
                    let op_c = opacity.clamp(0.0, 1.0);
                    if amt == 1.0 || op_c <= 0.0 {
                        continue;
                    }
                    let inv_amt = 1.0 - amt;
                    let mut u = [0u8; 32];
                    u[0..4].copy_from_slice(&width.saturating_mul(height).to_le_bytes());
                    u[4..8].copy_from_slice(&2u32.to_le_bytes());
                    u[12..16].copy_from_slice(&op_c.to_le_bytes());
                    u[16..20].copy_from_slice(&amt.to_le_bytes());
                    u[20..24].copy_from_slice(&inv_amt.to_le_bytes());
                    Some(u)
                }
                SpatialFilterOp::Invert { opacity } => {
                    let op_c = opacity.clamp(0.0, 1.0);
                    if op_c <= 0.0 {
                        continue;
                    }
                    let mut u = [0u8; 32];
                    u[0..4].copy_from_slice(&width.saturating_mul(height).to_le_bytes());
                    u[4..8].copy_from_slice(&3u32.to_le_bytes());
                    u[12..16].copy_from_slice(&op_c.to_le_bytes());
                    Some(u)
                }
                SpatialFilterOp::Levels {
                    black,
                    white,
                    gamma,
                    channel,
                    opacity,
                } => {
                    let op_c = opacity.clamp(0.0, 1.0);
                    if op_c <= 0.0 {
                        continue;
                    }
                    let b = black.clamp(0.0, 0.999);
                    let w_pt = white.clamp(b + 1e-3, 1.0);
                    let inv_span = 1.0 / (w_pt - b);
                    let inv_gamma = 1.0 / gamma.max(1e-3);
                    let mut u = [0u8; 32];
                    u[0..4].copy_from_slice(&width.saturating_mul(height).to_le_bytes());
                    u[4..8].copy_from_slice(&4u32.to_le_bytes());
                    u[8..12].copy_from_slice(&channel.min(3).to_le_bytes());
                    u[12..16].copy_from_slice(&op_c.to_le_bytes());
                    u[16..20].copy_from_slice(&b.to_le_bytes());
                    u[20..24].copy_from_slice(&inv_span.to_le_bytes());
                    u[24..28].copy_from_slice(&inv_gamma.to_le_bytes());
                    Some(u)
                }
                SpatialFilterOp::Vibrance { amount, opacity } => {
                    let amt = amount.clamp(0.0, 2.0);
                    let op_c = opacity.clamp(0.0, 1.0);
                    if amt <= 0.0 || op_c <= 0.0 {
                        continue;
                    }
                    let mut u = [0u8; 32];
                    u[0..4].copy_from_slice(&width.saturating_mul(height).to_le_bytes());
                    u[4..8].copy_from_slice(&5u32.to_le_bytes());
                    u[12..16].copy_from_slice(&op_c.to_le_bytes());
                    u[16..20].copy_from_slice(&amt.to_le_bytes());
                    Some(u)
                }
                SpatialFilterOp::WhiteBalance {
                    temperature,
                    tint,
                    opacity,
                } => {
                    let temp = temperature.clamp(-1.0, 1.0);
                    let t = tint.clamp(-1.0, 1.0);
                    let op_c = opacity.clamp(0.0, 1.0);
                    if (temp == 0.0 && t == 0.0) || op_c <= 0.0 {
                        continue;
                    }
                    let warm = 0.35 * temp;
                    let magenta = 0.15 * t;
                    let r_mul = 1.0 + warm + magenta;
                    let g_mul = 1.0 - magenta;
                    let b_mul = 1.0 - warm + magenta;
                    let mut u = [0u8; 32];
                    u[0..4].copy_from_slice(&width.saturating_mul(height).to_le_bytes());
                    u[4..8].copy_from_slice(&6u32.to_le_bytes());
                    u[12..16].copy_from_slice(&op_c.to_le_bytes());
                    u[16..20].copy_from_slice(&r_mul.to_le_bytes());
                    u[20..24].copy_from_slice(&g_mul.to_le_bytes());
                    u[24..28].copy_from_slice(&b_mul.to_le_bytes());
                    Some(u)
                }
                SpatialFilterOp::Posterize { levels, opacity } => {
                    let op_c = opacity.clamp(0.0, 1.0);
                    if op_c <= 0.0 {
                        continue;
                    }
                    let lv = levels.clamp(2, 64);
                    let steps = (lv - 1) as f32;
                    let inv_steps = 1.0 / steps;
                    let mut u = [0u8; 32];
                    u[0..4].copy_from_slice(&width.saturating_mul(height).to_le_bytes());
                    u[4..8].copy_from_slice(&7u32.to_le_bytes());
                    u[12..16].copy_from_slice(&op_c.to_le_bytes());
                    u[16..20].copy_from_slice(&steps.to_le_bytes());
                    u[20..24].copy_from_slice(&inv_steps.to_le_bytes());
                    Some(u)
                }
                SpatialFilterOp::Threshold { level, opacity } => {
                    let op_c = opacity.clamp(0.0, 1.0);
                    if op_c <= 0.0 {
                        continue;
                    }
                    let lv = level.clamp(0.0, 1.0);
                    let mut u = [0u8; 32];
                    u[0..4].copy_from_slice(&width.saturating_mul(height).to_le_bytes());
                    u[4..8].copy_from_slice(&8u32.to_le_bytes());
                    u[12..16].copy_from_slice(&op_c.to_le_bytes());
                    u[16..20].copy_from_slice(&lv.to_le_bytes());
                    Some(u)
                }
                _ => None,
            };
            if let Some(u) = color_adj_u {
                let total_px_u32 = width.saturating_mul(height);
                let u_buf = self.acquire_buffer("spatial-chain-adj-u", 32, u_usage);
                self.queue.write_buffer(&u_buf, 0, &u);
                let cur_in_place = if src_is_a { &buf_a } else { &buf_b };
                let bg_layout = self.color_adjust_pipeline.get_bind_group_layout(0);
                let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("spatial-chain-adj-bg"),
                    layout: &bg_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: u_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: cur_in_place.as_entire_binding(),
                        },
                    ],
                });
                {
                    let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("spatial-chain-adj-pass"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.color_adjust_pipeline);
                    pass.set_bind_group(0, &bg, &[]);
                    pass.dispatch_workgroups(total_px_u32.div_ceil(256), 1, 1);
                }
                u_bufs.push(u_buf);
                executed += 1;
                continue;
            }
            let color_grade_u: Option<[u8; 64]> = match *op {
                SpatialFilterOp::ChannelMixer {
                    matrix,
                    constants,
                    opacity,
                } => {
                    let op_c = opacity.clamp(0.0, 1.0);
                    if op_c <= 0.0 {
                        continue;
                    }
                    let mut u = [0u8; 64];
                    u[0..4].copy_from_slice(&width.saturating_mul(height).to_le_bytes());
                    u[4..8].copy_from_slice(&0u32.to_le_bytes());
                    u[12..16].copy_from_slice(&op_c.to_le_bytes());
                    let vals = [
                        matrix[0][0],
                        matrix[0][1],
                        matrix[0][2],
                        constants[0],
                        matrix[1][0],
                        matrix[1][1],
                        matrix[1][2],
                        constants[1],
                        matrix[2][0],
                        matrix[2][1],
                        matrix[2][2],
                        constants[2],
                    ];
                    for (i, v) in vals.iter().enumerate() {
                        let off = 16 + i * 4;
                        u[off..off + 4].copy_from_slice(&v.to_le_bytes());
                    }
                    Some(u)
                }
                SpatialFilterOp::ColorBalance {
                    shadows,
                    midtones,
                    highlights,
                    opacity,
                } => {
                    let op_c = opacity.clamp(0.0, 1.0);
                    if op_c <= 0.0
                        || (shadows == [0.0; 3] && midtones == [0.0; 3] && highlights == [0.0; 3])
                    {
                        continue;
                    }
                    let mut u = [0u8; 64];
                    u[0..4].copy_from_slice(&width.saturating_mul(height).to_le_bytes());
                    u[4..8].copy_from_slice(&1u32.to_le_bytes());
                    u[12..16].copy_from_slice(&op_c.to_le_bytes());
                    let vals = [
                        shadows[0],
                        shadows[1],
                        shadows[2],
                        0.0,
                        midtones[0],
                        midtones[1],
                        midtones[2],
                        0.0,
                        highlights[0],
                        highlights[1],
                        highlights[2],
                        0.0,
                    ];
                    for (i, v) in vals.iter().enumerate() {
                        let off = 16 + i * 4;
                        u[off..off + 4].copy_from_slice(&v.to_le_bytes());
                    }
                    Some(u)
                }
                SpatialFilterOp::SplitToning {
                    shadows,
                    highlights,
                    lo,
                    opacity,
                } => {
                    let op_c = opacity.clamp(0.0, 1.0);
                    if op_c <= 0.0 {
                        continue;
                    }
                    let mut u = [0u8; 64];
                    u[0..4].copy_from_slice(&width.saturating_mul(height).to_le_bytes());
                    u[4..8].copy_from_slice(&2u32.to_le_bytes());
                    u[12..16].copy_from_slice(&op_c.to_le_bytes());
                    let vals = [
                        shadows[0],
                        shadows[1],
                        shadows[2],
                        lo,
                        highlights[0],
                        highlights[1],
                        highlights[2],
                        0.0,
                    ];
                    for (i, v) in vals.iter().enumerate() {
                        let off = 16 + i * 4;
                        u[off..off + 4].copy_from_slice(&v.to_le_bytes());
                    }
                    Some(u)
                }
                SpatialFilterOp::BlackAndWhite {
                    weights,
                    tint,
                    amount,
                    opacity,
                } => {
                    let op_c = opacity.clamp(0.0, 1.0);
                    let amt = amount.clamp(0.0, 1.0);
                    if op_c <= 0.0 || amt <= 0.0 {
                        continue;
                    }
                    let (t, has_t) = match tint {
                        Some(v) => (v, 1.0f32),
                        None => ([1.0, 1.0, 1.0], 0.0f32),
                    };
                    let mut u = [0u8; 64];
                    u[0..4].copy_from_slice(&width.saturating_mul(height).to_le_bytes());
                    u[4..8].copy_from_slice(&3u32.to_le_bytes());
                    u[12..16].copy_from_slice(&op_c.to_le_bytes());
                    let vals = [
                        weights[0], weights[1], weights[2], amt, t[0], t[1], t[2], has_t,
                    ];
                    for (i, v) in vals.iter().enumerate() {
                        let off = 16 + i * 4;
                        u[off..off + 4].copy_from_slice(&v.to_le_bytes());
                    }
                    Some(u)
                }
                SpatialFilterOp::ShadowsHighlights {
                    shadows,
                    highlights,
                    opacity,
                } => {
                    let op_c = opacity.clamp(0.0, 1.0);
                    let sh = shadows.clamp(-1.0, 1.0);
                    let hi = highlights.clamp(-1.0, 1.0);
                    if op_c <= 0.0 || (sh == 0.0 && hi == 0.0) {
                        continue;
                    }
                    let mut u = [0u8; 64];
                    u[0..4].copy_from_slice(&width.saturating_mul(height).to_le_bytes());
                    u[4..8].copy_from_slice(&4u32.to_le_bytes());
                    u[12..16].copy_from_slice(&op_c.to_le_bytes());
                    u[16..20].copy_from_slice(&sh.to_le_bytes());
                    u[20..24].copy_from_slice(&hi.to_le_bytes());
                    Some(u)
                }
                SpatialFilterOp::Hsl {
                    hue_shift,
                    saturation,
                    lightness,
                    opacity,
                } => {
                    let op_c = opacity.clamp(0.0, 1.0);
                    let sat = saturation.clamp(0.0, 8.0);
                    let lig = lightness.clamp(-1.0, 1.0);
                    if op_c <= 0.0 || (hue_shift == 0.0 && sat == 1.0 && lig == 0.0) {
                        continue;
                    }
                    let mut u = [0u8; 64];
                    u[0..4].copy_from_slice(&width.saturating_mul(height).to_le_bytes());
                    u[4..8].copy_from_slice(&5u32.to_le_bytes());
                    u[12..16].copy_from_slice(&op_c.to_le_bytes());
                    u[16..20].copy_from_slice(&hue_shift.to_le_bytes());
                    u[20..24].copy_from_slice(&sat.to_le_bytes());
                    u[24..28].copy_from_slice(&lig.to_le_bytes());
                    Some(u)
                }
                _ => None,
            };
            if let Some(u) = color_grade_u {
                let total_px_u32 = width.saturating_mul(height);
                let u_buf = self.acquire_buffer("spatial-chain-grade-u", 64, u_usage);
                self.queue.write_buffer(&u_buf, 0, &u);
                let cur_in_place = if src_is_a { &buf_a } else { &buf_b };
                let bg_layout = self.color_grade_pipeline.get_bind_group_layout(0);
                let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("spatial-chain-grade-bg"),
                    layout: &bg_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: u_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: cur_in_place.as_entire_binding(),
                        },
                    ],
                });
                {
                    let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("spatial-chain-grade-pass"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.color_grade_pipeline);
                    pass.set_bind_group(0, &bg, &[]);
                    pass.dispatch_workgroups(total_px_u32.div_ceil(256), 1, 1);
                }
                u_bufs.push(u_buf);
                executed += 1;
                continue;
            }
            let color_ranges_u: Option<[u8; 192]> = match *op {
                SpatialFilterOp::HslRanges {
                    hue_shift,
                    saturation,
                    lightness,
                    ranges,
                    opacity,
                } => {
                    let op_c = opacity.clamp(0.0, 1.0);
                    let sat = saturation.clamp(0.0, 8.0);
                    let lig = lightness.clamp(-1.0, 1.0);
                    let global_id = hue_shift == 0.0 && sat == 1.0 && lig == 0.0;
                    if op_c <= 0.0
                        || (global_id
                            && ranges
                                .iter()
                                .all(|r| r[0] == 0.0 && r[1] == 0.0 && r[2] == 0.0))
                    {
                        continue;
                    }
                    let mut u = [0u8; 192];
                    u[0..4].copy_from_slice(&width.saturating_mul(height).to_le_bytes());
                    u[4..8].copy_from_slice(&0u32.to_le_bytes());
                    u[12..16].copy_from_slice(&op_c.to_le_bytes());
                    u[16..20].copy_from_slice(&hue_shift.to_le_bytes());
                    u[20..24].copy_from_slice(&sat.to_le_bytes());
                    u[24..28].copy_from_slice(&lig.to_le_bytes());
                    u[28..32]
                        .copy_from_slice(&(if global_id { 1.0f32 } else { 0.0f32 }).to_le_bytes());
                    for (i, r) in ranges.iter().enumerate() {
                        let base = 48 + i * 16;
                        u[base..base + 4].copy_from_slice(&r[0].to_le_bytes());
                        u[base + 4..base + 8].copy_from_slice(&r[1].to_le_bytes());
                        u[base + 8..base + 12].copy_from_slice(&r[2].to_le_bytes());
                    }
                    Some(u)
                }
                SpatialFilterOp::BlackAndWhiteRanges {
                    weights,
                    tint,
                    amount,
                    ranges,
                    opacity,
                } => {
                    let op_c = opacity.clamp(0.0, 1.0);
                    let amt = amount.clamp(0.0, 1.0);
                    if op_c <= 0.0 || amt <= 0.0 {
                        continue;
                    }
                    let (t, has_t) = match tint {
                        Some(v) => (v, 1.0f32),
                        None => ([1.0, 1.0, 1.0], 0.0f32),
                    };
                    let mut u = [0u8; 192];
                    u[0..4].copy_from_slice(&width.saturating_mul(height).to_le_bytes());
                    u[4..8].copy_from_slice(&1u32.to_le_bytes());
                    u[12..16].copy_from_slice(&op_c.to_le_bytes());
                    u[16..20].copy_from_slice(&weights[0].to_le_bytes());
                    u[20..24].copy_from_slice(&weights[1].to_le_bytes());
                    u[24..28].copy_from_slice(&weights[2].to_le_bytes());
                    u[28..32].copy_from_slice(&amt.to_le_bytes());
                    u[32..36].copy_from_slice(&t[0].to_le_bytes());
                    u[36..40].copy_from_slice(&t[1].to_le_bytes());
                    u[40..44].copy_from_slice(&t[2].to_le_bytes());
                    u[44..48].copy_from_slice(&has_t.to_le_bytes());
                    for (i, &w_band) in ranges.iter().enumerate() {
                        let off = 48 + i * 4;
                        u[off..off + 4].copy_from_slice(&w_band.clamp(0.0, 2.0).to_le_bytes());
                    }
                    Some(u)
                }
                SpatialFilterOp::SelectiveColor {
                    ranges,
                    active_mask,
                    opacity,
                } => {
                    let op_c = opacity.clamp(0.0, 1.0);
                    if op_c <= 0.0 || active_mask == 0 {
                        continue;
                    }
                    let mut u = [0u8; 192];
                    u[0..4].copy_from_slice(&width.saturating_mul(height).to_le_bytes());
                    u[4..8].copy_from_slice(&2u32.to_le_bytes());
                    u[8..12].copy_from_slice(&active_mask.to_le_bytes());
                    u[12..16].copy_from_slice(&op_c.to_le_bytes());
                    for (i, r) in ranges.iter().enumerate() {
                        let base = 48 + i * 16;
                        for (j, &val) in r.iter().enumerate() {
                            u[base + j * 4..base + (j + 1) * 4].copy_from_slice(&val.to_le_bytes());
                        }
                    }
                    Some(u)
                }
                _ => None,
            };
            if let Some(u) = color_ranges_u {
                let total_px_u32 = width.saturating_mul(height);
                let u_buf = self.acquire_buffer("spatial-chain-ranges-u", 192, u_usage);
                self.queue.write_buffer(&u_buf, 0, &u);
                let cur_in_place = if src_is_a { &buf_a } else { &buf_b };
                let bg_layout = self.color_ranges_pipeline.get_bind_group_layout(0);
                let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("spatial-chain-ranges-bg"),
                    layout: &bg_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: u_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: cur_in_place.as_entire_binding(),
                        },
                    ],
                });
                {
                    let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("spatial-chain-ranges-pass"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.color_ranges_pipeline);
                    pass.set_bind_group(0, &bg, &[]);
                    pass.dispatch_workgroups(total_px_u32.div_ceil(256), 1, 1);
                }
                u_bufs.push(u_buf);
                executed += 1;
                continue;
            }
            if let SpatialFilterOp::Pixelate {
                block_size,
                opacity,
            } = *op
            {
                let op_c = opacity.clamp(0.0, 1.0);
                if op_c <= 0.0 {
                    continue;
                }
                let block = block_size.clamp(2, 128);
                let mut u = [0u8; 16];
                u[0..4].copy_from_slice(&width.to_le_bytes());
                u[4..8].copy_from_slice(&height.to_le_bytes());
                u[8..12].copy_from_slice(&block.to_le_bytes());
                u[12..16].copy_from_slice(&op_c.to_le_bytes());
                let u_buf = self.acquire_buffer("spatial-chain-pixelate-u", 16, u_usage);
                self.queue.write_buffer(&u_buf, 0, &u);
                let cur_in_place = if src_is_a { &buf_a } else { &buf_b };
                let bg_layout = self.pixelate_pipeline.get_bind_group_layout(0);
                let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("spatial-chain-pixelate-bg"),
                    layout: &bg_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: u_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: cur_in_place.as_entire_binding(),
                        },
                    ],
                });
                {
                    let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("spatial-chain-pixelate-pass"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.pixelate_pipeline);
                    pass.set_bind_group(0, &bg, &[]);
                    pass.dispatch_workgroups(width.div_ceil(block), height.div_ceil(block), 1);
                }
                u_bufs.push(u_buf);
                executed += 1;
                continue;
            }
            let lut_1d_spec: Option<(u32, &[f32], f32)> = match *op {
                SpatialFilterOp::CurvesLut {
                    channel,
                    ref lut,
                    opacity,
                } => {
                    let op_c = opacity.clamp(0.0, 1.0);
                    if op_c <= 0.0 || channel > 6 || lut.len() != 4097 {
                        continue;
                    }
                    Some((channel, lut.as_slice(), op_c))
                }
                SpatialFilterOp::GradientMapLut {
                    ref lut_rgb,
                    opacity,
                } => {
                    let op_c = opacity.clamp(0.0, 1.0);
                    if op_c <= 0.0 || lut_rgb.len() != 3075 {
                        continue;
                    }
                    Some((7, lut_rgb.as_slice(), op_c))
                }
                _ => None,
            };
            if let Some((mode, lut_slice, op_c)) = lut_1d_spec {
                let total_px_u32 = width.saturating_mul(height);
                let mut u = [0u8; 16];
                u[0..4].copy_from_slice(&total_px_u32.to_le_bytes());
                u[4..8].copy_from_slice(&mode.to_le_bytes());
                u[8..12].copy_from_slice(&(lut_slice.len() as u32).to_le_bytes());
                u[12..16].copy_from_slice(&op_c.to_le_bytes());
                let u_buf = self.acquire_buffer("spatial-chain-lut1d-u", 16, u_usage);
                self.queue.write_buffer(&u_buf, 0, &u);
                let lut_byte_len = lut_slice.len() * 4;
                let mut lut_bytes = Vec::with_capacity(lut_byte_len);
                for &v in lut_slice {
                    lut_bytes.extend_from_slice(&v.to_le_bytes());
                }
                let lut_buf = self.acquire_buffer(
                    "spatial-chain-lut1d-table",
                    lut_byte_len as u64,
                    wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                );
                self.queue.write_buffer(&lut_buf, 0, &lut_bytes);
                let cur_in_place = if src_is_a { &buf_a } else { &buf_b };
                let bg_layout = self.color_lut_1d_pipeline.get_bind_group_layout(0);
                let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("spatial-chain-lut1d-bg"),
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
                            resource: cur_in_place.as_entire_binding(),
                        },
                    ],
                });
                {
                    let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("spatial-chain-lut1d-pass"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.color_lut_1d_pipeline);
                    pass.set_bind_group(0, &bg, &[]);
                    pass.dispatch_workgroups(total_px_u32.div_ceil(256), 1, 1);
                }
                u_bufs.push(u_buf);
                extra_s_bufs.push(lut_buf);
                executed += 1;
                continue;
            }
            if let SpatialFilterOp::ColorLut { size, ref table } = *op {
                let expected_lut = (size as usize)
                    .checked_mul(size as usize)
                    .and_then(|n| n.checked_mul(size as usize))
                    .and_then(|n| n.checked_mul(3));
                if !(2..=65).contains(&size) || expected_lut != Some(table.len()) {
                    continue;
                }
                let total_px_u32 = width.saturating_mul(height);
                let y_stride = size * 3;
                let z_stride = size * size * 3;
                let mut u = [0u8; 16];
                u[0..4].copy_from_slice(&total_px_u32.to_le_bytes());
                u[4..8].copy_from_slice(&size.to_le_bytes());
                u[8..12].copy_from_slice(&y_stride.to_le_bytes());
                u[12..16].copy_from_slice(&z_stride.to_le_bytes());
                let u_buf = self.acquire_buffer("spatial-chain-lut-u", 16, u_usage);
                self.queue.write_buffer(&u_buf, 0, &u);

                let lut_byte_len = table.len() * 4;
                let mut lut_bytes = self
                    .upload_scratch
                    .lock()
                    .map(|mut g| std::mem::take(&mut *g))
                    .unwrap_or_default();
                lut_bytes.clear();
                if lut_bytes.capacity() < lut_byte_len {
                    lut_bytes.reserve(lut_byte_len - lut_bytes.len());
                }
                for &f in table {
                    lut_bytes.extend_from_slice(&f.to_le_bytes());
                }
                let lut_buf = self.upload_bytes("spatial-chain-lut-table", &lut_bytes, s_usage);
                if lut_bytes.capacity() <= 64 * 1024 * 1024 {
                    if let Ok(mut g) = self.upload_scratch.lock() {
                        *g = lut_bytes;
                    }
                }

                let cur_in_place = if src_is_a { &buf_a } else { &buf_b };
                let bg_layout = self.color_lut_pipeline.get_bind_group_layout(0);
                let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("spatial-chain-lut-bg"),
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
                            resource: cur_in_place.as_entire_binding(),
                        },
                    ],
                });
                {
                    let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("spatial-chain-lut-pass"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.color_lut_pipeline);
                    pass.set_bind_group(0, &bg, &[]);
                    pass.dispatch_workgroups(total_px_u32.div_ceil(256), 1, 1);
                }
                u_bufs.push(u_buf);
                extra_s_bufs.push(lut_buf);
                crate::color_lut::record_color_lut_chain_hit();
                executed += 1;
                continue;
            }
            if let SpatialFilterOp::BoxBlur { radius, passes } = *op {
                if radius == 0 || passes == 0 {
                    continue;
                }
                let inv_window = 1.0f32 / (radius * 2 + 1) as f32;
                let mut u_h = [0u8; 32];
                u_h[0..4].copy_from_slice(&width.to_le_bytes());
                u_h[4..8].copy_from_slice(&height.to_le_bytes());
                u_h[8..12].copy_from_slice(&radius.to_le_bytes());
                u_h[12..16].copy_from_slice(&0u32.to_le_bytes());
                u_h[16..20].copy_from_slice(&inv_window.to_le_bytes());
                let mut u_v = u_h;
                u_v[12..16].copy_from_slice(&1u32.to_le_bytes());

                let u_h_buf = self.acquire_buffer("spatial-chain-box-h-u", 32, u_usage);
                self.queue.write_buffer(&u_h_buf, 0, &u_h);
                let u_v_buf = self.acquire_buffer("spatial-chain-box-v-u", 32, u_usage);
                self.queue.write_buffer(&u_v_buf, 0, &u_v);
                let dummy_k =
                    self.upload_bytes("spatial-chain-box-k", &1.0f32.to_le_bytes(), s_usage);
                let use_tiled = radius <= 32;
                let pipe_h = if use_tiled {
                    &self.separable_blur_h_tiled_pipeline
                } else {
                    &self.separable_blur_pipeline
                };
                let pipe_v = if use_tiled {
                    &self.separable_blur_v_tiled_pipeline
                } else {
                    &self.separable_blur_pipeline
                };
                let (h_wg_x, h_wg_y) = if use_tiled {
                    (width.div_ceil(256), height)
                } else {
                    (wg_x, wg_y)
                };
                let (v_wg_x, v_wg_y) = if use_tiled {
                    (width.div_ceil(8), height.div_ceil(32))
                } else {
                    (wg_x, wg_y)
                };

                for _ in 0..passes {
                    for (u_dir, pipe, dx, dy) in [
                        (&u_h_buf, pipe_h, h_wg_x, h_wg_y),
                        (&u_v_buf, pipe_v, v_wg_x, v_wg_y),
                    ] {
                        let (cur_src, cur_dst) = if src_is_a {
                            (&buf_a, &buf_b)
                        } else {
                            (&buf_b, &buf_a)
                        };
                        let bg_layout = pipe.get_bind_group_layout(0);
                        let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("spatial-chain-box-bg"),
                            layout: &bg_layout,
                            entries: &[
                                wgpu::BindGroupEntry {
                                    binding: 0,
                                    resource: u_dir.as_entire_binding(),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 1,
                                    resource: cur_src.as_entire_binding(),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 2,
                                    resource: cur_dst.as_entire_binding(),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 3,
                                    resource: dummy_k.as_entire_binding(),
                                },
                            ],
                        });
                        {
                            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                                label: Some("spatial-chain-box-pass"),
                                timestamp_writes: None,
                            });
                            pass.set_pipeline(pipe);
                            pass.set_bind_group(0, &bg, &[]);
                            pass.dispatch_workgroups(dx, dy, 1);
                        }
                        src_is_a = !src_is_a;
                    }
                }
                u_bufs.push(u_h_buf);
                u_bufs.push(u_v_buf);
                extra_s_bufs.push(dummy_k);
                executed += 1;
                continue;
            }
            if let SpatialFilterOp::GaussianBlur { sigma } = *op {
                if sigma <= 0.0 {
                    continue;
                }
                let radius = (sigma * 3.0).ceil().max(1.0) as u32;
                let r_i32 = radius as i32;
                let k_len = (radius * 2 + 1) as usize;
                let mut kernel = Vec::with_capacity(k_len);
                let mut sum = 0.0f32;
                let denom = 2.0 * sigma * sigma;
                for offset in -r_i32..=r_i32 {
                    let v = libm::expf(-((offset * offset) as f32) / denom);
                    kernel.push(v);
                    sum += v;
                }
                for w_k in kernel.iter_mut() {
                    *w_k /= sum;
                }
                let mut k_bytes = Vec::with_capacity(k_len * 4);
                for &w_k in &kernel {
                    k_bytes.extend_from_slice(&w_k.to_le_bytes());
                }
                let k_buf = self.upload_bytes("spatial-chain-gauss-k", &k_bytes, s_usage);

                let mut u_h = [0u8; 32];
                u_h[0..4].copy_from_slice(&width.to_le_bytes());
                u_h[4..8].copy_from_slice(&height.to_le_bytes());
                u_h[8..12].copy_from_slice(&radius.to_le_bytes());
                u_h[12..16].copy_from_slice(&2u32.to_le_bytes());
                let mut u_v = u_h;
                u_v[12..16].copy_from_slice(&3u32.to_le_bytes());

                let u_h_buf = self.acquire_buffer("spatial-chain-gauss-h-u", 32, u_usage);
                self.queue.write_buffer(&u_h_buf, 0, &u_h);
                let u_v_buf = self.acquire_buffer("spatial-chain-gauss-v-u", 32, u_usage);
                self.queue.write_buffer(&u_v_buf, 0, &u_v);
                let use_tiled = radius <= 32;
                let pipe_h = if use_tiled {
                    &self.separable_blur_h_tiled_pipeline
                } else {
                    &self.separable_blur_pipeline
                };
                let pipe_v = if use_tiled {
                    &self.separable_blur_v_tiled_pipeline
                } else {
                    &self.separable_blur_pipeline
                };
                let (h_wg_x, h_wg_y) = if use_tiled {
                    (width.div_ceil(256), height)
                } else {
                    (wg_x, wg_y)
                };
                let (v_wg_x, v_wg_y) = if use_tiled {
                    (width.div_ceil(8), height.div_ceil(32))
                } else {
                    (wg_x, wg_y)
                };

                for (u_dir, pipe, dx, dy) in [
                    (&u_h_buf, pipe_h, h_wg_x, h_wg_y),
                    (&u_v_buf, pipe_v, v_wg_x, v_wg_y),
                ] {
                    let (cur_src, cur_dst) = if src_is_a {
                        (&buf_a, &buf_b)
                    } else {
                        (&buf_b, &buf_a)
                    };
                    let bg_layout = pipe.get_bind_group_layout(0);
                    let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("spatial-chain-gauss-bg"),
                        layout: &bg_layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: u_dir.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: cur_src.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: cur_dst.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: k_buf.as_entire_binding(),
                            },
                        ],
                    });
                    {
                        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("spatial-chain-gauss-pass"),
                            timestamp_writes: None,
                        });
                        pass.set_pipeline(pipe);
                        pass.set_bind_group(0, &bg, &[]);
                        pass.dispatch_workgroups(dx, dy, 1);
                    }
                    src_is_a = !src_is_a;
                }
                u_bufs.push(u_h_buf);
                u_bufs.push(u_v_buf);
                extra_s_bufs.push(k_buf);
                executed += 1;
                continue;
            }
            if matches!(
                *op,
                SpatialFilterOp::Sharpen { .. }
                    | SpatialFilterOp::HighPass { .. }
                    | SpatialFilterOp::Glow { .. }
            ) {
                let aux = buf_c.get_or_insert_with(|| {
                    self.acquire_buffer("spatial-chain-c", byte_len as u64, pp_usage)
                });
                let (cur_orig, cur_other) = if src_is_a {
                    (&buf_a, &buf_b)
                } else {
                    (&buf_b, &buf_a)
                };
                let total_px_u32 = width.saturating_mul(height);
                let mix_wg = total_px_u32.div_ceil(256);
                let mix_layout = self.blur_mix_pipeline.get_bind_group_layout(0);

                let (radius, passes, mix_op_kind, mix_p0, glow_thr) = match *op {
                    SpatialFilterOp::Sharpen { amount, radius } => {
                        let amt = amount.clamp(0.0, 5.0);
                        if amt <= 0.0 {
                            continue;
                        }
                        (radius.clamp(1, 8), 1u32, 0u32, amt, None)
                    }
                    SpatialFilterOp::HighPass { radius } => {
                        (radius.clamp(1, 32), 2u32, 1u32, 0.0f32, None)
                    }
                    SpatialFilterOp::Glow {
                        threshold,
                        radius,
                        intensity,
                    } => {
                        let int_c = intensity.clamp(0.0, 4.0);
                        if int_c <= 0.0 {
                            continue;
                        }
                        (
                            radius.clamp(1, 64),
                            2u32,
                            3u32,
                            int_c,
                            Some(threshold.clamp(0.0, 1.0)),
                        )
                    }
                    _ => unreachable!(),
                };

                // 若为 Glow，先从 cur_orig 提取高光到 aux
                if let Some(thr) = glow_thr {
                    let mut u_ext = [0u8; 32];
                    u_ext[0..4].copy_from_slice(&total_px_u32.to_le_bytes());
                    u_ext[4..8].copy_from_slice(&2u32.to_le_bytes());
                    u_ext[16..20].copy_from_slice(&thr.to_le_bytes());
                    let u_ext_buf = self.acquire_buffer("spatial-chain-glow-ext-u", 32, u_usage);
                    self.queue.write_buffer(&u_ext_buf, 0, &u_ext);
                    let bg_ext = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("spatial-chain-glow-ext-bg"),
                        layout: &mix_layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: u_ext_buf.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: cur_orig.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: cur_orig.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: aux.as_entire_binding(),
                            },
                        ],
                    });
                    {
                        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("spatial-chain-glow-ext-pass"),
                            timestamp_writes: None,
                        });
                        pass.set_pipeline(&self.blur_mix_pipeline);
                        pass.set_bind_group(0, &bg_ext, &[]);
                        pass.dispatch_workgroups(mix_wg, 1, 1);
                    }
                    u_bufs.push(u_ext_buf);
                }

                // 执行 passes 趟 BoxBlur，结果落盘到 aux，保持 cur_orig 完整无损
                let inv_window = 1.0f32 / (radius * 2 + 1) as f32;
                let mut u_h = [0u8; 32];
                u_h[0..4].copy_from_slice(&width.to_le_bytes());
                u_h[4..8].copy_from_slice(&height.to_le_bytes());
                u_h[8..12].copy_from_slice(&radius.to_le_bytes());
                u_h[12..16].copy_from_slice(&0u32.to_le_bytes());
                u_h[16..20].copy_from_slice(&inv_window.to_le_bytes());
                let mut u_v = u_h;
                u_v[12..16].copy_from_slice(&1u32.to_le_bytes());

                let u_h_buf = self.acquire_buffer("spatial-chain-comp-box-h-u", 32, u_usage);
                self.queue.write_buffer(&u_h_buf, 0, &u_h);
                let u_v_buf = self.acquire_buffer("spatial-chain-comp-box-v-u", 32, u_usage);
                self.queue.write_buffer(&u_v_buf, 0, &u_v);
                let dummy_k =
                    self.upload_bytes("spatial-chain-comp-box-k", &1.0f32.to_le_bytes(), s_usage);

                let use_tiled = radius <= 32;
                let pipe_h = if use_tiled {
                    &self.separable_blur_h_tiled_pipeline
                } else {
                    &self.separable_blur_pipeline
                };
                let pipe_v = if use_tiled {
                    &self.separable_blur_v_tiled_pipeline
                } else {
                    &self.separable_blur_pipeline
                };
                let (h_wg_x, h_wg_y) = if use_tiled {
                    (width.div_ceil(256), height)
                } else {
                    (wg_x, wg_y)
                };
                let (v_wg_x, v_wg_y) = if use_tiled {
                    (width.div_ceil(8), height.div_ceil(32))
                } else {
                    (wg_x, wg_y)
                };

                for p_idx in 0..passes {
                    let h_src = if p_idx == 0 && glow_thr.is_none() {
                        cur_orig
                    } else {
                        &*aux
                    };
                    // H: h_src -> cur_other
                    let bg_h = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("spatial-chain-comp-h-bg"),
                        layout: &pipe_h.get_bind_group_layout(0),
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: u_h_buf.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: h_src.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: cur_other.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: dummy_k.as_entire_binding(),
                            },
                        ],
                    });
                    {
                        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("spatial-chain-comp-h-pass"),
                            timestamp_writes: None,
                        });
                        pass.set_pipeline(pipe_h);
                        pass.set_bind_group(0, &bg_h, &[]);
                        pass.dispatch_workgroups(h_wg_x, h_wg_y, 1);
                    }
                    // V: cur_other -> aux
                    let bg_v = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("spatial-chain-comp-v-bg"),
                        layout: &pipe_v.get_bind_group_layout(0),
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: u_v_buf.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: cur_other.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: aux.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: dummy_k.as_entire_binding(),
                            },
                        ],
                    });
                    {
                        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("spatial-chain-comp-v-pass"),
                            timestamp_writes: None,
                        });
                        pass.set_pipeline(pipe_v);
                        pass.set_bind_group(0, &bg_v, &[]);
                        pass.dispatch_workgroups(v_wg_x, v_wg_y, 1);
                    }
                }
                u_bufs.push(u_h_buf);
                u_bufs.push(u_v_buf);
                extra_s_bufs.push(dummy_k);

                // 混合 cur_orig 与 aux -> cur_other
                let mut u_mix = [0u8; 32];
                u_mix[0..4].copy_from_slice(&total_px_u32.to_le_bytes());
                u_mix[4..8].copy_from_slice(&mix_op_kind.to_le_bytes());
                u_mix[16..20].copy_from_slice(&mix_p0.to_le_bytes());
                let u_mix_buf = self.acquire_buffer("spatial-chain-comp-mix-u", 32, u_usage);
                self.queue.write_buffer(&u_mix_buf, 0, &u_mix);
                let bg_mix = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("spatial-chain-comp-mix-bg"),
                    layout: &mix_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: u_mix_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: cur_orig.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: aux.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: cur_other.as_entire_binding(),
                        },
                    ],
                });
                {
                    let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("spatial-chain-comp-mix-pass"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.blur_mix_pipeline);
                    pass.set_bind_group(0, &bg_mix, &[]);
                    pass.dispatch_workgroups(mix_wg, 1, 1);
                }
                u_bufs.push(u_mix_buf);
                src_is_a = !src_is_a;
                executed += 1;
                continue;
            }
            let (pipeline, u_bytes): (&wgpu::ComputePipeline, Vec<u8>) = match *op {
                SpatialFilterOp::MotionBlur {
                    distance,
                    dx,
                    dy,
                    samples,
                } => {
                    if distance <= 0.0 || samples < 2 {
                        continue;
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
                    MOTION_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    (&self.motion_pipeline, u.to_vec())
                }
                SpatialFilterOp::RadialBlur {
                    cx,
                    cy,
                    samples,
                    step_t,
                    inv_n,
                } => {
                    if samples < 2 {
                        continue;
                    }
                    let mut u = [0u8; 32];
                    u[0..4].copy_from_slice(&width.to_le_bytes());
                    u[4..8].copy_from_slice(&height.to_le_bytes());
                    u[8..12].copy_from_slice(&samples.to_le_bytes());
                    u[16..20].copy_from_slice(&cx.to_le_bytes());
                    u[20..24].copy_from_slice(&cy.to_le_bytes());
                    u[24..28].copy_from_slice(&step_t.to_le_bytes());
                    u[28..32].copy_from_slice(&inv_n.to_le_bytes());
                    RADIAL_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    (&self.radial_pipeline, u.to_vec())
                }
                SpatialFilterOp::EdgeDetect { strength } => {
                    if width < 2 || height < 2 || strength <= 0.0 {
                        continue;
                    }
                    let mut u = [0u8; 16];
                    u[0..4].copy_from_slice(&width.to_le_bytes());
                    u[4..8].copy_from_slice(&height.to_le_bytes());
                    u[8..12].copy_from_slice(&strength.to_le_bytes());
                    EDGE_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    (&self.edge_pipeline, u.to_vec())
                }
                SpatialFilterOp::GeoWarp {
                    hom,
                    k1,
                    k2,
                    tca_r,
                    tca_b,
                    v1,
                    v2,
                    scale,
                    wf,
                    hf,
                    fox,
                    foy,
                } => {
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
                        h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], k1, k2, tca_r, tca_b, v1,
                        v2, scale, inv_scale, wf, hf, fox, foy,
                    ];
                    for (i, v) in floats.iter().enumerate() {
                        let off = 16 + i * 4;
                        u[off..off + 4].copy_from_slice(&v.to_le_bytes());
                    }
                    GEO_WARP_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    (&self.geo_warp_pipeline, u.to_vec())
                }
                SpatialFilterOp::Relief {
                    is_alpha_height,
                    half_gain,
                    lx,
                    ly,
                    strength,
                } => {
                    if width < 3 || height < 3 || strength <= 0.0 {
                        continue;
                    }
                    let mut u = [0u8; 32];
                    u[0..4].copy_from_slice(&width.to_le_bytes());
                    u[4..8].copy_from_slice(&height.to_le_bytes());
                    u[8..12].copy_from_slice(&u32::from(is_alpha_height).to_le_bytes());
                    u[16..20].copy_from_slice(&half_gain.to_le_bytes());
                    u[20..24].copy_from_slice(&lx.to_le_bytes());
                    u[24..28].copy_from_slice(&ly.to_le_bytes());
                    u[28..32].copy_from_slice(&strength.to_le_bytes());
                    RELIEF_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    (&self.relief_pipeline, u.to_vec())
                }
                SpatialFilterOp::Vignette {
                    origin_minus_cx,
                    origin_minus_cy,
                    inv_max,
                    radius,
                    inv_soft,
                    strength,
                } => {
                    if strength <= 0.0 {
                        continue;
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
                    VIGNETTE_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    (&self.vignette_pipeline, u.to_vec())
                }
                SpatialFilterOp::ColorLut { .. }
                | SpatialFilterOp::Exposure { .. }
                | SpatialFilterOp::BrightnessContrast { .. }
                | SpatialFilterOp::Saturation { .. }
                | SpatialFilterOp::Invert { .. }
                | SpatialFilterOp::ChannelMixer { .. }
                | SpatialFilterOp::ColorBalance { .. }
                | SpatialFilterOp::SplitToning { .. }
                | SpatialFilterOp::Levels { .. }
                | SpatialFilterOp::Vibrance { .. }
                | SpatialFilterOp::WhiteBalance { .. }
                | SpatialFilterOp::Posterize { .. }
                | SpatialFilterOp::Threshold { .. }
                | SpatialFilterOp::BoxBlur { .. }
                | SpatialFilterOp::GaussianBlur { .. }
                | SpatialFilterOp::Sharpen { .. }
                | SpatialFilterOp::HighPass { .. }
                | SpatialFilterOp::Glow { .. }
                | SpatialFilterOp::BlackAndWhite { .. }
                | SpatialFilterOp::ShadowsHighlights { .. }
                | SpatialFilterOp::Hsl { .. }
                | SpatialFilterOp::CurvesLut { .. }
                | SpatialFilterOp::GradientMapLut { .. }
                | SpatialFilterOp::HslRanges { .. }
                | SpatialFilterOp::BlackAndWhiteRanges { .. }
                | SpatialFilterOp::SelectiveColor { .. }
                | SpatialFilterOp::Pixelate { .. } => unreachable!(),
            };

            let u_buf = self.acquire_buffer("spatial-chain-u", u_bytes.len() as u64, u_usage);
            self.queue.write_buffer(&u_buf, 0, &u_bytes);
            let (cur_src, cur_dst) = if src_is_a {
                (&buf_a, &buf_b)
            } else {
                (&buf_b, &buf_a)
            };
            let bg_layout = pipeline.get_bind_group_layout(0);
            let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("spatial-chain-bg"),
                layout: &bg_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: u_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: cur_src.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: cur_dst.as_entire_binding(),
                    },
                ],
            });
            {
                let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("spatial-chain-pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &bg, &[]);
                pass.dispatch_workgroups(wg_x, wg_y, 1);
            }
            u_bufs.push(u_buf);
            src_is_a = !src_is_a;
            executed += 1;
        }

        if executed == 0 && matches!(io, ChainIo::F32(_)) {
            self.release_buffer(buf_a, pp_usage);
            self.release_buffer(buf_b, pp_usage);
            if let Some(c) = buf_c {
                self.release_buffer(c, pp_usage);
            }
            return Ok(());
        }

        let final_buf = if src_is_a { &buf_a } else { &buf_b };
        let res = match &mut io {
            ChainIo::F32(pixels) => {
                let staging = self.acquire_staging(copy_len);
                enc.copy_buffer_to_buffer(final_buf, 0, &staging, 0, copy_len);
                self.queue.submit(Some(enc.finish()));
                self.finish_readback_with(staging, byte_len, copy_len, |raw| {
                    for (dst, chunk) in pixels.iter_mut().zip(raw.chunks_exact(4)) {
                        *dst = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                    }
                })
            }
            ChainIo::Rgba8 { dst, bg, .. } => {
                let rgba8_bytes = pixel_count * 4;
                let rgba8_copy = ((rgba8_bytes as u64 + 3) & !3).max(4);
                let out_u32_buf = self.acquire_buffer("spatial-chain-q-out", rgba8_copy, pp_usage);
                let mut u_q = [0u8; 32];
                u_q[0..4].copy_from_slice(&(pixel_count as u32).to_le_bytes());
                if let Some(bg_c) = *bg {
                    u_q[4..8].copy_from_slice(&1u32.to_le_bytes());
                    u_q[16..20].copy_from_slice(&bg_c[0].to_le_bytes());
                    u_q[20..24].copy_from_slice(&bg_c[1].to_le_bytes());
                    u_q[24..28].copy_from_slice(&bg_c[2].to_le_bytes());
                    u_q[28..32].copy_from_slice(&bg_c[3].to_le_bytes());
                }
                let u_q_buf = self.acquire_buffer("spatial-chain-q-u", 32, u_usage);
                self.queue.write_buffer(&u_q_buf, 0, &u_q);
                let bg_q = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("spatial-chain-q-bg"),
                    layout: &self.chain_quantize_rgba8_pipeline.get_bind_group_layout(0),
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: u_q_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: final_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: out_u32_buf.as_entire_binding(),
                        },
                    ],
                });
                {
                    let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("spatial-chain-q-pass"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(&self.chain_quantize_rgba8_pipeline);
                    pass.set_bind_group(0, &bg_q, &[]);
                    pass.dispatch_workgroups((pixel_count as u32).div_ceil(256), 1, 1);
                }
                let staging = self.acquire_staging(rgba8_copy);
                enc.copy_buffer_to_buffer(&out_u32_buf, 0, &staging, 0, rgba8_copy);
                self.queue.submit(Some(enc.finish()));
                let r = self.finish_readback_with(staging, rgba8_bytes, rgba8_copy, |raw| {
                    dst.copy_from_slice(&raw[..rgba8_bytes]);
                });
                self.release_buffer(u_q_buf, u_usage);
                self.release_buffer(out_u32_buf, pp_usage);
                r
            }
        };
        for u_buf in u_bufs {
            self.release_buffer(u_buf, u_usage);
        }
        for s_buf in extra_s_bufs {
            self.release_buffer(s_buf, s_usage);
        }
        self.release_buffer(buf_a, pp_usage);
        self.release_buffer(buf_b, pp_usage);
        if let Some(c) = buf_c {
            self.release_buffer(c, pp_usage);
        }
        res?;
        if ops.len() >= 2 {
            CHAIN_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            CHAIN_OPS_FUSED.fetch_add(executed, std::sync::atomic::Ordering::Relaxed);
        }
        SPATIAL_LAST_US.store(
            t0.elapsed().as_micros() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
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
            &mut g_px, w, h, None, -0.12, 0.03, 1.005, 0.995, 0.1, 0.05, 1.0, w as f32, h as f32,
            0.0, 0.0,
        )
        .expect("GPU geo_warp failed");
        assert!(g_px.iter().all(|v| v.is_finite()));

        gpu.apply_relief(&mut g_px, w, h, false, 1.5, 0.7, 0.7, 0.8)
            .expect("GPU relief failed");
        assert!(g_px.iter().all(|v| v.is_finite()));

        gpu.apply_vignette(&mut g_px, w, h, -16.0, -12.0, 0.05, 0.4, 2.0, 0.7)
            .expect("GPU vignette failed");
        assert!(g_px.iter().all(|v| v.is_finite()));

        gpu.apply_filter_chain(
            &mut g_px,
            w,
            h,
            &[
                SpatialFilterOp::MotionBlur {
                    distance: 6.0,
                    dx: 0.8,
                    dy: 0.6,
                    samples: 8,
                },
                SpatialFilterOp::EdgeDetect { strength: 1.2 },
                SpatialFilterOp::Relief {
                    is_alpha_height: false,
                    half_gain: 1.0,
                    lx: 0.7,
                    ly: 0.7,
                    strength: 0.8,
                },
                SpatialFilterOp::Vignette {
                    origin_minus_cx: -16.0,
                    origin_minus_cy: -12.0,
                    inv_max: 0.05,
                    radius: 0.4,
                    inv_soft: 2.0,
                    strength: 0.5,
                },
            ],
        )
        .expect("GPU filter chain failed");
        assert!(g_px.iter().all(|v| v.is_finite()));

        // 验证链尾融合 RGBA8 量化（含线性白底合成）与 f32 链路 + CPU sRGB 量化偏差 <= 1 LSB
        let mut f32_px = vec![0.0f32; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                let a = 0.25 + 0.75 * (x as f32 / w as f32);
                f32_px[idx] = (0.15 + 0.7 * (x as f32 / w as f32)) * a;
                f32_px[idx + 1] = (0.2 + 0.6 * (y as f32 / h as f32)) * a;
                f32_px[idx + 2] = 0.5 * a;
                f32_px[idx + 3] = a;
            }
        }
        let ops = [
            SpatialFilterOp::Exposure {
                ev: 0.25,
                opacity: 1.0,
            },
            SpatialFilterOp::Vignette {
                origin_minus_cx: -(w as f32 * 0.5),
                origin_minus_cy: -(h as f32 * 0.5),
                inv_max: 1.0 / ((w * w + h * h) as f32).sqrt().max(1.0),
                radius: 0.4,
                inv_soft: 2.0,
                strength: 0.5,
            },
        ];
        let mut ref_f32 = f32_px.clone();
        gpu.apply_filter_chain(&mut ref_f32, w, h, &ops)
            .expect("ref chain failed");
        let bg = [1.0f32, 1.0, 1.0, 1.0];
        let mut gpu_rgba8 = vec![0u8; (w * h * 4) as usize];
        gpu.apply_filter_chain_to_rgba8(&f32_px, w, h, &ops, Some(bg), &mut gpu_rgba8)
            .expect("rgba8 chain failed");
        let srgb_u8 = |v: f32| -> u8 {
            let c = v.clamp(0.0, 1.0);
            let e = if c <= 0.0031308 {
                12.92 * c
            } else {
                1.055 * libm::powf(c, 1.0 / 2.4) - 0.055
            };
            (e * 255.0 + 0.5).floor().clamp(0.0, 255.0) as u8
        };
        for i in 0..(w * h) as usize {
            let b = i * 4;
            let a_in = ref_f32[b + 3];
            let oma = 1.0 - a_in;
            let c0 = ref_f32[b] + bg[0] * oma;
            let c1 = ref_f32[b + 1] + bg[1] * oma;
            let c2 = ref_f32[b + 2] + bg[2] * oma;
            let a = (a_in + bg[3] * oma).clamp(0.0, 1.0);
            let inv_a = if a > 0.0 { 1.0 / a } else { 0.0 };
            let exp = [
                srgb_u8(c0 * inv_a),
                srgb_u8(c1 * inv_a),
                srgb_u8(c2 * inv_a),
                (a * 255.0 + 0.5).floor().clamp(0.0, 255.0) as u8,
            ];
            for ch in 0..4 {
                let diff = (gpu_rgba8[b + ch] as i32 - exp[ch] as i32).abs();
                assert!(
                    diff <= 1,
                    "rgba8 链尾量化偏差 > 1 LSB at px {i} ch {ch}: gpu={} exp={}",
                    gpu_rgba8[b + ch],
                    exp[ch]
                );
            }
        }
    }
}
