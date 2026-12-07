//! 水彩介质插件 —— **ABI v2** ✓（设计 11.1：其他介质通过 WASM 插件扩展 ✓）。
//!
//! 水彩与油画（`yanshi-medium-oil` ✓）的差别不在参数 ✓ 而在**行为** ✓：
//!
//! * **渗开的不规则边界** ✓：水在纸纤维上扩散 ⇒ 边界不是圆 ✓，
//!   这里用"按角度取确定性噪声调制半径"来模拟 ✓（同一 `seed` 下形状可复现 ✓）；
//! * **边缘沉积** ✓：颜料随水被推到湿润区的边缘并沉积 ⇒ 外沿更深、内部更淡 ✓
//!   （这是水彩最标志性的观感 ✓）；
//! * **留白 / 纸感** ✓：颜料是**半透明**的 ✓（整体 alpha 远低于油画 ✓），
//!   并叠一层纸纹颗粒 ✓ ⇒ 纸的白会透出来 ✓；
//! * **湿度** ✓：宿主给出的湿度越高 ✓，笔尖颜色被**目标处已有色**拉得越强 ✓（水带颜料 ✓）。
//!
//! 边界与其它插件一致 ✓：**零依赖、不导入任何宿主函数** ✓、随机性只来自 `seed` ✓、
//! 输出上限自报 `yanshi_max_dab` ✓、浮点属 **D2** ✓。

/// ABI 版本：**2** ✓（与油画同版 ✓ —— 输入缓冲提供笔尖色/目标色/载墨/湿度 ✓）。
pub const ABI_VERSION: u32 = 2;
/// 单点最大边长（像素），宿主据此施加配额 ✓。
pub const MAX_DAB: u32 = 512;
/// 输入缓冲长度：笔尖 RGBA(0-3)、目标 RGBA(4-7)、载墨(8)、湿度(9) ✓。
pub const INPUT_FLOATS: u32 = 10;

static mut DAB: [u8; (MAX_DAB * MAX_DAB * 4) as usize] = [0; (MAX_DAB * MAX_DAB * 4) as usize];
static mut INPUT: [f32; INPUT_FLOATS as usize] = [0.0; INPUT_FLOATS as usize];

fn watercolor_abi_version_body() -> u32 {
    ABI_VERSION
}

fn watercolor_max_dab_body() -> u32 {
    MAX_DAB
}

fn watercolor_input_ptr_body() -> usize {
    core::ptr::addr_of!(INPUT) as usize
}

fn watercolor_input_len_body() -> u32 {
    INPUT_FLOATS * 4
}

fn watercolor_dab_ptr_body() -> usize {
    core::ptr::addr_of!(DAB) as usize
}

/// splitmix64：确定、无外部状态 ✓。
fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// 平滑插值 ✓。
fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 由 `seed` 与**角度**得到确定性的边界扰动 ✓（模拟水在纸上的扩散形状 ✓）。
fn edge_wobble(seed: u64, angle: f32) -> f32 {
    let angle = angle.rem_euclid(core::f32::consts::TAU);
    let mut state = seed ^ angle_bucket(angle);
    let base = unit_interval(splitmix64(&mut state));
    let a = (angle * 3.0 + base * core::f32::consts::TAU).sin();
    let b = (angle * 7.0 + base * core::f32::consts::PI).sin();
    let c = (angle * 13.0 + base * core::f32::consts::FRAC_PI_2).sin();
    (a * 0.5 + b * 0.3 + c * 0.2) * 0.5 + 0.5
}

/// 角度 → 随机流种子：把 0..τ 的角量化成千分位桶并打散高位 ✓（`angle` 必须已折成正角 ✓）。
fn angle_bucket(angle: f32) -> u64 {
    ((angle * 1000.0) as u64).wrapping_mul(0x9E37_79B9)
}

/// u64 随机流 → **良态**的 0..=1 ✓：先掩到 32 位再归一化 ✓（不掩 ⇒ ~4.3e9 ✗）。
fn unit_interval(raw: u64) -> f32 {
    (raw as u32) as f32 / u32::MAX as f32
}

/// 落一个水彩点 ✓：不规则边界 + 边缘沉积 + 半透明纸感 ✓。
fn watercolor_dab_body(seed: u32, size: u32, pressure_milli: u32) -> u32 {
    // `clamp(1, MAX_DAB)` 与原写法**语义等价**：`size: u32` 除 0 外都 ≥ 1，
    let size = size.clamp(1, MAX_DAB);
    let pressure = (pressure_milli.min(1000)) as f32 / 1000.0;
    unsafe {
        let input = &*core::ptr::addr_of!(INPUT);
        let (tip_r, tip_g, tip_b, tip_a) = (input[0], input[1], input[2], input[3]);
        let (dst_r, dst_g, dst_b, _) = (input[4], input[5], input[6], input[7]);
        let load = input[8];
        let wetness = input[9];
        if load <= 0.0 || tip_a <= 0.0 {
            return 0; // 没水/没颜料 ✓。
        }
        let radius = size as f32 / 2.0;
        let mut state = (seed as u64) ^ 0xA076_1D64_78BD_642F;
        let pigment_base = 0.42 * pressure * load;
        let pull = (wetness * 0.8).clamp(0.0, 0.9); // 水多则目标色混得更多 ✓。
        let mix = |tip: f32, dst: f32| tip * (1.0 - pull) + dst * pull;
        let dab = &mut *core::ptr::addr_of_mut!(DAB);
        for y in 0..size {
            for x in 0..size {
                let dx = x as f32 + 0.5 - radius;
                let dy = y as f32 + 0.5 - radius;
                let distance = (dx * dx + dy * dy).sqrt();
                let angle = dy.atan2(dx);
                let wobble = 0.72 + 0.28 * edge_wobble(seed as u64, angle);
                let edge_radius = radius * wobble;
                let index = ((y * size + x) * 4) as usize;
                if distance > edge_radius {
                    dab[index] = 0;
                    dab[index + 1] = 0;
                    dab[index + 2] = 0;
                    dab[index + 3] = 0;
                    continue;
                }
                let t = distance / edge_radius.max(0.001);
                let ring = 1.0 - ((t - 0.78) / 0.32).abs();
                let deposit = 0.62 + 0.62 * smooth(ring.clamp(0.0, 1.0));
                let grain = 1.0 - 0.22 * ((splitmix64(&mut state) >> 40) as f32 / 16_777_215.0);
                let flow = 0.9 + 0.1 * (angle * 5.0 + seed as f32).sin();
                let coverage = (pigment_base * deposit * grain * flow).clamp(0.0, 1.0);
                dab[index] = (mix(tip_r, dst_r) * 255.0).clamp(0.0, 255.0) as u8;
                dab[index + 1] = (mix(tip_g, dst_g) * 255.0).clamp(0.0, 255.0) as u8;
                dab[index + 2] = (mix(tip_b, dst_b) * 255.0).clamp(0.0, 255.0) as u8;
                dab[index + 3] = (coverage * 255.0).clamp(0.0, 255.0) as u8;
            }
        }
    }
    size * size * 4
}

//
//

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_abi_version() -> u32 {
    watercolor_abi_version_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_watercolor_abi_version() -> u32 {
    watercolor_abi_version_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_max_dab() -> u32 {
    watercolor_max_dab_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_watercolor_max_dab() -> u32 {
    watercolor_max_dab_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_input_ptr() -> usize {
    watercolor_input_ptr_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_watercolor_input_ptr() -> usize {
    watercolor_input_ptr_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_input_len() -> u32 {
    watercolor_input_len_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_watercolor_input_len() -> u32 {
    watercolor_input_len_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_dab_ptr() -> usize {
    watercolor_dab_ptr_body()
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_watercolor_dab_ptr() -> usize {
    watercolor_dab_ptr_body()
}

#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub extern "C" fn yanshi_dab(seed: u32, size: u32, pressure_milli: u32) -> u32 {
    watercolor_dab_body(seed, size, pressure_milli)
}

#[cfg(not(target_arch = "wasm32"))]
#[no_mangle]
pub extern "C" fn yanshi_watercolor_dab(seed: u32, size: u32, pressure_milli: u32) -> u32 {
    watercolor_dab_body(seed, size, pressure_milli)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 第 1440 轮审计：`unit_interval` 必须是**良态**的 0..=1 ✓。
    /// 变异（去掉 `as u32` 掩码）⇒ u64 直接 `as f32` 冲到 ~4.3e9 ⇒ 本测试红 ✓。
    #[test]
    fn unit_interval_stays_in_zero_one() {
        let mut state = 0x1234_5678_9abc_def0_u64;
        for _ in 0..1024 {
            let v = unit_interval(splitmix64(&mut state));
            assert!(
                (0.0..=1.0 + 1e-6).contains(&v),
                "随机流归一化越界：{v}（应先掩到 32 位再除 u32::MAX）"
            );
        }
    }

    /// 角度是**圆上的坐标**：`-0.001` 与 `-0.001 + τ` 是同一条射线 ⇒ 扰动必须相同 ✓。
    /// 修复前负角不折回 0..τ（且 `× 1000 as u64` 把负值**饱和成 0** ⇒ 整个左半边
    /// 共用一个桶 ✗），等价格线给出不同扰动 ⇒ 本测试红 ✓。
    #[test]
    fn edge_wobble_is_periodic_in_angle() {
        let tau = core::f32::consts::TAU;
        for k in 0..64_u32 {
            let a = -0.7 - k as f32 * 0.01;
            let same_ray = a + tau;
            assert_eq!(
                edge_wobble(0xbeef, a),
                edge_wobble(0xbeef, same_ray),
                "角度 {a} 与 {same_ray} 是同一条射线，扰动必须一致"
            );
        }
    }

    /// `edge_wobble` 的输出范围 ✓（0..=1 ⇒ 调用方乘 0.28 加 0.72 落在 0.72..=1.0 ✓）。
    /// 与上面两条不同，这条**修复前也能过** ⇒ 只当哨兵，不充数 ✓。
    #[test]
    fn edge_wobble_output_bounded() {
        for seed in 0..32_u64 {
            let mut angle = -core::f32::consts::PI;
            while angle <= core::f32::consts::PI {
                let w = edge_wobble(seed, angle);
                assert!((0.0..=1.0).contains(&w), "扰动越界 {w}");
                angle += 0.05;
            }
        }
    }
}
