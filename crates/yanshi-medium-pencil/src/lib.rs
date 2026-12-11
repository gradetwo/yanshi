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
    let bytes = (size * size * 4) as usize;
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
    let mut state = (seed as u64) ^ 0x9E37_79B9_7F4A_7C15;
    let base_coarseness = 0.55 + 0.45 * ((splitmix64(&mut state) as u32) as f32 / u32::MAX as f32);
    let coarseness = (base_coarseness + texture * 0.25).clamp(0.0, 1.0);
    let pressure_curve = libm::powf(pressure, 1.5);
    let pull = (0.12 + wetness * 0.28).clamp(0.0, 0.5);
    let mix = |tip: f32, dst: f32| tip * (1.0 - pull) + dst * pull;
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 + 0.5 - half;
            let dy = y as f32 + 0.5 - half;
            let distance = (dx * dx + dy * dy).sqrt();
            let edge = (1.0 - distance / half).clamp(0.0, 1.0);
            let index = ((y * size + x) * 4) as usize;
            if edge <= 0.0 {
                dab[index..index + 4].fill(0);
                continue;
            }
            let soft = libm::powf(edge, 1.35);
            let noise = (splitmix64(&mut state) >> 40) as f32 / 16_777_215.0;
            let grain = 1.0 - coarseness * (1.0 - noise) * (1.0 - pressure * 0.55);
            let sparse = if grain < 0.28 { 0.0 } else { grain };
            let body = soft * sparse * pressure_curve * load.min(1.0);
            if body <= 0.0 {
                dab[index..index + 4].fill(0);
                continue;
            }
            dab[index] = ((mix(tip_r, dst_r) * 255.0).clamp(0.0, 255.0)) as u8;
            dab[index + 1] = ((mix(tip_g, dst_g) * 255.0).clamp(0.0, 255.0)) as u8;
            dab[index + 2] = ((mix(tip_b, dst_b) * 255.0).clamp(0.0, 255.0)) as u8;
            dab[index + 3] = ((body * tip_a).clamp(0.0, 1.0) * 255.0) as u8;
        }
    }
    bytes as u32
}

fn pencil_dab_body(seed: u32, size: u32, pressure_milli: u32) -> u32 {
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
