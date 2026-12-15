//! 水彩介质插件 —— **ABI v2** ✓（设计 11.1：其他介质通过 WASM 插件扩展 ✓）。

/// ABI 版本：**2** ✓（与油画同版 ✓ —— 输入缓冲提供笔尖色/目标色/载墨/湿度 ✓）。
pub const ABI_VERSION: u32 = 2;
/// 单点最大边长（像素），宿主据此施加配额 ✓。
pub const MAX_DAB: u32 = 512;
/// 输入缓冲长度：笔尖 RGBA(0-3)、目标 RGBA(4-7)、载墨(8)、湿度(9) ✓。
pub const INPUT_FLOATS: u32 = 11;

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

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn edge_wobble(seed: u64, angle: f32) -> f32 {
    // atan2f output is in [-PI, PI], so adding TAU when negative is bit-identical to rem_euclid(TAU)
    let angle = if angle < 0.0 {
        angle + core::f32::consts::TAU
    } else {
        angle
    };
    let mut state = seed ^ angle_bucket(angle);
    let base = unit_interval(splitmix64(&mut state));
    let a = libm::sinf(angle * 3.0 + base * core::f32::consts::TAU);
    let b = libm::sinf(angle * 7.0 + base * core::f32::consts::PI);
    let c = libm::sinf(angle * 13.0 + base * core::f32::consts::FRAC_PI_2);
    (a * 0.5 + b * 0.3 + c * 0.2) * 0.5 + 0.5
}

fn angle_bucket(angle: f32) -> u64 {
    ((angle * 1000.0) as u64).wrapping_mul(0x9E37_79B9)
}

fn unit_interval(raw: u64) -> f32 {
    (raw as u32) as f32 / u32::MAX as f32
}

/// 无锁可重入渲染单枚水彩 dab（PF-04 + FG-01 纸纹与湿边颜料沉淀调制）。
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
    let (dst_r, dst_g, dst_b, _) = (input[4], input[5], input[6], input[7]);
    let load = input[8];
    let wetness = input[9];
    let texture = if input[10].is_nan() {
        0.0
    } else {
        input[10].clamp(0.0, 1.0)
    };
    if load <= 0.0 || tip_a <= 0.0 {
        return 0;
    }
    let radius = size as f32 / 2.0;
    let mut state = (seed as u64) ^ 0xA076_1D64_78BD_642F;
    let pigment_base = 0.42 * pressure * load;
    let pull = (wetness * 0.8).clamp(0.0, 0.9);
    let mix = |tip: f32, dst: f32| tip * (1.0 - pull) + dst * pull;
    let r_u8 = (mix(tip_r, dst_r) * 255.0).clamp(0.0, 255.0) as u8;
    let g_u8 = (mix(tip_g, dst_g) * 255.0).clamp(0.0, 255.0) as u8;
    let b_u8 = (mix(tip_b, dst_b) * 255.0).clamp(0.0, 255.0) as u8;
    let r2 = radius * radius;
    let seed_u64 = seed as u64;
    let seed_f32 = seed as f32;
    let tooth_scale = 0.22 + 0.28 * texture;
    let settling_scale = texture * 0.35;
    let size_usize = size as usize;
    for y in 0..size {
        let dy = y as f32 + 0.5 - radius;
        let dy2 = dy * dy;
        let row = &mut dab[y as usize * size_usize * 4..(y as usize + 1) * size_usize * 4];
        for x in 0..size {
            let dx = x as f32 + 0.5 - radius;
            let dist_sq = dx * dx + dy2;
            let index = (x as usize) * 4;
            if dist_sq > r2 {
                row[index] = 0;
                row[index + 1] = 0;
                row[index + 2] = 0;
                row[index + 3] = 0;
                continue;
            }
            let distance = dist_sq.sqrt();
            let angle = libm::atan2f(dy, dx);
            let wobble = 0.72 + 0.28 * edge_wobble(seed_u64, angle);
            let edge_radius = radius * wobble;
            if distance > edge_radius {
                row[index] = 0;
                row[index + 1] = 0;
                row[index + 2] = 0;
                row[index + 3] = 0;
                continue;
            }
            let t = distance / edge_radius.max(0.001);
            let ring = 1.0 - ((t - 0.78) / 0.32).abs();
            // FG-01: texture > 0 激活纸纹颗粒与边缘颜料沉淀（texture == 0 保持原配方）
            let settling = 1.0 + settling_scale * smooth(((t - 0.65) / 0.35).clamp(0.0, 1.0));
            let deposit = (0.62 + 0.62 * smooth(ring.clamp(0.0, 1.0))) * settling;
            let raw_noise = (splitmix64(&mut state) >> 40) as f32 / 16_777_215.0;
            let paper_tooth = 1.0 - tooth_scale * raw_noise;
            let flow = 0.9 + 0.1 * libm::sinf(angle * 5.0 + seed_f32);
            // Feat-1: 干笔飞白（dry-brush flying-white）：低湿度 + 纸纹时，纸面高点跳过落墨形成自然飞白丝纹
            let dry_factor = ((0.25 - wetness) / 0.25).clamp(0.0, 1.0) * texture;
            let flying_white = if dry_factor > 0.01 {
                let grain_wave = 0.5 + 0.5 * libm::sinf(dx * 0.45 + dy * 0.15 + seed_f32 * 0.3);
                let tooth_height = raw_noise * 0.65 + grain_wave * 0.35;
                let cutoff = 1.0 - dry_factor * 0.58;
                if tooth_height > cutoff {
                    0.0
                } else {
                    1.0 - dry_factor * 0.25 * (tooth_height / cutoff.max(0.05))
                }
            } else {
                1.0
            };
            let coverage =
                (pigment_base * deposit * paper_tooth * flow * flying_white).clamp(0.0, 1.0);
            row[index] = r_u8;
            row[index + 1] = g_u8;
            row[index + 2] = b_u8;
            row[index + 3] = (coverage * 255.0).clamp(0.0, 255.0) as u8;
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

fn watercolor_dab_body(seed: u32, size: u32, pressure_milli: u32) -> u32 {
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
