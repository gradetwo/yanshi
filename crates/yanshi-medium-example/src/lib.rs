//! 示范笔刷介质插件 —— 展示第三方如何按 **原始 wasm ABI** 写一个介质 ✓。

/// ABI 版本：宿主必须核对 ✓（不匹配就拒绝加载 ✓）。
pub const ABI_VERSION: u32 = 1;

/// 单个"点"最大边长（像素）—— 宿主据此施加**配额** ✓。
pub const MAX_DAB: u32 = 512;

/// 固定输出缓冲：`MAX_DAB * MAX_DAB` 个 RGBA 字节 ✓。
static mut DAB: [u8; (MAX_DAB * MAX_DAB * 4) as usize] = [0; (MAX_DAB * MAX_DAB * 4) as usize];

/// 插件 ABI 版本 ✓。
fn example_abi_version_body() -> u32 {
    ABI_VERSION
}

/// 输出缓冲地址（宿主用 `memory.buffer` 读取 ✓）。
fn example_dab_ptr_body() -> usize {
    core::ptr::addr_of!(DAB) as usize
}

/// 单个点允许的最大边长 ✓（宿主配额依据 ✓）。
fn example_max_dab_body() -> u32 {
    MAX_DAB
}

/// splitmix64：完全确定、无状态依赖 ✓。
fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// 生成一个"点"：`seed` 驱动、`radius` 控制软边 ✓。
fn example_dab_body(seed: u32, size: u32, hardness_milli: u32) -> u32 {
    let size = size.clamp(1, MAX_DAB);
    let hardness = (hardness_milli.min(1000)) as f32 / 1000.0;
    let bytes = size * size * 4;
    let mut state = (seed as u64) ^ 0x5DEE_CE66_D1CE_4E5B;
    let tint = splitmix64(&mut state) as u32;
    let radius = size as f32 / 2.0;
    let hard = radius * hardness;
    unsafe {
        let dab = &mut *core::ptr::addr_of_mut!(DAB);
        for y in 0..size {
            for x in 0..size {
                let dx = x as f32 + 0.5 - radius;
                let dy = y as f32 + 0.5 - radius;
                let distance = (dx * dx + dy * dy).sqrt();
                let coverage = if distance <= hard {
                    1.0
                } else if radius > hard {
                    let t = 1.0 - (distance - hard) / (radius - hard);
                    (t * t * (3.0 - 2.0 * t)).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let index = ((y * size + x) * 4) as usize;
                let noise = splitmix64(&mut state) as u32;
                let r = (((tint >> 24) & 0xFF) as f32 * 0.5 + (noise >> 24) as f32 * 0.5) as u8;
                let g = (((tint >> 16) & 0xFF) as f32 * 0.5 + ((noise >> 16) & 0xFF) as f32 * 0.5)
                    as u8;
                let b =
                    (((tint >> 8) & 0xFF) as f32 * 0.5 + ((noise >> 8) & 0xFF) as f32 * 0.5) as u8;
                dab[index] = r;
                dab[index + 1] = g;
                dab[index + 2] = b;
                dab[index + 3] = (coverage * 255.0) as u8;
            }
        }
    }
    bytes
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_abi_version() -> u32 {
    example_abi_version_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_example_abi_version() -> u32 {
    example_abi_version_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_dab_ptr() -> usize {
    example_dab_ptr_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_example_dab_ptr() -> usize {
    example_dab_ptr_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_max_dab() -> u32 {
    example_max_dab_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_example_max_dab() -> u32 {
    example_max_dab_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_dab(seed: u32, size: u32, hardness_milli: u32) -> u32 {
    example_dab_body(seed, size, hardness_milli)
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_example_dab(seed: u32, size: u32, hardness_milli: u32) -> u32 {
    example_dab_body(seed, size, hardness_milli)
}
