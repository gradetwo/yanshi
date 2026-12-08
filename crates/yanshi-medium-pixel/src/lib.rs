//! 像素介质插件 —— **ABI v2** ✓（设计 11.1：其他介质通过 WASM 插件扩展 ✓）。

/// ABI 版本：**2** ✓（宿主注入笔尖色、目标色、载墨与湿度 ✓ —— 像素笔刷只用到笔尖色 ✓）。
pub const ABI_VERSION: u32 = 2;
/// 单点最大边长（像素）✓ —— 像素画常用 1..16，上限给足但仍受宿主配额约束 ✓。
pub const MAX_DAB: u32 = 512;
/// 输入缓冲长度：笔尖 RGBA(0-3)、目标 RGBA(4-7)、载墨(8)、湿度(9) ✓。
pub const INPUT_FLOATS: u32 = 10;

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

/// 落一个点 ✓。返回写入字节数（`size * size * 4` ✓）。
fn pixel_dab_body(_seed: u32, size: u32, pressure_milli: u32) -> u32 {
    let size = size.clamp(1, MAX_DAB);
    let paints = pressure_milli > 0;
    unsafe {
        let input = &*core::ptr::addr_of!(INPUT);
        let (tip_r, tip_g, tip_b, tip_a) = (input[0], input[1], input[2], input[3]);
        let load = input[8];
        let dab = &mut *core::ptr::addr_of_mut!(DAB);
        if !paints || load <= 0.0 || tip_a <= 0.0 {
            dab[..((size * size * 4) as usize)].fill(0);
            return 0;
        }
        let r = (tip_r.clamp(0.0, 1.0) * 255.0).round() as u8;
        let g = (tip_g.clamp(0.0, 1.0) * 255.0).round() as u8;
        let b = (tip_b.clamp(0.0, 1.0) * 255.0).round() as u8;
        let a = (tip_a.clamp(0.0, 1.0) * 255.0).round() as u8;
        for index in (0..((size * size) as usize)).map(|pixel| pixel * 4) {
            dab[index] = r;
            dab[index + 1] = g;
            dab[index + 2] = b;
            dab[index + 3] = a;
        }
    }
    size * size * 4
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
