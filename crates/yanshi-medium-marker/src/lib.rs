//! 马克笔介质插件 —— **ABI v2** ✓（设计 11.1：其他介质通过 WASM 插件扩展 ✓）。

/// ABI 版本：**2** ✓（宿主注入笔尖色、目标色、载墨与湿度 ✓）。
pub const ABI_VERSION: u32 = 2;
/// 单点最大边长（像素）✓ —— 马克笔头可以宽一些 ✓，但配额仍由宿主施加 ✓。
pub const MAX_DAB: u32 = 512;
/// 输入缓冲长度：笔尖 RGBA(0-3)、目标 RGBA(4-7)、载墨(8)、湿度(9) ✓。
pub const INPUT_FLOATS: u32 = 11;

static mut DAB: [u8; (MAX_DAB * MAX_DAB * 4) as usize] = [0; (MAX_DAB * MAX_DAB * 4) as usize];
static mut INPUT: [f32; INPUT_FLOATS as usize] = [0.0; INPUT_FLOATS as usize];

fn marker_abi_version_body() -> u32 {
    ABI_VERSION
}

fn marker_max_dab_body() -> u32 {
    MAX_DAB
}

fn marker_input_ptr_body() -> usize {
    core::ptr::addr_of!(INPUT) as usize
}

fn marker_input_len_body() -> u32 {
    INPUT_FLOATS * 4
}

fn marker_dab_ptr_body() -> usize {
    core::ptr::addr_of!(DAB) as usize
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// 无锁可重入渲染单枚马克笔 dab（PF-04 + FG-01 纤维纹理调制）。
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
    let (dst_r, dst_g, dst_b, dst_a) = (input[4], input[5], input[6], input[7]);
    let load = input[8];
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
    let nib_angle =
        ((splitmix64(&mut state) as u32) as f32 / u32::MAX as f32) * core::f32::consts::PI;
    let (sin_a, cos_a) = (libm::sinf(nib_angle), libm::cosf(nib_angle));
    let nib_ratio = 0.42;
    let layers = dst_a.clamp(0.0, 1.0);
    let darken = 1.0 - 0.38 * layers;
    let mix = |tip: f32, dst: f32| (tip * 0.72 + dst * 0.28) * darken;
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 + 0.5 - half;
            let dy = y as f32 + 0.5 - half;
            let along = dx * cos_a + dy * sin_a;
            let across = -dx * sin_a + dy * cos_a;
            let u = (along / half).abs();
            let v = (across / (half * nib_ratio)).abs();
            let cover = (1.0 - (u.max(v)).powi(4)).clamp(0.0, 1.0);
            let bleed = (1.0 - u.max(v)).clamp(0.0, 1.0).powi(6) * 0.18;
            let alpha_shape = (cover * 0.94 + bleed).clamp(0.0, 1.0);
            let index = ((y * size + x) * 4) as usize;
            if alpha_shape <= 0.0 {
                dab[index..index + 4].fill(0);
                continue;
            }
            let coverage = (alpha_shape * pressure * load.min(1.0)).clamp(0.0, 1.0);
            let grain = 1.0
                - (0.05 + 0.18 * texture) * ((splitmix64(&mut state) >> 40) as f32 / 16_777_215.0);
            dab[index] = ((mix(tip_r, dst_r) * 255.0).clamp(0.0, 255.0)) as u8;
            dab[index + 1] = ((mix(tip_g, dst_g) * 255.0).clamp(0.0, 255.0)) as u8;
            dab[index + 2] = ((mix(tip_b, dst_b) * 255.0).clamp(0.0, 255.0)) as u8;
            let alpha = (coverage * (0.82 + 0.18 * layers) * grain).clamp(0.0, 1.0);
            dab[index + 3] = (alpha * 255.0).clamp(0.0, 255.0) as u8;
        }
    }
    bytes as u32
}

fn marker_dab_body(seed: u32, size: u32, pressure_milli: u32) -> u32 {
    unsafe {
        let input = &*core::ptr::addr_of!(INPUT);
        let dab = &mut *core::ptr::addr_of_mut!(DAB);
        render_dab_into(seed, size, pressure_milli, input, dab)
    }
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_abi_version() -> u32 {
    marker_abi_version_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_marker_abi_version() -> u32 {
    marker_abi_version_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_max_dab() -> u32 {
    marker_max_dab_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_marker_max_dab() -> u32 {
    marker_max_dab_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_input_ptr() -> usize {
    marker_input_ptr_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_marker_input_ptr() -> usize {
    marker_input_ptr_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_input_len() -> u32 {
    marker_input_len_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_marker_input_len() -> u32 {
    marker_input_len_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_dab_ptr() -> usize {
    marker_dab_ptr_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_marker_dab_ptr() -> usize {
    marker_dab_ptr_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_dab(seed: u32, size: u32, pressure_milli: u32) -> u32 {
    marker_dab_body(seed, size, pressure_milli)
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_marker_dab(seed: u32, size: u32, pressure_milli: u32) -> u32 {
    marker_dab_body(seed, size, pressure_milli)
}
