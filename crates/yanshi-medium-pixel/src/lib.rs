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
    let (dst_r, dst_g, dst_b, _dst_a) = (input[4], input[5], input[6], input[7]);
    let load = input[8];
    let wetness = input[9].clamp(0.0, 1.0);
    let texture = if input[10].is_nan() {
        0.0
    } else {
        input[10].clamp(0.0, 1.0)
    };
    if !paints || load <= 0.0 || tip_a <= 0.0 {
        dab[..bytes].fill(0);
        return 0;
    }
    let pull = (wetness * 0.5).clamp(0.0, 0.5);
    let r = ((tip_r * (1.0 - pull) + dst_r * pull).clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = ((tip_g * (1.0 - pull) + dst_g * pull).clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = ((tip_b * (1.0 - pull) + dst_b * pull).clamp(0.0, 1.0) * 255.0).round() as u8;
    let a = (tip_a.clamp(0.0, 1.0) * 255.0).round() as u8;
    const BAYER2X2: [[f32; 2]; 2] = [[0.25, 0.75], [0.75, 0.25]];
    for y in 0..size {
        for x in 0..size {
            let index = ((y * size + x) * 4) as usize;
            if texture > 0.0 && texture > BAYER2X2[(y & 1) as usize][(x & 1) as usize] {
                dab[index..index + 4].fill(0);
            } else {
                dab[index] = r;
                dab[index + 1] = g;
                dab[index + 2] = b;
                dab[index + 3] = a;
            }
        }
    }
    bytes as u32
}

fn pixel_dab_body(seed: u32, size: u32, pressure_milli: u32) -> u32 {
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
