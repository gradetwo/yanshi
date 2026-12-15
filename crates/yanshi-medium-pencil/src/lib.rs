//! 铅笔介质插件 —— **ABI v2** ✓（设计 11.1：其他介质通过 WASM 插件扩展 ✓）。

/// ABI 版本：**2** ✓（宿主注入笔尖色、目标色、载墨与湿度 ✓ —— 铅笔只用到前两项 ✓）。
pub const ABI_VERSION: u32 = 2;
/// 单点最大边长（像素）✓。
pub const MAX_DAB: u32 = 512;
/// 输入缓冲长度：笔尖 RGBA(0-3)、目标 RGBA(4-7)、载墨(8)、湿度(9) ✓。
pub const INPUT_FLOATS: u32 = 11;

static mut DAB: [u8; (MAX_DAB * MAX_DAB * 4) as usize] = [0; (MAX_DAB * MAX_DAB * 4) as usize];
static mut INPUT: [f32; INPUT_FLOATS as usize] = [0.0; INPUT_FLOATS as usize];

fn pencil_abi_version_body() -> u32 {
    ABI_VERSION
}

fn pencil_max_dab_body() -> u32 {
    MAX_DAB
}

fn pencil_input_ptr_body() -> usize {
    core::ptr::addr_of!(INPUT) as usize
}

fn pencil_input_len_body() -> u32 {
    INPUT_FLOATS * 4
}

fn pencil_dab_ptr_body() -> usize {
    core::ptr::addr_of!(DAB) as usize
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// 无锁可重入渲染单枚铅笔 dab（PF-04 + FG-01 湿度涂抹与纸纹齿感调制）。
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
    let wetness = input[9].clamp(0.0, 1.0);
    let texture = if input[10].is_nan() {
        0.0
    } else {
        input[10].clamp(0.0, 1.0)
    };
    if load <= 0.0 || tip_a <= 0.0 {
        return 0;
    }
    let half = size as f32 / 2.0;
    let r2 = half * half;
    let mut state = (seed as u64) ^ 0x9E37_79B9_7F4A_7C15;
    let base_coarseness = 0.55 + 0.45 * ((splitmix64(&mut state) as u32) as f32 / u32::MAX as f32);
    let coarseness = (base_coarseness + texture * 0.25).clamp(0.0, 1.0);
    let pressure_curve = libm::powf(pressure, 1.5);
    let load_clamped = load.min(1.0);
    let p_scale = 1.0 - pressure * 0.55;
    let pull = (0.12 + wetness * 0.28).clamp(0.0, 0.5);
    let inv_pull = 1.0 - pull;
    let r_u8 = ((tip_r * inv_pull + dst_r * pull) * 255.0).clamp(0.0, 255.0) as u8;
    let g_u8 = ((tip_g * inv_pull + dst_g * pull) * 255.0).clamp(0.0, 255.0) as u8;
    let b_u8 = ((tip_b * inv_pull + dst_b * pull) * 255.0).clamp(0.0, 255.0) as u8;

    // 8-way exact IEEE-754 octant symmetry: dx(x)^2 + dy(y)^2 is bit-identical across
    // horizontal/vertical reflections and diagonal transpose, cutting sqrt + libm::powf by ~8x.
    let q = size_usize.div_ceil(2);
    thread_local! {
        static SOFT_QUAD: std::cell::RefCell<(u32, Vec<f32>, Vec<u16>)> =
            const { std::cell::RefCell::new((0, Vec::new(), Vec::new())) };
    }
    SOFT_QUAD.with(|cell| {
        let mut guard = cell.borrow_mut();
        if guard.0 != size {
            guard.0 = size;
            guard.1.clear();
            guard.1.resize(q * q, 0.0);
            guard.2.clear();
            guard.2.resize(q, q as u16);
            for qy in 0..q {
                let dy = qy as f32 + 0.5 - half;
                let dy2 = dy * dy;
                for qx in qy..q {
                    let dx = qx as f32 + 0.5 - half;
                    let dist_sq = dx * dx + dy2;
                    let val = if dist_sq >= r2 {
                        0.0
                    } else {
                        let edge = (1.0 - dist_sq.sqrt() / half).clamp(0.0, 1.0);
                        if edge <= 0.0 {
                            0.0
                        } else {
                            libm::powf(edge, 1.35)
                        }
                    };
                    guard.1[qy * q + qx] = val;
                    guard.1[qx * q + qy] = val;
                }
            }
            for qy in 0..q {
                let row_soft = &guard.1[qy * q..(qy + 1) * q];
                let first = row_soft.iter().position(|&v| v > 0.0).unwrap_or(q);
                guard.2[qy] = first as u16;
            }
        }
        let soft_quad = guard.1.as_slice();
        let row_first = guard.2.as_slice();
        let out = &mut dab[..bytes];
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
            let soft_row = &soft_quad[qy * q..(qy + 1) * q];
            for (offset, px) in row[x_start * 4..x_end * 4]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .enumerate()
            {
                let x = x_start + offset;
                let qx = x.min(size_usize - 1 - x);
                let soft = soft_row[qx];
                let noise = (splitmix64(&mut state) >> 40) as f32 / 16_777_215.0;
                let grain = 1.0 - coarseness * (1.0 - noise) * p_scale;
                let sparse = if grain < 0.28 { 0.0 } else { grain };
                let body = soft * sparse * pressure_curve * load_clamped;
                if body <= 0.0 {
                    px.fill(0);
                    continue;
                }
                px[0] = r_u8;
                px[1] = g_u8;
                px[2] = b_u8;
                px[3] = ((body * tip_a).clamp(0.0, 1.0) * 255.0) as u8;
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

fn pencil_dab_body(seed: u32, size: u32, pressure_milli: u32) -> u32 {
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
    pencil_abi_version_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_pencil_abi_version() -> u32 {
    pencil_abi_version_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_max_dab() -> u32 {
    pencil_max_dab_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_pencil_max_dab() -> u32 {
    pencil_max_dab_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_input_ptr() -> usize {
    pencil_input_ptr_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_pencil_input_ptr() -> usize {
    pencil_input_ptr_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_input_len() -> u32 {
    pencil_input_len_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_pencil_input_len() -> u32 {
    pencil_input_len_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_dab_ptr() -> usize {
    pencil_dab_ptr_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_pencil_dab_ptr() -> usize {
    pencil_dab_ptr_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_dab(seed: u32, size: u32, pressure_milli: u32) -> u32 {
    pencil_dab_body(seed, size, pressure_milli)
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_pencil_dab(seed: u32, size: u32, pressure_milli: u32) -> u32 {
    pencil_dab_body(seed, size, pressure_milli)
}
