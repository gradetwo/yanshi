//! 油画 / 水彩介质插件 —— **ABI v2** ✓（设计 11.1：其他介质通过 WASM 插件扩展 ✓）。

/// ABI 版本：**2** ✓（v1 仍是 1 ✓ —— 两个版本并存正是"id + version 随对象记录"要支持的 ✓）。
pub const ABI_VERSION: u32 = 2;
/// 单点最大边长（像素），宿主据此施加配额 ✓。
pub const MAX_DAB: u32 = 512;
/// 输入缓冲长度：笔尖 RGBA(0-3)、目标 RGBA(4-7)、载墨(8)、湿度(9)、纹理强度(10) —— 共 **11** 个 f32 ✓。
pub const INPUT_FLOATS: u32 = 11;

const BRISTLES: f32 = 7.0;

const BRISTLE_MEAN: f32 = 0.775;

const GRAIN_MEAN: f32 = 0.925;

#[inline(always)]
fn oil_bristle(dx: f32, dy_sin: f32, radius: f32, cos_a: f32) -> f32 {
    let across = dx * cos_a + dy_sin;
    let ridge = ((across / radius) * BRISTLES * 0.5 + 0.5).fract();
    0.55 + 0.45 * (3.0 * ridge * ridge - 2.0 * ridge * ridge * ridge)
}

struct OilRadialCache {
    size: u32,
    /// Top-left quadrant `(edge_sqrt, rim_factor)` (0.0 when `edge <= 0.0`),
    /// 8-way exact IEEE-754 symmetric across reflections and diagonal transpose.
    quad: Vec<(f32, f32)>,
    /// First inside `x` for each quadrant row `qy` (`q` if entire row is outside).
    row_first: Vec<u16>,
    /// Reused bristle scratch for `texture > 0.0` two-pass mean leveling.
    bristles: Vec<f32>,
}

impl OilRadialCache {
    const fn new() -> Self {
        Self {
            size: 0,
            quad: Vec::new(),
            row_first: Vec::new(),
            bristles: Vec::new(),
        }
    }

    fn ensure(&mut self, size: u32) {
        if self.size == size {
            return;
        }
        self.size = size;
        let size_usize = size as usize;
        let q = size_usize.div_ceil(2);
        let radius = size as f32 / 2.0;
        let r2 = radius * radius;
        self.quad.clear();
        self.quad.resize(q * q, (0.0, 0.0));
        self.row_first.clear();
        self.row_first.resize(q, q as u16);
        for qy in 0..q {
            let dy = qy as f32 + 0.5 - radius;
            let dy2 = dy * dy;
            for qx in qy..q {
                let dx = qx as f32 + 0.5 - radius;
                let dist_sq = dx * dx + dy2;
                let entry = if dist_sq >= r2 {
                    (0.0, 0.0)
                } else {
                    let edge = (1.0 - dist_sq.sqrt() / radius).clamp(0.0, 1.0);
                    if edge <= 0.0 {
                        (0.0, 0.0)
                    } else {
                        (edge.sqrt(), 0.75 + 0.45 * (1.0 - edge))
                    }
                };
                self.quad[qy * q + qx] = entry;
                self.quad[qx * q + qy] = entry;
            }
        }
        for qy in 0..q {
            let row = &self.quad[qy * q..(qy + 1) * q];
            let first = row.iter().position(|&(es, _)| es > 0.0).unwrap_or(q);
            self.row_first[qy] = first as u16;
        }
    }
}

static mut DAB: [u8; (MAX_DAB * MAX_DAB * 4) as usize] = [0; (MAX_DAB * MAX_DAB * 4) as usize];
static mut INPUT: [f32; INPUT_FLOATS as usize] = [0.0; INPUT_FLOATS as usize];

fn oil_abi_version_body() -> u32 {
    ABI_VERSION
}

fn oil_max_dab_body() -> u32 {
    MAX_DAB
}

fn oil_input_ptr_body() -> usize {
    core::ptr::addr_of!(INPUT) as usize
}

fn oil_input_len_body() -> u32 {
    INPUT_FLOATS * 4
}

fn oil_dab_ptr_body() -> usize {
    core::ptr::addr_of!(DAB) as usize
}

#[inline(always)]
fn toward_mean(value: f32, mean: f32, t: f32) -> f32 {
    value + (mean - value) * t
}

#[inline(always)]
fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn bristle_angle(state: &mut u64) -> f32 {
    ((splitmix64(state) as u32) as f32 / u32::MAX as f32) * core::f32::consts::PI
}

/// 无锁可重入渲染单枚油画 dab 到调用方提供的 `dab` 缓冲（PF-04）。
pub fn render_dab_into(
    seed: u32,
    size: u32,
    pressure_milli: u32,
    input: &[f32; 11],
    dab: &mut [u8],
) -> u32 {
    let size = size.clamp(1, MAX_DAB);
    let size_usize = size as usize;
    let bytes = size_usize * size_usize * 4;
    if dab.len() < bytes {
        return 0;
    }
    let pressure = (pressure_milli.min(1000)) as f32 / 1000.0;
    let (tip_r, tip_g, tip_b, tip_a) = (input[0], input[1], input[2], input[3]);
    let (dst_r, dst_g, dst_b, _dst_a) = (input[4], input[5], input[6], input[7]);
    let load = input[8];
    let wetness = input[9];
    let texture = input[10].clamp(0.0, 1.0);
    let texture = if texture.is_nan() { 0.0 } else { texture };
    if load <= 0.0 || tip_a <= 0.0 {
        return 0;
    }
    let radius = size as f32 / 2.0;
    let mut state = (seed as u64) ^ 0x9E37_79B9_7F4A_7C15;
    let angle = bristle_angle(&mut state);
    let (sin_a, cos_a) = (libm::sinf(angle), libm::cosf(angle));
    let pull = (wetness * 0.65).clamp(0.0, 0.95);
    let inv_pull = 1.0 - pull;
    let r_u8 = ((tip_r * inv_pull + dst_r * pull) * 255.0).clamp(0.0, 255.0) as u8;
    let g_u8 = ((tip_g * inv_pull + dst_g * pull) * 255.0).clamp(0.0, 255.0) as u8;
    let b_u8 = ((tip_b * inv_pull + dst_b * pull) * 255.0).clamp(0.0, 255.0) as u8;
    let q = size_usize.div_ceil(2);
    let out = &mut dab[..bytes];

    thread_local! {
        static OIL_CACHE: std::cell::RefCell<OilRadialCache> =
            const { std::cell::RefCell::new(OilRadialCache::new()) };
    }
    OIL_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        cache.ensure(size);
        let OilRadialCache {
            ref quad,
            ref row_first,
            ref mut bristles,
            ..
        } = *cache;

        if texture == 0.0 {
            for (y, row) in out.chunks_exact_mut(size_usize * 4).enumerate() {
                let qy = y.min(size_usize - 1 - y);
                let x_start = row_first[qy] as usize;
                if x_start >= q {
                    row.fill(0);
                    continue;
                }
                let x_end = size_usize - x_start;
                if x_start > 0 {
                    row[..x_start * 4].fill(0);
                    row[x_end * 4..].fill(0);
                }
                let dy = y as f32 + 0.5 - radius;
                let dy_sin = dy * sin_a;
                let quad_row = &quad[qy * q..(qy + 1) * q];
                for (offset, px) in row[x_start * 4..x_end * 4]
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .enumerate()
                {
                    let x = x_start + offset;
                    let qx = x.min(size_usize - 1 - x);
                    let (edge_sqrt, rim_factor) = quad_row[qx];
                    let dx = x as f32 + 0.5 - radius;
                    let bristle = oil_bristle(dx, dy_sin, radius, cos_a);
                    let body = bristle * rim_factor;
                    let coverage = (edge_sqrt * body * pressure * load).clamp(0.0, 1.0);
                    let grain = 1.0 - 0.15 * ((splitmix64(&mut state) >> 40) as f32 / 16_777_215.0);
                    px[0] = r_u8;
                    px[1] = g_u8;
                    px[2] = b_u8;
                    px[3] = ((coverage * grain) * 255.0).clamp(0.0, 255.0) as u8;
                }
            }
            return;
        }

        // texture > 0.0: pass 1 computes bristles + flat_level using cached radial table (0 sqrt).
        bristles.clear();
        let mut weight_sum = 0.0_f32;
        let mut coverage_sum = 0.0_f32;
        for y in 0..size_usize {
            let qy = y.min(size_usize - 1 - y);
            let x_start = row_first[qy] as usize;
            if x_start >= q {
                continue;
            }
            let x_end = size_usize - x_start;
            let dy = y as f32 + 0.5 - radius;
            let dy_sin = dy * sin_a;
            let quad_row = &quad[qy * q..(qy + 1) * q];
            for x in x_start..x_end {
                let qx = x.min(size_usize - 1 - x);
                let (edge_sqrt, rim_factor) = quad_row[qx];
                let dx = x as f32 + 0.5 - radius;
                let bristle = oil_bristle(dx, dy_sin, radius, cos_a);
                let weight = edge_sqrt * rim_factor * pressure * load;
                weight_sum += weight;
                coverage_sum += (weight * bristle).clamp(0.0, 1.0);
                bristles.push(bristle);
            }
        }

        let flat_level = if weight_sum > 0.0 {
            coverage_sum / weight_sum
        } else {
            BRISTLE_MEAN
        };

        let mut cursor = 0usize;
        for (y, row) in out.chunks_exact_mut(size_usize * 4).enumerate() {
            let qy = y.min(size_usize - 1 - y);
            let x_start = row_first[qy] as usize;
            if x_start >= q {
                row.fill(0);
                continue;
            }
            let x_end = size_usize - x_start;
            if x_start > 0 {
                row[..x_start * 4].fill(0);
                row[x_end * 4..].fill(0);
            }
            let count = x_end - x_start;
            let row_bristles = &bristles[cursor..cursor + count];
            cursor += count;
            let quad_row = &quad[qy * q..(qy + 1) * q];
            for (offset, (px, &bristle_raw)) in row[x_start * 4..x_end * 4]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(row_bristles.iter())
                .enumerate()
            {
                let x = x_start + offset;
                let qx = x.min(size_usize - 1 - x);
                let (edge_sqrt, rim_factor) = quad_row[qx];
                let bristle = toward_mean(bristle_raw, flat_level, texture);
                let body = bristle * rim_factor;
                let coverage = (edge_sqrt * body * pressure * load).clamp(0.0, 1.0);
                let grain = 1.0 - 0.15 * ((splitmix64(&mut state) >> 40) as f32 / 16_777_215.0);
                let grain = toward_mean(grain, GRAIN_MEAN, texture);
                px[0] = r_u8;
                px[1] = g_u8;
                px[2] = b_u8;
                px[3] = ((coverage * grain) * 255.0).clamp(0.0, 255.0) as u8;
            }
        }
    });
    bytes as u32
}

static LEGACY_ABI_BUSY: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

struct LegacyAbiGuard;

impl Drop for LegacyAbiGuard {
    fn drop(&mut self) {
        LEGACY_ABI_BUSY.store(false, core::sync::atomic::Ordering::Release);
    }
}

fn oil_dab_body(seed: u32, size: u32, pressure_milli: u32) -> u32 {
    if LEGACY_ABI_BUSY
        .compare_exchange(
            false,
            true,
            core::sync::atomic::Ordering::Acquire,
            core::sync::atomic::Ordering::Relaxed,
        )
        .is_err()
    {
        return 0;
    }
    let _guard = LegacyAbiGuard;
    unsafe {
        let input = &*core::ptr::addr_of!(INPUT);
        let dab = &mut *core::ptr::addr_of_mut!(DAB);
        render_dab_into(seed, size, pressure_milli, input, dab)
    }
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_abi_version() -> u32 {
    oil_abi_version_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_oil_abi_version() -> u32 {
    oil_abi_version_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_max_dab() -> u32 {
    oil_max_dab_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_oil_max_dab() -> u32 {
    oil_max_dab_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_input_ptr() -> usize {
    oil_input_ptr_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_oil_input_ptr() -> usize {
    oil_input_ptr_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_input_len() -> u32 {
    oil_input_len_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_oil_input_len() -> u32 {
    oil_input_len_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_dab_ptr() -> usize {
    oil_dab_ptr_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_oil_dab_ptr() -> usize {
    oil_dab_ptr_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_dab(seed: u32, size: u32, pressure_milli: u32) -> u32 {
    oil_dab_body(seed, size, pressure_milli)
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_oil_dab(seed: u32, size: u32, pressure_milli: u32) -> u32 {
    oil_dab_body(seed, size, pressure_milli)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::sync::atomic::{AtomicBool, Ordering};

    /// 上下文（照 ABI v2 的前 10 个 f32 ✓）：笔尖 RGBA / 目标 RGBA / 载墨 / 湿度 ✓。
    const CONTEXT: [f32; 10] = [
        0.70, 0.25, 0.10, 1.0, // 笔尖色 RGBA ✓
        0.20, 0.30, 0.40, 1.0,  // 目标处已有色 RGBA ✓
        0.90, // 载墨 ✓
        0.65, // 湿度 ✓
    ];

    /// 输入/输出缓冲都是 `static mut` ✓（全局的 ✓），而测试**默认多线程并行** ✓
    static LOCK: AtomicBool = AtomicBool::new(false);

    /// 锁的守卫 ✓：`Drop` 即释放 ✓ ⇒ 用例 assert 失败 panic 时**也会**释放 ✓
    struct Guard;

    impl Guard {
        fn acquire() -> Guard {
            while LOCK.swap(true, Ordering::Acquire) {
                core::hint::spin_loop();
            }
            Guard
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            LOCK.store(false, Ordering::Release);
        }
    }

    /// 渲染一枚 dab ✓，返回 RGBA 字节 ✓（`written` 与缓冲长度都已核对 ✓）。
    fn render(seed: u32, size: u32, pressure_milli: u32, texture: Option<f32>) -> Vec<u8> {
        let _guard = Guard::acquire();
        unsafe {
            let buffer = &mut *core::ptr::addr_of_mut!(INPUT);
            buffer[10] = 0.0;
            for (slot, value) in buffer.iter_mut().zip(CONTEXT.iter()) {
                *slot = *value;
            }
            if let Some(value) = texture {
                buffer[10] = value;
            }
        }
        let written = oil_dab_body(seed, size, pressure_milli);
        assert_eq!(written, size * size * 4, "落墨字节数应当是 size²×4");
        unsafe {
            core::slice::from_raw_parts(core::ptr::addr_of!(DAB) as *const u8, written as usize)
                .to_vec()
        }
    }

    /// FNV-1a 64 ✓：把"整块字节"压成一个能对着**改动前**比较的数字 ✓
    fn fnv1a64(bytes: &[u8]) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in bytes {
            hash ^= *byte as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
        }
        hash
    }

    /// 整枚 dab 的 alpha 平均 ✓（"墨量"的可测代理 ✓）。
    fn mean_alpha(bytes: &[u8]) -> f64 {
        let sum: f64 = bytes.iter().skip(3).step_by(4).map(|a| *a as f64).sum();
        sum / (bytes.len() / 4) as f64
    }

    /// 平滑度度量一：**同一行内横向相邻像素 alpha 的平均绝对差** ✓（越高频越敏感 ✓）。
    fn alpha_step_mean(bytes: &[u8], size: u32) -> f64 {
        let size = size as usize;
        let mut sum = 0.0_f64;
        let mut count = 0_usize;
        for y in 0..size {
            for x in 0..size - 1 {
                let left = bytes[(y * size + x) * 4 + 3] as f64;
                let right = bytes[(y * size + x + 1) * 4 + 3] as f64;
                sum += (left - right).abs();
                count += 1;
            }
        }
        assert!(count > 0, "至少要有一对相邻像素");
        sum / count as f64
    }

    /// 平滑度度量二：**alpha 的标准差** ✓（要求里提到的另一种度量 ✓，当佐证 ✓）。
    fn alpha_std_dev(bytes: &[u8], size: u32) -> f64 {
        let alphas: Vec<f64> = (0..bytes.len() / 4)
            .map(|pixel| bytes[pixel * 4 + 3] as f64)
            .collect();
        let count = alphas.len();
        assert!(count > 0, "dab 不该是空的");
        assert_eq!(count, (size * size) as usize);
        let mean = alphas.iter().sum::<f64>() / count as f64;
        let variance = alphas.iter().map(|a| (a - mean) * (a - mean)).sum::<f64>() / count as f64;
        variance.sqrt()
    }

    /// **最要紧的那一条** ✓：`texture` **缺席**（旧宿主只写 10 个槽 ✓）与
    #[test]
    fn texture_zero_is_byte_identical_to_before() {
        let absent = render(1, 46, 1000, None);
        let explicit_zero = render(1, 46, 1000, Some(0.0));
        assert!(!absent.is_empty(), "dab 不该是空的");
        assert_eq!(
            absent, explicit_zero,
            "texture 缺席（旧宿主不写第 11 槽）必须与显式 0.0 逐字节相同"
        );

        assert_eq!(INPUT_FLOATS, 11, "输入缓冲涨到 11 个 f32");
        assert_eq!(
            oil_input_len_body(),
            44,
            "yanshi_input_len() 应当是 44 字节"
        );
        assert_eq!(
            yanshi_oil_input_len(),
            44,
            "原生导出名（wasm 下就叫 yanshi_input_len）同样自报 44"
        );
        assert_eq!(oil_abi_version_body(), 2, "版本保持 2");
        assert_eq!(
            yanshi_oil_abi_version(),
            2,
            "宿主靠 input_len >= 44 发现新字段 ⇒ 版本不必、也不该动"
        );
    }

    /// **对着改动前比较** ✓：下面三个哈希是**改之前那版代码**跑出来的 ✓
    #[test]
    fn texture_zero_matches_prechange_golden() {
        for (seed, size, pressure_milli, expected) in [
            (1_u32, 46_u32, 1000_u32, 0xe453_9ca9_e99a_68e5_u64),
            (7, 17, 400, 0xe59b_bc59_bded_e6f8),
            (99, 3, 1000, 0x45e0_f371_8f47_f55f),
        ] {
            let bytes = render(seed, size, pressure_milli, None);
            assert_eq!(bytes.len(), (size * size * 4) as usize);
            assert_eq!(
                fnv1a64(&bytes),
                expected,
                "seed={seed} size={size} pressure={pressure_milli} 的字节与改动前不一致"
            );
        }
    }

    /// 要求 3 ✓：`texture` 拉高必须**measurably** 更平 ✓（不是"感觉上" ✓）——
    #[test]
    fn texture_reduces_grain() {
        let (seed, size, pressure_milli) = (1_u32, 46_u32, 1000_u32);
        let woven_mat = render(seed, size, pressure_milli, None); // 今天的样子 ✓（麻布感 ✓）
        let half = render(seed, size, pressure_milli, Some(0.5));
        let flat = render(seed, size, pressure_milli, Some(1.0));

        let step_none = alpha_step_mean(&woven_mat, size);
        let step_half = alpha_step_mean(&half, size);
        let step_full = alpha_step_mean(&flat, size);
        let std_none = alpha_std_dev(&woven_mat, size);
        let std_full = alpha_std_dev(&flat, size);
        eprintln!(
            "  [smoothness] 横向相邻 alpha 平均差：texture=0.0 -> {step_none:.4}, \
             0.5 -> {step_half:.4}, 1.0 -> {step_full:.4}"
        );
        eprintln!(
            "  [smoothness] alpha 标准差：texture=0.0 -> {std_none:.4}, 1.0 -> {std_full:.4}"
        );

        assert_ne!(
            woven_mat, flat,
            "texture=1.0 必须真的改变画面（否则这控件是假的）"
        );
        assert!(
            step_full < step_none * 0.5,
            "texture=1.0 的相邻差应当不到 0.0 的一半：{step_full:.4} vs {step_none:.4}"
        );
        assert!(
            step_half < step_none && step_full <= step_half,
            "削纹理应当单调：{step_none:.4} >= {step_half:.4} >= {step_full:.4}"
        );
        assert!(
            std_full < std_none,
            "alpha 标准差也应当下降：{std_full:.4} vs {std_none:.4}"
        );
    }

    /// **削纹理不该改墨色** ✓：`texture = 1.0` 的平均 alpha 必须与 0.0 基本相等 ✓。
    #[test]
    fn texture_keeps_the_average_ink() {
        for (seed, size, pressure_milli) in [
            (1_u32, 46_u32, 1000_u32),
            (2, 46, 1000),
            (7, 17, 400),
            (5, 19, 800),
            (1, 64, 250),
            (99, 3, 1000), // 9 像素的极小 dab ✓：容差放宽到 3%（见上 ✓）。
        ] {
            let before = mean_alpha(&render(seed, size, pressure_milli, None));
            let after = mean_alpha(&render(seed, size, pressure_milli, Some(1.0)));
            let shift = (after - before) / before * 100.0;
            let tolerance = if size >= 16 { 0.5 } else { 3.0 };
            eprintln!(
                "  [ink] seed={seed} size={size} pressure={pressure_milli}: \
                 texture=0.0 平均 alpha={before:.3}, 1.0={after:.3}（{shift:+.2}%，容差 ±{tolerance}%）"
            );
            assert!(
                shift.abs() < tolerance,
                "削平不该改平均墨量：seed={seed} size={size} {before:.3} -> {after:.3}（{shift:+.2}%）"
            );
        }
    }

    /// 要求 4 的另一半 ✓：**同一输入永远同一字节** ✓（确定性是这个插件的立身之本 ✓——
    #[test]
    fn texture_is_deterministic() {
        for texture in [0.0_f32, 0.25, 0.5, 0.75, 1.0] {
            let first = render(3, 23, 700, Some(texture));
            let second = render(3, 23, 700, Some(texture));
            assert_eq!(first, second, "texture={texture} 两次渲染必须逐字节相同");
        }
    }

    /// 要求 4 ✓：低于 0 按 0 ✓、高于 1 按 1 ✓。
    #[test]
    fn texture_is_clamped() {
        let zero = render(5, 19, 800, Some(0.0));
        let one = render(5, 19, 800, Some(1.0));
        let absent = render(5, 19, 800, None);
        for below in [-0.5_f32, -1.0e9, -f32::MIN_POSITIVE] {
            assert_eq!(
                render(5, 19, 800, Some(below)),
                zero,
                "texture={below} 应按 0.0 处理"
            );
        }
        for above in [1.5_f32, 1.0e9, f32::MAX] {
            assert_eq!(
                render(5, 19, 800, Some(above)),
                one,
                "texture={above} 应按 1.0 处理"
            );
        }
        assert_eq!(
            render(5, 19, 800, Some(f32::NAN)),
            absent,
            "NaN 应按 0.0（= 旧行为）处理"
        );
    }

    /// 第 1440 轮审计：鬃毛角必须是**良态**的 0..=π 均匀角 ✓。
    #[test]
    fn bristle_angle_is_a_well_conditioned_uniform_angle() {
        for seed in 0..256_u32 {
            let mut state = (seed as u64) ^ 0x9E37_79B9_7F4A_7C15;
            let angle = bristle_angle(&mut state);
            assert!(
                (0.0..=core::f32::consts::PI + 1e-6).contains(&angle),
                "seed={seed} 给出非法角度 {angle}（应在 0..=π）"
            );
        }
    }
}
