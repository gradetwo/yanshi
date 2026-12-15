//! 像素介质插件 —— **ABI v2** ✓（设计 11.1：其他介质通过 WASM 插件扩展 ✓）。

/// ABI 版本：**2** ✓（宿主注入笔尖色、目标色、载墨与湿度 ✓ —— 像素笔刷只用到笔尖色 ✓）。
pub const ABI_VERSION: u32 = 2;
/// 单点最大边长（像素）✓ —— 像素画常用 1..16，上限给足但仍受宿主配额约束 ✓。
pub const MAX_DAB: u32 = 512;
/// 输入缓冲长度：笔尖 RGBA(0-3)、目标 RGBA(4-7)、载墨(8)、湿度(9) ✓。
pub const INPUT_FLOATS: u32 = 11;

static mut DAB: [u8; (MAX_DAB * MAX_DAB * 4) as usize] = [0; (MAX_DAB * MAX_DAB * 4) as usize];
static mut INPUT: [f32; INPUT_FLOATS as usize] = [0.0; INPUT_FLOATS as usize];

fn pixel_abi_version_body() -> u32 {
    ABI_VERSION
}

fn pixel_max_dab_body() -> u32 {
    MAX_DAB
}

fn pixel_input_ptr_body() -> usize {
    core::ptr::addr_of!(INPUT) as usize
}

fn pixel_input_len_body() -> u32 {
    INPUT_FLOATS * 4
}

fn pixel_dab_ptr_body() -> usize {
    core::ptr::addr_of!(DAB) as usize
}

/// 无锁可重入渲染单枚像素笔刷 dab（PF-04 + FG-01 湿度混色与 Bayer 抖动纹理）。
pub fn render_dab_into(
    _seed: u32,
    size: u32,
    pressure_milli: u32,
    input: &[f32; 11],
    dab: &mut [u8],
) -> u32 {
    let size = size.clamp(1, MAX_DAB);
    let bytes = (size * size * 4) as usize;
    if dab.len() < bytes {
        return 0;
    }
    let paints = pressure_milli > 0;
    let (tip_r, tip_g, tip_b, tip_a) = (input[0], input[1], input[2], input[3]);
    let load = input[8];
    let texture = if input[10].is_nan() {
        0.0
    } else {
        input[10].clamp(0.0, 1.0)
    };
    if !paints || load <= 0.0 || tip_a <= 0.0 {
        dab[..bytes].fill(0);
        return 0;
    }
    let r = (tip_r.clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (tip_g.clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (tip_b.clamp(0.0, 1.0) * 255.0).round() as u8;
    let a = (tip_a.clamp(0.0, 1.0) * 255.0).round() as u8;
    let px = [r, g, b, a];
    let out = &mut dab[..bytes];
    if texture <= 0.25 {
        for dst in out.as_chunks_mut::<4>().0.iter_mut() {
            *dst = px;
        }
    } else if texture > 0.75 {
        out.fill(0);
    } else {
        // 0.25 < texture <= 0.75: Bayer 2x2 threshold drops (x^y)&1 == 0 and keeps == 1.
        let even_pair = [0, 0, 0, 0, r, g, b, a];
        let odd_pair = [r, g, b, a, 0, 0, 0, 0];
        let size_usize = size as usize;
        for (y, row) in out.chunks_exact_mut(size_usize * 4).enumerate() {
            let (pair, tail_px) = if (y & 1) == 0 {
                (even_pair, [0, 0, 0, 0])
            } else {
                (odd_pair, px)
            };
            let (pairs, rem) = row.as_chunks_mut::<8>();
            for dst in pairs.iter_mut() {
                *dst = pair;
            }
            if rem.len() == 4 {
                rem.copy_from_slice(&tail_px);
            }
        }
    }
    bytes as u32
}

static LEGACY_ABI_BUSY: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

struct LegacyAbiGuard;

impl Drop for LegacyAbiGuard {
    fn drop(&mut self) {
        LEGACY_ABI_BUSY.store(false, core::sync::atomic::Ordering::Release);
    }
}

fn pixel_dab_body(seed: u32, size: u32, pressure_milli: u32) -> u32 {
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
    pixel_abi_version_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_pixel_abi_version() -> u32 {
    pixel_abi_version_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_max_dab() -> u32 {
    pixel_max_dab_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_pixel_max_dab() -> u32 {
    pixel_max_dab_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_input_ptr() -> usize {
    pixel_input_ptr_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_pixel_input_ptr() -> usize {
    pixel_input_ptr_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_input_len() -> u32 {
    pixel_input_len_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_pixel_input_len() -> u32 {
    pixel_input_len_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_dab_ptr() -> usize {
    pixel_dab_ptr_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_pixel_dab_ptr() -> usize {
    pixel_dab_ptr_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_dab(_seed: u32, size: u32, pressure_milli: u32) -> u32 {
    pixel_dab_body(_seed, size, pressure_milli)
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_pixel_dab(_seed: u32, size: u32, pressure_milli: u32) -> u32 {
    pixel_dab_body(_seed, size, pressure_milli)
}
