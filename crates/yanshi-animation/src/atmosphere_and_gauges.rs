//! 氛围点光源、流转烟雾/鬼雾、有机湍流位移、程序化复古仪表与物理垂悬线缆。
//!
//! 覆盖国风暗室烛火/妖雾、独立艺术片进度条与情绪光效、以及复古丝网印合成器仪表/跳线等高表现力场景。

use serde::{Deserialize, Serialize};

/// 程序化复古仪表/UI 控件类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GaugeKind {
    /// 复古指针式 VU 音量/电平表（弧形刻度、红区、动态指针、边角铆钉）。
    #[default]
    VuMeter,
    /// 复古合成器旋钮（锯齿/齿轮轮廓、外环刻度、指针线与底部指示灯）。
    #[serde(alias = "knob")]
    RotaryKnob,
    /// CRT 示波器（暗底网格 + 动态正弦/谐波发光波形）。
    Oscilloscope,
    /// 极简几何进度条（适合电脑屏幕加载条→山坡匹配剪辑）。
    ProgressBar,
}

/// 实景摇曳点光源参数（烛火、火光、霓虹灯晕、LED 指示灯）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PointLightParams {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    pub color: [u8; 4],
    pub intensity: f32,
    pub flicker_hz: f32,
    pub flicker_amp: f32,
    pub falloff_power: f32,
    pub seed: u64,
}

/// 流转烟雾 / 鬼雾 / 气场粒子云参数（多倍频卷曲噪声）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SmokeFlowParams {
    pub primary_color: [u8; 4],
    pub secondary_color: [u8; 4],
    pub flow_x: f32,
    pub flow_y: f32,
    pub scale: f32,
    pub turbulence: f32,
    pub density: f32,
    pub region: Option<[f32; 4]>,
    pub seed: u64,
}

/// 程序化仪表参数。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ProceduralGaugeParams {
    pub gauge_kind: GaugeKind,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub primary_color: [u8; 4],
    pub accent_color: [u8; 4],
    pub bg_color: [u8; 4],
    pub outline_color: [u8; 4],
    pub seed: u64,
}

/// 物理垂悬线缆参数（悬链线/抛物线近似 + 微风/律动摆动）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CableParams {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub sag_px: f32,
    pub sway_amp: f32,
    pub sway_hz: f32,
    pub thickness: f32,
    pub color: [u8; 4],
    pub outline_color: Option<[u8; 4]>,
    pub seed: u64,
}

#[inline]
fn hash2d(ix: i32, iy: i32, seed: u64) -> f32 {
    let mut h = (ix as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ (iy as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9)
        ^ seed.wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^= h >> 30;
    h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h ^= h >> 27;
    ((h & 0x00ff_ffff) as f32) / 16_777_215.0
}

#[inline]
fn smooth_noise(x: f32, y: f32, seed: u64) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let a = hash2d(ix, iy, seed);
    let b = hash2d(ix + 1, iy, seed);
    let c = hash2d(ix, iy + 1, seed);
    let d = hash2d(ix + 1, iy + 1, seed);
    let top = a + (b - a) * ux;
    let bot = c + (d - c) * ux;
    top + (bot - top) * uy
}

#[inline]
fn fbm3(x: f32, y: f32, seed: u64) -> f32 {
    let n1 = smooth_noise(x, y, seed);
    let n2 = smooth_noise(x * 2.03 + 11.7, y * 2.03 - 5.3, seed.wrapping_add(31));
    let n3 = smooth_noise(x * 4.07 - 7.1, y * 4.07 + 19.4, seed.wrapping_add(97));
    n1 * 0.56 + n2 * 0.30 + n3 * 0.14
}

#[inline]
fn blend_pixel_over(dst: &mut [u8], idx: usize, sr: u8, sg: u8, sb: u8, sa: u8) {
    if sa == 0 {
        return;
    }
    let af = sa as f32 / 255.0;
    let da = dst[idx + 3] as f32 / 255.0;
    let out_a = af + da * (1.0 - af);
    if out_a <= 1e-5 {
        return;
    }
    for k in 0..3 {
        let sc = [sr, sg, sb][k] as f32;
        let dc = dst[idx + k] as f32;
        dst[idx + k] = ((sc * af + dc * da * (1.0 - af)) / out_a).clamp(0.0, 255.0) as u8;
    }
    dst[idx + 3] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
}

fn draw_filled_circle(dst: &mut [u8], w: u32, h: u32, cx: f32, cy: f32, r: f32, c: [u8; 4]) {
    let x0 = ((cx - r - 1.5).floor() as i32).max(0);
    let y0 = ((cy - r - 1.5).floor() as i32).max(0);
    let x1 = ((cx + r + 1.5).ceil() as i32).min(w as i32 - 1);
    let y1 = ((cy + r + 1.5).ceil() as i32).min(h as i32 - 1);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let cov = (r + 0.6 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                let idx = ((y as u32 * w + x as u32) * 4) as usize;
                let a = ((c[3] as f32) * cov).clamp(0.0, 255.0) as u8;
                blend_pixel_over(dst, idx, c[0], c[1], c[2], a);
            }
        }
    }
}

fn draw_thick_segment(
    dst: &mut [u8],
    w: u32,
    h: u32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    c: [u8; 4],
) {
    let half = (thickness * 0.5).max(0.5);
    let min_x = (x0.min(x1) - half - 1.5).floor().max(0.0) as i32;
    let min_y = (y0.min(y1) - half - 1.5).floor().max(0.0) as i32;
    let max_x = (x0.max(x1) + half + 1.5).ceil().min((w - 1) as f32) as i32;
    let max_y = (y0.max(y1) + half + 1.5).ceil().min((h - 1) as f32) as i32;
    let vx = x1 - x0;
    let vy = y1 - y0;
    let len2 = vx * vx + vy * vy;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let t = if len2 > 1e-6 {
                (((px - x0) * vx + (py - y0) * vy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let cx = x0 + vx * t;
            let cy = y0 + vy * t;
            let dist = ((px - cx) * (px - cx) + (py - cy) * (py - cy)).sqrt();
            let cov = (half + 0.6 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                let idx = ((y as u32 * w + x as u32) * 4) as usize;
                let a = ((c[3] as f32) * cov).clamp(0.0, 255.0) as u8;
                blend_pixel_over(dst, idx, c[0], c[1], c[2], a);
            }
        }
    }
}

fn draw_rounded_box(
    dst: &mut [u8],
    w: u32,
    h: u32,
    rx: f32,
    ry: f32,
    rw: f32,
    rh: f32,
    radius: f32,
    fill: [u8; 4],
    stroke: Option<([u8; 4], f32)>,
) {
    let rad = radius.min(rw * 0.5).min(rh * 0.5).max(0.0);
    let pad = stroke.map(|(_, sw)| sw).unwrap_or(0.0) + 2.0;
    let x0 = (rx - pad).floor().max(0.0) as i32;
    let y0 = (ry - pad).floor().max(0.0) as i32;
    let x1 = (rx + rw + pad).ceil().min((w - 1) as f32) as i32;
    let y1 = (ry + rh + pad).ceil().min((h - 1) as f32) as i32;
    let cx = rx + rw * 0.5;
    let cy = ry + rh * 0.5;
    let bx = rw * 0.5 - rad;
    let by = rh * 0.5 - rad;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let px = (x as f32 + 0.5 - cx).abs() - bx;
            let py = (y as f32 + 0.5 - cy).abs() - by;
            let ox = px.max(0.0);
            let oy = py.max(0.0);
            let sdf = (ox * ox + oy * oy).sqrt() + px.max(py).min(0.0) - rad;
            let idx = ((y as u32 * w + x as u32) * 4) as usize;
            if fill[3] > 0 {
                let cov = (0.6 - sdf).clamp(0.0, 1.0);
                if cov > 0.0 {
                    blend_pixel_over(dst, idx, fill[0], fill[1], fill[2], (fill[3] as f32 * cov) as u8);
                }
            }
            if let Some((sc, sw)) = stroke {
                let half = sw * 0.5;
                let scov = (half + 0.6 - sdf.abs()).clamp(0.0, 1.0);
                if scov > 0.0 {
                    blend_pixel_over(dst, idx, sc[0], sc[1], sc[2], (sc[3] as f32 * scov) as u8);
                }
            }
        }
    }
}

/// 对图层施加平滑有机湍流位移（适合鬼影、烛火热浪、水波与丝网印抖动）。
///
/// 优化：使用 X/Y 分离 1D 三角查表 + 源图非透明包围盒裁剪，跳过空白区域并削减 ~900× 三角计算。
pub fn apply_turbulence_displace(
    src: &[u8],
    w: u32,
    h: u32,
    amp: f32,
    scale: f32,
    hz: f32,
    frame: f32,
    fps: u32,
) -> Vec<u8> {
    if amp.abs() <= 1e-3 || w == 0 || h == 0 {
        return src.to_vec();
    }
    // 1. 先求非透明像素紧致包围盒
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;
    for y in 0..h {
        let row = (y * w) as usize * 4;
        for x in 0..w {
            if src[row + (x as usize) * 4 + 3] > 0 {
                found = true;
                if x < min_x { min_x = x; }
                if x >= max_x { max_x = x + 1; }
                if y < min_y { min_y = y; }
                if y >= max_y { max_y = y + 1; }
            }
        }
    }
    let mut out = vec![0u8; src.len()];
    if !found {
        return out;
    }

    let pad = amp.abs().ceil() as u32 + 2;
    let bx0 = min_x.saturating_sub(pad);
    let by0 = min_y.saturating_sub(pad);
    let bx1 = (max_x + pad).min(w);
    let by1 = (max_y + pad).min(h);

    // 2. 预计算 1D 分离三角项
    let inv_scale = 1.0 / scale.max(4.0);
    let t = (frame / fps.max(1) as f32) * hz * std::f32::consts::TAU;
    let half_amp = 0.5 * amp;
    let bw = (bx1 - bx0) as usize;
    let bh = (by1 - by0) as usize;
    let mut dx_x = Vec::with_capacity(bw);
    let mut dy_x = Vec::with_capacity(bw);
    for x in bx0..bx1 {
        let nx = x as f32 * inv_scale;
        dx_x.push((nx * 2.1 + t).sin() * half_amp);
        dy_x.push(-(nx * 1.5 + t * 0.61).cos() * half_amp);
    }
    let mut dx_y = Vec::with_capacity(bh);
    let mut dy_y = Vec::with_capacity(bh);
    for y in by0..by1 {
        let ny = y as f32 * inv_scale;
        dx_y.push((ny * 1.7 - t * 0.73).cos() * half_amp);
        dy_y.push((ny * 2.3 + t * 0.85).sin() * half_amp);
    }

    let max_wf = w as f32 - 1.001;
    let max_hf = h as f32 - 1.001;
    let wu = w as usize;
    for (yi, y) in (by0..by1).enumerate() {
        let yf = y as f32;
        let dxy = dx_y[yi];
        let dyy = dy_y[yi];
        let dst_row = (y as usize) * wu * 4;
        for (xi, x) in (bx0..bx1).enumerate() {
            let sx = (x as f32 + dx_x[xi] + dxy).clamp(0.0, max_wf);
            let sy = (yf + dy_x[xi] + dyy).clamp(0.0, max_hf);
            let x0 = sx as u32;
            let y0 = sy as u32;
            let x1 = (x0 + 1).min(w - 1);
            let y1 = (y0 + 1).min(h - 1);
            let i00 = ((y0 * w + x0) * 4) as usize;
            let i10 = ((y0 * w + x1) * 4) as usize;
            let i01 = ((y1 * w + x0) * 4) as usize;
            let i11 = ((y1 * w + x1) * 4) as usize;
            if (src[i00 + 3] | src[i10 + 3] | src[i01 + 3] | src[i11 + 3]) == 0 {
                continue;
            }
            let fx = sx - x0 as f32;
            let fy = sy - y0 as f32;
            let ifx = 1.0 - fx;
            let ify = 1.0 - fy;
            let w00 = ifx * ify;
            let w10 = fx * ify;
            let w01 = ifx * fy;
            let w11 = fx * fy;
            let di = dst_row + (x as usize) * 4;
            for k in 0..4 {
                let v = src[i00 + k] as f32 * w00
                    + src[i10 + k] as f32 * w10
                    + src[i01 + k] as f32 * w01
                    + src[i11 + k] as f32 * w11;
                out[di + k] = v.clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// 渲染实景摇曳点光源（烛火、火盆、幽光灯笼）。
///
/// 优化：预计算 512 项径向衰减/热核颜色查表 + 平方半径早退，零逐像素 `powf`。
pub fn rasterize_point_light(
    dst: &mut [u8],
    w: u32,
    h: u32,
    p: &PointLightParams,
    frame: f32,
    fps: u32,
) {
    let t = frame / fps.max(1) as f32;
    let phase = (p.seed as f32 * 0.37) % std::f32::consts::TAU;
    let flicker = 1.0
        + p.flicker_amp
            * (0.62 * (t * p.flicker_hz * std::f32::consts::TAU + phase).sin()
                + 0.38 * (t * p.flicker_hz * 2.31 * std::f32::consts::TAU + phase * 1.7).cos());
    let radius = (p.radius * (0.94 + 0.06 * flicker)).max(4.0);
    let intensity = (p.intensity * flicker).clamp(0.0, 3.0);
    if intensity <= 1e-4 || p.color[3] == 0 {
        return;
    }
    let falloff = p.falloff_power.clamp(0.5, 5.0);

    let x0 = ((p.x - radius).floor() as i32).max(0);
    let y0 = ((p.y - radius).floor() as i32).max(0);
    let x1 = ((p.x + radius).ceil() as i32).min(w as i32 - 1);
    let y1 = ((p.y + radius).ceil() as i32).min(h as i32 - 1);
    if x0 > x1 || y0 > y1 {
        return;
    }

    let cr = p.color[0] as f32;
    let cg = p.color[1] as f32;
    let cb = p.color[2] as f32;
    let ca = p.color[3] as f32 / 255.0;

    const LUT_N: usize = 512;
    let mut lut = [[0.0f32; 4]; LUT_N];
    for (i, slot) in lut.iter_mut().enumerate() {
        let norm = i as f32 / (LUT_N - 1) as f32;
        let atten = (1.0 - norm).powf(falloff) * intensity * ca;
        let sa = (atten * 255.0).clamp(0.0, 255.0);
        if sa > 0.01 {
            let hot = (1.0 - (norm * 3.5).clamp(0.0, 1.0)).powf(2.0) * 0.55;
            slot[0] = (cr + (255.0 - cr) * hot).clamp(0.0, 255.0);
            slot[1] = (cg + (255.0 - cg) * hot).clamp(0.0, 255.0);
            slot[2] = (cb + (255.0 - cb) * hot).clamp(0.0, 255.0);
            slot[3] = sa;
        }
    }

    let r2 = radius * radius;
    let inv_r_lut = (LUT_N - 1) as f32 / radius;
    let wu = w as usize;
    for y in y0..=y1 {
        let dy = y as f32 + 0.5 - p.y;
        let dy2 = dy * dy;
        let row_off = (y as usize) * wu * 4;
        let yf = y as f32;
        for x in x0..=x1 {
            let dx = x as f32 + 0.5 - p.x;
            let d2 = dx * dx + dy2;
            if d2 >= r2 {
                continue;
            }
            let li = ((d2.sqrt() * inv_r_lut) as usize).min(LUT_N - 1);
            let c = lut[li];
            if c[3] <= 0.01 {
                continue;
            }
            // Interleaved Gradient Noise (1-LSB dithering) to eliminate 8-bit dark-mode radial banding
            let ign = (52.9829189 * (0.06711056 * (x as f32) + 0.00583715 * yf).fract()).fract() - 0.5;
            let sa = (c[3] + ign).round().clamp(0.0, 255.0) as u8;
            if sa == 0 {
                continue;
            }
            let sr = (c[0] + ign).round().clamp(0.0, 255.0) as u8;
            let sg = (c[1] + ign).round().clamp(0.0, 255.0) as u8;
            let sb = (c[2] + ign).round().clamp(0.0, 255.0) as u8;
            let idx = row_off + (x as usize) * 4;
            if dst[idx + 3] == 0 {
                dst[idx] = sr;
                dst[idx + 1] = sg;
                dst[idx + 2] = sb;
                dst[idx + 3] = sa;
            } else {
                blend_pixel_over(dst, idx, sr, sg, sb, sa);
            }
        }
    }
}

/// 渲染流转烟雾 / 鬼雾 / 气场云雾（Domain-Warped fBM）。
///
/// 优化：当 `scale >= 24.0` 时在半分辨率（1/4 采样点）计算域扭曲噪声并双线性上采样，
/// 保持柔和烟雾质感的同时提速 ~4×。
pub fn rasterize_smoke_flow(
    dst: &mut [u8],
    w: u32,
    h: u32,
    p: &SmokeFlowParams,
    frame: f32,
    fps: u32,
) {
    let t = frame / fps.max(1) as f32;
    let (rx, ry, rw, rh) = match p.region {
        Some([x, y, rw, rh]) => (x, y, rw.max(1.0), rh.max(1.0)),
        None => (0.0, 0.0, w as f32, h as f32),
    };
    let x0 = rx.floor().max(0.0) as u32;
    let y0 = ry.floor().max(0.0) as u32;
    let x1 = (rx + rw).ceil().min(w as f32) as u32;
    let y1 = (ry + rh).ceil().min(h as f32) as u32;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let inv_scale = 1.0 / p.scale.max(12.0);
    let turb = p.turbulence.clamp(0.0, 3.0);
    let density = p.density.clamp(0.0, 2.0);
    let has_region = p.region.is_some();
    let fx_t = p.flow_x * t;
    let fy_t = p.flow_y * t;
    let seed_wy = p.seed.wrapping_add(53);
    let seed_v = p.seed.wrapping_add(131);

    let p0 = [
        p.primary_color[0] as f32,
        p.primary_color[1] as f32,
        p.primary_color[2] as f32,
        p.primary_color[3] as f32,
    ];
    let p1 = [
        p.secondary_color[0] as f32,
        p.secondary_color[1] as f32,
        p.secondary_color[2] as f32,
        p.secondary_color[3] as f32,
    ];

    let step = if p.scale >= 24.0 && (x1 - x0) >= 8 && (y1 - y0) >= 8 {
        2u32
    } else {
        1u32
    };

    if step == 2 {
        let gw = ((x1 - x0) / 2 + 2) as usize;
        let gh = ((y1 - y0) / 2 + 2) as usize;
        let mut grid = vec![0.0f32; gw * gh];
        for gy in 0..gh {
            let py = (y0 + (gy as u32) * 2).min(y1);
            let ny = (py as f32 - fy_t) * inv_scale;
            let row = gy * gw;
            for gx in 0..gw {
                let px = (x0 + (gx as u32) * 2).min(x1);
                let nx = (px as f32 - fx_t) * inv_scale;
                let wx = fbm3(nx + 1.7, ny + 9.2, p.seed) - 0.5;
                let wy = fbm3(nx + 8.3, ny + 2.8, seed_wy) - 0.5;
                grid[row + gx] = fbm3(nx + wx * turb * 2.2, ny + wy * turb * 2.2, seed_v);
            }
        }
        let wu = w as usize;
        for y in y0..y1 {
            let edge_y = if has_region {
                let vy = (y as f32 - ry) / rh;
                (vy * 4.0).min((1.0 - vy) * 4.0).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let dy = (y - y0) as usize;
            let gy = dy >> 1;
            let fy = if (dy & 1) == 0 { 0.0f32 } else { 0.5f32 };
            let r0 = gy * gw;
            let r1 = (gy + 1) * gw;
            let dst_row = (y as usize) * wu * 4;
            for x in x0..x1 {
                let dx = (x - x0) as usize;
                let gx = dx >> 1;
                let fx = if (dx & 1) == 0 { 0.0f32 } else { 0.5f32 };
                let v00 = grid[r0 + gx];
                let v10 = grid[r0 + gx + 1];
                let v01 = grid[r1 + gx];
                let v11 = grid[r1 + gx + 1];
                let v = (v00 + (v10 - v00) * fx) * (1.0 - fy) + (v01 + (v11 - v01) * fx) * fy;
                if v <= 0.365 {
                    continue;
                }
                let edge_x = if has_region {
                    let vx = (x as f32 - rx) / rw;
                    (vx * 4.0).min((1.0 - vx) * 4.0).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                let wisp = ((v - 0.36) / 0.52).clamp(0.0, 1.0);
                let a_norm = wisp * wisp * density * edge_x * edge_y;
                if a_norm <= 1e-3 {
                    continue;
                }
                let mix = ((v - 0.42) * 2.4).clamp(0.0, 1.0);
                let imix = 1.0 - mix;
                let sr = (p0[0] * imix + p1[0] * mix).clamp(0.0, 255.0) as u8;
                let sg = (p0[1] * imix + p1[1] * mix).clamp(0.0, 255.0) as u8;
                let sb = (p0[2] * imix + p1[2] * mix).clamp(0.0, 255.0) as u8;
                let base_a = p0[3] * imix + p1[3] * mix;
                let sa = (a_norm * base_a).clamp(0.0, 255.0) as u8;
                if sa == 0 {
                    continue;
                }
                let idx = dst_row + (x as usize) * 4;
                if dst[idx + 3] == 0 {
                    dst[idx] = sr;
                    dst[idx + 1] = sg;
                    dst[idx + 2] = sb;
                    dst[idx + 3] = sa;
                } else {
                    blend_pixel_over(dst, idx, sr, sg, sb, sa);
                }
            }
        }
        return;
    }

    let wu = w as usize;
    for y in y0..y1 {
        let edge_y = if has_region {
            let vy = (y as f32 - ry) / rh;
            (vy * 4.0).min((1.0 - vy) * 4.0).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let dst_row = (y as usize) * wu * 4;
        for x in x0..x1 {
            let edge_x = if has_region {
                let vx = (x as f32 - rx) / rw;
                (vx * 4.0).min((1.0 - vx) * 4.0).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let nx = (x as f32 - fx_t) * inv_scale;
            let ny = (y as f32 - fy_t) * inv_scale;
            let wx = fbm3(nx + 1.7, ny + 9.2, p.seed) - 0.5;
            let wy = fbm3(nx + 8.3, ny + 2.8, seed_wy) - 0.5;
            let v = fbm3(nx + wx * turb * 2.2, ny + wy * turb * 2.2, seed_v);
            if v <= 0.365 {
                continue;
            }
            let wisp = ((v - 0.36) / 0.52).clamp(0.0, 1.0);
            let a_norm = wisp * wisp * density * edge_x * edge_y;
            if a_norm <= 1e-3 {
                continue;
            }
            let mix = ((v - 0.42) * 2.4).clamp(0.0, 1.0);
            let imix = 1.0 - mix;
            let sr = (p0[0] * imix + p1[0] * mix).clamp(0.0, 255.0) as u8;
            let sg = (p0[1] * imix + p1[1] * mix).clamp(0.0, 255.0) as u8;
            let sb = (p0[2] * imix + p1[2] * mix).clamp(0.0, 255.0) as u8;
            let base_a = p0[3] * imix + p1[3] * mix;
            let sa = (a_norm * base_a).clamp(0.0, 255.0) as u8;
            if sa == 0 {
                continue;
            }
            let idx = dst_row + (x as usize) * 4;
            if dst[idx + 3] == 0 {
                dst[idx] = sr;
                dst[idx + 1] = sg;
                dst[idx + 2] = sb;
                dst[idx + 3] = sa;
            } else {
                blend_pixel_over(dst, idx, sr, sg, sb, sa);
            }
        }
    }
}

/// 渲染程序化复古仪表 / 合成器控件（VU 表、旋钮、CRT 示波器、极简进度条）。
pub fn rasterize_procedural_gauge(
    dst: &mut [u8],
    w: u32,
    h: u32,
    p: &ProceduralGaugeParams,
    value: f32,
    frame: f32,
    fps: u32,
) {
    let val = value.clamp(0.0, 1.0);
    match p.gauge_kind {
        GaugeKind::VuMeter => {
            // Cream/retro bezel box with rounded corners
            draw_rounded_box(
                dst,
                w,
                h,
                p.x,
                p.y,
                p.width,
                p.height,
                (p.height * 0.12).min(24.0),
                p.bg_color,
                Some((p.outline_color, 4.5)),
            );
            // Corner screws
            let r_screw = (p.height * 0.045).clamp(4.0, 10.0);
            let pad = r_screw * 2.4;
            for (sx, sy) in [
                (p.x + pad, p.y + p.height - pad),
                (p.x + p.width - pad, p.y + p.height - pad),
            ] {
                draw_filled_circle(dst, w, h, sx, sy, r_screw, [150, 142, 128, 255]);
                draw_thick_segment(
                    dst,
                    w,
                    h,
                    sx - r_screw * 0.6,
                    sy - r_screw * 0.6,
                    sx + r_screw * 0.6,
                    sy + r_screw * 0.6,
                    2.0,
                    p.outline_color,
                );
            }
            // Top-right peak LED
            let led_c = if val > 0.72 { p.accent_color } else { [90, 42, 42, 255] };
            draw_filled_circle(
                dst,
                w,
                h,
                p.x + p.width - pad * 1.1,
                p.y + pad * 1.1,
                r_screw * 1.15,
                led_c,
            );
            // Arc scale & ticks
            let pivot_x = p.x + p.width * 0.5;
            let pivot_y = p.y + p.height * 1.06;
            let arc_r = p.height * 0.78;
            let start_ang = -132.0_f32.to_radians();
            let end_ang = -48.0_f32.to_radians();
            let segs = 36;
            for i in 0..segs {
                let u0 = i as f32 / segs as f32;
                let u1 = (i + 1) as f32 / segs as f32;
                let a0 = start_ang + (end_ang - start_ang) * u0;
                let a1 = start_ang + (end_ang - start_ang) * u1;
                let is_red = u0 >= 0.72;
                let col = if is_red { p.accent_color } else { p.primary_color };
                let thick = if is_red { 12.0 } else { 3.0 };
                let r_line = if is_red { arc_r + 6.0 } else { arc_r };
                draw_thick_segment(
                    dst,
                    w,
                    h,
                    pivot_x + a0.cos() * r_line,
                    pivot_y + a0.sin() * r_line,
                    pivot_x + a1.cos() * r_line,
                    pivot_y + a1.sin() * r_line,
                    thick,
                    col,
                );
            }
            // Tick marks
            for i in 0..=12 {
                let u = i as f32 / 12.0;
                let a = start_ang + (end_ang - start_ang) * u;
                let len = if i % 3 == 0 { 16.0 } else { 9.0 };
                draw_thick_segment(
                    dst,
                    w,
                    h,
                    pivot_x + a.cos() * (arc_r - 2.0),
                    pivot_y + a.sin() * (arc_r - 2.0),
                    pivot_x + a.cos() * (arc_r + len),
                    pivot_y + a.sin() * (arc_r + len),
                    2.4,
                    p.outline_color,
                );
            }
            // Sweeping needle
            let needle_ang = start_ang + (end_ang - start_ang) * val;
            let needle_len = arc_r + 18.0;
            draw_thick_segment(
                dst,
                w,
                h,
                pivot_x,
                pivot_y,
                pivot_x + needle_ang.cos() * needle_len,
                pivot_y + needle_ang.sin() * needle_len,
                4.2,
                p.outline_color,
            );
        }
        GaugeKind::RotaryKnob => {
            let cx = p.x + p.width * 0.5;
            let cy = p.y + p.height * 0.5;
            let r = p.width.min(p.height) * 0.34;
            let start_ang = 135.0_f32.to_radians();
            let sweep = 270.0_f32.to_radians();
            // Outer radial ticks
            for i in 0..=16 {
                let u = i as f32 / 16.0;
                let a = start_ang + sweep * u;
                let r0 = r * 1.18;
                let r1 = r * if i % 4 == 0 { 1.46 } else { 1.34 };
                draw_thick_segment(
                    dst,
                    w,
                    h,
                    cx + a.cos() * r0,
                    cy + a.sin() * r0,
                    cx + a.cos() * r1,
                    cy + a.sin() * r1,
                    2.5,
                    p.outline_color,
                );
            }
            // Scalloped outer gear ring
            let cur_ang = start_ang + sweep * val;
            for k in 0..10 {
                let a = cur_ang + (k as f32) * std::f32::consts::TAU / 10.0;
                draw_filled_circle(
                    dst,
                    w,
                    h,
                    cx + a.cos() * (r * 0.92),
                    cy + a.sin() * (r * 0.92),
                    r * 0.24,
                    p.outline_color,
                );
            }
            draw_filled_circle(dst, w, h, cx, cy, r * 0.94, p.outline_color);
            draw_filled_circle(dst, w, h, cx, cy, r * 0.80, p.primary_color);
            // Pointer notch
            draw_thick_segment(
                dst,
                w,
                h,
                cx + cur_ang.cos() * (r * 0.25),
                cy + cur_ang.sin() * (r * 0.25),
                cx + cur_ang.cos() * (r * 0.78),
                cy + cur_ang.sin() * (r * 0.78),
                5.0,
                p.outline_color,
            );
            // Bottom indicator dots
            draw_filled_circle(dst, w, h, cx - r * 0.55, cy + r * 1.38, r * 0.12, p.bg_color);
            draw_filled_circle(dst, w, h, cx + r * 0.55, cy + r * 1.38, r * 0.12, p.accent_color);
        }
        GaugeKind::Oscilloscope => {
            draw_rounded_box(
                dst,
                w,
                h,
                p.x,
                p.y,
                p.width,
                p.height,
                8.0,
                p.bg_color,
                Some((p.outline_color, 3.5)),
            );
            // Subtle CRT grid
            let grid_c = [p.primary_color[0], p.primary_color[1], p.primary_color[2], 45];
            for i in 1..4 {
                let gy = p.y + p.height * (i as f32 / 4.0);
                draw_thick_segment(dst, w, h, p.x + 4.0, gy, p.x + p.width - 4.0, gy, 1.0, grid_c);
            }
            for i in 1..6 {
                let gx = p.x + p.width * (i as f32 / 6.0);
                draw_thick_segment(dst, w, h, gx, p.y + 4.0, gx, p.y + p.height - 4.0, 1.0, grid_c);
            }
            // Live animated waveform
            let t = frame / fps.max(1) as f32;
            let steps = 48usize;
            let cy = p.y + p.height * 0.5;
            let amp = p.height * (0.14 + 0.30 * val);
            let freq = 2.0 + val * 4.5;
            let mut prev = None;
            for i in 0..=steps {
                let u = i as f32 / steps as f32;
                let px = p.x + 8.0 + (p.width - 16.0) * u;
                let env = (u * std::f32::consts::PI).sin().powf(0.45);
                let wave = (u * freq * std::f32::consts::TAU - t * 8.0).sin()
                    + 0.35 * (u * freq * 2.0 * std::f32::consts::TAU + t * 5.0).cos();
                let py = cy + wave * amp * 0.72 * env;
                if let Some((lx, ly)) = prev {
                    draw_thick_segment(dst, w, h, lx, ly, px, py, 3.2, p.accent_color);
                }
                prev = Some((px, py));
            }
        }
        GaugeKind::ProgressBar => {
            draw_rounded_box(
                dst,
                w,
                h,
                p.x,
                p.y,
                p.width,
                p.height,
                0.0,
                p.bg_color,
                Some((p.outline_color, 3.0)),
            );
            let fill_w = (p.width - 6.0) * val;
            if fill_w > 1.0 {
                draw_rounded_box(
                    dst,
                    w,
                    h,
                    p.x + 3.0,
                    p.y + 3.0,
                    fill_w,
                    (p.height - 6.0).max(2.0),
                    0.0,
                    p.primary_color,
                    None,
                );
            }
        }
    }
}

/// 渲染物理垂悬线缆（模块化合成器跳线、电线、灯笼绳）。
pub fn rasterize_cable(
    dst: &mut [u8],
    w: u32,
    h: u32,
    p: &CableParams,
    frame: f32,
    fps: u32,
) {
    let t = frame / fps.max(1) as f32;
    let phase = (p.seed as f32 * 0.61) % std::f32::consts::TAU;
    let sway = (t * p.sway_hz * std::f32::consts::TAU + phase).sin() * p.sway_amp;
    let steps = 28usize;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let u = i as f32 / steps as f32;
        let sag_factor = 4.0 * u * (1.0 - u);
        let px = p.x0 + (p.x1 - p.x0) * u + sway * sag_factor;
        let py = p.y0 + (p.y1 - p.y0) * u + p.sag_px * sag_factor;
        pts.push((px, py));
    }
    if let Some(oc) = p.outline_color {
        for win in pts.windows(2) {
            draw_thick_segment(
                dst,
                w,
                h,
                win[0].0,
                win[0].1,
                win[1].0,
                win[1].1,
                p.thickness + 3.5,
                oc,
            );
        }
    }
    for win in pts.windows(2) {
        draw_thick_segment(
            dst,
            w,
            h,
            win[0].0,
            win[0].1,
            win[1].0,
            win[1].1,
            p.thickness,
            p.color,
        );
    }
    // Plug jacks at both ends
    let jack_r = (p.thickness * 0.9).max(3.5);
    draw_filled_circle(dst, w, h, p.x0, p.y0, jack_r, p.outline_color.unwrap_or(p.color));
    draw_filled_circle(dst, w, h, p.x1, p.y1, jack_r, p.outline_color.unwrap_or(p.color));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_light_smoke_gauge_and_cable_render_pixels() {
        let (w, h) = (160, 120);
        let mut buf = vec![0u8; (w * h * 4) as usize];

        rasterize_point_light(
            &mut buf,
            w,
            h,
            &PointLightParams {
                x: 80.0,
                y: 60.0,
                radius: 50.0,
                color: [255, 190, 90, 255],
                intensity: 1.0,
                flicker_hz: 6.0,
                flicker_amp: 0.15,
                falloff_power: 2.0,
                seed: 1,
            },
            3.0,
            24,
        );
        assert!(buf.chunks_exact(4).filter(|p| p[3] > 20).count() > 800);

        let mut sbuf = vec![0u8; (w * h * 4) as usize];
        rasterize_smoke_flow(
            &mut sbuf,
            w,
            h,
            &SmokeFlowParams {
                primary_color: [60, 190, 210, 220],
                secondary_color: [200, 240, 250, 240],
                flow_x: 24.0,
                flow_y: -12.0,
                scale: 28.0,
                turbulence: 1.2,
                density: 1.1,
                region: None,
                seed: 7,
            },
            5.0,
            24,
        );
        assert!(sbuf.chunks_exact(4).filter(|p| p[3] > 20).count() > 1000);

        let mut gbuf = vec![0u8; (w * h * 4) as usize];
        rasterize_procedural_gauge(
            &mut gbuf,
            w,
            h,
            &ProceduralGaugeParams {
                gauge_kind: GaugeKind::VuMeter,
                x: 10.0,
                y: 10.0,
                width: 140.0,
                height: 90.0,
                primary_color: [28, 24, 22, 255],
                accent_color: [224, 72, 68, 255],
                bg_color: [238, 226, 200, 255],
                outline_color: [22, 20, 18, 255],
                seed: 1,
            },
            0.78,
            2.0,
            24,
        );
        assert!(gbuf.chunks_exact(4).filter(|p| p[3] > 20).count() > 4000);

        let mut cbuf = vec![0u8; (w * h * 4) as usize];
        rasterize_cable(
            &mut cbuf,
            w,
            h,
            &CableParams {
                x0: 20.0,
                y0: 20.0,
                x1: 140.0,
                y1: 30.0,
                sag_px: 45.0,
                sway_amp: 8.0,
                sway_hz: 1.2,
                thickness: 4.0,
                color: [220, 80, 72, 255],
                outline_color: Some([20, 18, 16, 255]),
                seed: 3,
            },
            4.0,
            24,
        );
        assert!(cbuf.chunks_exact(4).filter(|p| p[3] > 20).count() > 200);

        let disp = apply_turbulence_displace(&gbuf, w, h, 4.0, 24.0, 2.0, 4.0, 24);
        assert_ne!(disp, gbuf);
    }
}
